import Foundation
import RewriterKit

/// Persistent bridge to `nanoattention`'s `nano session` subprocess (Zig + Metal) with exact-prefix KV reuse.
public final class NanoSessionBridge: @unchecked Sendable {
    public enum BridgeError: Error, LocalizedError, Sendable {
        case contextTooLong, engineFailed(String), cancelled
        public var errorDescription: String? {
            switch self { case .contextTooLong: "conversation too long"; case .engineFailed(let d): d; case .cancelled: "cancelled" }
        }
    }

    public struct TurnResult: Sendable {
        public let text: String; public let reasoning: String?; public let toolCalls: [Conversation.ToolCallWire]
        public let finishReason: String; public let promptTokens: Int; public let completionTokens: Int
        public let reusedPrefixTokens: Int; public let prefillSeconds: Double; public let decodeSeconds: Double
    }

    private struct SessionRequest: Encodable {
        let id: UInt32; let tokens: [UInt32]; let images: [String]?; let max_image_tokens: UInt32?; let max_tokens: UInt32; let reset: Bool
    }
    private struct SessionResponse: Decodable {
        let id: UInt32; let tokens: [UInt32]; let eos: Bool; let cache_before: UInt32; let cache_after: UInt32
        let reused_prefix_tokens: UInt32?; let prefill_seconds: Double?; let decode_seconds: Double?; let image_token_counts: [UInt32]?
    }

    public static let maxTurnTokens = 8_192
    public static let minAnswerReserve = 128
    public static let defaultMaxImageTokens: UInt32 = 1024

    public let nanoBinary: URL
    public let modelDirectory: URL
    public let draftDirectory: URL?
    public let knobsFile: URL
    public let maxContext: Int
    public let maxDraftTokens: Int?

    private let lock = NSLock(), stderrLock = NSLock()
    private var process: Process?, activeHelper: Process?, stdinPipe: Pipe?, stdoutPipe: Pipe?, stderrPipe: Pipe?
    private var stderrTail = Data(), lineBuffer = Data(), nextID: UInt32 = 1
    private var turnGeneration: UInt64 = 0, cancelledGeneration: UInt64 = 0
    private var cachedTokens: [UInt32] = [], cachedKVLength = 0, cachedImageURIs: [String] = []

    public init(
        nanoBinary: URL,
        modelDirectory: URL,
        draftDirectory: URL?,
        knobsFile: URL,
        maxContext: Int,
        maxDraftTokens: Int? = nil
    ) {
        self.nanoBinary = nanoBinary
        self.modelDirectory = modelDirectory
        self.draftDirectory = draftDirectory
        self.knobsFile = knobsFile
        self.maxContext = maxContext
        self.maxDraftTokens = maxDraftTokens
    }

    deinit { shutdown() }

    public func ensureStarted() throws {
        lock.lock(); defer { lock.unlock() }
        if process?.isRunning == true { return }
        try startLocked()
    }

    public func beginTurn() -> UInt64 { lock.lock(); defer { lock.unlock() }; turnGeneration &+= 1; return turnGeneration }
    private func isCancelled(_ turn: UInt64) -> Bool { lock.lock(); defer { lock.unlock() }; return cancelledGeneration == turn }

    public func cancelCurrent() {
        let (helper, teardown): (Process?, (Process?, FileHandle?, FileHandle?)) = lock.withLock {
            cancelledGeneration = turnGeneration
            return (activeHelper, takeTeardownLocked())
        }
        if let h = helper, h.isRunning { h.terminate() }
        Self.finishTeardown(teardown)
    }
    public func shutdown() { cancelCurrent() }

