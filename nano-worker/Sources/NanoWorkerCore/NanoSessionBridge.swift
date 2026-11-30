import Foundation
import RewriterKit

/// Persistent bridge to `nanoattention`'s `nano session` subprocess (Zig + Metal),
/// providing safe memory-capped preset enforcement, Single-Sync DFlash 2 speculative
/// decoding, native Metal Inkling vision encoding, and strict exact-prefix KV cache reuse.
public final class NanoSessionBridge: @unchecked Sendable {
    public enum BridgeError: Error, LocalizedError, Sendable {
        case contextTooLong
        case engineFailed(String)
        case cancelled

        public var errorDescription: String? {
            switch self {
            case .contextTooLong: "conversation too long"
            case .engineFailed(let detail): detail
            case .cancelled: "cancelled"
            }
        }
    }

    public struct TurnResult: Sendable {
        public let text: String
        public let reasoning: String?
        public let toolCalls: [Conversation.ToolCallWire]
        public let finishReason: String
        public let promptTokens: Int
        public let completionTokens: Int
        public let reusedPrefixTokens: Int
        public let prefillSeconds: Double
        public let decodeSeconds: Double
    }

    private struct SessionRequest: Encodable {
        let id: UInt32
        let tokens: [UInt32]
        let images: [String]?
        let max_image_tokens: UInt32?
        let max_tokens: UInt32
        let reset: Bool
    }

    private struct SessionResponse: Decodable {
        let id: UInt32
        let tokens: [UInt32]
        let eos: Bool
        let cache_before: UInt32
        let cache_after: UInt32
        let reused_prefix_tokens: UInt32?
        let prefill_seconds: Double?
        let decode_seconds: Double?
        let image_token_counts: [UInt32]?
    }

    /// Maximum tokens requested per turn (visible answer + internal thinking).
    public static let maxTurnTokens = 8_192
    /// Minimum room reserved for a reply before rejecting with HTTP 413 (`tooLong`).
    public static let minAnswerReserve = 128
    /// Default visual token budget per attached image.
    public static let defaultMaxImageTokens: UInt32 = 1024

    public let nanoBinary: URL
    public let modelDirectory: URL
    public let draftDirectory: URL?
    public let knobsFile: URL
    public let maxContext: Int

    private let lock = NSLock()
    private let stderrLock = NSLock()
    private var process: Process?
    private var stdinPipe: Pipe?
    private var stdoutPipe: Pipe?
    private var stderrPipe: Pipe?
    private var stderrTail = Data()
    private var lineBuffer = Data()
    private var nextID: UInt32 = 1
    private var cachedTokens: [UInt32] = []
    private var cachedKVLength: Int = 0
    private var cachedImageURIs: [String] = []

    public init(
        nanoBinary: URL,
        modelDirectory: URL,
        draftDirectory: URL?,
        knobsFile: URL,
        maxContext: Int
    ) {
        self.nanoBinary = nanoBinary
        self.modelDirectory = modelDirectory
        self.draftDirectory = draftDirectory
        self.knobsFile = knobsFile
        self.maxContext = maxContext
    }

    deinit {
        shutdown()
    }

    /// Starts the persistent `nano session` child if not already running.
    public func ensureStarted() throws {
        lock.lock()
        defer { lock.unlock() }
        if let proc = process, proc.isRunning {
            return
        }
        try startLocked()
    }

    /// Cancels any in-flight Metal turn by terminating the child `nano session`
    /// so the GPU stops immediately; the next request transparently respawns it.
    public func cancelCurrent() {
        lock.lock()
        defer { lock.unlock() }
        teardownLocked()
    }

    public func shutdown() {
        cancelCurrent()
    }

