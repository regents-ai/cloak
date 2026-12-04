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

/// One hardware-attested Confidential TEE chat model served on NEAR's own GPU fleet
/// (`owned_by == "nearai"`). Incognito third-party models (Anthropic, OpenAI, Google, xAI)
/// run outside NEAR's TEE and are strictly excluded from Cloak's catalog.
public struct NearModel: Codable, Identifiable, Equatable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let contextLength: Int?
    public let inputPricePerMillion: Double?
    public let outputPricePerMillion: Double?
    public let supportsImages: Bool
    public let supportsTools: Bool
    public let supportsReasoning: Bool
    public let isRedTeam: Bool

    public init(
        id: String,
        name: String,
        contextLength: Int? = nil,
        inputPricePerMillion: Double? = nil,
        outputPricePerMillion: Double? = nil,
        supportsImages: Bool = false,
        supportsTools: Bool = false,
        supportsReasoning: Bool = false,
        isRedTeam: Bool = false
    ) {
        self.id = id
        self.name = name
        self.contextLength = contextLength
        self.inputPricePerMillion = inputPricePerMillion
        self.outputPricePerMillion = outputPricePerMillion
        self.supportsImages = supportsImages
        self.supportsTools = supportsTools
        self.supportsReasoning = supportsReasoning
        self.isRedTeam = isRedTeam
    }

    /// Compact context window label (e.g. `"262K ctx"`, `"1M ctx"`).
    public var contextLabel: String? {
        guard let contextLength, contextLength > 0 else { return nil }
        if contextLength >= 1_000_000 {
            let m = Double(contextLength) / 1_048_576.0
            return m.rounded() == m ? "\(Int(m))M ctx" : String(format: "%.1fM ctx", m)
        }
        return "\(contextLength / 1024)K ctx"
    }

    /// Compact per-1M pricing summary (e.g. `"$0.04 / $1.35 per 1M"`).
    public var pricingLabel: String? {
        guard let input = inputPricePerMillion, let output = outputPricePerMillion else { return nil }
        return String(format: "$%.2f / $%.2f per 1M", input, output)
    }

    /// Concise single-line capability & pricing summary for menus and settings.
    public var compactSummary: String {
        var parts: [String] = []
        if let ctx = contextLabel { parts.append(ctx) }
        if let price = pricingLabel { parts.append(price) }
        if supportsImages { parts.append("Vision") }
        if supportsTools { parts.append("Tools") }
        if isRedTeam { parts.append("NEAR AI Red") }
        return parts.joined(separator: " · ")
    }

    /// Live-verified Confidential TEE models pinned against `reference/near-pins.json`.
    /// Used immediately before the first live `/v1/models` refresh and as offline fallback.
    public static let defaultCatalog: [NearModel] = [
        NearModel(
            id: "Qwen/Qwen3.8-27B",
            name: "Qwen 3.8 27B",
            contextLength: 262_144,
            inputPricePerMillion: 0.04,
            outputPricePerMillion: 1.35,
            supportsImages: true,
            supportsTools: true,
            supportsReasoning: true,
            isRedTeam: false
        ),
        NearModel(
            id: "z-ai/glm-5.3-flash",
            name: "GLM 5.3 Flash",
            contextLength: 1_048_576,
            inputPricePerMillion: 0.08,
            outputPricePerMillion: 0.50,
            supportsImages: true,
            supportsTools: true,
            supportsReasoning: true,
            isRedTeam: false
        ),
        NearModel(
            id: "deepseek-ai/DeepSeek-V4.1-Flash-1017",
            name: "DeepSeek V4.1 Flash",
            contextLength: 1_048_576,
            inputPricePerMillion: 0.30,
            outputPricePerMillion: 1.20,
            supportsImages: true,
            supportsTools: true,
            supportsReasoning: true,
            isRedTeam: false
        ),
        NearModel(
            id: "Qwen/Qwen3.6-35B-A3B-FP8",
            name: "Qwen 3.6 35B A3B",
            contextLength: 262_144,
            inputPricePerMillion: 0.17,
            outputPricePerMillion: 1.10,
            supportsImages: false,
            supportsTools: true,
            supportsReasoning: true,
            isRedTeam: false
        ),
        NearModel(
            id: "Qwen/Qwen3.8-27B-abliterated",
            name: "Qwen 3.8 27B (Red)",
            contextLength: 262_144,
            inputPricePerMillion: 0.04,
            outputPricePerMillion: 1.35,
            supportsImages: true,
            supportsTools: true,
            supportsReasoning: true,
            isRedTeam: true
        ),
        NearModel(
            id: "deepseek-ai/DeepSeek-V4.1-Flash-1017-abliterated",
            name: "DeepSeek V4.1 Flash (Red)",
            contextLength: 1_048_576,
            inputPricePerMillion: 0.30,
            outputPricePerMillion: 1.20,
            supportsImages: true,
            supportsTools: true,
            supportsReasoning: true,
            isRedTeam: true
        ),
    ]

    /// Friendly display name for a NEAR model ID.
    public static func displayName(for id: String, in catalog: [NearModel] = defaultCatalog) -> String {
        if let match = catalog.first(where: { $0.id == id }) {
            return match.name
        }
        return id.split(separator: "/").last.map(String.init) ?? id
    }

    private static let excludedUtilitySubstrings = [
        "privacy-filter", "whisper", "embedding", "reranker", "flux", "tts", "audio",
    ]

    private static let preferredOrder: [String] = [
        "Qwen/Qwen3.8-27B",
        "z-ai/glm-5.3-flash",
        "deepseek-ai/DeepSeek-V4.1-Flash-1017",
        "Qwen/Qwen3.6-35B-A3B-FP8",
        "Qwen/Qwen3-VL-30B-A3B-Instruct",
        "Qwen/Qwen3.8-27B-abliterated",
        "deepseek-ai/DeepSeek-V4.1-Flash-1017-abliterated",
    ]

    /// Parses NEAR's `/v1/models` JSON and returns ONLY ready Confidential TEE chat models
    /// owned by `nearai`. Strictly excludes Incognito third-party models, unready models,
    /// and utility/non-chat endpoints (privacy-filter, whisper, embeddings, rerankers, image gen).
    public static func parseConfidentialTEEModels(from data: Data) -> [NearModel] {
        guard let raw = try? JSONSerialization.jsonObject(with: data) else { return [] }
        let items: [[String: Any]]
        if let dict = raw as? [String: Any], let list = dict["data"] as? [[String: Any]] {
            items = list
        } else if let list = raw as? [[String: Any]] {
            items = list
        } else {
            return []
        }

        var parsed: [NearModel] = []
        var seen: Set<String> = []
        for item in items {
            guard let id = item["id"] as? String, !id.isEmpty, seen.insert(id).inserted else { continue }
            guard let owner = item["owned_by"] as? String, owner.lowercased() == "nearai" else { continue }
            if let ready = item["is_ready"] as? Bool, !ready { continue }
            let lowerID = id.lowercased()
            if excludedUtilitySubstrings.contains(where: { lowerID.contains($0) }) { continue }

            let inputModalities = (item["input_modalities"] as? [String])?.map { $0.lowercased() }
            let outputModalities = (item["output_modalities"] as? [String])?.map { $0.lowercased() }
            if let inputModalities, !inputModalities.contains("text") { continue }
            if let outputModalities, !outputModalities.contains("text") { continue }

            let rawName = (item["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let isRed = lowerID.contains("abliterated")
            let friendlyName: String
            if let known = defaultCatalog.first(where: { $0.id == id }) {
                friendlyName = known.name
            } else if let rawName, !rawName.isEmpty {
                friendlyName = isRed && !rawName.lowercased().contains("red")
                    ? rawName.replacingOccurrences(of: " Abliterated", with: " (Red)", options: .caseInsensitive)
                    : rawName
            } else {
                friendlyName = id.split(separator: "/").last.map(String.init) ?? id
            }

            let contextLength = item["context_length"] as? Int
            let pricing = item["pricing"] as? [String: Any]
            let inputPrice = numericDouble(pricing?["input"])
            let outputPrice = numericDouble(pricing?["output"])
            let features = Set((item["supported_features"] as? [String])?.map { $0.lowercased() } ?? [])
            let supportsImages = inputModalities?.contains("image") ?? false
            let supportsTools = features.contains("tools")
            let supportsReasoning = features.contains("reasoning")

            parsed.append(NearModel(
                id: id,
                name: friendlyName,
                contextLength: contextLength,
                inputPricePerMillion: inputPrice,
                outputPricePerMillion: outputPrice,
                supportsImages: supportsImages,
                supportsTools: supportsTools,
                supportsReasoning: supportsReasoning,
                isRedTeam: isRed
            ))
        }

        return parsed.sorted { a, b in
            if a.isRedTeam != b.isRedTeam { return !a.isRedTeam }
            let idxA = preferredOrder.firstIndex(of: a.id)
            let idxB = preferredOrder.firstIndex(of: b.id)
            switch (idxA, idxB) {
            case let (ia?, ib?): return ia < ib
            case (_?, nil): return true
            case (nil, _?): return false
            case (nil, nil): return a.name.localizedStandardCompare(b.name) == .orderedAscending
            }
        }
    }

    /// Encodes a list of NEAR Confidential TEE models in OpenAI `/v1/models` shape
    /// (used by `CloakDoor` for Connected Apps).
    public static func openAIModelsJSON(for models: [NearModel]) throws -> Data {
        let list = models.isEmpty ? defaultCatalog : models
        let items: [[String: Any]] = list.map { model in
            var entry: [String: Any] = [
                "id": model.id,
                "object": "model",
                "owned_by": "near-ai",
                "name": model.name,
            ]
            if let ctx = model.contextLength {
                entry["context_length"] = ctx
            }
            if let input = model.inputPricePerMillion, let output = model.outputPricePerMillion {
                entry["pricing"] = ["input": input, "output": output]
            }
            return entry
        }
        let payload: [String: Any] = ["object": "list", "data": items]
        return try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
    }

    private static func numericDouble(_ value: Any?) -> Double? {
        if let d = value as? Double { return d }
        if let n = value as? NSNumber { return n.doubleValue }
        if let s = value as? String { return Double(s) }
        return nil
    }
}

/// Cryptographic response signature outcome returned by `cloak-near` after verifying
/// `GET /v1/signature/{id}?signing_algo=ed25519` against the exact encrypted request
/// and uncompressed encrypted response wire bytes and the verified preflight enclave keys.
public struct NearResponseSignature: Codable, Sendable, Equatable {
    public enum Status: String, Codable, Sendable, Equatable {
        case verified
        case unavailable
    }

    public enum Kind: String, Codable, Sendable, Equatable {
        case providerTee = "provider_tee"
        case gateway = "gateway"
    }

    public let status: Status
    public let kind: Kind?
    /// Completion ID (`chat_id` from Rust snake_case -> `chatId` via `.convertFromSnakeCase`).
    public let chatId: String?
    public let signingAlgo: String?
    public let signingAddress: String?
    public let requestHash: String?
    public let responseHash: String?
    public let detail: String?

    public init(
        status: Status,
        kind: Kind? = nil,
        chatId: String? = nil,
        signingAlgo: String? = nil,
        signingAddress: String? = nil,
        requestHash: String? = nil,
        responseHash: String? = nil,
        detail: String? = nil
    ) {
        self.status = status
        self.kind = kind
        self.chatId = chatId
        self.signingAlgo = signingAlgo
        self.signingAddress = signingAddress
        self.requestHash = requestHash
        self.responseHash = responseHash
        self.detail = detail
    }

    public var isVerified: Bool {
        status == .verified && kind != nil
    }

    /// Short, honest badge text for chat turns (never claims model TEE signing for gateway-only or unavailable signatures).
    public var badgeLabel: String {
        switch (status, kind) {
        case (.verified, .providerTee):
            return "Model TEE signed"
        case (.verified, .gateway):
            return "Gateway signed"
        case (.verified, nil), (.unavailable, _):
            return "Signature unavailable"
        }
    }

    /// Detailed title for the `What Cloak sent` cryptographic verification card.
    public var verificationTitle: String {
        switch (status, kind) {
        case (.verified, .providerTee):
            return "Model TEE signed (provider_tee)"
        case (.verified, .gateway):
            return "Gateway TEE signed (gateway)"
        case (.verified, nil), (.unavailable, _):
            return "Response signature unavailable"
        }
    }

    public var tooltipDetail: String {
        switch (status, kind) {
        case (.verified, .providerTee):
            return "Cloak verified that the model’s protected server signed this encrypted request and response."
        case (.verified, .gateway):
            return "Cloak verified that the NEAR gateway signed this encrypted request and response."
        case (.verified, nil), (.unavailable, _):
            return "Cloak could open the encrypted reply but could not verify a separate response signature."
        }
    }

    /// Compact truncated hash display for tooltips/inspector rows.
    public static func shortHex(_ hex: String?) -> String? {
        guard let hex, !hex.isEmpty else { return nil }
        guard hex.count > 16 else { return hex }
        return "\(hex.prefix(8))…\(hex.suffix(8))"
    }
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
    public enum SignatureFailure: Sendable {
        case invalid
        case requiredButUnavailable
    }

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

    /// The helper reports these reply errors before returning any answer text.
    public var signatureFailure: SignatureFailure? {
        guard kind == .reply else { return nil }
        if text.hasPrefix("response signature failed verification:") { return .invalid }
        if text.hasPrefix("required response signature unavailable:") { return .requiredButUnavailable }
        return nil
    }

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
    /// Wire protocol version used by the bundled `cloak-near` helper.
    public static let encryptionVersion = 4
    /// Human-readable E2EE protocol badge.
    public static var encryptionLabel: String { "E2EE v\(encryptionVersion)" }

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

    /// Fetches NEAR's live Confidential TEE model catalog (`GET /v1/models`)
    /// through `cloak-near` on `route` (honoring Tor for NEAR when enabled).
    public func models(
        route: NearRoute,
        requirePostQuantumTLS: Bool = false
    ) throws(NearStop) -> [NearModel] {
        let line = try exchange(asking: false) { () throws(NearStop) -> [String: Any] in
            var payload: [String: Any] = [
                "request": "models",
                "route": route.line,
            ]
            if requirePostQuantumTLS { payload["require_pq"] = true }
            return payload
        }
        switch try answer(line, asking: false) {
        case .models:
            guard let object = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
                let rawModels = object["models"],
                let modelsData = try? JSONSerialization.data(withJSONObject: rawModels)
            else {
                throw NearStop(kind: .helper, code: nil, sent: false, text: "the helper's model catalog did not read")
            }
            let parsed = NearModel.parseConfidentialTEEModels(from: modelsData)
            guard !parsed.isEmpty else {
                throw NearStop(kind: .fetch, code: nil, sent: false, text: "NEAR returned no ready Confidential TEE models")
            }
            return parsed
        case .stopped(let stop): throw stop
        case .passed, .replied:
            throw NearStop(kind: .helper, code: nil, sent: false, text: "the helper answered a models request unexpectedly")
        }
    }

    /// Checks NEAR's hardware for `model`, or finds a check that passed within
    /// `proofAge`; sends nothing to the model. When `requirePostQuantumTLS` is
    /// `true`, the helper refuses unless the gateway negotiates a hybrid ML-KEM
    /// key exchange group (`X25519MLKEM768`).
    public func check(
        model: String = Near.model,
        route: NearRoute,
        proofAge: ProofFreshness,
        requirePostQuantumTLS: Bool = false
    ) throws(NearStop) -> NearProof {
        let line = try exchange(asking: false) { () throws(NearStop) -> [String: Any] in
            var payload: [String: Any] = [
                "request": "check",
                "model": model,
                "route": route.line,
                "proof_age": proofAge.rawValue,
            ]
            if requirePostQuantumTLS { payload["require_pq"] = true }
            return payload
        }
        switch try answer(line, asking: false) {
        case .passed(let proof): return proof
        case .stopped(let stop): throw stop
        case .replied, .models: throw NearStop(kind: .helper, code: nil, sent: false, text: "the helper answered a check unexpectedly")
        }
    }

    /// Sends `turn`'s text as written to `model`, after the conversation's earlier
    /// turns as sent and answered, once the check passes (within `proofAge`).
    /// Verifies NEAR's `/v1/signature/{id}?signing_algo=ed25519` receipt against
    /// the exact encrypted wire bytes; tampered signatures always fail closed,
    /// and missing signatures fail closed when `requireSignature` is `true`.
    public func ask(
        model: String = Near.model,
        route: NearRoute,
        proofAge: ProofFreshness,
        key: Key,
        turn: UUID,
        in conversation: Conversation,
        requireSignature: Bool = false,
        requirePostQuantumTLS: Bool = false
    ) throws(NearStop) -> (text: String, proof: NearProof, tokens: Tokens?, signature: NearResponseSignature?) {
        guard let messages = Remote.messages(for: turn, in: conversation) else {
            throw NearStop(kind: .request, code: nil, sent: false, text: "the turn is not in the conversation")
        }
        let targetModel = model.isEmpty ? Self.model : model
        let line = try exchange(asking: true) { () throws(NearStop) -> [String: Any] in
            let secret: String
            do { secret = try key() } catch { throw NearStop(kind: .key, code: nil, sent: false, text: "\(error)") }
            var payload: [String: Any] = [
                "request": "ask", "model": targetModel, "route": route.line, "proof_age": proofAge.rawValue, "key": secret,
                "body": ["model": targetModel, "messages": messages] as [String: Any],
            ]
            if requirePostQuantumTLS { payload["require_pq"] = true }
            if requireSignature { payload["require_signature"] = true }
            return payload
        }
        switch try answer(line, asking: true) {
        case .replied(let proof, let signature):
            guard let object = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
                let reply = object["reply"] as? [String: Any], let completion = try? JSONSerialization.data(withJSONObject: reply)
            else { throw NearStop(kind: .helper, code: nil, sent: true, text: "the helper's reply did not read") }
            let text: String
            do throws(RemoteStop) {
                text = try Remote.content(of: completion).trimmingCharacters(in: .whitespacesAndNewlines)
            } catch {
                throw NearStop(kind: .reply, code: nil, sent: true, text: error.detail)
            }
            return (text, proof, Self.tokens(in: completion), signature)
        case .stopped(let stop): throw stop
        case .passed, .models: throw NearStop(kind: .helper, code: nil, sent: true, text: "the helper answered an ask unexpectedly")
        }
    }

    /// Top-level fields permitted by `cloak-near`'s strict E2EE allowlist (`guest/near/src/chat.rs`).
    private nonisolated static let allowedTopLevelKeys: Set<String> = [
        "model", "stream", "temperature", "top_p", "max_tokens", "max_completion_tokens",
        "n", "seed", "stop", "presence_penalty", "frequency_penalty", "parallel_tool_calls",
        "messages", "tools", "tool_choice",
    ]
    /// Per-message keys permitted by `cloak-near`'s chat schema.
    private nonisolated static let allowedMessageKeys: Set<String> = [
        "role", "tool_call_id", "content", "name", "reasoning_content", "reasoning", "refusal", "tool_calls",
    ]

    /// Normalizes an OpenAI `/v1/chat/completions` JSON request body into the exact
    /// Chat schema accepted by `cloak-near` (`guest/near/src/chat.rs`). Drops unsupported
    /// client extensions such as `stream_options`, `metadata`, and non-function tools
    /// before the helper encrypts the normalized JSON.
    ///
    /// Preserves the requested `model` when it is in `allowedModels` (a verified NEAR
    /// Confidential TEE model); maps unknown/foreign client model names (e.g.
    /// `claude-sonnet-4-6`) safely onto `defaultModel`.
    public nonisolated static func sanitizedChatPayload(
        from body: Data,
        defaultModel: String = Near.model,
        allowedModels: Set<String> = Set(NearModel.defaultCatalog.map(\.id))
    ) throws(NearStop) -> [String: Any] {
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

        let fallback = defaultModel.isEmpty ? Self.model : defaultModel
        if let requested = (raw["model"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
            !requested.isEmpty,
            allowedModels.contains(requested)
        {
            payload["model"] = requested
        } else {
            payload["model"] = fallback
        }
        payload["stream"] = false
        return payload
    }

    /// Sends a raw OpenAI `/v1/chat/completions` JSON payload through `cloak-near`
    /// with Intel TDX + NVIDIA GPU attestation verification, E2EE v4 encryption,
    /// and Ed25519 response signature verification, returning the raw OpenAI
    /// completion JSON (used by `CloakDoor` Connected Apps).
    public func complete(
        defaultModel: String = Near.model,
        allowedModels: Set<String> = Set(NearModel.defaultCatalog.map(\.id)),
        route: NearRoute,
        proofAge: ProofFreshness,
        key: Key,
        body: Data,
        requireSignature: Bool = false,
        requirePostQuantumTLS: Bool = false
    ) throws(NearStop) -> Data {
        var allowed = allowedModels
        if !defaultModel.isEmpty { allowed.insert(defaultModel) }
        let payload = try Self.sanitizedChatPayload(from: body, defaultModel: defaultModel, allowedModels: allowed)
        let targetModel = (payload["model"] as? String) ?? Self.model
        let line = try exchange(asking: true) { () throws(NearStop) -> [String: Any] in
            let secret: String
            do { secret = try key() } catch { throw NearStop(kind: .key, code: nil, sent: false, text: "\(error)") }
            var req: [String: Any] = [
                "request": "ask", "model": targetModel, "route": route.line, "proof_age": proofAge.rawValue, "key": secret,
                "body": payload,
            ]
            if requirePostQuantumTLS { req["require_pq"] = true }
            if requireSignature { req["require_signature"] = true }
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
        case .passed, .models: throw NearStop(kind: .helper, code: nil, sent: true, text: "the helper answered an ask unexpectedly")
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

    /// One answer line (guest/near, "Answers"). A reply's completion and model
    /// list are read from the raw JSON line itself.
    private enum Answer: Decodable {
        case models
        case passed(NearProof)
        case replied(NearProof, NearResponseSignature?)
        case stopped(NearStop)

        enum CodingKeys: String, CodingKey {
            case answer, sent, proof, signature, stop, code, text
        }

        init(from decoder: any Decoder) throws {
            let answer = try decoder.container(keyedBy: CodingKeys.self)
            switch try answer.decode(String.self, forKey: .answer) {
            case "models": self = .models
            case "passed": self = .passed(try answer.decode(NearProof.self, forKey: .proof))
            case "replied":
                self = .replied(
                    try answer.decode(NearProof.self, forKey: .proof),
                    try answer.decodeIfPresent(NearResponseSignature.self, forKey: .signature)
                )
            case "stopped":
                self = .stopped(NearStop(
                    kind: try answer.decode(NearStop.Kind.self, forKey: .stop), code: try answer.decodeIfPresent(Int.self, forKey: .code),
                    sent: try answer.decode(Bool.self, forKey: .sent), text: try answer.decode(String.self, forKey: .text)))
            default: throw DecodingError.dataCorruptedError(forKey: .answer, in: answer, debugDescription: "not an answer")
            }
        }
    }
}
