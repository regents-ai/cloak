import Foundation
import NanoWorkerCore
import RewriterKit
import Synchronization
import os

private let log = Logger(subsystem: "sh.regents.cloak.worker.nano", category: "worker")

final class NanoWorker: @unchecked Sendable {
    private enum State { case idle, answering(Task<Void, Never>) }
    let pin: ModelPin
    let bridge: NanoSessionBridge
    private let state = Mutex(State.idle)

    init(pin: ModelPin, bridge: NanoSessionBridge) { self.pin = pin; self.bridge = bridge }

    func receive(_ frame: Frames.Incoming) throws(ProtocolFault) {
        switch frame.kind {
        case .request, .conversation:
            try state.withLock { s throws(ProtocolFault) in
                guard case .idle = s else { throw ProtocolFault("request while busy") }
                let turn = bridge.beginTurn()
                s = .answering(Task.detached(priority: .userInitiated) { await self.answer(frame, turn: turn) })
            }
        case .cancel: _ = cancel()
        }
    }

    func finish() async { await cancel()?.value; bridge.shutdown() }

    private func cancel() -> Task<Void, Never>? {
        let task = state.withLock { s -> Task<Void, Never>? in
            guard case .answering(let t) = s else { return nil }; t.cancel(); return t
        }
        if task != nil { bridge.cancelCurrent() }
        return task
    }

    private func answer(_ frame: Frames.Incoming, turn: UInt64) async {
        let (status, reply): (UInt16, Data) = frame.kind == .conversation
            ? respond(toConversation: frame.payload, turn: turn)
            : { log.info("rejected non-conversation frame on nano worker"); return (400, Reply.error("invalid request")) }()
        state.withLock { $0 = .idle }
        if !Frames.answer(status: status, body: reply) { log.info("supervisor channel closed while writing answer") }
    }

    private func respond(toConversation body: Data, turn: UInt64) -> (UInt16, Data) {
        if Task.isCancelled { return (499, Reply.error("cancelled")) }
        guard let conversation = try? JSONDecoder().decode(Conversation.self, from: body) else {
            log.info("rejected invalid conversation frame on nano worker"); return (400, Reply.error("invalid request"))
        }
        do {
            let r = try bridge.complete(conversation: conversation, turn: turn)
            if r.text.isEmpty && r.toolCalls.isEmpty && !(r.reasoning ?? "").isEmpty { return (422, Reply.error("thinking limit reached")) }
            log.info("nano completed: prompt=\(r.promptTokens) reused=\(r.reusedPrefixTokens) out=\(r.completionTokens) prefill=\(String(format: "%.3f", r.prefillSeconds), privacy: .public)s decode=\(String(format: "%.3f", r.decodeSeconds), privacy: .public)s tools=\(r.toolCalls.count)")
            return (200, Reply.completion(model: pin.name, text: r.text, reasoning: r.reasoning, toolCalls: r.toolCalls.isEmpty ? nil : r.toolCalls, promptTokens: r.promptTokens, completionTokens: r.completionTokens, finishReason: r.finishReason))
        } catch let err as NanoSessionBridge.BridgeError {
            switch err {
            case .contextTooLong: return (413, Reply.error("conversation too long"))
            case .cancelled: return (499, Reply.error("cancelled"))
            case .engineFailed(let d): log.error("nano engine failed: \(d, privacy: .public)"); return (500, Reply.error(d))
            }
        } catch {
            log.error("nano error: \(error.localizedDescription, privacy: .public)"); return (500, Reply.error(error.localizedDescription))
        }
    }
}

@main
struct CloakNanoWorkerMain {
    static func main() async {
        let opts = WorkerBootstrap.initialize(
            usage: "usage: cloak-worker-nano --name <model> --dir <model directory>",
            validatePin: { ($0.engine == .nano && $0.answers != nil) ? nil : "\($0.name) is not a nano answer model" }
        )
        guard let answers = opts.pin.answers else { stop("\(opts.name) is not a nano answer model") }
        let workerDir = URL(filePath: CommandLine.arguments[0]).standardizedFileURL.deletingLastPathComponent()
        let nanoBinary = workerDir.appending(path: "nano")
        let preset = NanoDFlash2Preset.resolve(
            modelName: opts.name,
            modelDirectory: opts.directory,
            workerDirectory: workerDir
        )
        guard FileManager.default.isExecutableFile(atPath: nanoBinary.path) else {
            stop("nano engine binary missing at \(nanoBinary.path)")
        }
        guard FileManager.default.isReadableFile(atPath: preset.presetURL.path) else {
            stop("nano safe preset missing at \(preset.presetURL.path)")
        }
        let hasDraft = preset.draftPath != nil
        let bridge = NanoSessionBridge(
            nanoBinary: nanoBinary,
            modelDirectory: opts.directory,
            draftDirectory: preset.draftPath,
            knobsFile: preset.presetURL,
            maxContext: Int(answers.contextTokens),
            maxDraftTokens: hasDraft ? preset.maxDraftTokens : nil
        )
        do { try bridge.ensureStarted() } catch { stop("failed to start nano session: \(error)") }
        let worker = NanoWorker(pin: opts.pin, bridge: bridge)
        let familyName = preset.family.rawValue
        let ctxTokens = answers.contextTokens
        let maxDraft = preset.maxDraftTokens
        log.info(
            """
            loaded nano worker \(opts.name, privacy: .public) \
            (family=\(familyName, privacy: .public), ctx=\(ctxTokens), \
            dflash2=\(hasDraft), maxDraft=\(maxDraft))
            """
        )
        await WorkerBootstrap.runLoop(receive: { try worker.receive($0) }, finish: { await worker.finish() })
    }
}