    /// Executes one full conversation turn synchronously on the calling worker thread/task.
    public func complete(conversation: Conversation) throws -> TurnResult {
        let rendered = InklingTemplate.render(
            messages: conversation.messages,
            reasoningEffort: conversation.reasoningEffort,
            toolsJSON: conversation.toolsJSON
        )

        let promptTokens = try tokenize(rendered.prompt)
        guard !promptTokens.isEmpty else {
            throw BridgeError.engineFailed("empty tokenized prompt")
        }

        // Vision tokens expand each `<|unused_200054|>` placeholder up to `defaultMaxImageTokens`.
        let estimatedImageExpansion = rendered.imageDataURIs.count * Int(Self.defaultMaxImageTokens)
        if promptTokens.count + estimatedImageExpansion + Self.minAnswerReserve > maxContext {
            throw BridgeError.contextTooLong
        }

        let (requestPayload, resetUsed, prefixReused) = try prepareAndSend(
            promptTokens: promptTokens,
            imageDataURIs: rendered.imageDataURIs
        )

        let response: SessionResponse
        do {
            response = try readResponse(expectedID: requestPayload.id)
        } catch {
            // If the child crashed or was cancelled, clear cached state cleanly.
            lock.lock()
            teardownLocked()
            lock.unlock()
            throw error
        }

        // Update exact committed KV cache state. Keep unexpanded `promptTokens` so
        // follow-up turns after an attached photo reuse the encoded vision KV cache too!
        lock.lock()
        if resetUsed {
            cachedTokens = promptTokens + response.tokens
            cachedImageURIs = rendered.imageDataURIs
        } else {
            cachedTokens.append(contentsOf: requestPayload.tokens)
            cachedTokens.append(contentsOf: response.tokens)
        }
        cachedKVLength = Int(response.cache_after)
        lock.unlock()

        let specialText = try detokenizeSpecial(response.tokens)
        let parsed = InklingParser.parse(
            specialText: specialText,
            declaredTools: rendered.declaredToolNames,
            stoppedByEOS: response.eos
        )

        return TurnResult(
            text: parsed.text,
            reasoning: parsed.reasoning,
            toolCalls: parsed.toolCalls,
            finishReason: parsed.finishReason,
            promptTokens: promptTokens.count,
            completionTokens: response.tokens.count,
            reusedPrefixTokens: Int(response.reused_prefix_tokens ?? UInt32(prefixReused)),
            prefillSeconds: response.prefill_seconds ?? 0,
            decodeSeconds: response.decode_seconds ?? 0
        )
    }

    // MARK: - Prefix planning & session I/O

    /// Computes whether `promptTokens` can reuse `cachedTokens` with `reset: false`.
    public static func planSuffix(
        promptTokens: [UInt32],
        imageDataURIs: [String],
        cachedTokens: [UInt32],
        cachedImageURIs: [String]
    ) -> (tokensToSend: [UInt32], imagesToSend: [String], reset: Bool, reusedPrefix: Int) {
        if imageDataURIs == cachedImageURIs,
           !cachedTokens.isEmpty,
           promptTokens.count > cachedTokens.count,
           promptTokens.starts(with: cachedTokens)
        {
            return (
                tokensToSend: Array(promptTokens[cachedTokens.count...]),
                imagesToSend: [],
                reset: false,
                reusedPrefix: cachedTokens.count
            )
        }
        return (
            tokensToSend: promptTokens,
            imagesToSend: imageDataURIs,
            reset: true,
            reusedPrefix: 0
        )
    }

    private static func expandPlaceholders(_ tokens: [UInt32], counts: [UInt32]) -> [UInt32] {
        let imageTokenID: UInt32 = 200_054
        var out: [UInt32] = []
        out.reserveCapacity(tokens.count + counts.reduce(0) { $0 + Int($1) })
        var idx = 0
        for t in tokens {
            if t == imageTokenID, idx < counts.count {
                out.append(contentsOf: repeatElement(imageTokenID, count: Int(counts[idx])))
                idx += 1
            } else {
                out.append(t)
            }
        }
        return out
    }

