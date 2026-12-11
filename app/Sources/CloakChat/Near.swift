import CloakControl
import CryptoKit
import Dispatch
import Foundation
import Security
import Synchronization

public enum NearRoute: Sendable, Equatable {
    case direct, tor(socket: String, service: String, intel: String)
    var line: [String: String] { switch self { case .direct: ["via": "direct"]; case .tor(let s, let n, let i): ["via": "tor", "socket": s, "service_identity": n, "intel_identity": i] } }
}

public enum ProofFreshness: Int, CaseIterable, Identifiable, Sendable { case everyMessage = 0, tenMinutes = 600, oneHour = 3600; public var id: Self { self } }

public struct NearModel: Codable, Identifiable, Equatable, Hashable, Sendable {
    public let id: String, name: String, contextLength: Int?, inputPricePerMillion: Double?, outputPricePerMillion: Double?
    public let supportsImages: Bool, supportsTools: Bool, supportsReasoning: Bool, isRedTeam: Bool

    public init(id: String, name: String, contextLength: Int? = nil, inputPricePerMillion: Double? = nil, outputPricePerMillion: Double? = nil,
                supportsImages: Bool = false, supportsTools: Bool = false, supportsReasoning: Bool = false, isRedTeam: Bool = false) {
        self.id = id; self.name = name; self.contextLength = contextLength; self.inputPricePerMillion = inputPricePerMillion
        self.outputPricePerMillion = outputPricePerMillion; self.supportsImages = supportsImages; self.supportsTools = supportsTools
        self.supportsReasoning = supportsReasoning; self.isRedTeam = isRedTeam
    }

    public var contextLabel: String? {
        guard let c = contextLength, c > 0 else { return nil }
        if c >= 1_000_000 { let m = Double(c) / 1_048_576.0; return m.rounded() == m ? "\(Int(m))M ctx" : String(format: "%.1fM ctx", m) }
        return "\(c / 1024)K ctx"
    }
    public var pricingLabel: String? { inputPricePerMillion.flatMap { i in outputPricePerMillion.map { String(format: "$%.2f / $%.2f per 1M", i, $0) } } }
    public var compactSummary: String { [contextLabel, pricingLabel, supportsImages ? "Vision" : nil, supportsTools ? "Tools" : nil, isRedTeam ? "NEAR AI Red" : nil].compactMap { $0 }.joined(separator: " · ") }

    public static let defaultCatalog: [NearModel] = [
        NearModel(id: "Qwen/Qwen3.8-27B", name: "Qwen 3.8 27B", contextLength: 262_144, inputPricePerMillion: 0.04, outputPricePerMillion: 1.35, supportsImages: true, supportsTools: true, supportsReasoning: true),
        NearModel(id: "z-ai/glm-5.3-flash", name: "GLM 5.3 Flash", contextLength: 1_048_576, inputPricePerMillion: 0.08, outputPricePerMillion: 0.50, supportsImages: true, supportsTools: true, supportsReasoning: true),
        NearModel(id: "deepseek-ai/DeepSeek-V4.1-Flash-1017", name: "DeepSeek V4.1 Flash", contextLength: 1_048_576, inputPricePerMillion: 0.30, outputPricePerMillion: 1.20, supportsImages: true, supportsTools: true, supportsReasoning: true),
        NearModel(id: "Qwen/Qwen3.6-35B-A3B-FP8", name: "Qwen 3.6 35B A3B", contextLength: 262_144, inputPricePerMillion: 0.17, outputPricePerMillion: 1.10, supportsImages: false, supportsTools: true, supportsReasoning: true),
        NearModel(id: "Qwen/Qwen3.8-27B-abliterated", name: "Qwen 3.8 27B (Red)", contextLength: 262_144, inputPricePerMillion: 0.04, outputPricePerMillion: 1.35, supportsImages: true, supportsTools: true, supportsReasoning: true, isRedTeam: true),
        NearModel(id: "deepseek-ai/DeepSeek-V4.1-Flash-1017-abliterated", name: "DeepSeek V4.1 Flash (Red)", contextLength: 1_048_576, inputPricePerMillion: 0.30, outputPricePerMillion: 1.20, supportsImages: true, supportsTools: true, supportsReasoning: true, isRedTeam: true),
    ]

    public static func displayName(for id: String, in catalog: [NearModel] = defaultCatalog) -> String {
        catalog.first(where: { $0.id == id })?.name ?? id.split(separator: "/").last.map(String.init) ?? id
    }

