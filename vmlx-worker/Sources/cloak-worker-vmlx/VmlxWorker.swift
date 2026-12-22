import CoreImage
import Foundation
import MLX
import MLXLLM
import MLXLMCommon
import RewriterKit
import Synchronization
import os

/// Runs one Local Llama conversation request (`L` frame) at a time on a pinned
/// pure-Swift vMLX / JANGH2 model (`osaurus-ai/vmlx-swift`). Speaks the exact
/// same `RewriterKit.Frames` binary protocol as `cloak-rewriter-llama`:
///
///     idle --conversation--> answering --answer written--> idle
///
/// Never serves `R` (rewrite) frames: prompt rewriting stays strictly on the
/// zero-HTTP `llama-worker` under Cloak's pinned GBNF grammars.
final class VmlxWorker: @unchecked Sendable {
    let pin: ModelPin
    let directory: URL
    let container: ModelContainer
    let batchEngine: BatchEngine
    /// Enables DSpark MTP speculative decoding on >=24 GB Macs (~12.9 GiB peak);
    /// uses lean autoregressive JANGH2 (~10.3 GiB peak, 57-63 tok/s) on 16 GB Macs.
    let useDSpark: Bool
    /// Resolved speculative decoding strategy (Inkling DSpark or bundle-native MTP such as Qwen 3.8 Flash Next).
    let defaultDraftStrategy: DraftStrategy?
    /// Human-readable label for startup diagnostics.
    let draftStrategyLabel: String
    /// True only when loaded through `VLMModelFactory` with a working vision tower.
    let supportsImages: Bool
    /// Ephemeral session cache chain key rotated on disconnect/lock to prevent cross-session KV reuse.
    private let cacheChainId = Mutex("cloak-local-\(UUID().uuidString)")
    private let host: ConversationFrameHost

    init(
        pin: ModelPin,
        directory: URL,
        container: ModelContainer,
        batchEngine: BatchEngine,
        supportsImages: Bool = false
    ) {
        self.pin = pin
        self.directory = directory
        self.container = container
        self.batchEngine = batchEngine
        self.supportsImages = supportsImages
        self.host = ConversationFrameHost(workerLabel: "vmlx", pin: pin)
        let requestedSpecMode = (ProcessInfo.processInfo.environment["CLOAK_LOCAL_SPEC_MODE"] ?? "dflash_mtp")
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        let specDisabled = requestedSpecMode == "off"
        // DSpark MTP speculative decoding is Inkling-specific (JANGH2 / mtp.safetensors) on >=24 GB Macs.
        let hasDSparkWeights = !specDisabled && pin.name.contains("inkling")
            && (FileManager.default.fileExists(atPath: directory.appending(path: "jang_config.json").path)
                || FileManager.default.fileExists(atPath: directory.appending(path: "mtp.safetensors").path))
        self.useDSpark = !supportsImages && hasDSparkWeights && ProcessInfo.processInfo.physicalMemory >= (24 << 30)
        if specDisabled {
            self.defaultDraftStrategy = nil
            self.draftStrategyLabel = "off"
        } else if self.useDSpark {
            self.defaultDraftStrategy = .dspark(drafterPath: directory)
            self.draftStrategyLabel = "dspark"
        } else if !pin.name.contains("inkling") {
            let configData = try? Data(contentsOf: directory.appending(path: "config.json"))
            if let dflash = Qwen4TurboProfile.resolveCompanionDFlash2(
                modelDirectory: directory,
                configData: configData,
                logger: log
            ) {
                // DFlash 2 and native MTP are mutually exclusive; companion DFlash 2 takes priority.
                self.defaultDraftStrategy = dflash.strategy
                self.draftStrategyLabel = dflash.label
            } else {
                let jangConfig: JangConfig? = JangLoader.isJangModel(at: directory)
                    ? (try? JangLoader.loadConfig(at: directory))
                    : nil
                let mtpStatus = try? MTPBundleInspector.inspect(
                    modelDirectory: directory,
                    jangConfig: jangConfig
                )
                let resolved = VMLXServerRuntimeSettings().resolvedMTPDraftStrategy(
                    configData: configData,
                    jangConfig: jangConfig,
                    status: mtpStatus,
                    bundleDirectory: directory)
                self.defaultDraftStrategy = resolved
                if let resolved {
                    self.draftStrategyLabel = String(describing: resolved)
                } else {
                    self.draftStrategyLabel = "none"
                }
            }
        } else {
            self.defaultDraftStrategy = nil
            self.draftStrategyLabel = "none"
        }
    }

    func receive(_ frame: Frames.Incoming) throws(ProtocolFault) {
        try host.receive(frame) { [self] conversation, answers, started in
            await self.respond(to: conversation, answers: answers, started: started)
        }
    }

