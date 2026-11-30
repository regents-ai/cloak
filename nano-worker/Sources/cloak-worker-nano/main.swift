import Foundation
import NanoWorkerCore
import RewriterKit
import Synchronization
import os

// cloak-worker-nano --name <model> --dir <model directory>
//
// Sandboxed Swift bridge to `nanoattention` (justrach/nanoattention, MIT) for
// accelerated Zig + Metal local inference on Apple Silicon (Inkling 2 Mini NVFP4
// + Single-Sync DFlash 2 speculative decoding + native Metal vision + persistent
// KV prefix caching). Speaks the exact same RewriterKit.Frames binary protocol
// as cloak-rewriter-llama and cloak-worker-vmlx.

private let log = Logger(subsystem: "sh.regents.cloak.worker.nano", category: "worker")

final class NanoWorker: @unchecked Sendable {
    private enum State {
        case idle
        case answering(Task<Void, Never>)
    }

    let pin: ModelPin
    let bridge: NanoSessionBridge
    private let state = Mutex(State.idle)

    init(pin: ModelPin, bridge: NanoSessionBridge) {
        self.pin = pin
        self.bridge = bridge
    }

    func receive(_ frame: Frames.Incoming) throws(ProtocolFault) {
        switch frame.kind {
        case .request, .conversation:
            try state.withLock { state throws(ProtocolFault) in
                guard case .idle = state else { throw ProtocolFault("request while busy") }
                state = .answering(Task.detached(priority: .userInitiated) {
                    await self.answer(frame)
                })
            }
        case .cancel:
            _ = cancel()
        }
    }

    func finish() async {
        await cancel()?.value
        bridge.shutdown()
    }

    private func cancel() -> Task<Void, Never>? {
        let task = state.withLock { state -> Task<Void, Never>? in
            guard case .answering(let t) = state else { return nil }
            t.cancel()
            return t
        }
        if task != nil {
            bridge.cancelCurrent()
        }
        return task
    }

    private func answer(_ frame: Frames.Incoming) async {
        let (status, reply): (UInt16, Data)
        switch frame.kind {
        case .conversation:
            (status, reply) = respond(toConversation: frame.payload)
        case .request, .cancel:
            log.info("rejected non-conversation frame on nano worker")
            (status, reply) = (400, Reply.error("invalid request"))
        }
        state.withLock { $0 = .idle }
        if !Frames.answer(status: status, body: reply) {
            log.info("supervisor channel closed while writing answer")
        }
    }

    private func respond(toConversation body: Data) -> (UInt16, Data) {
        guard let conversation = try? JSONDecoder().decode(Conversation.self, from: body) else {
            log.info("rejected invalid conversation frame on nano worker")
            return (400, Reply.error("invalid request"))
        }

        do {
            let result = try bridge.complete(conversation: conversation)
            if result.text.isEmpty && result.toolCalls.isEmpty && !(result.reasoning ?? "").isEmpty {
                return (422, Reply.error("thinking limit reached"))
            }
            log.info(
                "nano completed: prompt=\(result.promptTokens) reused=\(result.reusedPrefixTokens) out=\(result.completionTokens) prefill=\(String(format: "%.3f", result.prefillSeconds), privacy: .public)s decode=\(String(format: "%.3f", result.decodeSeconds), privacy: .public)s tools=\(result.toolCalls.count)"
            )
            return (
                200,
                Reply.completion(
                    model: pin.name,
                    text: result.text,
                    reasoning: result.reasoning,
                    toolCalls: result.toolCalls.isEmpty ? nil : result.toolCalls,
                    promptTokens: result.promptTokens,
                    completionTokens: result.completionTokens,
                    finishReason: result.finishReason
                )
            )
        } catch let err as NanoSessionBridge.BridgeError {
            switch err {
            case .contextTooLong:
                return (413, Reply.error("conversation too long"))
            case .cancelled:
                return (499, Reply.error("cancelled"))
            case .engineFailed(let detail):
                log.error("nano engine failed: \(detail, privacy: .public)")
                return (500, Reply.error(detail))
            }
        } catch {
            log.error("nano error: \(error.localizedDescription, privacy: .public)")
            return (500, Reply.error(error.localizedDescription))
        }
    }
}

@main
struct CloakNanoWorkerMain {
    static func main() async {
        Frames.claimOutput()
        signal(SIGPIPE, SIG_IGN)

        var arguments = [String: String]()
        var rest = CommandLine.arguments.dropFirst()
        while let flag = rest.popFirst() {
            guard ["--name", "--dir"].contains(flag), arguments[flag] == nil, let value = rest.popFirst() else {
                stop("usage: cloak-worker-nano --name <model> --dir <model directory>")
            }
            arguments[flag] = value
        }
        guard let name = arguments["--name"], let dir = arguments["--dir"] else {
            stop("usage: cloak-worker-nano --name <model> --dir <model directory>")
        }
        let directory = URL(filePath: dir, directoryHint: .isDirectory)

        let pin: ModelPin
        do {
            pin = try ModelPin.load(name: name)
        } catch {
            stop("cannot load \(name): \(error)")
        }
        guard pin.engine == .nano, let answers = pin.answers else {
            stop("\(name) is not a nano answer model")
        }
        do {
            try pin.verify(directory: directory)
        } catch {
            stop("cannot load \(name): \(error)", status: 3)
        }

        // Locate sibling `nano` binary and safe preset right beside this executable in `worker/`.
        let workerDir = URL(filePath: CommandLine.arguments[0]).standardizedFileURL.deletingLastPathComponent()
        let nanoBinary = workerDir.appending(path: "nano")
        let knobsFile = workerDir.appending(path: "inkling-safe.json")
        guard FileManager.default.isExecutableFile(atPath: nanoBinary.path) else {
            stop("nano engine binary missing at \(nanoBinary.path)")
        }
        guard FileManager.default.isReadableFile(atPath: knobsFile.path) else {
            stop("nano safe preset missing at \(knobsFile.path)")
        }

        let draftDir = directory.appending(path: "dflash2", directoryHint: .isDirectory)
        let hasDraft = FileManager.default.fileExists(atPath: draftDir.appending(path: "model.safetensors").path)
            && FileManager.default.fileExists(atPath: draftDir.appending(path: "config.json").path)

        let bridge = NanoSessionBridge(
            nanoBinary: nanoBinary,
            modelDirectory: directory,
            draftDirectory: hasDraft ? draftDir : nil,
            knobsFile: knobsFile,
            maxContext: Int(answers.contextTokens)
        )
        do {
            try bridge.ensureStarted()
        } catch {
            stop("failed to start nano session: \(error)")
        }

        let worker = NanoWorker(pin: pin, bridge: bridge)
        log.info("loaded nano worker \(name, privacy: .public) (ctx=\(answers.contextTokens), dflash2=\(hasDraft))")
        guard Frames.ready() else {
            bridge.shutdown()
            stop("supervisor channel closed")
        }

        do {
            for try await frame in Frames.incoming() {
                try worker.receive(frame)
            }
            await worker.finish()
        } catch {
            await worker.finish()
            stop("\(error)")
        }
    }

    private static func stop(_ message: String, status: Int32 = 1) -> Never {
        log.error("\(message, privacy: .public)")
        fputs("cloak-worker-nano: \(message)\n", stderr)
        exit(status)
    }
}