    private static let excludedUtilitySubstrings = ["privacy-filter", "whisper", "embedding", "reranker", "flux", "tts", "audio"]
    private static let preferredOrder = [
        "Qwen/Qwen3.8-27B", "z-ai/glm-5.3-flash", "deepseek-ai/DeepSeek-V4.1-Flash-1017", "Qwen/Qwen3.6-35B-A3B-FP8",
        "Qwen/Qwen3-VL-30B-A3B-Instruct", "Qwen/Qwen3.8-27B-abliterated", "deepseek-ai/DeepSeek-V4.1-Flash-1017-abliterated",
    ]

    public static func parseConfidentialTEEModels(from data: Data) -> [NearModel] {
        guard let raw = try? JSONSerialization.jsonObject(with: data) else { return [] }
        let items: [[String: Any]] = (raw as? [String: Any])?["data"] as? [[String: Any]] ?? (raw as? [[String: Any]]) ?? []
        var parsed: [NearModel] = [], seen: Set<String> = []
        for item in items {
            guard let id = item["id"] as? String, !id.isEmpty, seen.insert(id).inserted, (item["owned_by"] as? String)?.lowercased() == "nearai", (item["is_ready"] as? Bool) ?? true else { continue }
            let lowerID = id.lowercased(); if excludedUtilitySubstrings.contains(where: lowerID.contains) { continue }
            let inMod = (item["input_modalities"] as? [String])?.map { $0.lowercased() }, outMod = (item["output_modalities"] as? [String])?.map { $0.lowercased() }
            if (inMod.map { !$0.contains("text") } ?? false) || (outMod.map { !$0.contains("text") } ?? false) { continue }
            let isRed = lowerID.contains("abliterated"), rawName = (item["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let friendlyName = defaultCatalog.first(where: { $0.id == id })?.name
                ?? rawName.flatMap { $0.isEmpty ? nil : (isRed && !$0.lowercased().contains("red") ? $0.replacingOccurrences(of: " Abliterated", with: " (Red)", options: .caseInsensitive) : $0) }
                ?? id.split(separator: "/").last.map(String.init) ?? id
            let pricing = item["pricing"] as? [String: Any], features = Set((item["supported_features"] as? [String])?.map { $0.lowercased() } ?? [])
            parsed.append(NearModel(id: id, name: friendlyName, contextLength: item["context_length"] as? Int, inputPricePerMillion: numericDouble(pricing?["input"]),
                                    outputPricePerMillion: numericDouble(pricing?["output"]), supportsImages: inMod?.contains("image") ?? false,
                                    supportsTools: features.contains("tools"), supportsReasoning: features.contains("reasoning"), isRedTeam: isRed))
        }
        return parsed.sorted { a, b in
            if a.isRedTeam != b.isRedTeam { return !a.isRedTeam }
            switch (preferredOrder.firstIndex(of: a.id), preferredOrder.firstIndex(of: b.id)) {
            case let (ia?, ib?): return ia < ib; case (_?, nil): return true; case (nil, _?): return false
            case (nil, nil): return a.name.localizedStandardCompare(b.name) == .orderedAscending
            }
        }
    }

    public static func openAIModelsJSON(for models: [NearModel]) throws -> Data {
        let items: [[String: Any]] = (models.isEmpty ? defaultCatalog : models).map { m in
            var e: [String: Any] = ["id": m.id, "object": "model", "owned_by": "near-ai", "name": m.name]
            if let ctx = m.contextLength { e["context_length"] = ctx }
            if let i = m.inputPricePerMillion, let o = m.outputPricePerMillion { e["pricing"] = ["input": i, "output": o] }
            return e
        }
        return try JSONSerialization.data(withJSONObject: ["object": "list", "data": items], options: [.withoutEscapingSlashes])
    }

    private static func numericDouble(_ v: Any?) -> Double? { (v as? Double) ?? (v as? NSNumber)?.doubleValue ?? (v as? String).flatMap(Double.init) }
}

public struct NearResponseSignature: Codable, Sendable, Equatable {
    public enum Status: String, Codable, Sendable, Equatable { case verified, unavailable }
    public enum Kind: String, Codable, Sendable, Equatable { case providerTee = "provider_tee", gateway = "gateway" }

    public let status: Status, kind: Kind?, chatId: String?, signingAlgo: String?, signingAddress: String?, requestHash: String?, responseHash: String?, detail: String?

    public init(status: Status, kind: Kind? = nil, chatId: String? = nil, signingAlgo: String? = nil, signingAddress: String? = nil, requestHash: String? = nil, responseHash: String? = nil, detail: String? = nil) {
        self.status = status; self.kind = kind; self.chatId = chatId; self.signingAlgo = signingAlgo
        self.signingAddress = signingAddress; self.requestHash = requestHash; self.responseHash = responseHash; self.detail = detail
    }

    public var isVerified: Bool { status == .verified && kind != nil }
    public var badgeLabel: String { copy.0 }
    public var tooltipDetail: String { copy.1 }
    private var copy: (String, String) {
        switch (status, kind) {
        case (.verified, .providerTee): ("Model TEE signed", "Cloak verified that the model’s protected server signed this encrypted request and response.")
        case (.verified, .gateway): ("Gateway signed", "Cloak verified that the NEAR gateway signed this encrypted request and response.")
        case (.verified, nil), (.unavailable, _): ("Signature unavailable", "Cloak could open the encrypted reply but could not verify a separate response signature.")
        }
    }
    public static func shortHex(_ hex: String?) -> String? { guard let hex, !hex.isEmpty else { return nil }; return hex.count > 16 ? "\(hex.prefix(8))…\(hex.suffix(8))" : hex }
}

public struct NearProof: Sendable, Equatable, Decodable {
    public let passedAt: Date, modelServers: Int, gpus: Int, tlsProtocol: String?, tlsCipherSuite: String?, tlsKeyExchange: String?
    public init(passedAt: Date, modelServers: Int, gpus: Int, tlsProtocol: String? = nil, tlsCipherSuite: String? = nil, tlsKeyExchange: String? = nil) {
        self.passedAt = passedAt; self.modelServers = modelServers; self.gpus = gpus; self.tlsProtocol = tlsProtocol; self.tlsCipherSuite = tlsCipherSuite; self.tlsKeyExchange = tlsKeyExchange
    }
    public var isHybridPostQuantumTLS: Bool { tlsKeyExchange?.uppercased().contains("MLKEM") ?? false }
    public var tlsSummary: String? { switch (tlsProtocol, tlsKeyExchange) { case let (p?, k?): "\(p) · \(k)"; case let (nil, k?): k; case let (p?, nil): p; case (nil, nil): nil } }
}

public struct NearStop: Error, Sendable, Equatable {
    public enum SignatureFailure: Sendable { case invalid, requiredButUnavailable }
    public enum Kind: String, Sendable, Decodable { case line, request, fetch, refused, connect, pin, send, status, reply, receipt, helper, ended, key }
    public let kind: Kind, code: Int?, sent: Bool, text: String
    public var signatureFailure: SignatureFailure? {
        guard kind == .reply else { return nil }
        if text.hasPrefix("the reply was refused: response signature failed verification:") { return .invalid }
        return text.hasPrefix("the reply was refused: required response signature unavailable:") ? .requiredButUnavailable : nil
    }
    public init(kind: Kind, code: Int? = nil, sent: Bool, text: String) { self.kind = kind; self.code = code; self.sent = sent; self.text = text }
}

public enum NearKeychain {
    static let service = KeychainStore.service("sh.regents.cloak.near")
    private static var item: [String: Any] { [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: "near"] }

    @concurrent public static func has() async throws(Keychain.Failure) -> Bool {
        let r = KeychainStore.readAttributes(matching: item); if r.status == errSecItemNotFound { return false }
        guard r.status == errSecSuccess else { throw Keychain.Failure(status: r.status) }; return true
    }
    public static func key() throws(Keychain.Failure) -> String {
        let r = KeychainStore.readData(matching: item, migrationLabel: "Regents Cloak NEAR key")
        guard r.status == errSecSuccess, let d = r.data, let k = String(data: d, encoding: .utf8) else { throw Keychain.Failure(status: r.status) }; return k
    }
    @concurrent public static func store(_ key: String) async throws(Keychain.Failure) {
        let s = KeychainStore.upsert(base: item, label: "Regents Cloak NEAR key", data: Data(key.utf8)); guard s == errSecSuccess else { throw Keychain.Failure(status: s) }
    }
    @concurrent public static func remove() async throws(Keychain.Failure) {
        let s = KeychainStore.delete(matching: item); guard s == errSecSuccess || s == errSecItemNotFound else { throw Keychain.Failure(status: s) }
    }
}

public actor Near {
    public static let model = "Qwen/Qwen3.8-27B", encryptionVersion = 4
    public static var encryptionLabel: String { "E2EE v\(encryptionVersion)" }
    public static var displayModel: String { model.split(separator: "/").last.map(String.init) ?? model }
    public typealias Key = @Sendable () throws -> String

    private let helper: URL, sha256: String, queue = DispatchSerialQueue(label: "sh.regents.cloak.near"), current = Mutex<Process?>(nil)
    private var running: Running?
    public nonisolated var unownedExecutor: UnownedSerialExecutor { queue.asUnownedSerialExecutor() }
    public init(helper: URL, sha256: String) { self.helper = helper; self.sha256 = sha256 }

    public func models(route: NearRoute, requirePostQuantumTLS: Bool = false) throws(NearStop) -> [NearModel] {
        let line = try exchange(asking: false) { var p: [String: Any] = ["request": "models", "route": route.line]; if requirePostQuantumTLS { p["require_pq"] = true }; return p }
        switch try answer(line, asking: false) {
        case .models:
            guard let obj = try? JSONSerialization.jsonObject(with: line) as? [String: Any], let raw = obj["models"], let data = try? JSONSerialization.data(withJSONObject: raw) else {
                throw NearStop(kind: .helper, sent: false, text: "the helper's model catalog did not read")
            }
            let parsed = NearModel.parseConfidentialTEEModels(from: data)
            guard !parsed.isEmpty else { throw NearStop(kind: .fetch, sent: false, text: "NEAR returned no ready Confidential TEE models") }
            return parsed
        case .stopped(let s): throw s
        case .passed, .replied: throw NearStop(kind: .helper, sent: false, text: "the helper answered a models request unexpectedly")
        }
    }

    public func check(model: String = Near.model, route: NearRoute, proofAge: ProofFreshness, requirePostQuantumTLS: Bool = false) throws(NearStop) -> NearProof {
        let line = try exchange(asking: false) { var p: [String: Any] = ["request": "check", "model": model, "route": route.line, "proof_age": proofAge.rawValue]; if requirePostQuantumTLS { p["require_pq"] = true }; return p }
        switch try answer(line, asking: false) {
        case .passed(let proof): return proof
        case .stopped(let s): throw s
        case .replied, .models: throw NearStop(kind: .helper, sent: false, text: "the helper answered a check unexpectedly")
        }
    }

    public func ask(
        model: String = Near.model, route: NearRoute, proofAge: ProofFreshness, key: Key, turn: UUID, in conversation: Conversation,
        requireSignature: Bool = false, requirePostQuantumTLS: Bool = false
    ) throws(NearStop) -> (text: String, proof: NearProof, tokens: Tokens?, signature: NearResponseSignature?) {
        guard let messages = Remote.messages(for: turn, in: conversation) else { throw NearStop(kind: .request, sent: false, text: "the turn is not in the conversation") }
        let targetModel = model.isEmpty ? Self.model : model
        let (completion, proof, sig) = try askRaw(model: targetModel, body: ["model": targetModel, "messages": messages], route: route, proofAge: proofAge, key: key, requireSignature: requireSignature, requirePostQuantumTLS: requirePostQuantumTLS)
        let text: String; do throws(RemoteStop) { text = try Remote.content(of: completion).trimmingCharacters(in: .whitespacesAndNewlines) } catch { throw NearStop(kind: .reply, sent: true, text: error.detail) }
        return (text, proof, Self.tokens(in: completion), sig)
    }

    private nonisolated static let allowedTopLevelKeys: Set<String> = ["model", "stream", "temperature", "top_p", "max_tokens", "max_completion_tokens", "n", "seed", "stop", "presence_penalty", "frequency_penalty", "parallel_tool_calls", "messages", "tools", "tool_choice"]
    private nonisolated static let allowedMessageKeys: Set<String> = ["role", "tool_call_id", "content", "name", "reasoning_content", "reasoning", "refusal", "tool_calls"]

    public nonisolated static func sanitizedChatPayload(from body: Data, defaultModel: String = Near.model, allowedModels: Set<String> = Set(NearModel.defaultCatalog.map(\.id))) throws(NearStop) -> [String: Any] {
        guard let raw = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else { throw NearStop(kind: .request, sent: false, text: "request body did not read as JSON") }
        var payload: [String: Any] = [:]; for (k, v) in raw where allowedTopLevelKeys.contains(k) && !(v is NSNull) { payload[k] = v }
        guard let rawMessages = payload["messages"] as? [[String: Any]], !rawMessages.isEmpty else { throw NearStop(kind: .request, sent: false, text: "request must include a nonempty messages array") }
        payload["messages"] = rawMessages.map { msg -> [String: Any] in
            var clean: [String: Any] = [:]
            for (k, v) in msg where allowedMessageKeys.contains(k) && !(v is NSNull) {
                if k == "tool_calls", let calls = v as? [[String: Any]] {
                    clean[k] = calls.compactMap { call -> [String: Any]? in
                        guard let fn = call["function"] as? [String: Any], let name = fn["name"] as? String else { return nil }
                        var c: [String: Any] = ["type": (call["type"] as? String) ?? "function", "function": ["name": name, "arguments": (fn["arguments"] as? String) ?? "{}"]]
                        if let id = call["id"] as? String { c["id"] = id }; return c
                    }
                } else { clean[k] = v }
            }
            return clean
        }
        if let rawTools = payload["tools"] as? [[String: Any]] {
            let cleanTools: [[String: Any]] = rawTools.compactMap { tool in
                guard (tool["type"] as? String) == "function", let fn = tool["function"] as? [String: Any], let name = fn["name"] as? String else { return nil }
                var cf: [String: Any] = ["name": name]; if let d = fn["description"] as? String { cf["description"] = d }; if let p = fn["parameters"], !(p is NSNull) { cf["parameters"] = p }
                return ["type": "function", "function": cf]
            }
            if cleanTools.isEmpty { payload.removeValue(forKey: "tools"); payload.removeValue(forKey: "tool_choice") } else { payload["tools"] = cleanTools }
        }
        if let choice = payload["tool_choice"], !(choice is String) {
            if let obj = choice as? [String: Any], let fn = obj["function"] as? [String: Any], let name = fn["name"] as? String { payload["tool_choice"] = ["type": "function", "function": ["name": name]] }
            else { payload.removeValue(forKey: "tool_choice") }
        }
        let fallback = defaultModel.isEmpty ? Self.model : defaultModel, requested = (raw["model"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        payload["model"] = (requested.map { !$0.isEmpty && allowedModels.contains($0) } == true) ? requested! : fallback
        payload["stream"] = false; return payload
    }

    public func complete(
        defaultModel: String = Near.model, allowedModels: Set<String> = Set(NearModel.defaultCatalog.map(\.id)),
        route: NearRoute, proofAge: ProofFreshness, key: Key, body: Data, requireSignature: Bool = false, requirePostQuantumTLS: Bool = false
    ) throws(NearStop) -> Data {
        var allowed = allowedModels; if !defaultModel.isEmpty { allowed.insert(defaultModel) }
        let payload = try Self.sanitizedChatPayload(from: body, defaultModel: defaultModel, allowedModels: allowed)
        return try askRaw(model: (payload["model"] as? String) ?? Self.model, body: payload, route: route, proofAge: proofAge, key: key, requireSignature: requireSignature, requirePostQuantumTLS: requirePostQuantumTLS).0
    }

    private func askRaw(model: String, body: [String: Any], route: NearRoute, proofAge: ProofFreshness, key: Key, requireSignature: Bool, requirePostQuantumTLS: Bool) throws(NearStop) -> (Data, NearProof, NearResponseSignature?) {
        let line = try exchange(asking: true) { () throws(NearStop) in
            let secret: String; do { secret = try key() } catch { throw NearStop(kind: .key, sent: false, text: "\(error)") }
            var req: [String: Any] = ["request": "ask", "model": model, "route": route.line, "proof_age": proofAge.rawValue, "key": secret, "body": body]
            if requirePostQuantumTLS { req["require_pq"] = true }; if requireSignature { req["require_signature"] = true }; return req
        }
        switch try answer(line, asking: true) {
        case .replied(let proof, let sig):
            guard let obj = try? JSONSerialization.jsonObject(with: line) as? [String: Any], let reply = obj["reply"] as? [String: Any],
                  let completion = try? JSONSerialization.data(withJSONObject: reply, options: [.withoutEscapingSlashes]) else { throw NearStop(kind: .helper, sent: true, text: "the helper's reply did not read") }
            return (completion, proof, sig)
        case .stopped(let s): throw s
        case .passed, .models: throw NearStop(kind: .helper, sent: true, text: "the helper answered an ask unexpectedly")
        }
    }

    private static func tokens(in completion: Data) -> Tokens? {
        struct Comp: Decodable { struct Usage: Decodable { let prompt_tokens: Int, completion_tokens: Int }; let usage: Usage }
        guard let u = try? JSONDecoder().decode(Comp.self, from: completion).usage, u.prompt_tokens >= 0, u.completion_tokens >= 0 else { return nil }
        return Tokens(input: u.prompt_tokens, output: u.completion_tokens)
    }

    public nonisolated func stop() {
        let proc: Process? = current.withLock { let p = $0; $0 = nil; return p }
        proc?.terminate()
        if let proc { Task { await self.dropIfMatching(proc) } }
    }

    func exchange(asking: Bool, build: () throws(NearStop) -> [String: Any]) throws(NearStop) -> Data {
        let running = try start(), req = try build()
        guard var line = try? JSONSerialization.data(withJSONObject: req, options: .withoutEscapingSlashes) else { throw NearStop(kind: .line, sent: false, text: "cannot build the line") }
        line.append(0x0a)
        do { try running.input.write(contentsOf: line) } catch { drop(); throw NearStop(kind: .ended, sent: false, text: "cannot write to the helper: \(error)") }
        guard let ans = running.line() else { drop(); throw NearStop(kind: .ended, sent: asking, text: "the helper quit") }
        return ans
    }

    private func answer(_ line: Data, asking: Bool) throws(NearStop) -> Answer { try decoded(line, asking: asking) }

    func decoded<A: Decodable>(_ line: Data, asking: Bool) throws(NearStop) -> A {
        let dec = JSONDecoder(); dec.keyDecodingStrategy = .convertFromSnakeCase; dec.dateDecodingStrategy = .secondsSince1970
        guard let ans = try? dec.decode(A.self, from: line) else { drop(); throw NearStop(kind: .helper, sent: asking, text: "the helper's answer did not read") }
        return ans
    }

    private func start() throws(NearStop) -> Running {
        if let running {
            if running.process.isRunning { return running }
            drop()
        }
        let digest: String
        do { digest = SHA256.hash(data: try Data(contentsOf: helper, options: .mappedIfSafe)).map { String(format: "%02x", $0) }.joined() }
        catch { throw NearStop(kind: .helper, sent: false, text: "cannot read the helper: \(error)") }
        guard digest == sha256 else { throw NearStop(kind: .helper, sent: false, text: "\(helper.path) has sha256 \(digest), pinned \(sha256)") }
        let process = Process(); process.executableURL = helper; let input = Pipe(), output = Pipe()
        process.standardInput = input; process.standardOutput = output; _ = fcntl(input.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1)
        do { try process.run() } catch { throw NearStop(kind: .helper, sent: false, text: "cannot start the helper: \(error)") }
        current.withLock { $0 = process }
        let started = Running(process: process, input: input.fileHandleForWriting, output: output.fileHandleForReading); running = started; return started
    }

    private func dropIfMatching(_ proc: Process) {
        if running?.process === proc { drop() }
    }

    private func drop() {
        guard let running else { return }
        if running.process.isRunning { running.process.terminate() }
        try? running.input.close(); try? running.output.close()
        let droppedProc = running.process
        self.running = nil
        current.withLock { if $0 === droppedProc { $0 = nil } }
    }

    private final class Running {
        let process: Process, input: FileHandle, output: FileHandle; private var pending = Data()
        init(process: Process, input: FileHandle, output: FileHandle) { self.process = process; self.input = input; self.output = output }
        func line() -> Data? {
            while true {
                if let end = pending.firstIndex(of: 0x0a) { let line = Data(pending[..<end]); pending.removeSubrange(...end); return line }
                let block = output.availableData; if block.isEmpty { return nil }; pending += block
            }
        }
    }

    private enum Answer: Decodable {
        case models, passed(NearProof), replied(NearProof, NearResponseSignature?), stopped(NearStop)
        enum CodingKeys: String, CodingKey { case answer, sent, proof, signature, stop, code, text }
        init(from decoder: any Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            switch try c.decode(String.self, forKey: .answer) {
            case "models": self = .models
            case "passed": self = .passed(try c.decode(NearProof.self, forKey: .proof))
            case "replied": self = .replied(try c.decode(NearProof.self, forKey: .proof), try c.decodeIfPresent(NearResponseSignature.self, forKey: .signature))
            case "stopped": self = .stopped(NearStop(kind: try c.decode(NearStop.Kind.self, forKey: .stop), code: try c.decodeIfPresent(Int.self, forKey: .code), sent: try c.decode(Bool.self, forKey: .sent), text: try c.decode(String.self, forKey: .text)))
            default: throw DecodingError.dataCorruptedError(forKey: .answer, in: c, debugDescription: "not an answer")
            }
        }
    }
}
