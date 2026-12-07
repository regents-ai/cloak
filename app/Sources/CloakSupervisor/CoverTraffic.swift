import CloakControl
import Foundation
import Network
import Observation

public struct CoverEntry: Codable, Identifiable, Equatable, Sendable {
    public let id: UUID
    public let timestamp: Date
    public let url: String
    public let status: Int?
    public let bytes, durationMs: Int
    public let error: String?

    public init(id: UUID = UUID(), timestamp: Date = .now, url: String, status: Int?, bytes: Int, durationMs: Int, error: String? = nil) {
        self.id = id; self.timestamp = timestamp; self.url = url; self.status = status
        self.bytes = bytes; self.durationMs = durationMs; self.error = error
    }

    public var formattedLine: String {
        let time = timestamp.formatted(.dateTime.hour().minute().second())
        let outcome = status.map { "\($0) · \(bytes >= 1024 ? String(format: "%.1f KB", Double(bytes) / 1024) : "\(bytes) B") · \(durationMs) ms" }
            ?? "error (\(error ?? "unreachable")) · \(durationMs) ms"
        return "\(time)  \(outcome)  \(url)"
    }
}

@MainActor
@Observable
public final class CoverLog {
    public static let maxEntries = 2_000
    public let file: URL
    public private(set) var entries: [CoverEntry] = []

    public init(file: URL = Places.support.appending(path: "cover-log.jsonl")) { self.file = file; load() }
    public func countInLastHour(now: Date = .now) -> Int { entries.count(where: { $0.timestamp >= now.addingTimeInterval(-3600) }) }

    public func append(_ entry: CoverEntry) {
        entries.append(entry)
        if entries.count > Self.maxEntries { entries.removeFirst(entries.count - Self.maxEntries); rewriteFile(); return }
        appendLine(entry)
    }

    public func clearLastHour(now: Date = .now) {
        let before = entries.count
        entries.removeAll(where: { $0.timestamp >= now.addingTimeInterval(-3600) })
        if entries.count != before { rewriteFile() }
    }

    public func clearAll() { entries.removeAll(); try? FileManager.default.removeItem(at: file) }

    private static func isoEncoder() -> JSONEncoder { let e = JSONEncoder(); e.dateEncodingStrategy = .iso8601; return e }

    private func load() {
        guard let data = try? Data(contentsOf: file), !data.isEmpty else { return }
        let dec = JSONDecoder(); dec.dateDecodingStrategy = .iso8601
        var loaded = data.split(separator: 0x0a).compactMap { $0.isEmpty ? nil : (try? dec.decode(CoverEntry.self, from: Data($0))) }
        if loaded.count > Self.maxEntries { loaded.removeFirst(loaded.count - Self.maxEntries) }
        entries = loaded
    }

    private func appendLine(_ entry: CoverEntry) {
        guard var line = try? Self.isoEncoder().encode(entry) else { return }
        line.append(0x0a)
        do {
            try Places.makeOwnerOnly(file.deletingLastPathComponent())
            if !FileManager.default.fileExists(atPath: file.path) {
                try Places.writeOwnerOnlyAtomically(line, to: file, excludeFromBackup: true)
            } else {
                let h = try FileHandle(forWritingTo: file); defer { try? h.close() }
                try h.seekToEnd(); try h.write(contentsOf: line)
            }
        } catch {}
    }

    private func rewriteFile() {
        if entries.isEmpty { try? FileManager.default.removeItem(at: file); return }
        let enc = Self.isoEncoder()
        var data = Data()
        for e in entries { if let l = try? enc.encode(e) { data.append(l); data.append(0x0a) } }
        do {
            try Places.makeOwnerOnly(file.deletingLastPathComponent())
            try Places.writeOwnerOnlyAtomically(data, to: file, excludeFromBackup: true)
        } catch {}
    }
}

