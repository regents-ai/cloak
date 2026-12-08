import Foundation
import Majorana1Metal
import MLX
import MLXLMCommon
import RewriterKit
import Synchronization
import os

/// Sandboxed pure-Swift Apple Silicon Metal worker for `SyzygyResearch/Majorana-1`
/// (`inkling_packed_v1`, 1.716 bpw trellis quantization of Inkling-2-Mini).
///
/// Speaks the exact same `RewriterKit.Frames` stdin/stdout protocol as `VmlxWorker`,
/// running directly from packed 5.59 GB trellis weights in ~5.98 GB GPU RAM (or ~3.91 GB
/// with `.flashSplitOuter` cold-expert mmap streaming on 8–12 GB machines).
final class MajoranaWorker: @unchecked Sendable {
    private enum State {
        case idle
        case answering(Task<Void, Never>)
    }

    static let answerTokens = 4_096
    static let thinkingTokens = 8_192
    private static let endMessageTokenID = 200_006
    private static let contentTextTokenID = 200_003

    let pin: ModelPin
    let model: MajoranaModel
    let tokenizer: any MLXLMCommon.Tokenizer
    private let state = Mutex(State.idle)

    static func isPackedBundle(at directory: URL) -> Bool {
        let fm = FileManager.default
        return fm.fileExists(atPath: directory.appending(path: "packed/experts/codebook.safetensors").path)
            && fm.fileExists(atPath: directory.appending(path: "packed/head/unembed.safetensors").path)
    }

    init(pin: ModelPin, model: MajoranaModel, tokenizer: any MLXLMCommon.Tokenizer) {
        self.pin = pin
        self.model = model
        self.tokenizer = tokenizer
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

    func finish() async {
        await cancel()?.value
        Memory.clearCache()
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
            log.info("rejected non-conversation frame on majorana worker")
            (status, reply) = (400, Reply.error("invalid request"))
        }
        state.withLock { $0 = .idle }
        Memory.clearCache()
        if !Frames.answer(status: status, body: reply) {
            log.info("supervisor channel closed while writing answer")
        }
    }

    private func respond(toConversation body: Data) async -> (UInt16, Data) {
        guard let answers = pin.answers, let conversation = try? JSONDecoder().decode(Conversation.self, from: body) else {
            return (400, Reply.error("invalid request"))
        }

        let started = ContinuousClock.now
        let maxContext = Int(answers.contextTokens)
        let effortLevel: Int = switch (conversation.reasoningEffort ?? "medium").lowercased() {
        case "none", "minimal": 0
        case "low": 1
        case "high": 3
        default: 2
        }

        let promptText = Self.formatInklingPrompt(messages: conversation.messages, effortLevel: effortLevel)
        let promptIDs = tokenizer.encode(text: promptText, addSpecialTokens: false)
        if promptIDs.isEmpty {
            return (400, Reply.error("empty prompt"))
        }
        if promptIDs.count + Self.answerTokens > maxContext {
            return (413, Reply.error("conversation too long"))
        }

        let availableTokens = maxContext - promptIDs.count
        let effortThinkingCap: Int = switch effortLevel {
        case 0: 512
        case 1: 1_536
        case 2: 4_096
        default: Self.thinkingTokens
        }
        let effectiveThinkingTokens = min(effortThinkingCap, max(0, availableTokens - Self.answerTokens))
        let maxTotalTokens = min(Self.answerTokens + effectiveThinkingTokens, availableTokens)

        let cache = model.makeCache()
        var logits = model.forwardLastLogits(promptIDs, cache: cache)
        var nextTok = Int(argMax(logits).item(Int32.self))

        var inAnswer = (effortLevel == 0)
        var thinkingIDs: [Int] = []
        var answerIDs: [Int] = []
        var lastEmitted = ""
        var lastEmit = ContinuousClock.now
        var stoppedByBudget = false
        var channelClosed = false
        var generatedCount = 0

        while generatedCount < maxTotalTokens {
            if Task.isCancelled {
                return (499, Reply.error("cancelled"))
            }
            if nextTok == Self.endMessageTokenID {
                break
            }
            generatedCount += 1

            if !inAnswer && nextTok == Self.contentTextTokenID {
                inAnswer = true
            } else if inAnswer {
                answerIDs.append(nextTok)
                let now = ContinuousClock.now
                if answerIDs.count % 4 == 0 || lastEmit.duration(to: now) >= .milliseconds(60) {
                    let visible = tokenizer.decode(tokenIds: answerIDs, skipSpecialTokens: true)
                    if visible != lastEmitted {
                        lastEmitted = visible
                        lastEmit = now
                        if !Frames.partial(Data(visible.utf8)) {
                            channelClosed = true
                            break
                        }
                    }
                }
                if answerIDs.count >= Self.answerTokens {
                    stoppedByBudget = true
                    break
                }
            } else {
                thinkingIDs.append(nextTok)
                if thinkingIDs.count >= effectiveThinkingTokens {
                    break
                }
            }

            logits = model.forwardLastLogits([nextTok], cache: cache)
            nextTok = Int(argMax(logits).item(Int32.self))
        }

        if Task.isCancelled || channelClosed {
            return (499, Reply.error("cancelled"))
        }

        let visibleText = tokenizer.decode(tokenIds: answerIDs, skipSpecialTokens: true)
        let reasoningText = thinkingIDs.isEmpty ? nil : tokenizer.decode(tokenIds: thinkingIDs, skipSpecialTokens: true)
        let trimmed = visibleText.trimmingCharacters(in: .whitespacesAndNewlines)

        if trimmed.isEmpty {
            if !thinkingIDs.isEmpty && thinkingIDs.count >= effectiveThinkingTokens {
                return (422, Reply.error("thinking limit reached"))
            }
            return (500, Reply.error("empty answer"))
        }

        if visibleText != lastEmitted {
            _ = Frames.partial(Data(visibleText.utf8))
        }

        let elapsed = started.duration(to: .now)
        let finishReason = stoppedByBudget ? "length" : "stop"
        log.info(
            "majorana1 answer \(finishReason, privacy: .public): \(promptIDs.count) prompt tokens, \(generatedCount) generated in \(elapsed, privacy: .public); active \(Memory.activeMemory) bytes"
        )
        return (
            200,
            Reply.completion(
                model: pin.name,
                text: visibleText,
                reasoning: reasoningText,
                toolCalls: nil,
                promptTokens: promptIDs.count,
                completionTokens: generatedCount,
                finishReason: finishReason
            )
        )
    }

    private static func formatInklingPrompt(messages: [Conversation.Message], effortLevel: Int) -> String {
        var out = ""
        var hasSystem = false
        for msg in messages {
            switch msg.role {
            case "system":
                hasSystem = true
                out += "<|message_system|><|content_text|>Thinking effort level: \(effortLevel)\n\(msg.content)<|end_message|>"
            case "assistant":
                out += "<|message_model|><|content_text|>\(msg.content)<|end_message|>"
            default:
                if !hasSystem {
                    hasSystem = true
                    out += "<|message_system|><|content_text|>Thinking effort level: \(effortLevel)<|end_message|>"
                }
                out += "<|message_user|><|content_text|>\(msg.content)<|end_message|>"
            }
        }
        if !hasSystem {
            out = "<|message_system|><|content_text|>Thinking effort level: \(effortLevel)<|end_message|>" + out
        }
        if effortLevel == 0 {
            out += "<|message_model|><|content_thought|><|content_text|>"
        } else {
            out += "<|message_model|><|content_thought|>"
        }
        return out
    }
}
