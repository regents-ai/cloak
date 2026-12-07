import Foundation

public struct DiscoveredLocalModel: Identifiable, Equatable, Hashable, Sendable, Codable {
    public enum ServerKind: String, CaseIterable, Codable, Sendable {
        case splash = "Splash"
        case tensorFold = "TensorFold"
        case mlxServe = "mlx-serve"
        case lmStudio = "LM Studio"
        case ollama = "Ollama"
        case darkbloomLocal = "Darkbloom Local"

        public var defaultPort: UInt16? {
            switch self {
            case .splash: 8000; case .tensorFold: 8080; case .mlxServe: 11234
            case .lmStudio: 1234; case .ollama: 11434; case .darkbloomLocal: nil
            }
        }
    }

    public let server: ServerKind
    public let baseURL: URL
    public let modelID: String
    public let createdAt: Date?
    public let qualityScore, recencyScore: Int

    public var id: String { "\(server.rawValue)::\(baseURL.absoluteString)::\(modelID)" }
    public var displayName: String {
        (modelID.split(separator: "/").last.map(String.init) ?? modelID)
            .replacingOccurrences(of: ".gguf", with: "", options: .caseInsensitive)
            .replacingOccurrences(of: "_", with: " ")
    }

    public init(server: ServerKind, baseURL: URL, modelID: String, createdAt: Date? = nil) {
        self.server = server; self.baseURL = baseURL; self.modelID = modelID; self.createdAt = createdAt
        let rank = LocalModelRanking.score(identifier: modelID, createdAt: createdAt)
        qualityScore = rank.quality; recencyScore = rank.recency
    }
}

public enum LocalModelRanking {
    public struct Score: Equatable, Sendable {
        public let recency, quality: Int
        public var combined: Int { recency * 10 + quality }
    }

    private static let recencyTiers: [(Int, [String])] = [
        (99, ["inkling-2-small", "inkling 2 small", "inkling-small-2"]),
        (98, ["inkling-2", "inkling 2", "inkling-mini"]),
        (96, ["qwen3.8", "qwen 3.8", "qwen4"]),
        (95, ["qwen3.6", "qwen 3.6"]),
        (94, ["deepseek-v4", "deepseek v4"]),
        (92, ["bonsai-2", "bonsai 2"]),
        (90, ["gemma-4", "gemma 4"]),
        (86, ["qwen3.5", "qwen 3.5"]),
        (84, ["nemotron-3", "nemotron 3"]),
        (76, ["qwen3", "qwen 3", "llama-4"]),
        (64, ["deepseek-r1", "deepseek-v3", "llama-3.3"]),
    ]

    private static let qualityTiers: [(Int, [String])] = [
        (98, ["inkling-2-small", "inkling 2 small", "594b"]),
        (94, ["35b", "32b", "70b", "72b", "120b"]),
        (90, ["27b", "26b", "inkling-2", "inkling 2", "inkling-mini"]),
        (78, ["14b", "12b"]),
        (72, ["9b", "8b", "7b"]),
        (58, ["4b"]),
        (42, ["2b", "1.7b", "1.5b", "1b"]),
    ]

    public static func score(identifier: String, label: String = "", memoryBytes: UInt64 = 0, isMLX: Bool = false, createdAt: Date? = nil) -> Score {
        let text = "\(identifier) \(label)".lowercased()
        var recency = recencyTiers.first { $0.1.contains(where: text.contains) }?.0 ?? 40
        if let createdAt {
            let cal = Calendar(identifier: .gregorian)
            let year = cal.component(.year, from: createdAt), month = cal.component(.month, from: createdAt)
            if year >= 2026 { recency = max(recency, min(99, 75 + month * 2)) }
            else if year == 2025 { recency = max(recency, 60 + month) }
        }
        var quality = qualityTiers.first { $0.1.contains(where: text.contains) }?.0 ?? 50
        if ["jangh2", "oq4", "oqe", "nvfp4", "full quality"].contains(where: text.contains) { quality = min(100, quality + 6) }
        else if ["oq2", "iq4", "q4_k_m", "mxfp8", "iq2_xxs-mix"].contains(where: text.contains) { quality = min(100, quality + 3) }
        if isMLX { quality = min(100, quality + 4) }
        if memoryBytes >= (14 << 30) { quality = min(100, quality + 2) }
        return Score(recency: recency, quality: quality)
    }