    private func prepareAndSend(
        promptTokens: [UInt32],
        imageDataURIs: [String]
    ) throws -> (SessionRequest, Bool, Int) {
        lock.lock()
        defer { lock.unlock() }

        if process == nil || process?.isRunning == false {
            try startLocked()
        }

        let plan = Self.planSuffix(
            promptTokens: promptTokens,
            imageDataURIs: imageDataURIs,
            cachedTokens: cachedTokens,
            cachedImageURIs: cachedImageURIs
        )

        let activePosition = plan.reset ? 0 : cachedKVLength
        let imageBudget = plan.imagesToSend.count * Int(Self.defaultMaxImageTokens)
        let available = maxContext - activePosition - plan.tokensToSend.count - imageBudget
        guard available >= Self.minAnswerReserve else {
            throw BridgeError.contextTooLong
        }
        let maxTokens = UInt32(min(Self.maxTurnTokens, available))

        let reqID = nextID
        nextID &+= 1
        let req = SessionRequest(
            id: reqID,
            tokens: plan.tokensToSend,
            images: plan.imagesToSend.isEmpty ? nil : plan.imagesToSend,
            max_image_tokens: plan.imagesToSend.isEmpty ? nil : Self.defaultMaxImageTokens,
            max_tokens: maxTokens,
            reset: plan.reset
        )

        guard let writer = stdinPipe?.fileHandleForWriting else {
            throw BridgeError.engineFailed("nano session stdin unavailable")
        }
        var data = try JSONEncoder().encode(req)
        data.append(0x0A) // newline
        try writer.write(contentsOf: data)
        return (req, plan.reset, plan.reusedPrefix)
    }

    private func readResponse(expectedID: UInt32) throws -> SessionResponse {
        guard let reader = stdoutPipe?.fileHandleForReading else {
            throw BridgeError.engineFailed("nano session stdout unavailable")
        }
        while true {
            if let nl = lineBuffer.firstIndex(of: 0x0A) {
                let lineData = lineBuffer.subdata(in: lineBuffer.startIndex..<nl)
                lineBuffer.removeSubrange(lineBuffer.startIndex...nl)
                if lineData.isEmpty { continue }
                if let resp = try? JSONDecoder().decode(SessionResponse.self, from: lineData) {
                    guard resp.id == expectedID else {
                        throw BridgeError.engineFailed("nano session response id mismatch (\(resp.id) != \(expectedID))")
                    }
                    return resp
                }
                let raw = String(decoding: lineData, as: UTF8.self)
                if raw.localizedCaseInsensitiveContains("ContextExhausted") {
                    throw BridgeError.contextTooLong
                }
                throw BridgeError.engineFailed("unexpected nano session reply: \(raw.prefix(240))")
            }
            let chunk = reader.availableData
            if chunk.isEmpty {
                let errText = drainStderrSnippet()
                if errText.localizedCaseInsensitiveContains("ContextExhausted") {
                    throw BridgeError.contextTooLong
                }
                throw BridgeError.engineFailed(errText.isEmpty ? "nano session exited unexpectedly" : errText)
            }
            lineBuffer.append(chunk)
        }
    }

