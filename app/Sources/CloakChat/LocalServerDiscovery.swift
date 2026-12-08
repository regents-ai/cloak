import CloakFFI
import Foundation

public struct DiscoveredLocalModel: Identifiable, Equatable, Hashable, Sendable, Codable {
    public enum ServerKind: String, CaseIterable, Codable, Sendable {
        case splash = "Splash", tensorFold = "TensorFold", mlxServe = "mlx-serve"
        case lmStudio = "LM Studio", ollama = "Ollama", darkbloomLocal = "Darkbloom Local"

        public var defaultPort: UInt16? {
            switch self {
            case .splash: 8000; case .tensorFold: 8080; case .mlxServe: 11234
            case .lmStudio: 1234; case .ollama: 11434; case .darkbloomLocal: nil
            }
        }
        static func fromFFI(_ raw: String) -> ServerKind {
            switch raw.lowercased() {
            case "ollama": .ollama; case "lm studio": .lmStudio; case "splash": .splash
            case "mlx-serve": .mlxServe; case "darkbloom local": .darkbloomLocal
            default: .tensorFold
            }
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

    public var id: String { "\(server.rawValue)::\(baseURL.absoluteString)::\(modelID)" }
    public var supportsEmbeddings: Bool { capabilities.contains("embeddings") }
    public var supportsDecisions: Bool { capabilities.contains("decision") }
    public var localityDisclosure: String {
        switch server {
        case .lmStudio:
            "External loopback API — execution location is not verified by Cloak (LM Link or remote MCP tools may forward requests off-device)."
        default:
            "External loopback API — execution location is not verified by Cloak (remote plugins or proxies configured in this server may leave this device)."
        }
    }
    public var displayName: String {
        (modelID.split(separator: "/").last.map(String.init) ?? modelID)
            .replacingOccurrences(of: ".gguf", with: "", options: .caseInsensitive)
            .replacingOccurrences(of: "_", with: " ")
    }

    public init(
        server: ServerKind,
        baseURL: URL,
        modelID: String,
        createdAt: Date? = nil,
        capabilities: [String]? = nil,
        executionLocality: ExecutionLocality = .externalLoopbackUnverified
    ) {
        self.server = server; self.baseURL = baseURL; self.modelID = modelID; self.createdAt = createdAt
        let rank = LocalModelRanking.score(identifier: modelID, createdAt: createdAt)
        qualityScore = rank.quality; recencyScore = rank.recency
        self.capabilities = capabilities ?? LocalServerDiscovery.inferCapabilities(for: modelID)
        self.executionLocality = executionLocality
    }
}

public enum LocalModelRanking {
    public struct Score: Equatable, Sendable {
        public let recency, quality: Int
        public var combined: Int { recency * 10 + quality }
    }

    private static let recencyTiers: [(Int, [String])] = [
        (99, ["inkling-2-small", "inkling 2 small", "inkling-small-2"]), (98, ["inkling-2", "inkling 2", "inkling-mini"]),
        (96, ["qwen3.8", "qwen 3.8", "qwen4"]), (95, ["qwen3.6", "qwen 3.6"]), (94, ["deepseek-v4", "deepseek v4"]),
        (92, ["bonsai-2", "bonsai 2"]), (90, ["gemma-4", "gemma 4"]), (86, ["qwen3.5", "qwen 3.5"]),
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
    private final class NoRedirectDelegate: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest) async -> URLRequest? { nil }
    }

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
        if low.contains("decision") || low.contains("systemone") || low.contains("jev") { caps.append("decision") }
        if !low.contains("embed") && !low.contains("rerank") { caps.append("chat") }
        return caps
    }

