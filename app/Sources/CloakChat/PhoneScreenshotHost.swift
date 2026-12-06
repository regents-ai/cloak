import CryptoKit
import Foundation
import ImageIO
import UniformTypeIdentifiers

/// A phone can name an approved collection and a returned result, never a local path.
public struct PhoneScreenshotFolder: Identifiable, Sendable {
    public let id: String
    public let name: String
    public let url: URL
    let identity: ApprovedCollectionDirectory.Identity

    public init?(path: String, scope: String) {
        guard let root = try? ApprovedCollectionDirectory(URL(filePath: path)) else { return nil }
        identity = root.identity
        url = root.url
        name = url.lastPathComponent
        let parts = [scope, url.path, String(root.identity.device), String(root.identity.inode)]
        let digest = SHA256.hash(data: Data(parts.joined(separator: "\0").utf8))
        id = digest.map { String(format: "%02x", $0) }.joined()
    }
}

/// The helper's HTTP listener authenticates the phone. One private pipe wakes this
/// host on demand, including when the handoff sheet is closed.
@MainActor public final class PhoneScreenshotHost {
    private struct Request: Decodable {
        let ticket: String
        let operation: String
        let searchID: String?
        let folderID: String?
        let resultID: String?
        let query: String?
    }
    private struct Delivery: Decodable {
        let epoch: String
        let shared: [String]
        let request: Request?
    }
    private struct Response: Encodable {
        let code: Int
        var body: Data?
        var jpeg: Bool?
        static func json(_ value: Any, code: Int = 200) throws -> Self {
            Self(code: code, body: try JSONSerialization.data(withJSONObject: value))
        }
    }
    private struct Reply: Encodable {
        let command = "screens-reply"
        let id: String
        let response: Response
    }
    private struct Share: Encodable {
        let command = "share-folder"
        let id: String
        let folderID: String
        let shared: Bool
    }
    private struct Search {
        let id: String
        let folderID: String
        let query: String
        let worker: LocalMediaSearch
        var hits: [(String, LocalMediaMatch)] = []
        var phase = "searching"
        var error: String?
    }

    private let helper: PhoneHelper
    private let pack: URL
    private let index = LocalMediaSearch.Index()
    private let folders: @MainActor () -> [PhoneScreenshotFolder]
    private var epoch = ""
    private var search: Search?
    private var draining = false
    private var notified = false

    public init(helper: URL, store: URL, key: Data, pack: URL = LocalMediaSearch.pack,
                folders: @escaping @MainActor () -> [PhoneScreenshotFolder]) {
        self.helper = PhoneHelper(executable: helper, storage: store, key: key)
        self.pack = pack
        self.folders = folders
    }

    public func command<T: Encodable & Sendable>(_ request: T) async throws -> Data {
        try await helper.command(request) { [weak self] in
            Task { @MainActor in await self?.drain() }
        }
    }

    public func share(folder id: String, with pair: String, enabled: Bool) async throws {
        if enabled && !folders().contains(where: { $0.id == id }) { throw CocoaError(.fileReadNoPermission) }
        _ = try await command(Share(id: pair, folderID: id, shared: enabled))
    }

    private func drain() async {
        notified = true
        guard !draining else { return }
        draining = true
        defer { draining = false }
        do {
            while notified {
                notified = false
                let data = try await command(["command":"screens-next"])
                let delivery = try JSONDecoder().decode(Delivery.self, from: data)
                if epoch != delivery.epoch {
                    epoch = delivery.epoch
                    search?.worker.cancel()
                    search = nil
                    index.clear()
                }
                guard let request = delivery.request else { continue }
                let response = (try? await handle(request, shared: delivery.shared)) ?? Response(code: 500)
                _ = try await command(Reply(id: request.ticket, response: response))
                notified = true
            }
        } catch { /* An interrupted helper drops its outstanding HTTP requests. */ }
    }

    private func handle(_ request: Request, shared: [String]) async throws -> Response {
        let available = folders().filter { shared.contains($0.id) }
        if request.operation == "folders" {
            return try .json(["folders": available.map { ["id": $0.id, "name": $0.name] }])
        }
        if request.operation == "start", let id = request.searchID, let query = request.query {
            guard let folder = available.first(where: { $0.id == request.folderID }) else { return Response(code: 403) }
            if let search, search.id == id {
                return search.folderID == folder.id && search.query == query ? try .json([:], code: 202) : Response(code: 409)
            }
            start(id: id, query: query, folder: folder)
            return try .json([:], code: 202)
        }
        if request.operation == "cancel" {
            if let search, search.id == request.searchID {
                search.worker.cancel()
                self.search = nil
            }
            return Response(code: 204)
        }
        guard let search, search.id == request.searchID else { return Response(code: 404) }
        guard let folder = available.first(where: { $0.id == search.folderID }) else {
            search.worker.cancel()
            self.search = nil
            index.clear()
            return Response(code: 403)
        }
        if request.operation == "status" {
            var result: [String: Any] = ["state": search.phase,
                "results": search.hits.map { ["id": $0.0, "name": $0.1.url.lastPathComponent] }]
            if let error = search.error { result["error"] = error }
            return try .json(result)
        }
        guard request.operation == "image", let hit = search.hits.first(where: { $0.0 == request.resultID })?.1 else {
            return Response(code: 404)
        }
        let bytes = try? await Task.detached(priority: .userInitiated) {
            try Self.preview(hit.sourceBytes(in: folder.url))
        }.value
        guard folders().contains(where: { $0.id == folder.id }) else { return Response(code: 403) }
        guard let bytes else { return Response(code: 404) }
        return Response(code: 200, body: bytes, jpeg: true)
    }