    private func drainStderrSnippet() -> String {
        stderrLock.lock()
        let data = stderrTail
        stderrLock.unlock()
        return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func startLocked() throws {
        teardownLocked()
        let proc = Process()
        proc.executableURL = nanoBinary
        var args = [
            "session", modelDirectory.path,
            "--context", String(maxContext),
            "--knobs", knobsFile.path,
            "--knob", "batch=256",
            "--knob", "expert_tile_rows=256",
            "--knob", "d2_gate=false",
            "--knob", "tail_trim=128",
        ]
        if let draft = draftDirectory {
            args += ["--draft", draft.path]
        }
        proc.arguments = args

        let inPipe = Pipe()
        let outPipe = Pipe()
        let errPipe = Pipe()
        proc.standardInput = inPipe
        proc.standardOutput = outPipe
        proc.standardError = errPipe

        stderrLock.lock()
        stderrTail.removeAll(keepingCapacity: true)
        stderrLock.unlock()

        // Continuously drain stderr into a bounded 8 KiB ring buffer so long-lived
        // sessions can never block on a full 64 KiB macOS pipe buffer.
        errPipe.fileHandleForReading.readabilityHandler = { [weak self] handle in
            let chunk = handle.availableData
            if chunk.isEmpty {
                handle.readabilityHandler = nil
                return
            }
            guard let self else { return }
            self.stderrLock.lock()
            self.stderrTail.append(chunk)
            if self.stderrTail.count > 8192 {
                self.stderrTail.removeFirst(self.stderrTail.count - 8192)
            }
            self.stderrLock.unlock()
        }

        try proc.run()
        self.process = proc
        self.stdinPipe = inPipe
        self.stdoutPipe = outPipe
        self.stderrPipe = errPipe
        self.lineBuffer.removeAll(keepingCapacity: true)
        self.cachedTokens.removeAll(keepingCapacity: true)
        self.cachedKVLength = 0
        self.cachedImageURIs.removeAll(keepingCapacity: true)
    }

    private func teardownLocked() {
        stderrPipe?.fileHandleForReading.readabilityHandler = nil
        if let proc = process {
            if proc.isRunning {
                proc.terminate()
                proc.waitUntilExit()
            }
        }
        try? stdinPipe?.fileHandleForWriting.close()
        try? stdoutPipe?.fileHandleForReading.close()
        try? stderrPipe?.fileHandleForReading.close()
        process = nil
        stdinPipe = nil
        stdoutPipe = nil
        stderrPipe = nil
        lineBuffer.removeAll(keepingCapacity: false)
        cachedTokens.removeAll(keepingCapacity: false)
        cachedKVLength = 0
        cachedImageURIs.removeAll(keepingCapacity: false)
    }

    // MARK: - CPU-only tokenize & detokenize helpers (fast, <40ms, zero GPU)

    public func tokenize(_ text: String) throws -> [UInt32] {
        let out = try runHelper(arguments: ["tokenize", modelDirectory.path], stdin: Data(text.utf8))
        guard let ids = try? JSONDecoder().decode([UInt32].self, from: out) else {
            throw BridgeError.engineFailed("nano tokenize returned invalid JSON")
        }
        return ids
    }

    public func detokenizeSpecial(_ ids: [UInt32]) throws -> String {
        guard !ids.isEmpty else { return "" }
        let input = try JSONEncoder().encode(ids)
        let out = try runHelper(arguments: ["detokenize", modelDirectory.path, "--special"], stdin: input)
        return String(decoding: out, as: UTF8.self)
    }

    private func runHelper(arguments: [String], stdin inputData: Data) throws -> Data {
        let proc = Process()
        proc.executableURL = nanoBinary
        proc.arguments = arguments
        let inPipe = Pipe()
        let outPipe = Pipe()
        let errPipe = Pipe()
        proc.standardInput = inPipe
        proc.standardOutput = outPipe
        proc.standardError = errPipe
        try proc.run()

        // Write stdin on a background queue so large prompts never deadlock stdout pipes.
        let writeGroup = DispatchGroup()
        writeGroup.enter()
        DispatchQueue.global(qos: .userInitiated).async {
            try? inPipe.fileHandleForWriting.write(contentsOf: inputData)
            try? inPipe.fileHandleForWriting.close()
            writeGroup.leave()
        }

        let outData = (try? outPipe.fileHandleForReading.readToEnd()) ?? Data()
        let errData = (try? errPipe.fileHandleForReading.readToEnd()) ?? Data()
        writeGroup.wait()
        proc.waitUntilExit()

        guard proc.terminationStatus == 0 else {
            let msg = String(decoding: errData, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            throw BridgeError.engineFailed("nano \(arguments.first ?? "helper") failed (\(proc.terminationStatus)): \(msg)")
        }
        return outData
    }
}