    public static func sorted(_ models: [DiscoveredLocalModel]) -> [DiscoveredLocalModel] {
        models.sorted { lhs, rhs in
            let lc = lhs.recencyScore * 10 + lhs.qualityScore, rc = rhs.recencyScore * 10 + rhs.qualityScore
            if lc != rc { return lc > rc }
            if lhs.qualityScore != rhs.qualityScore { return lhs.qualityScore > rhs.qualityScore }
            return lhs.displayName.localizedStandardCompare(rhs.displayName) == .orderedAscending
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
        guard url.scheme?.lowercased() == "http",
              url.user == nil, url.password == nil,
              let host = url.host()?.lowercased() else { return false }
        return ["127.0.0.1", "localhost", "::1", "[::1]"].contains(host)
    }

    public static func discover(
        darkbloomLocalFile: URL? = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".darkbloom/local.json"),
        timeout: TimeInterval = 1.2
    ) async -> [DiscoveredLocalModel] {
        var targets: [(DiscoveredLocalModel.ServerKind, URL)] = [
            (.splash, URL(string: "http://127.0.0.1:8000")!), (.tensorFold, URL(string: "http://127.0.0.1:8080")!),
            (.mlxServe, URL(string: "http://127.0.0.1:11234")!), (.lmStudio, URL(string: "http://127.0.0.1:1234")!),
            (.ollama, URL(string: "http://127.0.0.1:11434")!),
        ]
        if let db = readDarkbloomLocalBaseURL(from: darkbloomLocalFile), isLoopback(db) { targets.append((.darkbloomLocal, db)) }
        let session = loopbackSession(timeout: timeout)
        defer { session.invalidateAndCancel() }
        let all = await withTaskGroup(of: [DiscoveredLocalModel].self) { group in
            for (kind, baseURL) in targets { group.addTask { await probe(kind: kind, baseURL: baseURL, session: session) } }
            var collected: [DiscoveredLocalModel] = []
            for await batch in group { collected.append(contentsOf: batch) }
            return collected
        }
        return LocalModelRanking.sorted(all)
    }

    public static func complete(baseURL: URL, modelID: String, body: Data, bearerToken: String? = nil, timeout: TimeInterval = 180) async throws -> Data {
        guard isLoopback(baseURL) else { throw DiscoveryError.nonLoopbackRejected }
        var outbound = body
        if var root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] {
            root["model"] = modelID; root["stream"] = false
            if let encoded = try? JSONSerialization.data(withJSONObject: root, options: [.withoutEscapingSlashes]) { outbound = encoded }
        }
        var request = URLRequest(url: baseURL.appending(path: "v1/chat/completions"))
        request.httpMethod = "POST"; request.timeoutInterval = timeout; request.httpBody = outbound
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        if let bearerToken, !bearerToken.isEmpty { request.setValue("Bearer \(bearerToken)", forHTTPHeaderField: "Authorization") }
        let session = loopbackSession(timeout: timeout)
        defer { session.invalidateAndCancel() }
        let data: Data, response: URLResponse
        do { (data, response) = try await session.data(for: request) } catch { throw DiscoveryError.unreachable(error.localizedDescription) }
        guard let http = response as? HTTPURLResponse else { throw DiscoveryError.invalidResponse(0) }
        if (400...499).contains(http.statusCode) {
            let detail = Self.extractErrorDetail(from: data) ?? "Local server returned HTTP \(http.statusCode)."
            throw DiscoveryError.clientError(http.statusCode, detail)
        }
        guard (200...299).contains(http.statusCode) else { throw DiscoveryError.invalidResponse(http.statusCode) }
        return data
    }

    private static func extractErrorDetail(from data: Data) -> String? {
        if let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            if let err = root["error"] as? [String: Any], let msg = err["message"] as? String, !msg.isEmpty { return msg }
            if let msg = root["error"] as? String, !msg.isEmpty { return msg }
            if let msg = root["message"] as? String, !msg.isEmpty { return msg }
        }
        let text = String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        return text.isEmpty ? nil : String(text.prefix(400))
    }

    public static func parseModels(data: Data, kind: DiscoveredLocalModel.ServerKind, baseURL: URL) -> [DiscoveredLocalModel] {
        guard isLoopback(baseURL), let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let items = root["data"] as? [[String: Any]] else { return [] }
        let result: [DiscoveredLocalModel] = items.compactMap { item in
            guard let id = item["id"] as? String, !id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            let lower = id.lowercased()
            guard !lower.contains("embed"), !lower.contains("rerank") else { return nil }
            let ts = (item["created"] as? Double) ?? (item["created"] as? Int).map(Double.init)
            let created = ts.flatMap { $0 > 1_500_000_000 ? Date(timeIntervalSince1970: $0) : nil }
            return DiscoveredLocalModel(server: kind, baseURL: baseURL, modelID: id, createdAt: created)
        }
        return LocalModelRanking.sorted(result)
    }

    private static func probe(kind: DiscoveredLocalModel.ServerKind, baseURL: URL, session: URLSession) async -> [DiscoveredLocalModel] {
        guard isLoopback(baseURL) else { return [] }
        var req = URLRequest(url: baseURL.appending(path: "v1/models")); req.httpMethod = "GET"
        guard let (data, resp) = try? await session.data(for: req), (resp as? HTTPURLResponse)?.statusCode == 200 else { return [] }
        return parseModels(data: data, kind: kind, baseURL: baseURL)
    }

    public static func readDarkbloomLocalBaseURL(
        from file: URL? = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".darkbloom/local.json")
    ) -> URL? {
        guard let file, let data = try? Data(contentsOf: file),
              let host = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["host"] as? String else { return nil }
        let normalized = (host.hasPrefix("http://") || host.hasPrefix("https://")) ? host : "http://\(host)"
        guard var url = URL(string: normalized) else { return nil }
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
