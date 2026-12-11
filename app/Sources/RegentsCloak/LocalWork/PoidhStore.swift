import Foundation
import Observation

enum PoidhRead: Hashable, Sendable {
    case recent
    case detail(PoidhID)

    var url: URL {
        switch self {
        case .recent: URL(string: "https://poidh.xyz/bounties/data?limit=100")!
        case .detail(let id): id.url.appending(path: "data")
        }
    }

    var label: String {
        switch self { case .recent: "Recent bounties"; case .detail(let id): id.label }
    }

    enum Response {
        case recent(PoidhPage)
        case detail(PoidhBounty)
    }

    private final class NoRedirect: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                        newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
            completionHandler(nil)
        }
    }

    static let session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.httpCookieStorage = nil
        config.urlCredentialStorage = nil
        config.urlCache = nil
        config.timeoutIntervalForResource = 20
        return URLSession(configuration: config, delegate: NoRedirect(), delegateQueue: nil)
    }()

    @concurrent func fetch(using session: URLSession) async throws -> Response {
        try Task.checkCancellation()
        var request = URLRequest(url: url, timeoutInterval: 12)
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        let (bytes, response) = try await session.bytes(for: request)
        defer { bytes.task.cancel() }
        guard let http = response as? HTTPURLResponse else { throw PoidhError.unavailable }
        if case .detail = self, http.statusCode == 404 { throw PoidhError.missing }
        guard http.statusCode == 200 else { throw PoidhError.unavailable }
        guard http.mimeType == "application/json" else { throw PoidhError.invalid }
        var data = Data()
        for try await byte in bytes {
            if data.count >= 2_000_000 { throw PoidhError.oversized }
            data.append(byte)
        }
        try Task.checkCancellation()
        let decoder = JSONDecoder()
        switch self {
        case .recent:
            return .recent(try decoder.decode(PoidhPage.self, from: data))
        case .detail(let id):
            let row = try decoder.decode(PoidhBounty.Record.self, from: data)
            return .detail(try PoidhBounty(row, expected: id))
        }
    }
}

struct PoidhPage: Decodable, Sendable {
    var rows: [PoidhBounty] = []
    private var historical = 0, unsupported = 0, invalid = 0
    var exclusions: String {
        [historical > 0 ? "\(historical) Degen or v2" : nil,
         unsupported > 0 ? "\(unsupported) on other networks" : nil,
         invalid > 0 ? "\(invalid) inconsistent or incomplete" : nil]
            .compactMap { $0 }.joined(separator: " · ")
    }

    init() {}

    private enum CodingKeys: CodingKey { case items, url }
    init(from decoder: Decoder) throws {
        var items = try decoder.container(keyedBy: CodingKeys.self).nestedUnkeyedContainer(forKey: .items)
        var seen = Set<PoidhID>()
        // One bad record must not hide its neighbors. Discard both copies of a duplicate.
        while !items.isAtEnd {
            let item = try items.superDecoder()
            do {
                let fields = try item.container(keyedBy: CodingKeys.self)
                let id = try PoidhID(link: fields.decode(String.self, forKey: .url))
                if seen.insert(id).inserted {
                    rows.append(try PoidhBounty(PoidhBounty.Record(from: item)))
                } else {
                    if let i = rows.firstIndex(where: { $0.id == id }) { rows.remove(at: i); invalid += 1 }
                    invalid += 1
                }
            } catch PoidhError.retired, PoidhError.legacy { historical += 1 }
            catch PoidhError.network { unsupported += 1 }
            catch { invalid += 1 }
        }
    }
}

@MainActor @Observable
final class PoidhStore {
    private(set) var page: PoidhPage?
    var failure: (read: PoidhRead, reason: PoidhError)?
    var request: PoidhRead?
    var query = "" { didSet { if query != oldValue { failure = nil } } }
    var network: PoidhID.Network? { didSet { if network != oldValue { failure = nil } } }
    // A cached feed omits issuer corrections and can lag behind a cancellation.
    // Only an explicit detail read replaces an individual snapshot.
    private var details: [PoidhID: Result<PoidhBounty, PoidhError>] = [:]
    private(set) var removedPin: PoidhID?
    var pin: PoidhID? { didSet { removedPin = nil } }
    var focus: PoidhID?

    var search: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }
    var isLink: Bool { search.contains("://") }
    var lookup: Result<PoidhID, PoidhError> {
        do { return .success(try PoidhID(link: search)) }
        catch { return .failure(error) }
    }
    var results: [PoidhBounty] {
        let text = search
        return page?.rows.filter { (network == nil || $0.id.network == network) && $0.matches(text) } ?? []
    }
    var pinned: PoidhBounty? { page?.rows.first { $0.id == pin } }
    var review: [PoidhBounty] {
        guard let current = page?.rows.first(where: { $0.id == focus }) else { return [] }
        if let pinned, pinned.id != current.id { return [pinned, current] }
        return [current]
    }

    func load(_ read: PoidhRead, using session: URLSession = PoidhRead.session) async {
        guard !Task.isCancelled, request == read else { return }
        do {
            let response = try await read.fetch(using: session)
            guard !Task.isCancelled, request == read else { return }
            failure = nil
            removedPin = nil
            switch response {
            case .recent(var recent):
                for index in recent.rows.indices {
                    let id = recent.rows[index].id
                    switch details[id] {
                    case .success(let snapshot): recent.rows[index] = snapshot
                    case .failure: recent.rows[index].detailUnavailable = true
                    case nil: break
                    }
                }
                page = recent
                focus = nil
            case .detail(let bounty):
                details[bounty.id] = .success(bounty)
                if page == nil { page = PoidhPage() }
                if let index = page?.rows.firstIndex(where: { $0.id == bounty.id }) {
                    page?.rows[index] = bounty
                } else {
                    page?.rows.insert(bounty, at: 0)
                }
                if focus == nil {
                    focus = bounty.id
                    if isLink { query = ""; network = nil }
                }
            }
            if let previous = pin, pinned == nil {
                pin = nil
                removedPin = previous
            }
        } catch {
            guard !Task.isCancelled, request == read else { return }
            let reason = (error as? PoidhError) ?? (error is DecodingError ? .invalid : .unavailable)
            failure = (read, reason)
            if case .detail(let id) = read {
                if reason == .unavailable, let index = page?.rows.firstIndex(where: { $0.id == id }) {
                    page?.rows[index].detailUnavailable = true
                    if let snapshot = page?.rows[index] { details[id] = .success(snapshot) }
                } else {
                    details[id] = .failure(reason)
                    page?.rows.removeAll { $0.id == id }
                    if pin == id { pin = nil }
                    focus = nil
                }
            } else {
                page = nil
                focus = nil
            }
        }
        request = nil
    }
}