    public func complete(conversation: Conversation, turn: UInt64? = nil) throws -> TurnResult {
        let gen = turn ?? beginTurn()
        guard !isCancelled(gen) else { throw BridgeError.cancelled }
        let rendered = InklingTemplate.render(messages: conversation.messages, reasoningEffort: conversation.reasoningEffort, toolsJSON: conversation.toolsJSON)
        let promptTokens = try tokenize(rendered.prompt, turn: gen)
        guard !isCancelled(gen) else { throw BridgeError.cancelled }
        guard !promptTokens.isEmpty else { throw BridgeError.engineFailed("empty tokenized prompt") }
        if promptTokens.count + rendered.imageDataURIs.count * Int(Self.defaultMaxImageTokens) + Self.minAnswerReserve > maxContext {
            throw BridgeError.contextTooLong
        }
        let (req, reader, resetUsed, prefixReused) = try prepareAndSend(promptTokens: promptTokens, imageDataURIs: rendered.imageDataURIs, turn: gen)
        let resp: SessionResponse
        do { resp = try readResponse(expectedID: req.id, reader: reader, turn: gen) }
        catch {
            let (wasCancelled, teardown): (Bool, (Process?, FileHandle?, FileHandle?)) = lock.withLock { (cancelledGeneration == gen, takeTeardownLocked()) }
            Self.finishTeardown(teardown)
            throw wasCancelled ? BridgeError.cancelled : error
        }

        guard !isCancelled(gen) else { throw BridgeError.cancelled }
        lock.lock()
        if resetUsed { cachedTokens = promptTokens + resp.tokens; cachedImageURIs = rendered.imageDataURIs }
        else { cachedTokens.append(contentsOf: req.tokens); cachedTokens.append(contentsOf: resp.tokens) }
        cachedKVLength = Int(resp.cache_after)
        lock.unlock()

        let parsed = InklingParser.parse(specialText: try detokenizeSpecial(resp.tokens, turn: gen), declaredTools: rendered.declaredToolNames, stoppedByEOS: resp.eos)
        guard !isCancelled(gen) else { throw BridgeError.cancelled }
        return TurnResult(
            text: parsed.text, reasoning: parsed.reasoning, toolCalls: parsed.toolCalls, finishReason: parsed.finishReason,
            promptTokens: promptTokens.count, completionTokens: resp.tokens.count,
            reusedPrefixTokens: Int(resp.reused_prefix_tokens ?? UInt32(prefixReused)),
            prefillSeconds: resp.prefill_seconds ?? 0, decodeSeconds: resp.decode_seconds ?? 0
        )
    }

    public static func planSuffix(
        promptTokens: [UInt32], imageDataURIs: [String], cachedTokens: [UInt32], cachedImageURIs: [String]
    ) -> (tokensToSend: [UInt32], imagesToSend: [String], reset: Bool, reusedPrefix: Int) {
        if imageDataURIs == cachedImageURIs, !cachedTokens.isEmpty, promptTokens.count > cachedTokens.count, promptTokens.starts(with: cachedTokens) {
            return (Array(promptTokens[cachedTokens.count...]), [], false, cachedTokens.count)
        }
        return (promptTokens, imageDataURIs, true, 0)
    }

    private func prepareAndSend(promptTokens: [UInt32], imageDataURIs: [String], turn: UInt64) throws -> (SessionRequest, FileHandle, Bool, Int) {
        lock.lock(); defer { lock.unlock() }
        guard cancelledGeneration != turn else { throw BridgeError.cancelled }
        if process?.isRunning != true { try startLocked() }
        let plan = Self.planSuffix(promptTokens: promptTokens, imageDataURIs: imageDataURIs, cachedTokens: cachedTokens, cachedImageURIs: cachedImageURIs)
        let available = maxContext - (plan.reset ? 0 : cachedKVLength) - plan.tokensToSend.count - plan.imagesToSend.count * Int(Self.defaultMaxImageTokens)
        guard available >= Self.minAnswerReserve else { throw BridgeError.contextTooLong }
        let reqID = nextID; nextID &+= 1
        let req = SessionRequest(
            id: reqID, tokens: plan.tokensToSend, images: plan.imagesToSend.isEmpty ? nil : plan.imagesToSend,
            max_image_tokens: plan.imagesToSend.isEmpty ? nil : Self.defaultMaxImageTokens,
            max_tokens: UInt32(min(Self.maxTurnTokens, available)), reset: plan.reset
        )
        guard let writer = stdinPipe?.fileHandleForWriting, let reader = stdoutPipe?.fileHandleForReading else {
            throw BridgeError.engineFailed("nano session pipe unavailable")
        }
        var data = try JSONEncoder().encode(req); data.append(0x0A)
        try writer.write(contentsOf: data)
        return (req, reader, plan.reset, plan.reusedPrefix)
    }

