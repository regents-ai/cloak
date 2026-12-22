import CloakControl
import CloakFFI
import Foundation

public enum EvidenceSource: String, Codable, Equatable, Hashable, Sendable {
    case unknown, nameInferred, providerDeclared, qualified
}

public enum InputModality: String, Codable, Equatable, Hashable, Sendable { case text, image, audio, video }
public enum RequirementMode: String, Codable, Equatable, Hashable, Sendable { case none, optional, required }

public struct ExecutionRequirements: Codable, Equatable, Sendable {
    public var operation: String = "/v1/chat/completions"
    public var requiredInputModalities: [InputModality] = [.text]
    public var toolMode: RequirementMode = .none
    public var structuredOutputMode: RequirementMode = .none
    public var requestedContextBudget: UInt32?
    public var minimumEvidence: EvidenceSource?
    public var strictCapabilityMatching: Bool = true
}

public struct TargetEvidence: Codable, Equatable, Hashable, Sendable {
    public let providerId, endpointId: String
    public var runtimeInstanceId: String?
    public let exactModelId: String
    public var revisionOrArtifactId: String?
    public let advertisedCapabilities: [String]
    public var qualifiedCapabilities: [String] = []
    public var servingContextLimit: UInt32?
    public var observedAtUnix: UInt64 = UInt64(Date().timeIntervalSince1970)
    public var expiresAtUnix: UInt64?
    public let source: EvidenceSource
    public var explicitManualLegacy: Bool = false
}

public struct TargetRejection: Codable, Equatable, Sendable { public let endpointId, exactModelId, reason: String }

public struct TargetSelectionDecision: Codable, Equatable, Sendable {
    public let selected: TargetEvidence?
    public let eligible: [TargetEvidence]
    public let rejected: [TargetRejection]
    public let shadowDiffersFromLegacy: Bool
    public let legacyChoiceEndpointId, legacyChoiceModelId: String?
}

public struct DiscoveredLocalModel: Identifiable, Equatable, Hashable, Sendable, Codable {
    public enum ServerKind: String, CaseIterable, Codable, Sendable {
        case splash = "Splash", tensorFold = "TensorFold", mlxServe = "mlx-serve"
        case omlx = "oMLX", mlxExl3 = "mlx-exl3", museInference = "muse-inference"
        case lmStudio = "LM Studio", ollama = "Ollama", darkbloomLocal = "Darkbloom Local"
        case compatible = "Local server", llamaServer = "llama-server", jan = "Jan", vllm = "vLLM", sglang = "SGLang"
        case basalt = "Basalt", basaltCUDA = "Basalt CUDA", basaltMac = "Basalt Mac"

        public var defaultPort: UInt16? {
            switch self {
            case .splash, .vllm, .museInference:
                8000
            case .sglang:
                30000
            case .tensorFold:
                8080
            case .mlxServe:
                11234
            case .lmStudio:
                1234
            case .ollama:
                11434
            case .darkbloomLocal, .compatible, .omlx, .mlxExl3:
                nil
            case .jan:
                1337
            case .llamaServer, .basalt, .basaltCUDA, .basaltMac:
                8080
            }
        }
        static func fromFFI(_ raw: String) -> ServerKind {
            allCases.first { $0.rawValue.caseInsensitiveCompare(raw) == .orderedSame } ?? .compatible
        }
    }

    public enum ExecutionLocality: String, Codable, Sendable {
        case verifiedOnDevice
        case externalLoopbackUnverified
    }

    public let server: ServerKind
    public let baseURL: URL
    public let modelID: String
    public let createdAt: Date?
    public let qualityScore, recencyScore: Int
    public let capabilities: [String]
    public let executionLocality: ExecutionLocality
    public let evidenceSource: EvidenceSource
    public let servingContextLimit: UInt32?
    public let observedAt: Date?
    public let expiresAt: Date?
    public let healthStatus: String?
    public let serverVersion: String?
    public let caveatBadges: [String]