    public static func discover(
        darkbloomLocalFile: URL? = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".darkbloom/local.json"),
        timeout: TimeInterval = 1.2,
        includeAuxiliary: Bool = false
    ) async -> [DiscoveredLocalModel] {
        struct Req: Encodable { let timeoutMs: UInt64 }
        struct FFIServer: Decodable { let kind, baseUrl: String; let models: [String]; let modelCapabilities: [String: [String]]? }
        let ms = UInt64(max(100, min(5000, Int(timeout * 1000))))
        let ffiServers: [FFIServer] = await Task.detached(priority: .utility) {
            (try? CloakFFI.invoke("local_server.discover", params: Req(timeoutMs: ms))) ?? []
        }.value
        var collected: [DiscoveredLocalModel] = []
        for s in ffiServers {
            guard let url = URL(string: s.baseUrl), isLoopback(url) else { continue }
            let kind = DiscoveredLocalModel.ServerKind.fromFFI(s.kind)
            for id in s.models {
                let caps = s.modelCapabilities?[id] ?? inferCapabilities(for: id)
                if !includeAuxiliary && !caps.contains("chat") { continue }
                collected.append(DiscoveredLocalModel(server: kind, baseURL: url, modelID: id, capabilities: caps))
            }
        }
        var extra: [(DiscoveredLocalModel.ServerKind, URL)] = [(.mlxServe, URL(string: "http://127.0.0.1:11234")!)]
        if let db = readDarkbloomLocalBaseURL(from: darkbloomLocalFile), isLoopback(db) { extra.append((.darkbloomLocal, db)) }
        let session = loopbackSession(timeout: timeout); defer { session.invalidateAndCancel() }
        for (kind, baseURL) in extra {
            var req = URLRequest(url: baseURL.appending(path: "v1/models")); req.httpMethod = "GET"
            if let (data, resp) = try? await session.data(for: req), (resp as? HTTPURLResponse)?.statusCode == 200 {
                collected.append(contentsOf: parseModels(data: data, kind: kind, baseURL: baseURL, includeAuxiliary: includeAuxiliary))
            }
        }
        return LocalModelRanking.sorted(collected)
    }

    public static func complete(baseURL: URL, modelID: String, body: Data, bearerToken: String? = nil, timeout: TimeInterval = 180) async throws -> Data {
        var outbound = body
        if var root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] {
            root["model"] = modelID; root["stream"] = false
            if let encoded = try? JSONSerialization.data(withJSONObject: root, options: [.withoutEscapingSlashes]) { outbound = encoded }
        }
        return try await postLoopback(baseURL: baseURL, path: "v1/chat/completions", body: outbound, bearerToken: bearerToken, timeout: timeout)
    }

    public static func embeddings(baseURL: URL, modelID: String? = nil, body: Data, bearerToken: String? = nil, timeout: TimeInterval = 60) async throws -> Data {
        var outbound = body
        if let modelID, !modelID.isEmpty, var root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] {
            if (root["model"] as? String)?.isEmpty ?? true { root["model"] = modelID }
            if let encoded = try? JSONSerialization.data(withJSONObject: root, options: [.withoutEscapingSlashes]) { outbound = encoded }
        }
        return try await postLoopback(baseURL: baseURL, path: "v1/embeddings", body: outbound, bearerToken: bearerToken, timeout: timeout)
    }

    private static func postLoopback(baseURL: URL, path: String, body: Data, bearerToken: String?, timeout: TimeInterval) async throws -> Data {
        guard isLoopback(baseURL) else { throw DiscoveryError.nonLoopbackRejected }
        var request = URLRequest(url: baseURL.appending(path: path))
        request.httpMethod = "POST"; request.timeoutInterval = timeout; request.httpBody = body
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        if let bearerToken, !bearerToken.isEmpty { request.setValue("Bearer \(bearerToken)", forHTTPHeaderField: "Authorization") }
        let session = loopbackSession(timeout: timeout); defer { session.invalidateAndCancel() }
        let (data, response): (Data, URLResponse)
        do { (data, response) = try await session.data(for: request) } catch { throw DiscoveryError.unreachable(error.localizedDescription) }
        guard let http = response as? HTTPURLResponse else { throw DiscoveryError.invalidResponse(0) }
        if (400...499).contains(http.statusCode) {
            let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
            let detail = ((root?["error"] as? [String: Any])?["message"] as? String) ?? (root?["error"] as? String) ?? (root?["message"] as? String)
                ?? String(String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines).prefix(400))
            throw DiscoveryError.clientError(http.statusCode, detail.isEmpty ? "Local server returned HTTP \(http.statusCode)." : detail)
        }
        guard (200...299).contains(http.statusCode) else { throw DiscoveryError.invalidResponse(http.statusCode) }
        return data
    }

    public static func parseModels(data: Data, kind: DiscoveredLocalModel.ServerKind, baseURL: URL, includeAuxiliary: Bool = false) -> [DiscoveredLocalModel] {
        guard isLoopback(baseURL), let items = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["data"] as? [[String: Any]] else { return [] }
        return LocalModelRanking.sorted(items.compactMap { item in
            guard let id = item["id"] as? String, !id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            let caps = inferCapabilities(for: id)
            if !includeAuxiliary && !caps.contains("chat") { return nil }
            let ts = (item["created"] as? Double) ?? (item["created"] as? Int).map(Double.init)
            return DiscoveredLocalModel(server: kind, baseURL: baseURL, modelID: id, createdAt: ts.flatMap { $0 > 1_500_000_000 ? Date(timeIntervalSince1970: $0) : nil }, capabilities: caps)
        })
    }

    public static func readDarkbloomLocalBaseURL(from file: URL? = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".darkbloom/local.json")) -> URL? {
        guard let file, let data = try? Data(contentsOf: file), let host = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["host"] as? String else { return nil }
        guard var url = URL(string: (host.hasPrefix("http://") || host.hasPrefix("https://")) ? host : "http://\(host)") else { return nil }
        if url.path == "/v1" { url.deleteLastPathComponent() }
        return url
    }

    private static func loopbackSession(timeout: TimeInterval) -> URLSession {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.connectionProxyDictionary = [:]; cfg.httpCookieStorage = nil; cfg.httpShouldSetCookies = false; cfg.urlCache = nil
        cfg.timeoutIntervalForRequest = timeout; cfg.timeoutIntervalForResource = timeout
        return URLSession(configuration: cfg, delegate: NoRedirectDelegate(), delegateQueue: nil)
    }
}
