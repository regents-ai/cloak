import CloakControl
import CryptoKit
import Dispatch
import Foundation
import Security
import Synchronization

// NEAR mode: each message goes as written to one model on NEAR AI Cloud,
// paid by the owner's own NEAR key, once NEAR's hardware proof passes. The
// proof and the request are the helper's, cloak-near (guest/near, "The
// helper"); this side starts it, writes it one line, and reads its answer.

/// How NEAR mode's helper reaches NEAR and Intel.
public enum NearRoute: Sendable, Equatable {
    /// An ordinary connection: NEAR and Intel see this Mac's internet address.
    case direct
    /// Through tor's SOCKS socket file `socket`, NEAR's connections under the
    /// user name `near` and Intel's under `intel`, each on circuits of its own.
    case tor(socket: String, near: String, intel: String)

    /// As the helper's line has it.
    var line: [String: String] {
        switch self {
        case .direct: ["via": "direct"]
        case .tor(let socket, let near, let intel): ["via": "tor", "socket": socket, "near_identity": near, "intel_identity": intel]
        }
    }
}

/// How long a passed check is used again, in seconds: the helper's
/// `proof_age`.
public enum ProofFreshness: Int, CaseIterable, Identifiable, Sendable {
    case everyMessage = 0
    case tenMinutes = 600
    case oneHour = 3600

    public var id: Self { self }
}

/// What a passed check covered, and when it passed: for a check used again,
/// at an earlier line. Includes local-only TLS transport metadata captured
/// directly from `rustls::ClientConnection` (never transmitted as telemetry).
public struct NearProof: Sendable, Equatable, Decodable {
    public let passedAt: Date
    /// How many of the model's servers the Intel check covered.
    public let modelServers: Int
    /// How many GPUs of one server Intel passed.
    public let gpus: Int
    /// Negotiated TLS protocol version (e.g. "TLS 1.3").
    public let tlsProtocol: String?
    /// Negotiated TLS cipher suite (e.g. "TLS13_AES_256_GCM_SHA384").
    public let tlsCipherSuite: String?
    /// Negotiated TLS key exchange group (e.g. "X25519MLKEM768" or "X25519").
    public let tlsKeyExchange: String?

    public init(
        passedAt: Date,
        modelServers: Int,
        gpus: Int,
        tlsProtocol: String? = nil,
        tlsCipherSuite: String? = nil,
        tlsKeyExchange: String? = nil
    ) {
        self.passedAt = passedAt
        self.modelServers = modelServers
        self.gpus = gpus
        self.tlsProtocol = tlsProtocol
        self.tlsCipherSuite = tlsCipherSuite
        self.tlsKeyExchange = tlsKeyExchange
    }

    /// True when the gateway connection negotiated a hybrid post-quantum key
    /// exchange group (e.g. `X25519MLKEM768`).
    public var isHybridPostQuantumTLS: Bool {
        guard let kex = tlsKeyExchange?.uppercased() else { return false }
        return kex.contains("MLKEM")
    }

    /// Compact local display string (e.g. "TLS 1.3 · X25519MLKEM768").
    public var tlsSummary: String? {
        switch (tlsProtocol, tlsKeyExchange) {
        case let (proto?, kex?): "\(proto) · \(kex)"
        case let (nil, kex?): kex
        case let (proto?, nil): proto
        case (nil, nil): nil
        }
    }
}

/// Why a check or a message stopped, and whether the message may have
/// reached NEAR.
public struct NearStop: Error, Sendable, Equatable {
    public enum Kind: String, Sendable, Decodable {
        /// The helper's own steps (guest/near, "Answers").
        case line, request, fetch, refused, connect, pin, send, status, reply
        /// The helper does not match its pin, or cannot start, or its answer
        /// did not read.
        case helper
        /// The helper quit before it answered.
        case ended
        /// The keychain did not give the key.
        case key
    }

    public let kind: Kind
    /// NEAR's HTTP status, for `status` only.
    public let code: Int?
    /// Whether the message may have reached NEAR.
    public let sent: Bool
    /// Technical detail for the log; never the key or a message's text.
    public let text: String

    public init(kind: Kind, code: Int? = nil, sent: Bool, text: String) {
        self.kind = kind
        self.code = code
        self.sent = sent
        self.text = text
    }
}