    private func start(id: String, query: String, folder: PhoneScreenshotFolder) {
        search?.worker.cancel()
        let worker = LocalMediaSearch(index: index)
        search = Search(id: id, folderID: folder.id, query: query, worker: worker)
        let pack = pack
        Task {
            do {
                let hits = try await Task.detached(priority: .utility) {
                    try worker.screenshots(query: query, folder: folder, pack: pack).matches
                }.value
                guard search?.worker === worker, folders().contains(where: { $0.id == folder.id }) else { return }
                search?.hits = hits.prefix(25).map { (UUID().uuidString.lowercased(), $0) }
                search?.phase = "ready"
            } catch {
                guard search?.worker === worker else { return }
                search?.phase = "failed"
                // Only the app's own messages may cross the network. OS errors can contain paths.
                search?.error = (error as? MediaSearchError)?.errorDescription ?? "Cloak could not search this folder."
            }
        }
    }

    private nonisolated static func preview(_ bytes: Data) throws -> Data {
        guard let image = CGImageSourceCreateWithData(bytes as CFData, nil),
              CGImageSourceGetType(image) as String? == UTType.png.identifier else { throw CocoaError(.fileReadCorruptFile) }
        for size in [1600, 900] {
            let options: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true, kCGImageSourceThumbnailMaxPixelSize: size]
            guard let thumbnail = CGImageSourceCreateThumbnailAtIndex(image, 0, options as CFDictionary) else {
                throw CocoaError(.fileReadCorruptFile)
            }
            let out = NSMutableData()
            guard let dest = CGImageDestinationCreateWithData(out, UTType.jpeg.identifier as CFString, 1, nil) else {
                throw CocoaError(.fileWriteUnknown)
            }
            CGImageDestinationAddImage(dest, thumbnail, [kCGImageDestinationLossyCompressionQuality: 0.77] as CFDictionary)
            guard CGImageDestinationFinalize(dest) else { throw CocoaError(.fileWriteUnknown) }
            if out.length <= 1_480_000 { return out as Data }
        }
        throw CocoaError(.fileWriteUnknown)
    }
}

private actor PhoneHelper {
    private let executable: URL
    private let storage: URL
    private let key: Data
    private var process: Process?
    private var input: FileHandle?
    private var output: FileHandle?
    private var events: FileHandle?
    private var buffer = Data()

    init(executable: URL, storage: URL, key: Data) {
        self.executable = executable
        self.storage = storage
        self.key = key
    }

    func command<T: Encodable & Sendable>(_ request: T, wake: @escaping @Sendable () -> Void) throws -> Data {
        if process?.isRunning != true {
            events?.readabilityHandler = nil
            let worker = Process()
            let to = Pipe(), from = Pipe(), notifications = Pipe()
            worker.executableURL = executable
            worker.arguments = [storage.path, Host.current().localizedName ?? "Cloak on Mac"]
            worker.standardInput = to
            worker.standardOutput = from
            worker.standardError = notifications
            try worker.run()
            process = worker
            input = to.fileHandleForWriting
            output = from.fileHandleForReading
            events = notifications.fileHandleForReading
            events?.readabilityHandler = { stream in
                if stream.availableData.isEmpty { stream.readabilityHandler = nil } else { wake() }
            }
            buffer.removeAll()
            _ = try exchange(["command": "open", "key": key.base64EncodedString()])
        }
        return try exchange(request)
    }

    private func exchange<T: Encodable>(_ request: T) throws -> Data {
        guard let input, let output else { throw CocoaError(.fileReadUnknown) }
        var data = try JSONEncoder().encode(request)
        data.append(10)
        try input.write(contentsOf: data)
        while !buffer.contains(10) {
            let chunk = output.availableData
            guard !chunk.isEmpty, buffer.count < 24 * 1024 * 1024 else { throw CocoaError(.fileReadUnknown) }
            buffer.append(chunk)
        }
        let end = buffer.firstIndex(of: 10)!
        let line = Data(buffer[..<end])
        buffer.removeSubrange(...end)
        if let failure = try? JSONDecoder().decode(PhoneServiceError.self, from: line) { throw failure }
        return line
    }
}

private struct PhoneServiceError: Decodable, LocalizedError {
    let error: String
    var errorDescription: String? { error }
}