    public var id: String { "\(server.rawValue)::\(baseURL.absoluteString)::\(modelID)" }
    public func targetEvidence(explicitManualLegacy: Bool = false) -> TargetEvidence {
        TargetEvidence(
            providerId: server.rawValue, endpointId: baseURL.absoluteString, exactModelId: modelID,
            advertisedCapabilities: capabilities, servingContextLimit: servingContextLimit,
            observedAtUnix: UInt64((observedAt ?? .now).timeIntervalSince1970),
            expiresAtUnix: expiresAt.map { UInt64($0.timeIntervalSince1970) },
            source: evidenceSource, explicitManualLegacy: explicitManualLegacy
        )
    }
    public var supportsEmbeddings: Bool { capabilities.contains("embeddings") }
    public var supportsDecisions: Bool { capabilities.contains("decision") }
    public var supportsVideo: Bool { capabilities.contains("video") }
    public static func cleanDisplayName(for modelID: String) -> String {
        let stripped = (modelID.split(separator: "/").last.map(String.init) ?? modelID)
            .replacingOccurrences(of: ".gguf", with: "", options: .caseInsensitive)
            .replacingOccurrences(of: "_", with: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if !stripped.isEmpty { return stripped }
        let trimmed = modelID.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? "Unnamed model" : trimmed
    }

    public var displayName: String {
        Self.cleanDisplayName(for: modelID)
    }

    public init(
        server: ServerKind,
        baseURL: URL,
        modelID: String,
        createdAt: Date? = nil,
        capabilities: [String]? = nil,
        executionLocality: ExecutionLocality = .externalLoopbackUnverified,
        evidenceSource: EvidenceSource? = nil,
        servingContextLimit: UInt32? = nil,
        observedAt: Date? = nil,
        expiresAt: Date? = nil,
        healthStatus: String? = nil,
        serverVersion: String? = nil,
        caveatBadges: [String] = []
    ) {
        self.server = server; self.baseURL = baseURL; self.modelID = modelID; self.createdAt = createdAt
        let rank = LocalModelRanking.score(identifier: modelID, createdAt: createdAt)
        qualityScore = rank.quality; recencyScore = rank.recency
        let resolvedCaps = capabilities ?? LocalServerDiscovery.inferCapabilities(for: modelID)
        self.capabilities = resolvedCaps
        self.executionLocality = executionLocality
        self.evidenceSource = evidenceSource ?? (resolvedCaps.isEmpty ? .unknown : .nameInferred)
        self.servingContextLimit = servingContextLimit
        self.observedAt = observedAt
        self.expiresAt = expiresAt
        self.healthStatus = healthStatus
        self.serverVersion = serverVersion
        self.caveatBadges = caveatBadges
    }
}

public enum LocalModelRanking {
    public struct Score: Equatable, Sendable {
        public let recency, quality: Int
        public var combined: Int { recency * 10 + quality }
    }

    private static let recencyTiers: [(Int, [String])] = [
        (99, ["inkling-2-small", "inkling 2 small", "inkling-small-2"]), (98, ["inkling-2", "inkling 2", "inkling-mini"]),
        (97, ["muse-glimmer", "glimmer", "nemochonk"]),
        (96, ["qwen3.8", "qwen 3.8", "qwen4", "nemotron-cascade"]), (95, ["qwen3.6", "qwen 3.6"]), (94, ["deepseek-v4", "deepseek v4"]),
        (92, ["bonsai-2", "bonsai 2"]), (90, ["gemma-4", "gemma 4"]), (88, ["nemotron-3.5", "nemotron 3.5"]), (86, ["qwen3.5", "qwen 3.5"]),
        (84, ["nemotron-3", "nemotron 3"]), (76, ["qwen3", "qwen 3", "llama-4"]), (64, ["deepseek-r1", "deepseek-v3", "llama-3.3"]),
    ]
    private static let qualityTiers: [(Int, [String])] = [
        (98, ["inkling-2-small", "inkling 2 small", "594b"]), (94, ["35b", "32b", "70b", "72b", "120b"]),
        (90, ["27b", "26b", "inkling-2", "inkling 2", "inkling-mini"]), (78, ["14b", "12b"]),
        (72, ["9b", "8b", "7b"]), (58, ["4b"]), (42, ["2b", "1.7b", "1.5b", "1b"]),
    ]