    /// Rotates the ephemeral KV prefix cache chain ID and clears cached MLX buffers
    /// on disconnect, chat deletion, or Emergency Local Lock.
    func resetPrefixCacheSession() {
        cacheChainId.withLock { $0 = "cloak-local-\(UUID().uuidString)" }
        Memory.clearCache()
    }

    func finish() async {
        await host.finish { self.resetPrefixCacheSession() }
    }

    private func respond(
        to conversation: Conversation,
        answers: ModelPin.Answers,
        started: ContinuousClock.Instant
    ) async -> ConversationFrameHost.FrameReply {
        let maxContext = Int(answers.contextTokens)
        let rawMessages = conversation.messages
        if !supportsImages, rawMessages.contains(where: { !($0.images ?? []).isEmpty }) {
            log.error("rejected image-attached request on non-vision vmlx worker \(self.pin.name, privacy: .public)")
            return host.error(400, "vision is not loaded for \(pin.name); cannot process attached images")
        }
        let reasoningEffort = conversation.reasoningEffort ?? "medium"
        let toolSpecs = Self.parseToolSpecs(from: conversation.toolsJSON)

        do {
            let lmInput: LMInput = try await container.perform { context in
                let chatMessages: [Chat.Message] = try rawMessages.map { msg in
                    switch msg.role {
                    case "system":
                        return .system(msg.content)
                    case "tool":
                        return Chat.Message(
                            role: .tool,
                            content: msg.content,
                            toolCallId: msg.toolCallId
                        )
                    case "assistant":
                        let priorToolCalls: [ToolCall]? = msg.toolCalls.map { calls in
                            calls.map { wire in
                                let args = Self.parseToolArguments(from: wire.function.arguments)
                                return ToolCall(function: .init(name: wire.function.name, arguments: args))
                            }
                        }
                        return Chat.Message(
                            role: .assistant,
                            content: msg.content,
                            reasoningContent: msg.reasoningContent,
                            toolCalls: priorToolCalls
                        )
                    default:
                        if let encodedImages = msg.images, !encodedImages.isEmpty {
                            let decoded: [UserInput.Image] = try encodedImages.map { b64 in
                                guard let data = Data(base64Encoded: b64), let ci = CIImage(data: data) else {
                                    throw WorkerError("attached image could not be decoded")
                                }
                                return .ciImage(ci)
                            }
                            return .user(msg.content, images: decoded)
                        }
                        return .user(msg.content)
                    }
                }
                var additionalContext: [String: any Sendable] = ["reasoning_effort": reasoningEffort]
                additionalContext["enable_thinking"] = !(reasoningEffort == "low" || reasoningEffort == "none" || reasoningEffort == "minimal")
                let userInput = UserInput(
                    chat: chatMessages,
                    tools: toolSpecs,
                    additionalContext: additionalContext
                )
                return try await context.processor.prepare(input: userInput)
            }
            let promptCount = lmInput.text.tokens.size
            _ = Frames.phase(.tokenizeDone, tokenDelta: UInt32(min(promptCount, Int(UInt32.max))))
            let effortThinkingCap: Int = switch reasoningEffort {
            case "none", "minimal", "low": 1_536
            case "medium": 4_096
            default: LocalAnswerBudget.thinkingTokens
            }
            guard let budget = LocalAnswerBudget.compute(
                promptTokens: promptCount,
                maxContext: maxContext,
                thinkingCap: effortThinkingCap
            ) else {
                return host.error(413, "conversation too long", logInfo: "answer too long for pinned context")
            }

            var params = GenerateParameters(
                maxTokens: budget.maxTotalTokens,
                temperature: 0.7,
                topP: 0.95
            )
            params.cacheChainId = cacheChainId.withLock { $0 }
            if let defaultDraftStrategy {
                params.draftStrategy = defaultDraftStrategy
            }

            _ = Frames.phase(.prefillBegin)
            let stream = await batchEngine.generate(input: lmInput, parameters: params)
            var visible = ""
            var reasoning = ""
            var emittedToolCalls: [Conversation.ToolCallWire] = []
            var emitter = PartialFrameEmitter()
            var thinkingChunks = 0
            var answerChunks = 0
            var sawFirstGen = false
            var sawFirstVisible = false
            var info: GenerateCompletionInfo?
            var stoppedByBudget = false
            var channelClosed = false

            streamLoop: for await item in stream {
                if Task.isCancelled {
                    break streamLoop
                }
                switch item {
                case .chunk(let text):
                    guard !text.isEmpty else { continue }
                    if !sawFirstGen {
                        sawFirstGen = true
                        _ = Frames.phase(.prefillEnd)
                        _ = Frames.phase(.firstGenToken)
                    }
                    if !sawFirstVisible {
                        sawFirstVisible = true
                        _ = Frames.phase(.firstVisibleToken)
                    }
                    visible += text
                    answerChunks += 1
                    if !emitter.emitIfDue(visible, count: answerChunks) {
                        channelClosed = true
                        stoppedByBudget = false
                        visible = ""
                        break streamLoop
                    }
                    if answerChunks >= LocalAnswerBudget.answerTokens {
                        stoppedByBudget = true
                        break streamLoop
                    }
                case .reasoning(let text):
                    guard !text.isEmpty else { continue }
                    if !sawFirstGen {
                        sawFirstGen = true
                        _ = Frames.phase(.prefillEnd)
                        _ = Frames.phase(.firstGenToken)
                    }
                    reasoning += text
                    thinkingChunks += 1
                    if visible.isEmpty && emittedToolCalls.isEmpty && thinkingChunks >= budget.thinkingTokens {
                        break streamLoop
                    }
                case .info(let completionInfo):
                    info = completionInfo
                case .toolCall(let call):
                    if !sawFirstGen {
                        sawFirstGen = true
                        _ = Frames.phase(.prefillEnd)
                        _ = Frames.phase(.firstGenToken)
                    }
                    if !sawFirstVisible {
                        sawFirstVisible = true
                        _ = Frames.phase(.firstVisibleToken)
                    }
                    let callID = "call_\(UUID().uuidString.replacingOccurrences(of: "-", with: "").prefix(16))"
                    let argsJSON = Self.encodeToolArguments(call.function.arguments)
                    emittedToolCalls.append(
                        Conversation.ToolCallWire(
                            id: callID,
                            function: .init(name: call.function.name, arguments: argsJSON)
                        )
                    )
                case .prefillProgress, .toolCallProgress:
                    break
                @unknown default:
                    break
                }
            }

            if Task.isCancelled || channelClosed {
                return host.error(499, "cancelled", logInfo: "answer cancelled")
            }
            if visible.isEmpty && emittedToolCalls.isEmpty && thinkingChunks >= budget.thinkingTokens {
                return host.error(422, "thinking limit reached", logInfo: "answer exhausted thinking budget")
            }
            let trimmed = visible.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.isEmpty && emittedToolCalls.isEmpty {
                return thinkingChunks > 0
                    ? host.error(422, "thinking limit reached", logInfo: "answer exhausted thinking budget")
                    : host.failed("answer failed", detail: "empty answer")
            }
            emitter.flush(visible)
            let completionTokens = info?.generationTokenCount ?? (thinkingChunks + answerChunks)
            _ = Frames.phase(.decodeFinished, tokenDelta: UInt32(min(max(0, completionTokens), Int(UInt32.max))))
            let promptTokens = info?.promptTokenCount ?? promptCount
            let finishReason = !emittedToolCalls.isEmpty ? "tool_calls" : (stoppedByBudget ? "length" : "stop")
            return host.ok(
                started: started,
                text: visible,
                reasoning: reasoning.isEmpty ? nil : reasoning,
                toolCalls: emittedToolCalls,
                promptTokens: promptTokens,
                completionTokens: completionTokens,
                finishReason: finishReason
            )
        } catch is CancellationError {
            return host.error(499, "cancelled", logInfo: "answer cancelled")
        } catch {
            return host.failed("answer failed", detail: String(describing: error))
        }
    }

