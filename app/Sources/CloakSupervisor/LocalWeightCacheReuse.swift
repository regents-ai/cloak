import CloakFFI
import Foundation
import os

public enum LocalWeightCacheReuse {
    private static let logger = Logger(subsystem: "sh.regents.cloak.app", category: "weight-reuse")

    public static func defaultSearchRoots(home: URL = FileManager.default.homeDirectoryForCurrentUser) -> [URL] {
        [
            home.appending(path: ".cache/huggingface/hub"),
            home.appending(path: "Library/Caches/llama.cpp"),
            home.appending(path: ".lmstudio/models"),
            home.appending(path: ".ollama/models/blobs"),
            home.appending(path: "Library/Application Support/Darkbloom/models"),
            home.appending(path: "Library/Application Support/Regents Cloak/models"),
        ]
    }

    @concurrent
    public static func tryImportVerified(file: Manifest.Model.File, into destinationFolder: URL, searchRoots: [URL]? = nil) async -> Bool {
        if Checks.isInPlace(file, in: destinationFolder) { return true }
        guard !Task.isCancelled else { return false }
        struct FileSpec: Encodable { let path, remotePath, sourceRepo, sourceRevision, sha256: String; let size: UInt64 }
        struct Req: Encodable { let file: FileSpec; let dest: String; let roots: [String] }
        struct Res: Decodable { let reused: Bool }
        let dest = destinationFolder.appending(path: file.path).path
        let roots = (searchRoots ?? defaultSearchRoots()).map(\.path)
        let spec = FileSpec(path: file.path, remotePath: file.path, sourceRepo: "", sourceRevision: "", sha256: file.sha256, size: UInt64(max(0, file.size)))
        let reused = (try? CloakFFI.invoke("models.cache_reuse", params: Req(file: spec, dest: dest, roots: roots)) as Res)?.reused ?? false
        if reused { logger.notice("reused SHA-256-verified weight \(file.path, privacy: .public) via CloakFFI cache_reuse") }
        return reused
    }
}
