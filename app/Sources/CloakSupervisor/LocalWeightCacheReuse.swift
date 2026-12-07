import Darwin
import Foundation
import os

public enum LocalWeightCacheReuse {
    private static let logger = Logger(subsystem: "sh.regents.cloak.app", category: "weight-reuse")

    public static func defaultSearchRoots(home: URL = FileManager.default.homeDirectoryForCurrentUser) -> [URL] {
        [
            home.appending(path: ".cache/huggingface/hub"),
            home.appending(path: ".lmstudio/models"),
            home.appending(path: ".ollama/models/blobs"),
            home.appending(path: "Library/Application Support/Darkbloom/models"),
            home.appending(path: "Library/Application Support/Regents Cloak/models"),
        ]
    }

    @concurrent
    public static func tryImportVerified(file: Manifest.Model.File, into destinationFolder: URL, searchRoots: [URL]? = nil) async -> Bool {
        let dest = destinationFolder.appending(path: file.path)
        if Checks.isInPlace(file, in: destinationFolder) { return true }
        for candidate in findCandidates(for: file, in: searchRoots ?? defaultSearchRoots(), excluding: dest) {
            guard !Task.isCancelled else { return false }
            guard (try? await Checks.sha256(candidate)) == file.sha256 else { continue }
            if cloneOrCopyAtomically(from: candidate, to: dest) {
                logger.notice("reused SHA-256-verified weight \(file.path, privacy: .public) via zero-copy clone from \(candidate.lastPathComponent, privacy: .public)")
                return true
            }
        }
        return false
    }

    static func findCandidates(for file: Manifest.Model.File, in roots: [URL], excluding destination: URL) -> [URL] {
        let fm = FileManager.default, destCanonical = destination.standardizedFileURL.path
        var results: [URL] = [], seen = Set<String>()
        func consider(_ url: URL) {
            let p = url.standardizedFileURL.path
            guard p != destCanonical, !seen.contains(p),
                  let a = try? fm.attributesOfItem(atPath: p), a[.type] as? FileAttributeType == .typeRegular, (a[.size] as? Int) == file.size else { return }
            seen.insert(p); results.append(url)
        }
        let targetName = URL(filePath: file.path).lastPathComponent
        for root in roots where fm.fileExists(atPath: root.path) {
            for direct in ["sha256-\(file.sha256)", file.sha256] {
                let u = root.appending(path: direct)
                if fm.fileExists(atPath: u.path) { consider(u) }
            }
            guard let en = fm.enumerator(at: root, includingPropertiesForKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey], options: [.skipsPackageDescendants]) else { continue }
            var visited = 0
            while let item = en.nextObject() as? URL {
                visited += 1; if visited > 4000 { break }
                guard let v = try? item.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey]),
                      v.isSymbolicLink != true, v.isRegularFile == true, v.fileSize == file.size else { continue }
                let name = item.lastPathComponent
                if name == file.sha256 || name == "sha256-\(file.sha256)" || name == targetName {
                    let p = item.standardizedFileURL.path
                    if p != destCanonical, seen.insert(p).inserted { results.insert(item, at: 0) }
                } else { consider(item) }
            }
        }
        return results
    }

    private static func cloneOrCopyAtomically(from source: URL, to destination: URL) -> Bool {
        let fm = FileManager.default, parent = destination.deletingLastPathComponent()
        guard (try? fm.createDirectory(at: parent, withIntermediateDirectories: true)) != nil else { return false }
        let temp = parent.appending(path: ".\(destination.lastPathComponent).\(UUID().uuidString).clone")
        defer { try? fm.removeItem(at: temp) }
        if clonefile(source.path, temp.path, 0) != 0 {
            guard (try? fm.copyItem(at: source, to: temp)) != nil else { return false }
        }
        try? fm.setAttributes([.posixPermissions: 0o644], ofItemAtPath: temp.path)
        return rename(temp.path, destination.path) == 0
    }
}
