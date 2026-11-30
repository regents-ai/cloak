import Darwin
import Foundation
import os

/// SHA-256-verified zero-copy (`clonefile(2)`) local model weight reuse across
/// existing caches on this Mac (HuggingFace Hub, LM Studio, Ollama, Darkbloom).
///
/// Security & storage invariants:
/// - Never trusts filenames or external directories blindly: every candidate MUST
///   match BOTH `file.size` AND cryptographic `Checks.sha256 == file.sha256`.
/// - Uses APFS `clonefile(2)` (Copy-on-Write extents) so the imported file
///   consumes **0 extra disk bytes** on APFS while staying 100% isolated inside
///   `Application Support/Regents Cloak/models/` (sandbox-compatible and immune
///   to external cache deletion or mutation). Falls back to atomic copy on
///   cross-volume imports (`EXDEV`).
public enum LocalWeightCacheReuse {
    private static let logger = Logger(subsystem: "sh.regents.cloak.app", category: "weight-reuse")

    /// Default local cache roots scanned on macOS before downloading multi-GB weights.
    public static func defaultSearchRoots(
        home: URL = FileManager.default.homeDirectoryForCurrentUser
    ) -> [URL] {
        [
            home.appending(path: ".cache/huggingface/hub"),
            home.appending(path: ".lmstudio/models"),
            home.appending(path: ".ollama/models/blobs"),
            home.appending(path: "Library/Application Support/Darkbloom/models"),
            home.appending(path: "Library/Application Support/Regents Cloak/models"),
        ]
    }

    /// Attempts to locate an exact SHA-256-verified copy of `file` inside `searchRoots`
    /// and zero-copy clone it atomically into `destinationFolder/<file.path>`.
    /// Returns `true` only when the destination file is in place and verified.
    @concurrent
    public static func tryImportVerified(
        file: Manifest.Model.File,
        into destinationFolder: URL,
        searchRoots: [URL]? = nil
    ) async -> Bool {
        let destination = destinationFolder.appending(path: file.path)
        if Checks.isInPlace(file, in: destinationFolder) { return true }

        let roots = searchRoots ?? defaultSearchRoots()
        let candidates = findCandidates(for: file, in: roots, excluding: destination)
        guard !candidates.isEmpty else { return false }

        for candidate in candidates {
            guard !Task.isCancelled else { return false }
            guard let digest = try? await Checks.sha256(candidate), digest == file.sha256 else {
                continue
            }
            if cloneOrCopyAtomically(from: candidate, to: destination) {
                logger.notice("reused SHA-256-verified weight \(file.path, privacy: .public) via zero-copy clone from \(candidate.lastPathComponent, privacy: .public)")
                return true
            }
        }
        return false
    }

    /// Scans `searchRoots` for candidate files matching exact size (or HF/Ollama hash filename)
    /// without reading file contents yet.
    static func findCandidates(
        for file: Manifest.Model.File,
        in roots: [URL],
        excluding destination: URL
    ) -> [URL] {
        let fm = FileManager.default
        let destCanonical = destination.standardizedFileURL.path
        var results: [URL] = []
        var seen = Set<String>()

        func consider(_ url: URL) {
            let path = url.standardizedFileURL.path
            guard path != destCanonical, !seen.contains(path) else { return }
            guard let attrs = try? fm.attributesOfItem(atPath: path),
                  attrs[.type] as? FileAttributeType == .typeRegular,
                  (attrs[.size] as? Int) == file.size
            else { return }
            seen.insert(path)
            results.append(url)
        }

        for root in roots {
            guard fm.fileExists(atPath: root.path) else { continue }

            // 1. O(1) direct hash-named blobs (Ollama: sha256-<hash>, HF Hub: models--*/blobs/<hash>)
            let ollamaBlob = root.appending(path: "sha256-\(file.sha256)")
            if fm.fileExists(atPath: ollamaBlob.path) {
                consider(ollamaBlob)
            }
            let directBlob = root.appending(path: file.sha256)
            if fm.fileExists(atPath: directBlob.path) {
                consider(directBlob)
            }

            // 2. Bounded directory walk for HF Hub `blobs/<sha256>`, LM Studio, and sibling model caches.
            guard let enumerator = fm.enumerator(
                at: root,
                includingPropertiesForKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey],
                options: [.skipsPackageDescendants]
            ) else { continue }

            var visited = 0
            while let item = enumerator.nextObject() as? URL {
                visited += 1
                if visited > 4000 { break }
                guard let vals = try? item.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey]),
                      vals.isSymbolicLink != true,
                      vals.isRegularFile == true,
                      vals.fileSize == file.size
                else { continue }
                // Prioritize hash-named blobs or matching basename first.
                let name = item.lastPathComponent
                if name == file.sha256 || name == "sha256-\(file.sha256)" || name == URL(filePath: file.path).lastPathComponent {
                    let path = item.standardizedFileURL.path
                    if path != destCanonical, seen.insert(path).inserted {
                        results.insert(item, at: 0)
                    }
                } else {
                    consider(item)
                }
            }
        }
        return results
    }

    /// Atomically installs `source` to `destination` using APFS `clonefile(2)` (0 extra disk
    /// bytes, isolated CoW extents) with fallback to regular file copy across filesystems.
    private static func cloneOrCopyAtomically(from source: URL, to destination: URL) -> Bool {
        let fm = FileManager.default
        let parent = destination.deletingLastPathComponent()
        do {
            try fm.createDirectory(at: parent, withIntermediateDirectories: true)
        } catch {
            return false
        }
        let temp = parent.appending(path: ".\(destination.lastPathComponent).\(UUID().uuidString).clone")
        defer { try? fm.removeItem(at: temp) }

        let cloned = clonefile(source.path, temp.path, 0) == 0
        if !cloned {
            do {
                try fm.copyItem(at: source, to: temp)
            } catch {
                return false
            }
        }
        try? fm.setAttributes([.posixPermissions: 0o644], ofItemAtPath: temp.path)
        return rename(temp.path, destination.path) == 0
    }
}
