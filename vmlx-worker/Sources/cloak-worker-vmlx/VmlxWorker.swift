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
    private enum State {
        case idle
        case answering(Task<Void, Never>)
    }

    /// Visible answer token budget for one Local chat turn (Decision R7).
    static let answerTokens = 4_096
    /// Separate thinking token budget for reasoning models like Inkling 2 Mini
    /// so long internal reasoning never starves the visible answer.
    static let thinkingTokens = 8_192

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
    private let state = Mutex(State.idle)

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
        // DSpark MTP speculative decoding is Inkling-specific (JANGH2 / mtp.safetensors) on >=24 GB Macs.
        let hasDSparkWeights = pin.name.contains("inkling")
            && (FileManager.default.fileExists(atPath: directory.appending(path: "jang_config.json").path)
                || FileManager.default.fileExists(atPath: directory.appending(path: "mtp.safetensors").path))
        self.useDSpark = !supportsImages && hasDSparkWeights && ProcessInfo.processInfo.physicalMemory >= (24 << 30)
        if self.useDSpark {
            self.defaultDraftStrategy = .dspark(drafterPath: directory)
            self.draftStrategyLabel = "dspark"
        } else if !pin.name.contains("inkling") {
            let configData = try? Data(contentsOf: directory.appending(path: "config.json"))
            let jangConfig: JangConfig? = JangLoader.isJangModel(at: directory)
                ? (try? JangLoader.loadConfig(at: directory))
                : nil
            let mtpStatus = try? MTPBundleInspector.inspect(modelDirectory: directory, jangConfig: jangConfig)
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
        } else {
            self.defaultDraftStrategy = nil
            self.draftStrategyLabel = "none"
        }
    }

    func receive(_ frame: Frames.Incoming) throws(ProtocolFault) {
        switch frame.kind {
        case .request, .conversation:
            try state.withLock { state throws(ProtocolFault) in
                guard case .idle = state else { throw ProtocolFault("request while busy") }
                state = .answering(Task { await self.answer(frame) })
            }
        case .cancel:
            _ = cancel()
        }
    }

    /// Rotates the ephemeral KV prefix cache chain ID and clears cached MLX buffers
    /// on disconnect, chat deletion, or Emergency Local Lock.
    func resetPrefixCacheSession() {
        cacheChainId.withLock { $0 = "cloak-local-\(UUID().uuidString)" }
        Memory.clearCache()
    }

    func finish() async {
        await cancel()?.value
        resetPrefixCacheSession()
    }

    private func cancel() -> Task<Void, Never>? {
        state.withLock { state in
            guard case .answering(let task) = state else { return nil }
            task.cancel()
            return task
        }
    }

    private func answer(_ frame: Frames.Incoming) async {
        let (status, reply): (UInt16, Data)
        switch frame.kind {
        case .conversation:
            (status, reply) = await respond(toConversation: frame.payload)
        case .request, .cancel:
            log.info("rejected non-conversation frame on vmlx worker")
            (status, reply) = (400, Reply.error("invalid request"))
        }
        state.withLock { $0 = .idle }
        // Reclaim temporary Metal/MLX activation buffers immediately after every turn.
        Memory.clearCache()
        if !Frames.answer(status: status, body: reply) {
            log.info("supervisor channel closed while writing answer")
        }
    }

    private func respond(toConversation body: Data) async -> (UInt16, Data) {
        guard let answers = pin.answers, let conversation = try? JSONDecoder().decode(Conversation.self, from: body) else {
            log.info("rejected invalid conversation frame on vmlx worker")
            return (400, Reply.error("invalid request"))
        }

        let maxContext = Int(answers.contextTokens)
        let rawMessages = conversation.messages
        if !supportsImages, rawMessages.contains(where: { !($0.images ?? []).isEmpty }) {
            log.error("rejected image-attached request on non-vision vmlx worker \(self.pin.name, privacy: .public)")
            return (400, Reply.error("vision is not loaded for \(pin.name); cannot process attached images"))
        }
        let reasoningEffort = conversation.reasoningEffort ?? "medium"
        let toolSpecs = Self.parseToolSpecs(from: conversation.toolsJSON)

        enum Outcome: Sendable {
            case ok(
                text: String,
                reasoning: String?,
                toolCalls: [Conversation.ToolCallWire],
                promptTokens: Int,
                completionTokens: Int,
                finishReason: String
            )
            case tooLong
            case thinkingExhausted
            case cancelled
            case failed(String)
        }

        let started = ContinuousClock.now
        let outcome: Outcome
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
                    additionalContext: additionalContext)
                return try await context.processor.prepare(input: userInput)
            }
            let promptCount = lmInput.text.tokens.size
            if promptCount + Self.answerTokens > maxContext {
                outcome = .tooLong
            } else {
                let availableTokens = maxContext - promptCount
                let effortThinkingCap: Int = switch reasoningEffort {
                case "none", "minimal", "low": 1_536
                case "medium": 4_096
                default: Self.thinkingTokens
                }
                let effectiveThinkingTokens = min(effortThinkingCap, max(0, availableTokens - Self.answerTokens))
                let effectiveMaxTokens = min(Self.answerTokens + effectiveThinkingTokens, availableTokens)
                var params = GenerateParameters(
                    maxTokens: effectiveMaxTokens,
                    temperature: 0.7,
                    topP: 0.95
                )
                params.cacheChainId = cacheChainId.withLock { $0 }
                if let defaultDraftStrategy {
                    params.draftStrategy = defaultDraftStrategy
                }
                let generateParams = params

                let stream = await batchEngine.generate(input: lmInput, parameters: generateParams)
                var visible = ""
                var reasoning = ""
                var emittedToolCalls: [Conversation.ToolCallWire] = []
                var lastEmitted = ""
                var lastEmit = ContinuousClock.now
                var thinkingChunks = 0
                var answerChunks = 0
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
                        visible += text
                        answerChunks += 1
                        let now = ContinuousClock.now
                        if visible != lastEmitted,
                            answerChunks % 4 == 0 || lastEmit.duration(to: now) >= .milliseconds(60)
                        {
                            lastEmitted = visible
                            lastEmit = now
                            if !Frames.partial(Data(lastEmitted.utf8)) {
                                channelClosed = true
                                stoppedByBudget = false
                                visible = ""
                                break streamLoop
                            }
                        }
                        if answerChunks >= Self.answerTokens {
                            stoppedByBudget = true
                            break streamLoop
                        }
                    case .reasoning(let text):
                        guard !text.isEmpty else { continue }
                        reasoning += text
                        thinkingChunks += 1
                        if visible.isEmpty && emittedToolCalls.isEmpty && thinkingChunks >= effectiveThinkingTokens {
                            break streamLoop
                        }
                    case .info(let completionInfo):
                        info = completionInfo
                    case .toolCall(let call):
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
                    outcome = .cancelled
                } else if visible.isEmpty && emittedToolCalls.isEmpty && thinkingChunks >= effectiveThinkingTokens {
                    outcome = .thinkingExhausted
                } else {
                    let trimmed = visible.trimmingCharacters(in: .whitespacesAndNewlines)
                    if trimmed.isEmpty && emittedToolCalls.isEmpty {
                        outcome = thinkingChunks > 0 ? .thinkingExhausted : .failed("empty answer")
                    } else {
                        if !visible.isEmpty, visible != lastEmitted {
                            _ = Frames.partial(Data(visible.utf8))
                        }
                        let completionTokens = info?.generationTokenCount ?? (thinkingChunks + answerChunks)
                        let promptTokens = info?.promptTokenCount ?? promptCount
                        let finishReason: String
                        if !emittedToolCalls.isEmpty {
                            finishReason = "tool_calls"
                        } else if stoppedByBudget {
                            finishReason = "length"
                        } else {
                            finishReason = "stop"
                        }
                        outcome = .ok(
                            text: visible,
                            reasoning: reasoning.isEmpty ? nil : reasoning,
                            toolCalls: emittedToolCalls,
                            promptTokens: promptTokens,
                            completionTokens: completionTokens,
                            finishReason: finishReason
                        )
                    }
                }
            }
        } catch is CancellationError {
            outcome = .cancelled
        } catch {
            outcome = .failed(String(describing: error))
        }

        switch outcome {
        case .ok(let text, let reasoning, let toolCalls, let promptTokens, let completionTokens, let finishReason):
            let elapsed = started.duration(to: .now)
            log.info(
                "vmlx answer \(finishReason, privacy: .public): \(promptTokens) prompt tokens, \(completionTokens) generated, \(toolCalls.count) tool_calls in \(elapsed, privacy: .public); active \(Memory.activeMemory) bytes"
            )
            return (
                200,
                Reply.completion(
                    model: pin.name,
                    text: text,
                    reasoning: reasoning,
                    toolCalls: toolCalls.isEmpty ? nil : toolCalls,
                    promptTokens: promptTokens,
                    completionTokens: completionTokens,
                    finishReason: finishReason)
            )
        case .tooLong:
            log.info("vmlx answer too long for pinned context")
            return (413, Reply.error("conversation too long"))
        case .thinkingExhausted:
            log.info("vmlx answer exhausted thinking budget")
            return (422, Reply.error("thinking limit reached"))
        case .cancelled:
            log.info("vmlx answer cancelled")
            return (499, Reply.error("cancelled"))
        case .failed(let detail):
            log.error("vmlx answer failed: \(detail, privacy: .public)")
            return (500, Reply.error("answer failed"))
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