    private func readResponse(expectedID: UInt32, reader: FileHandle, turn: UInt64) throws -> SessionResponse {
        while true {
            let lineResult: (cancelled: Bool, line: Data?) = lock.withLock {
                if cancelledGeneration == turn { return (true, nil) }
                guard let nl = lineBuffer.firstIndex(of: 0x0A) else { return (false, nil) }
                let lineData = lineBuffer.subdata(in: lineBuffer.startIndex..<nl)
                lineBuffer.removeSubrange(lineBuffer.startIndex...nl)
                return (false, lineData)
            }
            if lineResult.cancelled { throw BridgeError.cancelled }
            if let lineData = lineResult.line {
                if lineData.isEmpty { continue }
                if let resp = try? JSONDecoder().decode(SessionResponse.self, from: lineData) {
                    guard resp.id == expectedID else { throw BridgeError.engineFailed("nano session response id mismatch (\(resp.id) != \(expectedID))") }
                    return resp
                }
                let raw = String(decoding: lineData, as: UTF8.self)
                if raw.localizedCaseInsensitiveContains("ContextExhausted") { throw BridgeError.contextTooLong }
                throw BridgeError.engineFailed("unexpected nano session reply: \(raw.prefix(240))")
            }
            let chunk = reader.availableData
            if chunk.isEmpty {
                if isCancelled(turn) { throw BridgeError.cancelled }
                let errText = drainStderrSnippet()
                if errText.localizedCaseInsensitiveContains("ContextExhausted") { throw BridgeError.contextTooLong }
                throw BridgeError.engineFailed(errText.isEmpty ? "nano session exited unexpectedly" : errText)
            }
            let cancelled = lock.withLock { () -> Bool in
                guard cancelledGeneration != turn else { return true }
                lineBuffer.append(chunk)
                return false
            }
            if cancelled { throw BridgeError.cancelled }
        }
    }