    private static func parseToolSpecs(from json: String?) -> [ToolSpec]? {
        guard let json, let data = json.data(using: .utf8),
            let raw = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]],
            !raw.isEmpty
        else {
            return nil
        }
        return raw.map { dict in
            dict.mapValues { convertToSendable($0) }
        }
    }

    private static func parseToolArguments(from json: String) -> [String: JSONValue] {
        guard let data = json.data(using: .utf8),
            let decoded = try? JSONDecoder().decode([String: JSONValue].self, from: data)
        else {
            return [:]
        }
        return decoded
    }

    private static func encodeToolArguments(_ arguments: [String: JSONValue]) -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard let data = try? encoder.encode(arguments),
            let text = String(data: data, encoding: .utf8)
        else {
            return "{}"
        }
        return text
    }

    private static func convertToSendable(_ value: Any) -> any Sendable {
        switch value {
        case let dict as [String: Any]:
            return dict.mapValues { convertToSendable($0) }
        case let array as [Any]:
            return array.map { convertToSendable($0) }
        case let s as String:
            return s
        case let n as NSNumber:
            if CFGetTypeID(n) == CFBooleanGetTypeID() {
                return n.boolValue
            }
            if Double(n.intValue) == n.doubleValue {
                return n.intValue
            }
            return n.doubleValue
        default:
            return String(describing: value)
        }
    }
}
