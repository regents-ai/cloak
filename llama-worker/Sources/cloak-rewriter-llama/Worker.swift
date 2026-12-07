import Foundation
import LlamaEngine
import RewriterKit
import Synchronization
import os

/// Runs one request at a time (MAC03): rewrite/details (`R`) or Local Llama answer (`L`).
final class Worker: Sendable {
    private enum State { case idle, answering(Task<Void, Never>) }
    static let answerTokens: Int32 = 4_096
    static let thinkingTokens: Int32 = 8_192

    let pin: ModelPin; let engine: Engine
    private let state = Mutex(State.idle)

    init(pin: ModelPin, engine: Engine) { self.pin = pin; self.engine = engine }

    func receive(_ frame: Frames.Incoming) throws(ProtocolFault) {
        switch frame.kind {
        case .request, .conversation:
            try state.withLock { s throws(ProtocolFault) in
                guard case .idle = s else { throw ProtocolFault("request while busy") }
                engine.arm()
                s = .answering(Task { await answer(frame) })
            }
        case .cancel: _ = cancel()
        }
    }

    func finish() async { await cancel()?.value }

    private func cancel() -> Task<Void, Never>? {
        state.withLock { s in
            guard case .answering(let task) = s else { return nil }
            engine.cancel(); return task
        }
    }

    private func answer(_ frame: Frames.Incoming) async {
        let (status, reply) = frame.kind == .conversation ? await respond(toConversation: frame.payload) : await respond(to: frame.payload)
        state.withLock { $0 = .idle }
        if !Frames.answer(status: status, body: reply) { log.info("supervisor channel closed while writing answer") }
    }

    private func respond(to body: Data) async -> (UInt16, Data) {
        guard let request = try? JSONDecoder().decode(ChatRequest.self, from: body), request.model == pin.name,
              let (ask, grammar) = engine.grammar(for: request) else {
            log.info("rejected a request that is neither the daemon's rewrite request nor Cloak's details request, or went to a model that never rewords")
            return (400, Reply.error("invalid request"))
        }
        let name = ask == .rewrite ? "rewrite" : "details"
        let r = await engine.rewrite(request, grammar: grammar)
        let finishReason: String
        switch r.finish {
        case .stop: finishReason = "stop"
        case .length: finishReason = "length"
        case .tooLong, .thinkingExhausted: preconditionFailure("only a Local Llama answer has a cap")
        case .cancelled: log.info("\(name, privacy: .public) cancelled"); return (499, Reply.error("cancelled"))
        case .failed(let step, let code):
            log.error("\(name, privacy: .public) failed at its \(step, privacy: .public) step, llama.cpp code \(code)")
            return (500, Reply.error("rewrite failed"))
        }
        log.info("\(name, privacy: .public) \(finishReason, privacy: .public): \(r.promptTokens) prompt tokens in \(r.promptSeconds, format: .fixed(precision: 2)) s, \(r.generatedTokens) generated in \(r.generateSeconds, format: .fixed(precision: 2)) s; context \(r.contextTokens) tokens, Metal allocated \(r.metalAllocatedBytes) bytes")
        return (200, Reply.completion(model: pin.name, text: r.text, promptTokens: r.promptTokens, completionTokens: r.generatedTokens, finishReason: finishReason))
    }

    private func respond(toConversation body: Data) async -> (UInt16, Data) {
        guard let answers = pin.answers, let conversation = try? JSONDecoder().decode(Conversation.self, from: body) else {
            log.info("rejected a conversation that is not a Local Llama chat, or went to a model that does not answer them")
            return (400, Reply.error("invalid request"))
        }
        var decodedImages: [[Data]] = [], totalImages = 0
        decodedImages.reserveCapacity(conversation.messages.count)
        for msg in conversation.messages {
            guard let encodedList = msg.images, !encodedList.isEmpty else { decodedImages.append([]); continue }
            guard engine.supportsVision else {
                log.info("rejected image input for model without a vision projector")
                return (400, Reply.error("model does not support image input"))
            }
            var list: [Data] = []; list.reserveCapacity(encodedList.count)
            for encoded in encodedList {
                guard let raw = Data(base64Encoded: encoded), !raw.isEmpty else {
                    log.info("rejected invalid base64 image payload"); return (400, Reply.error("invalid image payload"))
                }
                list.append(raw)
            }
            totalImages += list.count; decodedImages.append(list)
        }
        let a = await engine.answer(conversation, decodedImages: totalImages > 0 ? decodedImages : nil,
                                    maxAnswerTokens: Self.answerTokens, maxThinkingTokens: Self.thinkingTokens,
                                    maxContext: answers.contextTokens) { [engine] partial in
            if !Frames.partial(Data(partial.utf8)) { engine.cancel() }
        }
        let finishReason: String
        switch a.finish {
        case .stop: finishReason = "stop"
        case .length: finishReason = "length"
        case .tooLong: log.info("answer too long: \(a.promptTokens) prompt tokens"); return (413, Reply.error("conversation too long"))
        case .thinkingExhausted: log.info("answer exhausted thinking budget after \(a.generatedTokens) tokens"); return (422, Reply.error("thinking limit reached"))
        case .cancelled: log.info("answer cancelled"); return (499, Reply.error("cancelled"))
        case .failed(let step, let code):
            log.error("answer failed at its \(step, privacy: .public) step, llama.cpp code \(code)")
            return (500, Reply.error("answer failed"))
        }
        log.info("answer \(finishReason, privacy: .public): \(a.promptTokens) prompt tokens in \(a.promptSeconds, format: .fixed(precision: 2)) s, \(a.generatedTokens) generated in \(a.generateSeconds, format: .fixed(precision: 2)) s; context \(a.contextTokens) tokens, Metal allocated \(a.metalAllocatedBytes) bytes")
        return (200, Reply.completion(model: pin.name, text: a.text, reasoning: a.reasoning, promptTokens: a.promptTokens, completionTokens: a.generatedTokens, finishReason: finishReason))
    }
}
