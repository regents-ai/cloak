import AVFoundation
import CloakControl
import CryptoKit
import Foundation
import ImageIO

public struct MediaSearchError: LocalizedError, Sendable {
    public let errorDescription: String?
    init(_ detail: String) { errorDescription = detail }
}

public struct LocalMediaMatch: Identifiable, Sendable {
    public let id: String
    public let relativePath: String
    public let url: URL
    public let digest: String
    public let score: Double
    fileprivate let directoryID: ApprovedCollectionDirectory.Identity

    public func sourceBytes(in folder: URL) throws -> Data {
        let root = try ApprovedCollectionDirectory(folder)
        guard root.identity == directoryID else { throw CocoaError(.fileReadNoPermission) }
        let bytes = try LocalMediaSearch.readMedia(url, in: root)
        guard LocalMediaSearch.hash(bytes) == digest else {
            throw MediaSearchError("This source changed. Search the collection again.")
        }
        return bytes
    }
}

public struct LocalMediaResults: Sendable {
    public let matches: [LocalMediaMatch]
    public let skipped: Int
}

/// One search runs the verified CPU addon on copied PNG/WAV bytes. Its stdin, environment,
/// working directory, executable, outputs, and readable directories are all host-controlled.
public final class LocalMediaSearch: @unchecked Sendable {
    public static var pack: URL { Places.support.appending(path: "qvac-media-v1", directoryHint: .isDirectory) }
    private static let manifestHash = "bd14faea30841b0b268c859d885207cf778f5ff107e3eb49548a0567f25ead2b"
    private static let binary = "node_modules/bare-runtime-darwin-arm64/bin/bare"
    public static let sandbox = """
    (version 1)
    (deny default)
    (import "dyld-support.sb")
    (allow syscall*)
    (allow mach-bootstrap)
    (allow process-exec (literal (param "BARE")))
    (allow signal (target self))
    (allow sysctl-read)
    (allow file-read-metadata)
    (allow file-read* (subpath "/System/Library") (subpath "/usr/lib") (subpath "/Library/Apple/System") (subpath "/private/var/db/dyld") (literal "/dev/null") (literal "/dev/urandom") (subpath (param "PACK")) (subpath (param "SCRATCH")))
    (allow file-map-executable (subpath (param "PACK")) (subpath "/System/Library") (subpath "/usr/lib"))
    (allow file-write* (subpath (param "SCRATCH")) (literal "/dev/null"))
    (allow mach-lookup (global-name "com.apple.system.logger") (global-name "com.apple.system.notification_center"))
    """

    private let lock = NSLock()
    private var child: Process?
    private var cancelled = false
    public init() {}
    public func cancel() {
        lock.withLock {
            cancelled = true
            if let child, child.isRunning { child.terminate() }
        }
    }