    private func drainStderrSnippet() -> String {
        stderrLock.lock(); let data = stderrTail; stderrLock.unlock()
        return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public static func sessionArguments(
        modelDirectory: URL,
        maxContext: Int,
        knobsFile: URL,
        draftDirectory: URL?,
        maxDraftTokens: Int? = nil
    ) -> [String] {
        var args = [
            "session",
            modelDirectory.path,
            "--context", String(maxContext),
            "--knobs", knobsFile.path,
            "--knob", "batch=256",
            "--knob", "expert_tile_rows=256",
            "--knob", "d2_gate=false",
            "--knob", "tail_trim=128",
        ]
        if let draft = draftDirectory {
            args += ["--draft", draft.path]
            if let clamp = maxDraftTokens, clamp > 0 {
                args += [
                    "--knob", "dflash_dcut=true",
                    "--knob", "dflash_quant=1",
                    "--knob", "dflash_max_draft_tokens=\(clamp)",
                ]
            }
        }
        return args
    }

    private func startLocked() throws {
        Self.finishTeardown(takeTeardownLocked())
        let proc = Process()
        proc.executableURL = nanoBinary
        proc.arguments = Self.sessionArguments(
            modelDirectory: modelDirectory,
            maxContext: maxContext,
            knobsFile: knobsFile,
            draftDirectory: draftDirectory,
            maxDraftTokens: maxDraftTokens
        )
        let inPipe = Pipe(), outPipe = Pipe(), errPipe = Pipe()
        proc.standardInput = inPipe; proc.standardOutput = outPipe; proc.standardError = errPipe
        stderrLock.lock(); stderrTail.removeAll(keepingCapacity: true); stderrLock.unlock()
        errPipe.fileHandleForReading.readabilityHandler = { [weak self] handle in
            let chunk = handle.availableData
            if chunk.isEmpty { handle.readabilityHandler = nil; return }
            guard let self else { return }
            self.stderrLock.lock()
            self.stderrTail.append(chunk)
            if self.stderrTail.count > 8192 { self.stderrTail.removeFirst(self.stderrTail.count - 8192) }
            self.stderrLock.unlock()
        }
        try proc.run()
        process = proc; stdinPipe = inPipe; stdoutPipe = outPipe; stderrPipe = errPipe
        lineBuffer.removeAll(keepingCapacity: true); cachedTokens.removeAll(keepingCapacity: true)
        cachedKVLength = 0; cachedImageURIs.removeAll(keepingCapacity: true)
    }

    private func takeTeardownLocked() -> (Process?, FileHandle?, FileHandle?) {
        stderrPipe?.fileHandleForReading.readabilityHandler = nil
        let res = (process, stdinPipe?.fileHandleForWriting, stderrPipe?.fileHandleForReading)
        process = nil; stdinPipe = nil; stdoutPipe = nil; stderrPipe = nil
        lineBuffer.removeAll(keepingCapacity: false); cachedTokens.removeAll(keepingCapacity: false)
        cachedKVLength = 0; cachedImageURIs.removeAll(keepingCapacity: false)
        return res
    }

    private static func finishTeardown(_ t: (Process?, FileHandle?, FileHandle?)) {
        if let proc = t.0, proc.isRunning { proc.terminate(); proc.waitUntilExit() }
        try? t.1?.close(); try? t.2?.close()
    }

    public func tokenize(_ text: String, turn: UInt64? = nil) throws -> [UInt32] {
        let out = try runHelper(arguments: ["tokenize", modelDirectory.path], stdin: Data(text.utf8), turn: turn)
        guard let ids = try? JSONDecoder().decode([UInt32].self, from: out) else { throw BridgeError.engineFailed("nano tokenize returned invalid JSON") }
        return ids
    }

    public func detokenizeSpecial(_ ids: [UInt32], turn: UInt64? = nil) throws -> String {
        guard !ids.isEmpty else { return "" }
        return String(decoding: try runHelper(arguments: ["detokenize", modelDirectory.path, "--special"], stdin: try JSONEncoder().encode(ids), turn: turn), as: UTF8.self)
    }

    private func runHelper(arguments: [String], stdin inputData: Data, turn: UInt64?) throws -> Data {
        let proc = Process(), inPipe = Pipe(), outPipe = Pipe(), errPipe = Pipe()
        proc.executableURL = nanoBinary; proc.arguments = arguments
        proc.standardInput = inPipe; proc.standardOutput = outPipe; proc.standardError = errPipe
        try lock.withLock { if let turn, cancelledGeneration == turn { throw BridgeError.cancelled }; try proc.run(); activeHelper = proc }
        defer { lock.withLock { if activeHelper === proc { activeHelper = nil } } }
        let ioGroup = DispatchGroup()
        ioGroup.enter()
        DispatchQueue.global(qos: .userInitiated).async {
            try? inPipe.fileHandleForWriting.write(contentsOf: inputData)
            try? inPipe.fileHandleForWriting.close()
            ioGroup.leave()
        }
        let errBox = NSLock(); nonisolated(unsafe) var errData = Data()
        ioGroup.enter()
        DispatchQueue.global(qos: .userInitiated).async {
            let d = (try? errPipe.fileHandleForReading.readToEnd()) ?? Data()
            errBox.withLock { errData = d }
            ioGroup.leave()
        }
        let outData = (try? outPipe.fileHandleForReading.readToEnd()) ?? Data()
        ioGroup.wait(); proc.waitUntilExit()
        let capturedErr = errBox.withLock { errData }
        if let turn, isCancelled(turn) { throw BridgeError.cancelled }
        guard proc.terminationStatus == 0 else {
            let msg = String(decoding: capturedErr, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            throw BridgeError.engineFailed("nano \(arguments.first ?? "helper") failed (\(proc.terminationStatus)): \(msg)")
        }
        return outData
    }
}