/// The owner's NEAR key, stored in Apple's Data Protection Keychain when
/// profiled (with transparent legacy fallback), this device only.
public enum NearKeychain {
    static let service = KeychainStore.service("sh.regents.cloak.near")

    private static var item: [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: "near",
        ]
    }

    /// Whether a key is kept; reads its attributes only, never the key.
    @concurrent
    public static func has() async throws(Keychain.Failure) -> Bool {
        let result = KeychainStore.readAttributes(matching: item)
        guard result.status != errSecItemNotFound else { return false }
        guard result.status == errSecSuccess else { throw Keychain.Failure(status: result.status) }
        return true
    }

    /// The key. Blocking: called while a line is built, off the main thread.
    public static func key() throws(Keychain.Failure) -> String {
        let result = KeychainStore.readData(matching: item, migrationLabel: "Regents Cloak NEAR key")
        guard result.status == errSecSuccess, let data = result.data, let key = String(data: data, encoding: .utf8) else {
            throw Keychain.Failure(status: result.status)
        }
        return key
    }

    /// Keeps `key` in place of any key kept before.
    @concurrent
    public static func store(_ key: String) async throws(Keychain.Failure) {
        let status = KeychainStore.upsert(base: item, label: "Regents Cloak NEAR key", data: Data(key.utf8))
        guard status == errSecSuccess else { throw Keychain.Failure(status: status) }
    }

    /// Removes the key; none kept is no failure.
    @concurrent
    public static func remove() async throws(Keychain.Failure) {
        let status = KeychainStore.delete(matching: item)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw Keychain.Failure(status: status) }
    }
}