    public func run(query: String, folder: URL, pack: URL = LocalMediaSearch.pack) throws -> LocalMediaResults {
        guard !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw MediaSearchError("Enter a search phrase.") }
        let fm = FileManager.default
        let directory = try ApprovedCollectionDirectory(folder)
        let root = directory.url
        try verifyPack(pack)
        let scratch = try Self.canonical(fm.temporaryDirectory).appending(path: "cloak-media-" + UUID().uuidString, directoryHint: .isDirectory)
        try fm.createDirectory(at: scratch, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? fm.removeItem(at: scratch) }
        let keys: [URLResourceKey] = [.isRegularFileKey, .isSymbolicLinkKey, .isDirectoryKey, .isUbiquitousItemKey, .ubiquitousItemDownloadingStatusKey]
        var inaccessible = 0
        guard let files = fm.enumerator(at: root, includingPropertiesForKeys: keys, options: [.skipsHiddenFiles, .skipsPackageDescendants], errorHandler: { _,_ in
            inaccessible += 1
            return true
        }) else { throw MediaSearchError("Cloak could not open this folder.") }
        var sources: [String: (URL, String)] = [:]
        var skipped = 0
        for case let entry as URL in files {
            try checkCancellation()
            try directory.check()
            let url = entry.standardizedFileURL
            guard ["png", "wav"].contains(url.pathExtension.lowercased()) else { continue }
            do {
                let data = try Self.readMedia(url, in: directory)
                if url.pathExtension.lowercased() == "wav" {
                    guard data.count >= 12, data.starts(with: "RIFF".utf8), data[8..<12].elementsEqual("WAVE".utf8),
                          let audio = try? AVAudioPlayer(data: data), audio.duration > 0, audio.duration <= 10 else { skipped += 1; continue }
                } else {
                    guard let image = CGImageSourceCreateWithData(data as CFData, nil),
                          CGImageSourceGetType(image) as String? == "public.png",
                          let props = CGImageSourceCopyPropertiesAtIndex(image, 0, nil) as? [String: Any],
                          let width = props[kCGImagePropertyPixelWidth as String] as? Int,
                          let height = props[kCGImagePropertyPixelHeight as String] as? Int,
                          width > 0, height > 0, width <= 16_000_000 / height else { skipped += 1; continue }
                }
                let id = String(sources.count)
                try data.write(to: scratch.appending(path: id))
                sources[id] = (url, Self.hash(data))
            } catch let error as CocoaError where error.code == .fileWriteOutOfSpace { throw error }
              catch { skipped += 1 }
        }
        guard !sources.isEmpty else {
            throw MediaSearchError("No readable PNG screenshots or WAV clips up to 10 seconds were found.")
        }
        try directory.check()
        let request: [String: Any] = ["query": query, "ids": sources.keys.sorted()]
        try JSONSerialization.data(withJSONObject: request).write(to: scratch.appending(path: "request.json"))
        let pack = try Self.canonical(pack)
        let executable = pack.appending(path: Self.binary)
        let runner = Process()
        runner.executableURL = URL(filePath: "/usr/bin/sandbox-exec")
        runner.currentDirectoryURL = scratch
        runner.environment = ["HOME":scratch.path, "TMPDIR":scratch.path, "PATH":"/usr/bin:/bin"]
        runner.arguments = ["-D", "BARE=" + executable.path, "-D", "PACK=" + pack.path,
                            "-D", "SCRATCH=" + scratch.path, "-p", Self.sandbox, executable.path,
                            pack.appending(path: "search.cjs").path, pack.path, scratch.path]
        runner.standardInput = FileHandle.nullDevice
        runner.standardOutput = FileHandle.nullDevice
        runner.standardError = FileHandle.nullDevice
        try lock.withLock {
            if cancelled { throw CancellationError() }
            try runner.run()
            child = runner
        }
        runner.waitUntilExit()
        lock.withLock { child = nil }
        try checkCancellation()
        try directory.check()
        guard runner.terminationStatus == 0 else { throw MediaSearchError("Local media search stopped. Check the development pack and the selected sources.") }
        struct Ranking: Decodable { let id: String; let score: Double }
        let output = try Data(contentsOf: scratch.appending(path: "result.json"))
        let ranked = try JSONDecoder().decode([Ranking].self, from: output)
        guard Set(ranked.map(\.id)) == Set(sources.keys), ranked.count == sources.count else {
            throw MediaSearchError("The worker returned an incomplete ranking.")
        }
        let matches = try ranked.map { result in
            guard let (url, digest) = sources[result.id], result.score.isFinite else { throw MediaSearchError("Invalid media result.") }
            return LocalMediaMatch(id: result.id, relativePath: try directory.relativePath(of: url), url: url, digest: digest, score: result.score, directoryID: directory.identity)
        }
        return LocalMediaResults(matches: matches, skipped: skipped + inaccessible)
    }

    private func checkCancellation() throws {
        if lock.withLock({ cancelled }) { throw CancellationError() }
    }

    fileprivate static func hash(_ data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    // Foundation keeps the /var facade on macOS. Seatbelt and F_GETPATH use /private/var.
    private static func canonical(_ url: URL) throws -> URL {
        guard let path = Darwin.realpath(url.path, nil) else { throw CocoaError(.fileReadNoSuchFile) }
        defer { free(path) }
        return URL(filePath: String(cString: path))
    }

    fileprivate static func readMedia(_ url: URL, in folder: ApprovedCollectionDirectory) throws -> Data {
        let ext = url.pathExtension.lowercased()
        guard ["png", "wav"].contains(ext) else { throw CocoaError(.fileReadNoPermission) }
        let values = try url.resourceValues(forKeys: [.isSymbolicLinkKey, .isRegularFileKey, .fileSizeKey, .isUbiquitousItemKey, .ubiquitousItemDownloadingStatusKey])
        guard values.isRegularFile == true, values.isSymbolicLink == false, let size = values.fileSize,
              size > 0, size <= 32 * 1_024 * 1_024,
              values.isUbiquitousItem != true || values.ubiquitousItemDownloadingStatus != .notDownloaded else { throw CocoaError(.fileReadNoPermission) }
        return try folder.read(url, limit: size)
    }

    private func verifyPack(_ pack: URL) throws {
        let fm = FileManager.default
        let manifestURL = pack.appending(path: "files.sha256")
        guard (try? pack.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) == false,
              let info = try? manifestURL.resourceValues(forKeys: [.isSymbolicLinkKey, .isRegularFileKey, .fileSizeKey]),
              info.isSymbolicLink == false, info.isRegularFile == true, let size = info.fileSize, size <= 2_000_000 else {
            throw MediaSearchError("Stage the verified QVAC development pack to enable media search.")
        }
        let manifest = try Data(contentsOf: manifestURL)
        guard Self.hash(manifest) == Self.manifestHash, let text = String(data: manifest, encoding: .utf8) else {
            throw MediaSearchError("The media pack does not match the tested revision.")
        }
        let expected = Set(text.split(separator: "\n").map { String($0.dropFirst(66)) }).union(["files.sha256"])
        guard let contents = fm.enumerator(at: pack, includingPropertiesForKeys: [.isDirectoryKey, .isSymbolicLinkKey, .isRegularFileKey]) else {
            throw MediaSearchError("Open the verified media pack.")
        }
        var present = Set<String>()
        for case let url as URL in contents {
            let values = try url.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey, .isRegularFileKey])
            guard values.isSymbolicLink == false else { throw MediaSearchError("Unexpected link in the media pack.") }
            if values.isDirectory == true { continue }
            let name = String(url.path.dropFirst(pack.path.count + 1))
            guard values.isRegularFile == true, expected.contains(name) else {
                throw MediaSearchError("Unexpected content in the media pack. Restage the tested version.")
            }
            present.insert(name)
        }
        guard present == expected else { throw MediaSearchError("The media pack is incomplete.") }
        for line in text.split(separator: "\n") {
            try checkCancellation()
            let name = String(line.dropFirst(66))
            let file = pack.appending(path: name)
            guard let reader = FileHandle(forReadingAtPath: file.path) else { throw MediaSearchError("The media pack is incomplete.") }
            var digest = SHA256()
            do {
                defer { try? reader.close() }
                while let bytes = try reader.read(upToCount: 1_048_576), !bytes.isEmpty { try checkCancellation(); digest.update(data: bytes) }
            }
            let hash = digest.finalize().map { String(format:"%02x",$0) }.joined()
            guard hash == String(line.prefix(64)) else { throw MediaSearchError("The media pack changed. Restage the tested version.") }
        }
    }
}