    public static func score(identifier: String, label: String = "", memoryBytes: UInt64 = 0, isMLX: Bool = false, createdAt: Date? = nil) -> Score {
        let text = "\(identifier) \(label)".lowercased()
        var recency = recencyTiers.first { $0.1.contains(where: text.contains) }?.0 ?? 40
        if let createdAt {
            let cal = Calendar(identifier: .gregorian), y = cal.component(.year, from: createdAt), m = cal.component(.month, from: createdAt)
            if y >= 2026 { recency = max(recency, min(99, 75 + m * 2)) } else if y == 2025 { recency = max(recency, 60 + m) }
        }
        var quality = qualityTiers.first { $0.1.contains(where: text.contains) }?.0 ?? 50
        if ["jangh2", "oq4", "oqe", "nvfp4", "full quality"].contains(where: text.contains) { quality = min(100, quality + 6) }
        else if ["oq2", "iq4", "q4_k_m", "mxfp8", "iq2_xxs-mix"].contains(where: text.contains) { quality = min(100, quality + 3) }
        if isMLX { quality = min(100, quality + 4) }
        if memoryBytes >= (14 << 30) { quality = min(100, quality + 2) }
        return Score(recency: recency, quality: quality)
    }

    public static func sorted(_ models: [DiscoveredLocalModel]) -> [DiscoveredLocalModel] {
        models.sorted {
            let lc = $0.recencyScore * 10 + $0.qualityScore, rc = $1.recencyScore * 10 + $1.qualityScore
            return lc != rc ? lc > rc : ($0.qualityScore != $1.qualityScore ? $0.qualityScore > $1.qualityScore : $0.displayName.localizedStandardCompare($1.displayName) == .orderedAscending)
        }
    }
}

public enum LocalServerDiscovery {
    public enum DiscoveryError: LocalizedError, Sendable {
        case nonLoopbackRejected, unreachable(String), invalidResponse(Int), clientError(Int, String)
        public var errorDescription: String? {
            switch self {
            case .nonLoopbackRejected: "Refused non-loopback local server address. External local servers must listen on 127.0.0.1 only."
            case .unreachable(let detail): "Local server unreachable: \(detail)"
            case .invalidResponse(let status): "Local server returned HTTP \(status)."
            case .clientError(let status, let detail): detail.isEmpty ? "Local server returned HTTP \(status)." : detail
            }
        }
    }

    public static func isLoopback(_ url: URL) -> Bool {
        struct Req: Encodable { let url: String }; struct Res: Decodable { let loopback: Bool }
        return (try? CloakFFI.invoke("local_server.is_loopback_url", params: Req(url: url.absoluteString)) as Res)?.loopback ?? false
    }

    static func inferCapabilities(for modelID: String) -> [String] {
        let low = modelID.lowercased(); var caps: [String] = []
        if low.contains("embed") || low.contains("bge-") || low.contains("nomic-embed") { caps.append("embeddings") }
        let isDecision = low.contains("decision") || low.contains("systemone") || low.contains("jev")
            || low.contains("nemotron-3.5-decision") || low.contains("nemotronfordecision")
            || low.contains("hs-decide") || low.contains("hindsight")
            || low.contains("clef") || low.contains("openjev")
        if isDecision { caps.append("decision") }
        let isDecisionOnly = low.contains("nemotron-3.5-decision") || low.contains("nemotronfordecision")
        if !low.contains("embed") && !low.contains("rerank") && !isDecisionOnly { caps.append("chat") }
        return caps
    }

    /// Rewrites `localhost` to numeric `127.0.0.1` so outbound probes avoid DNS rebinding (SM-8).
    public static func numericLoopbackURL(_ url: URL) -> URL? {
        guard isLoopback(url), var comps = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return nil }
        if comps.host?.lowercased() == "localhost" { comps.host = "127.0.0.1" }
        return comps.url
    }

    /// Returns `true` only when both URLs normalize to valid loopback endpoints with identical
    /// scheme, numeric host, and port.
    public static func loopbackOriginMatches(_ lhs: URL, _ rhs: URL) -> Bool {
        guard let l = numericLoopbackURL(lhs),
              let r = numericLoopbackURL(rhs),
              let lc = URLComponents(url: l, resolvingAgainstBaseURL: false),
              let rc = URLComponents(url: r, resolvingAgainstBaseURL: false),
              let ls = lc.scheme?.lowercased(),
              let rs = rc.scheme?.lowercased(),
              let lh = lc.host?.lowercased(),
              let rh = rc.host?.lowercased()
        else { return false }
        let lp = lc.port ?? (ls == "https" ? 443 : 80)
        let rp = rc.port ?? (rs == "https" ? 443 : 80)
        return ls == rs && lh == rh && lp == rp
    }