/// NEAR mode's helper, started at the first line after its file matches its
/// pin, and given one line at a time on its own queue: each method blocks on
/// the helper's pipes with no suspension point, so lines go in the order
/// they came, each once its answer is read. One that quits is dropped; the
/// line it stopped is never written again, and the next starts a new one.
public actor Near {
    /// The one model, on NEAR AI Cloud.
    public static let model = "Qwen/Qwen3.8-27B"
    /// E2EE wire protocol version enforced by `cloak-near` (`X-Encryption-Version: 3`,
    /// authenticating canonical reply public key + field label via AEAD AAD; never downgraded).
    public static let encryptionVersion = 3
    /// Human-readable E2EE protocol badge.
    public static let encryptionLabel = "E2EE v3"

    /// Concise display name derived from `model` (e.g. "Qwen3.8-27B").
    public static var displayModel: String {
        model.split(separator: "/").last.map(String.init) ?? model
    }

    /// The NEAR key, read as an `ask` line is built: `NearKeychain.key` in
    /// the app.
    public typealias Key = @Sendable () throws -> String

    private let helper: URL
    private let sha256: String
    private let queue = DispatchSerialQueue(label: "sh.regents.cloak.near")
    /// The helper's process while one runs, for `stop`, which must not wait
    /// behind a line under way.
    private let current = Mutex<Process?>(nil)
    private var running: Running?

    public nonisolated var unownedExecutor: UnownedSerialExecutor { queue.asUnownedSerialExecutor() }

    public init(helper: URL, sha256: String) {
        self.helper = helper
        self.sha256 = sha256
    }

    /// Checks NEAR's hardware, or finds a check that passed within
    /// `proofAge`; sends nothing to the model. When `requirePostQuantumTLS` is
    /// `true`, the helper refuses unless the gateway negotiates a hybrid ML-KEM
    /// key exchange group (`X25519MLKEM768`).
    public func check(
        route: NearRoute,
        proofAge: ProofFreshness,
        requirePostQuantumTLS: Bool = false
    ) throws(NearStop) -> NearProof {
        let line = try exchange(asking: false) { () throws(NearStop) -> [String: Any] in
            var payload: [String: Any] = [
                "request": "check",
                "model": Self.model,
                "route": route.line,
                "proof_age": proofAge.rawValue,
            ]
            if requirePostQuantumTLS { payload["require_pq"] = true }
            return payload
        }
        switch try answer(line, asking: false) {
        case .passed(let proof): return proof
        case .stopped(let stop): throw stop
        case .replied: throw NearStop(kind: .helper, code: nil, sent: false, text: "the helper answered a check with a reply")
        }
    }

    /// Sends `turn`'s text as written, after the conversation's earlier
    /// turns as sent and answered, once the check passes (within
    /// `proofAge`). Returns the answer, trimmed, the check it went on, and
    /// the tokens NEAR counted for it: nil when the reply has no `usage`
    /// that reads, which stops nothing.
    public func ask(
        route: NearRoute,
        proofAge: ProofFreshness,
        key: Key,
        turn: UUID,
        in conversation: Conversation,
        requirePostQuantumTLS: Bool = false
    ) throws(NearStop) -> (text: String, proof: NearProof, tokens: Tokens?) {
        guard let messages = Remote.messages(for: turn, in: conversation) else {
            throw NearStop(kind: .request, code: nil, sent: false, text: "the turn is not in the conversation")
        }
        let line = try exchange(asking: true) { () throws(NearStop) -> [String: Any] in
            let secret: String
            do { secret = try key() } catch { throw NearStop(kind: .key, code: nil, sent: false, text: "\(error)") }
            var payload: [String: Any] = [
                "request": "ask", "model": Self.model, "route": route.line, "proof_age": proofAge.rawValue, "key": secret,
                "body": ["model": Self.model, "messages": messages] as [String: Any],
            ]
            if requirePostQuantumTLS { payload["require_pq"] = true }
            return payload
        }
        switch try answer(line, asking: true) {
        case .replied(let proof):
            guard let object = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
                let reply = object["reply"] as? [String: Any], let completion = try? JSONSerialization.data(withJSONObject: reply)
            else { throw NearStop(kind: .helper, code: nil, sent: true, text: "the helper's reply did not read") }
            let text: String
            do throws(RemoteStop) {
                text = try Remote.content(of: completion).trimmingCharacters(in: .whitespacesAndNewlines)
            } catch {
                throw NearStop(kind: .reply, code: nil, sent: true, text: error.detail)
            }
            return (text, proof, Self.tokens(in: completion))
        case .stopped(let stop): throw stop
        case .passed: throw NearStop(kind: .helper, code: nil, sent: true, text: "the helper answered an ask with a check")
        }
    }

    /// Top-level fields permitted by `cloak-near`'s strict E2EE allowlist (`guest/near/src/chat.rs`).
    private nonisolated static let allowedTopLevelKeys: Set<String> = [
        "model", "stream", "temperature", "top_p", "max_tokens", "max_completion_tokens",
        "n", "seed", "stop", "presence_penalty", "frequency_penalty", "parallel_tool_calls",
        "messages", "tools", "tool_choice",
    ]
    /// Per-message keys covered by `cloak-near`'s strict E2EE sealing (`seal_message`).
    private nonisolated static let allowedMessageKeys: Set<String> = [
        "role", "tool_call_id", "content", "name", "reasoning_content", "reasoning", "refusal", "tool_calls",
    ]

    /// Normalizes an OpenAI `/v1/chat/completions` JSON request body into the exact
    /// E2EE-covered schema accepted by `cloak-near` (`guest/near/src/chat.rs`), stripping
    /// uncovered client extensions (e.g. `top_k`, `stream_options`, `metadata`, `user`,
    /// `reasoning_effort`, non-function tools, or `cache_control`) so Connected Apps
    /// (Claude Code, OpenCode, Goose, Cursor) never fail strict E2EE sealing.
    public nonisolated static func sanitizedChatPayload(from body: Data) throws(NearStop) -> [String: Any] {
        guard let raw = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            throw NearStop(kind: .request, code: nil, sent: false, text: "request body did not read as JSON")
        }
        var payload: [String: Any] = [:]
        for (key, value) in raw where Self.allowedTopLevelKeys.contains(key) {
            if value is NSNull { continue }
            payload[key] = value
        }
        guard let rawMessages = payload["messages"] as? [[String: Any]], !rawMessages.isEmpty else {
            throw NearStop(kind: .request, code: nil, sent: false, text: "request must include a nonempty messages array")
        }
        payload["messages"] = rawMessages.map { msg -> [String: Any] in
            var clean: [String: Any] = [:]
            for (k, v) in msg where Self.allowedMessageKeys.contains(k) {
                if v is NSNull { continue }
                if k == "tool_calls", let calls = v as? [[String: Any]] {
                    clean[k] = calls.compactMap { call -> [String: Any]? in
                        guard let fn = call["function"] as? [String: Any],
                            let name = fn["name"] as? String
                        else { return nil }
                        var cleanCall: [String: Any] = [
                            "type": (call["type"] as? String) ?? "function",
                            "function": [
                                "name": name,
                                "arguments": (fn["arguments"] as? String) ?? "{}",
                            ],
                        ]
                        if let id = call["id"] as? String {
                            cleanCall["id"] = id
                        }
                        return cleanCall
                    }
                } else {
                    clean[k] = v
                }
            }
            return clean
        }

        if let rawTools = payload["tools"] as? [[String: Any]] {
            let cleanTools: [[String: Any]] = rawTools.compactMap { tool in
                guard (tool["type"] as? String) == "function",
                    let fn = tool["function"] as? [String: Any],
                    let name = fn["name"] as? String
                else { return nil }
                var cleanFn: [String: Any] = ["name": name]
                if let desc = fn["description"] as? String {
                    cleanFn["description"] = desc
                }
                if let params = fn["parameters"], !(params is NSNull) {
                    cleanFn["parameters"] = params
                }
                return ["type": "function", "function": cleanFn]
            }
            if cleanTools.isEmpty {
                payload.removeValue(forKey: "tools")
                payload.removeValue(forKey: "tool_choice")
            } else {
                payload["tools"] = cleanTools
            }
        }

        if let choice = payload["tool_choice"] {
            if choice is String {
                // "auto", "none", "required" are accepted directly by cloak-near.
            } else if let obj = choice as? [String: Any],
                let fn = obj["function"] as? [String: Any],
                let name = fn["name"] as? String
            {
                payload["tool_choice"] = ["type": "function", "function": ["name": name]]
            } else {
                payload.removeValue(forKey: "tool_choice")
            }
        }

        payload["model"] = Self.model
        payload["stream"] = false
        return payload
    }

    /// Sends a raw OpenAI `/v1/chat/completions` JSON payload through `cloak-near`
    /// with Intel TDX + NVIDIA GPU attestation verification and E2EE v3 encryption,
    /// returning the raw OpenAI completion JSON (used by `CloakDoor` Connected Apps).
    public func complete(
        route: NearRoute,
        proofAge: ProofFreshness,
        key: Key,
        body: Data,
        requirePostQuantumTLS: Bool = false
    ) throws(NearStop) -> Data {
        let payload = try Self.sanitizedChatPayload(from: body)
        let line = try exchange(asking: true) { () throws(NearStop) -> [String: Any] in
            let secret: String
            do { secret = try key() } catch { throw NearStop(kind: .key, code: nil, sent: false, text: "\(error)") }
            var req: [String: Any] = [
                "request": "ask", "model": Self.model, "route": route.line, "proof_age": proofAge.rawValue, "key": secret,
                "body": payload,
            ]
            if requirePostQuantumTLS { req["require_pq"] = true }
            return req
        }
        switch try answer(line, asking: true) {
        case .replied:
            guard let object = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
                let reply = object["reply"] as? [String: Any],
                let completion = try? JSONSerialization.data(withJSONObject: reply, options: [.withoutEscapingSlashes])
            else {
                throw NearStop(kind: .helper, code: nil, sent: true, text: "the helper's reply did not read")
            }
            return completion
        case .stopped(let stop): throw stop
        case .passed: throw NearStop(kind: .helper, code: nil, sent: true, text: "the helper answered an ask with a check")
        }
    }

    /// The tokens in `completion`'s `usage`, in OpenAI's shape, as NEAR
    /// counted them; nil when it has none, or one that does not read.
    private static func tokens(in completion: Data) -> Tokens? {
        struct Completion: Decodable {
            let usage: Usage
            struct Usage: Decodable {
                let prompt_tokens: Int
                let completion_tokens: Int
            }
        }
        guard let usage = try? JSONDecoder().decode(Completion.self, from: completion).usage,
            usage.prompt_tokens >= 0, usage.completion_tokens >= 0
        else { return nil }
        return Tokens(input: usage.prompt_tokens, output: usage.completion_tokens)
    }

    /// Ends the helper at once, a line under way or not: at quit.
    public nonisolated func stop() {
        current.withLock { process in
            if let process { process.terminate() }
        }
    }

    /// Starts the helper if none runs, writes the line `build` makes, and
    /// reads the helper's answer line. `asking`: the line is an `ask`, which
    /// may have reached NEAR once the helper has it all.
    private func exchange(asking: Bool, build: () throws(NearStop) -> [String: Any]) throws(NearStop) -> Data {
        let running = try start()
        let request = try build()
        guard var line = try? JSONSerialization.data(withJSONObject: request, options: .withoutEscapingSlashes) else {
            throw NearStop(kind: .line, code: nil, sent: false, text: "cannot build the line")
        }
        line.append(0x0a)
        do {
            try running.input.write(contentsOf: line)
        } catch {
            // The helper never had the whole line, so it sent nothing.
            drop()
            throw NearStop(kind: .ended, code: nil, sent: false, text: "cannot write to the helper: \(error)")
        }
        guard let answer = running.line() else {
            drop()
            throw NearStop(kind: .ended, code: nil, sent: asking, text: "the helper quit")
        }
        return answer
    }

    private func answer(_ line: Data, asking: Bool) throws(NearStop) -> Answer {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        decoder.dateDecodingStrategy = .secondsSince1970
        guard let answer = try? decoder.decode(Answer.self, from: line) else {
            drop()
            throw NearStop(kind: .helper, code: nil, sent: asking, text: "the helper's answer did not read")
        }
        return answer
    }

    /// The helper running, or a new one once its file matches its pin.
    private func start() throws(NearStop) -> Running {
        if let running { return running }
        let digest: String
        do {
            digest = SHA256.hash(data: try Data(contentsOf: helper, options: .mappedIfSafe)).map { String(format: "%02x", $0) }.joined()
        } catch {
            throw NearStop(kind: .helper, code: nil, sent: false, text: "cannot read the helper: \(error)")
        }
        guard digest == sha256 else {
            throw NearStop(kind: .helper, code: nil, sent: false, text: "\(helper.path) has sha256 \(digest), pinned \(sha256)")
        }
        let process = Process()
        process.executableURL = helper
        let input = Pipe()
        let output = Pipe()
        process.standardInput = input
        process.standardOutput = output
        // A write to a helper that quit fails here, rather than ending the app.
        _ = fcntl(input.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1)
        do {
            try process.run()
        } catch {
            throw NearStop(kind: .helper, code: nil, sent: false, text: "cannot start the helper: \(error)")
        }
        current.withLock { $0 = process }
        let started = Running(process: process, input: input.fileHandleForWriting, output: output.fileHandleForReading)
        running = started
        return started
    }

    /// Ends the helper and forgets it.
    private func drop() {
        guard let running else { return }
        running.process.terminate()
        try? running.input.close()
        try? running.output.close()
        self.running = nil
        current.withLock { $0 = nil }
    }

    /// The helper while it runs: its process, the pipe it reads, and the
    /// pipe it answers on, with what has come of its next answer.
    private final class Running {
        let process: Process
        let input: FileHandle
        let output: FileHandle
        private var pending = Data()

        init(process: Process, input: FileHandle, output: FileHandle) {
            self.process = process
            self.input = input
            self.output = output
        }

        /// The next answer line, without its end; nil once the helper's
        /// output ends.
        func line() -> Data? {
            while true {
                if let end = pending.firstIndex(of: 0x0a) {
                    let line = Data(pending[..<end])
                    pending.removeSubrange(...end)
                    return line
                }
                // availableData returns what has arrived, and nothing at the end.
                let block = output.availableData
                if block.isEmpty { return nil }
                pending += block
            }
        }
    }

    /// One answer line (guest/near, "Answers"). A reply's completion is
    /// read from the line itself.
    private enum Answer: Decodable {
        case passed(NearProof)
        case replied(NearProof)
        case stopped(NearStop)

        enum CodingKeys: String, CodingKey {
            case answer, sent, proof, stop, code, text
        }

        init(from decoder: any Decoder) throws {
            let answer = try decoder.container(keyedBy: CodingKeys.self)
            switch try answer.decode(String.self, forKey: .answer) {
            case "passed": self = .passed(try answer.decode(NearProof.self, forKey: .proof))
            case "replied": self = .replied(try answer.decode(NearProof.self, forKey: .proof))
            case "stopped":
                self = .stopped(NearStop(
                    kind: try answer.decode(NearStop.Kind.self, forKey: .stop), code: try answer.decodeIfPresent(Int.self, forKey: .code),
                    sent: try answer.decode(Bool.self, forKey: .sent), text: try answer.decode(String.self, forKey: .text)))
            default: throw DecodingError.dataCorruptedError(forKey: .answer, in: answer, debugDescription: "not an answer")
            }
        }
    }
}