@MainActor
public final class CoverTraffic {
    public static let defaultPool: [String] = [
        "https://en.wikipedia.org/wiki/Main_Page", "https://en.wikipedia.org/wiki/Portal:Current_events", "https://en.wikipedia.org/wiki/Special:RecentChanges",
        "https://en.wikipedia.org/wiki/Special:NewPages", "https://en.wikipedia.org/wiki/Deaths_in_2026", "https://en.wikipedia.org/wiki/2026",
        "https://de.wikipedia.org/wiki/Wikipedia:Hauptseite", "https://fr.wikipedia.org/wiki/Wikip%C3%A9dia:Accueil_principal", "https://es.wikipedia.org/wiki/Wikipedia:Portada",
        "https://en.wikinews.org/wiki/Main_Page", "https://news.ycombinator.com/", "https://news.ycombinator.com/newest",
        "https://news.ycombinator.com/front", "https://news.ycombinator.com/ask", "https://news.ycombinator.com/show",
        "https://news.ycombinator.com/best", "https://news.ycombinator.com/active", "https://news.ycombinator.com/newcomments",
        "https://github.com/trending", "https://github.com/trending/python", "https://github.com/trending/rust",
        "https://github.com/trending/javascript", "https://github.com/explore", "https://www.bbc.com/news",
        "https://www.bbc.com/news/world", "https://www.bbc.com/sport", "https://www.theguardian.com/international",
        "https://www.theguardian.com/world", "https://www.theguardian.com/science", "https://arxiv.org/list/cs.AI/recent",
        "https://arxiv.org/list/cs.LG/recent", "https://arxiv.org/list/cs.CR/new", "https://arxiv.org/list/math/new",
        "https://lobste.rs/", "https://lobste.rs/newest", "https://lobste.rs/recent",
        "https://www.npr.org/sections/news/", "https://text.npr.org/", "https://openlibrary.org/trending/daily",
        "https://lemmy.ml/", "https://tildes.net/", "https://slashdot.org/",
        "https://arstechnica.com/", "https://www.theverge.com/", "https://www.aljazeera.com/",
        "https://www.aljazeera.com/news/", "https://www.dw.com/en/top-stories/s-9097", "https://phys.org/",
        "https://pypi.org/", "https://lite.cnn.com/", "https://www.cbc.ca/lite/news",
        "https://mastodon.social/explore", "https://bsky.app/", "https://hckrnews.com/",
        "https://www.wired.com/", "https://www.vox.com/", "https://www.sciencedaily.com/news/top/", "https://www.quantamagazine.org/",
    ]

    public let log: CoverLog
    private var task: Task<Void, Never>?; private var activeSocket: String?; private var generation: UInt64 = 0

    public init(log: CoverLog = CoverLog()) { self.log = log }
    public var isRunning: Bool { task != nil }

    public func start(torSocket: String) {
        if task != nil, activeSocket == torSocket { return }
        stop(); generation &+= 1
        let gen = generation; activeSocket = torSocket
        let subset = Array(Self.defaultPool.shuffled().prefix(16))
        task = Task.detached(priority: .background) { [weak self] in
            try? await Task.sleep(for: .milliseconds(Int.random(in: 2_000...4_000)))
            while !Task.isCancelled {
                if let url = subset.randomElement().flatMap(URL.init(string:)) {
                    let entry = await Self.fetch(url: url, torSocket: torSocket)
                    if !Task.isCancelled {
                        await MainActor.run { guard let self, self.generation == gen, self.task != nil else { return }; self.log.append(entry) }
                    }
                }
                try? await Task.sleep(for: .milliseconds(Int.random(in: 12_000...28_000)))
            }
        }
    }

    public func stop() { generation &+= 1; task?.cancel(); task = nil; activeSocket = nil }

    private nonisolated static func fetch(url: URL, torSocket: String) async -> CoverEntry {
        let started = ContinuousClock.now
        let cfg = URLSessionConfiguration.ephemeral
        cfg.httpCookieAcceptPolicy = .never; cfg.httpShouldSetCookies = false; cfg.urlCache = nil
        cfg.requestCachePolicy = .reloadIgnoringLocalAndRemoteCacheData; cfg.timeoutIntervalForRequest = 25; cfg.timeoutIntervalForResource = 35
        let proxy = ProxyConfiguration(socksv5Proxy: .unix(path: torSocket))
        proxy.applyCredential(username: "cover-\(UUID().uuidString.prefix(12))", password: "x")
        cfg.proxyConfigurations = [proxy]
        let session = URLSession(configuration: cfg); defer { session.finishTasksAndInvalidate() }
        var req = URLRequest(url: url); req.httpMethod = "GET"; req.setValue("Mozilla/5.0", forHTTPHeaderField: "User-Agent")
        func elapsedMs() -> Int {
            let e = ContinuousClock.now - started
            return max(Int(e.components.seconds * 1_000 + e.components.attoseconds / 1_000_000_000_000_000), 0)
        }
        do {
            let (data, resp) = try await session.data(for: req)
            return CoverEntry(url: url.absoluteString, status: (resp as? HTTPURLResponse)?.statusCode, bytes: data.count, durationMs: elapsedMs())
        } catch {
            return CoverEntry(url: url.absoluteString, status: nil, bytes: 0, durationMs: elapsedMs(), error: (error as? URLError)?.localizedDescription ?? error.localizedDescription)
        }
    }
}