    /// Returns `key` only when `baseURL` matches `verifiedEndpoint`'s normalized loopback origin.
    public static func boundBearerToken(
        for baseURL: URL,
        verifiedEndpoint: URL?,
        key: String?
    ) -> String? {
        guard let verifiedEndpoint,
              let key, !key.isEmpty,
              loopbackOriginMatches(baseURL, verifiedEndpoint)
        else { return nil }
        return key
    }

    public static func discover(
        darkbloomLocalFile: URL? = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".darkbloom/local.json"),
        customEndpoints: [String] = [],
        timeout: TimeInterval = 1.2,
        includeAuxiliary: Bool = false
    ) async -> [DiscoveredLocalModel] {
        struct Req: Encodable { let timeoutMs: UInt64; let customEndpoints: [String] }
        struct FFIServer: Decodable {
            let kind, baseUrl: String; let models: [String]; let modelCapabilities: [String: [String]]?
            let targetEvidence: [TargetEvidence]?
            let healthStatus, serverVersion: String?; let caveatBadges: [String]?
        }
        let ms = UInt64(max(100, min(5000, Int(timeout * 1000))))
        let ffiServers: [FFIServer] = await Task.detached(priority: .utility) {
            (try? CloakFFI.invoke("local_server.discover", params: Req(timeoutMs: ms, customEndpoints: customEndpoints))) ?? []
        }.value
        var collected: [DiscoveredLocalModel] = []
        var seenPairs = Set<String>()
        func dedupKey(_ url: URL, _ modelID: String) -> String {
            let normURL = (numericLoopbackURL(url) ?? url).absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/")).lowercased()
            return "\(normURL)::\(modelID)"
        }
        for s in ffiServers {
            guard let rawURL = URL(string: s.baseUrl), let url = numericLoopbackURL(rawURL) else { continue }
            let kind = DiscoveredLocalModel.ServerKind.fromFFI(s.kind)
            let byModel = Dictionary((s.targetEvidence ?? []).map { ($0.exactModelId, $0) }, uniquingKeysWith: { first, _ in first })
            for id in s.models where seenPairs.insert(dedupKey(url, id)).inserted {
                let ev = byModel[id]
                let caps = ev?.advertisedCapabilities ?? s.modelCapabilities?[id] ?? inferCapabilities(for: id)
                if !includeAuxiliary && !caps.contains("chat") { continue }
                collected.append(DiscoveredLocalModel(
                    server: kind, baseURL: url, modelID: id, capabilities: caps,
                    evidenceSource: ev?.source, servingContextLimit: ev?.servingContextLimit,
                    observedAt: ev.map { Date(timeIntervalSince1970: TimeInterval($0.observedAtUnix)) },
                    expiresAt: ev?.expiresAtUnix.map { Date(timeIntervalSince1970: TimeInterval($0)) },
                    healthStatus: s.healthStatus, serverVersion: s.serverVersion, caveatBadges: s.caveatBadges ?? []
                ))
            }
        }
        if let dbRaw = readDarkbloomLocalBaseURL(from: darkbloomLocalFile), let db = numericLoopbackURL(dbRaw) {
            let session = loopbackSession(timeout: timeout); defer { session.invalidateAndCancel() }
            var req = URLRequest(url: db.appending(path: "v1/models")); req.httpMethod = "GET"
            if let (data, resp) = try? await session.data(for: req), (resp as? HTTPURLResponse)?.statusCode == 200 {
                for model in parseModels(data: data, kind: .darkbloomLocal, baseURL: db, includeAuxiliary: includeAuxiliary)
                    where seenPairs.insert(dedupKey(model.baseURL, model.modelID)).inserted {
                    collected.append(model)
                }
            }
        }
        return LocalModelRanking.sorted(collected)
    }

    public static func complete(
        baseURL: URL, modelID: String, body: Data, bearerToken: String? = nil, timeout: TimeInterval = 600,
        textOnly: Bool = true, serverKind: DiscoveredLocalModel.ServerKind? = nil, onPartial: (@Sendable (String) -> Void)? = nil
    ) async throws -> Data {
        guard var root = try JSONSerialization.jsonObject(with: body) as? [String: Any],
              !modelID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw CocoaError(.coderInvalidValue) }
        if let serverKind {
            struct GuardReq: Encodable { let kind, bodyBase64: String }
            do {
                try CloakFFI.invokeVoid("local_server.check_capability_guard", params: GuardReq(kind: serverKind.rawValue, bodyBase64: body.base64EncodedString()))
            } catch let ffiErr as CloakFFIError {
                throw DiscoveryError.clientError(422, ffiErr.message)
            }
        }
        let streaming = onPartial != nil
        root["model"] = modelID
        root["stream"] = streaming
        let outbound = try JSONSerialization.data(withJSONObject: root, options: [.withoutEscapingSlashes])
        let reply = try await postLoopback(
            baseURL: baseURL, path: "v1/chat/completions", body: outbound,
            bearerToken: bearerToken, timeout: timeout, serverKind: serverKind,
            streamModel: streaming ? modelID : nil, allowTools: !textOnly, onPartial: streaming ? onPartial : nil
        )
        try Task.checkCancellation()
        struct Check: Encodable { let completionBase64, model: String; let textOnly, strictModelEcho: Bool }
        try CloakFFI.invokeVoid("local_server.validate_completion", params: Check(
            completionBase64: reply.base64EncodedString(), model: modelID,
            textOnly: textOnly, strictModelEcho: serverKind == .mlxServe))
        return reply
    }

    public static func embeddings(baseURL: URL, modelID: String? = nil, body: Data, bearerToken: String? = nil, timeout: TimeInterval = 60) async throws -> Data {
        var outbound = body
        if let modelID, !modelID.isEmpty, var root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] {
            if (root["model"] as? String)?.isEmpty ?? true { root["model"] = modelID }
            if let encoded = try? JSONSerialization.data(withJSONObject: root, options: [.withoutEscapingSlashes]) { outbound = encoded }
        }
        return try await postLoopback(baseURL: baseURL, path: "v1/embeddings", body: outbound, bearerToken: bearerToken, timeout: timeout)
    }

    private static func postLoopback(
        baseURL: URL, path: String, body: Data, bearerToken: String?, timeout: TimeInterval,
        serverKind: DiscoveredLocalModel.ServerKind? = nil,
        streamModel: String? = nil, allowTools: Bool = false, onPartial: (@Sendable (String) -> Void)? = nil
    ) async throws -> Data {
        guard let numericBase = numericLoopbackURL(baseURL) else { throw DiscoveryError.nonLoopbackRejected }
        var request = URLRequest(url: numericBase.appending(path: path))
        request.httpMethod = "POST"; request.timeoutInterval = timeout; request.httpBody = body
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        if let bearerToken, !bearerToken.isEmpty { request.setValue("Bearer \(bearerToken)", forHTTPHeaderField: "Authorization") }
        let session = loopbackSession(timeout: timeout); defer { session.invalidateAndCancel() }
        let (data, response): (Data, URLResponse)
        if let streamModel {
            // Some engines answer a streaming request with a single JSON object.
            // Stream or buffer chunks from that same response once; retrying can duplicate work.
            let outcome = try await streamOrBufferLoopback(
                session: session, request: request, model: streamModel, allowTools: allowTools, onPartial: onPartial
            )
            try Task.checkCancellation()
            switch outcome {
            case .sseComplete(let json): return json
            case .buffered(let raw, let http): (data, response) = (raw, http)
            }
        } else {
            do { (data, response) = try await session.data(for: request) } catch is CancellationError {
                throw CancellationError()
            } catch let urlErr as URLError where urlErr.code == .cancelled {
                throw CancellationError()
            } catch {
                throw DiscoveryError.unreachable(error.localizedDescription)
            }
        }
        guard let http = response as? HTTPURLResponse else { throw DiscoveryError.invalidResponse(0) }
        if (400...499).contains(http.statusCode) || http.statusCode == 503 {
            let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
            let errorMessage = (root?["error"] as? [String: Any])?["message"] as? String
            let fallbackText = String(
                String(decoding: data, as: UTF8.self)
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                    .prefix(400)
            )
            let rawDetail = errorMessage
                ?? (root?["error"] as? String)
                ?? (root?["message"] as? String)
                ?? fallbackText
            let translated = serverKind.flatMap { kind -> String? in
                struct Req: Encodable { let kind, raw: String }
                struct Res: Decodable { let message: String? }
                let req = Req(kind: kind.rawValue, raw: rawDetail)
                return (try? CloakFFI.invoke("local_server.format_error", params: req) as Res)?.message
            }
            let detail = translated ?? rawDetail
            if (400...499).contains(http.statusCode) || translated != nil {
                let fallback = "Local server returned HTTP \(http.statusCode)."
                throw DiscoveryError.clientError(http.statusCode, detail.isEmpty ? fallback : detail)
            }
        }
        guard (200...299).contains(http.statusCode) else { throw DiscoveryError.invalidResponse(http.statusCode) }
        return data
    }

    private static func streamOrBufferLoopback(
        session: URLSession, request: URLRequest, model: String, allowTools: Bool, onPartial: (@Sendable (String) -> Void)?
    ) async throws -> CloakLoopbackStreamDelegate.Outcome {
        try await session.cloakStreamOrBufferLoopback(
            for: request,
            model: model,
            allowTools: allowTools,
            onPartial: onPartial,
            nonHTTPError: { DiscoveryError.invalidResponse(0) }
        )
    }

    /// Evaluates candidate targets against exact `ExecutionRequirements` via Rust `local_server.evaluate_targets`.
    public static func evaluateTargets(
        candidates: [TargetEvidence], requirements: ExecutionRequirements, nowUnix: UInt64? = nil
    ) -> TargetSelectionDecision? {
        struct Req: Encodable { let candidates: [TargetEvidence]; let requirements: ExecutionRequirements; let nowUnix: UInt64? }
        return try? CloakFFI.invoke("local_server.evaluate_targets", params: Req(candidates: candidates, requirements: requirements, nowUnix: nowUnix))
    }

    public static func parseModels(data: Data, kind: DiscoveredLocalModel.ServerKind, baseURL: URL, includeAuxiliary: Bool = false) -> [DiscoveredLocalModel] {
        guard isLoopback(baseURL), let items = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["data"] as? [[String: Any]] else { return [] }
        let now = Date()
        return LocalModelRanking.sorted(items.compactMap { item in
            guard let id = item["id"] as? String, !id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            let declaredCaps = (item["capabilities"] as? [String])?.map { $0.lowercased() }
            let archDecision = (item["architectures"] as? [String])?.contains {
                let low = $0.lowercased()
                return low.contains("nemotronfordecision") || low.contains("decision")
            } ?? false
            let ctx = ["serving_context_limit", "context_length", "max_model_len", "max_context_length", "n_ctx"]
                .compactMap { (item[$0] as? Int).flatMap { $0 > 0 ? UInt32($0) : nil } }.first
            let hasDeclared = (declaredCaps != nil) || (ctx != nil) || archDecision
            var caps = declaredCaps.map { $0.isEmpty ? inferCapabilities(for: id) : $0 } ?? inferCapabilities(for: id)
            if archDecision && !caps.contains("decision") { caps.append("decision") }
            if !includeAuxiliary && !caps.contains("chat") { return nil }
            let ts = (item["created"] as? Double) ?? (item["created"] as? Int).map(Double.init)
            return DiscoveredLocalModel(
                server: kind, baseURL: baseURL, modelID: id,
                createdAt: ts.flatMap { $0 > 1_500_000_000 ? Date(timeIntervalSince1970: $0) : nil },
                capabilities: caps, evidenceSource: hasDeclared ? .providerDeclared : (caps.isEmpty ? .unknown : .nameInferred),
                servingContextLimit: ctx, observedAt: now, expiresAt: now.addingTimeInterval(300)
            )
        })
    }

    public static func readDarkbloomLocalBaseURL(from file: URL? = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".darkbloom/local.json")) -> URL? {
        guard let file, let data = try? Data(contentsOf: file), let host = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["host"] as? String else { return nil }
        guard var url = URL(string: (host.hasPrefix("http://") || host.hasPrefix("https://")) ? host : "http://\(host)") else { return nil }
        if url.path == "/v1" { url.deleteLastPathComponent() }
        return url
    }

    private static func loopbackSession(timeout: TimeInterval) -> URLSession {
        URLSession.cloakEphemeralNoRedirect(requestTimeout: timeout, resourceTimeout: timeout, bypassProxies: true)
    }
}
