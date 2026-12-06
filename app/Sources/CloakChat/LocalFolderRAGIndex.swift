import CloakControl
import Accelerate
import CoreServices
import Foundation
import NaturalLanguage
import PDFKit
import SQLite3
import Synchronization

/// Extracted Obsidian / Markdown PKM metadata (YAML frontmatter `title`, `tags`, `aliases`,
/// inline `#tags`, and `[[wikilink]]` note targets) used to enrich Local Mode RAG search.
public struct MarkdownNoteMetadata: Equatable, Sendable {
    public let title: String?
    public let tags: [String]
    public let aliases: [String]
    public let wikilinks: [String]

    public init(title: String? = nil, tags: [String] = [], aliases: [String] = [], wikilinks: [String] = []) {
        self.title = title
        self.tags = tags
        self.aliases = aliases
        self.wikilinks = wikilinks
    }

    /// Parses YAML frontmatter (`title`, `tags`, `aliases`), inline `#tags`, and
    /// `[[Target#Heading|Display]]` wikilinks from a Markdown document.
    public static func parse(from markdown: String) -> MarkdownNoteMetadata {
        let lines = markdown.components(separatedBy: .newlines)
        var title: String?
        var tags: [String] = []
        var aliases: [String] = []
        var bodyStartLine = 0

        // 1. Optional YAML frontmatter fenced by `---` on line 0.
        if lines.first?.trimmingCharacters(in: .whitespaces) == "---" {
            var closingIdx: Int?
            for i in 1..<min(lines.count, 120) {
                let trimmed = lines[i].trimmingCharacters(in: .whitespaces)
                if trimmed == "---" || trimmed == "..." {
                    closingIdx = i
                    break
                }
            }
            if let endIdx = closingIdx {
                bodyStartLine = endIdx + 1
                var activeListKey: String?
                for i in 1..<endIdx {
                    let line = lines[i]
                    let trimmed = line.trimmingCharacters(in: .whitespaces)
                    if trimmed.isEmpty || trimmed.hasPrefix("#") { continue }

                    if trimmed.hasPrefix("- "), let key = activeListKey {
                        let item = cleanYAMLValue(String(trimmed.dropFirst(2)))
                        if !item.isEmpty {
                            if key == "tags" || key == "tag" { tags.append(item.trimmingCharacters(in: CharacterSet(charactersIn: "#"))) }
                            if key == "aliases" || key == "alias" { aliases.append(item) }
                        }
                        continue
                    }

                    activeListKey = nil
                    guard let colon = trimmed.firstIndex(of: ":") else { continue }
                    let key = trimmed[..<colon].trimmingCharacters(in: .whitespaces).lowercased()
                    let rawVal = trimmed[trimmed.index(after: colon)...].trimmingCharacters(in: .whitespaces)
                    switch key {
                    case "title":
                        let val = cleanYAMLValue(rawVal)
                        if !val.isEmpty { title = val }
                    case "tags", "tag":
                        if rawVal.isEmpty {
                            activeListKey = "tags"
                        } else {
                            for item in parseYAMLInlineList(rawVal) {
                                let clean = item.trimmingCharacters(in: CharacterSet(charactersIn: "#"))
                                if !clean.isEmpty { tags.append(clean) }
                            }
                        }
                    case "aliases", "alias":
                        if rawVal.isEmpty {
                            activeListKey = "aliases"
                        } else {
                            aliases.append(contentsOf: parseYAMLInlineList(rawVal).filter { !$0.isEmpty })
                        }
                    default:
                        break
                    }
                }
            }
        }

        // 2. Scan body for `[[wikilinks]]` and inline `#tags` (skipping fenced code blocks).
        var wikilinks: [String] = []
        var seenLinks: Set<String> = []
        var seenTags: Set<String> = Set(tags.map { $0.lowercased() })
        var inCodeFence = false

        for i in bodyStartLine..<lines.count {
            let line = lines[i]
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
                inCodeFence.toggle()
                continue
            }
            if inCodeFence { continue }

            // Extract `[[target#heading|alias]]`
            var searchStart = line.startIndex
            while let open = line.range(of: "[[", range: searchStart..<line.endIndex),
                  let close = line.range(of: "]]", range: open.upperBound..<line.endIndex)
            {
                let inner = String(line[open.upperBound..<close.lowerBound])
                let beforePipe = inner.split(separator: "|", maxSplits: 1, omittingEmptySubsequences: false).first.map(String.init) ?? inner
                let beforeHash = beforePipe.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false).first.map(String.init) ?? beforePipe
                let target = beforeHash.trimmingCharacters(in: .whitespacesAndNewlines)
                if !target.isEmpty {
                    let key = target.lowercased()
                    if seenLinks.insert(key).inserted {
                        wikilinks.append(target)
                    }
                }
                searchStart = close.upperBound
            }

            // Extract inline `#tag` tokens preceded by start-of-line or whitespace.
            let scalars = Array(line)
            var idx = 0
            while idx < scalars.count {
                if scalars[idx] == "#" {
                    let precededByBoundary = (idx == 0) || scalars[idx - 1].isWhitespace || scalars[idx - 1] == "(" || scalars[idx - 1] == "["
                    if precededByBoundary, idx + 1 < scalars.count, scalars[idx + 1].isLetter {
                        var end = idx + 1
                        while end < scalars.count {
                            let c = scalars[end]
                            if c.isLetter || c.isNumber || c == "_" || c == "-" || c == "/" {
                                end += 1
                            } else {
                                break
                            }
                        }
                        let tag = String(scalars[(idx + 1)..<end])
                        if tag.count >= 2, seenTags.insert(tag.lowercased()).inserted {
                            tags.append(tag)
                        }
                        idx = end
                        continue
                    }
                }
                idx += 1
            }
        }

        return MarkdownNoteMetadata(title: title, tags: tags, aliases: aliases, wikilinks: wikilinks)
    }

    private static func cleanYAMLValue(_ raw: String) -> String {
        raw.trimmingCharacters(in: .whitespacesAndNewlines)
            .trimmingCharacters(in: CharacterSet(charactersIn: "\"'"))
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func parseYAMLInlineList(_ raw: String) -> [String] {
        var stripped = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if stripped.hasPrefix("[") && stripped.hasSuffix("]") {
            stripped = String(stripped.dropFirst().dropLast())
        }
        return stripped
            .split(separator: ",")
            .map { cleanYAMLValue(String($0)) }
            .filter { !$0.isEmpty }
    }
}

/// A single line-cited or page-cited match returned by `LocalFolderRAGIndex`.
public struct LocalFolderRAGHit: Equatable, Sendable, Identifiable {
    public var id: String { "\(sourceURL?.path ?? relativePath)#\(citation)" }
    public let relativePath: String
    /// Exact line range (`L42-L78`) or PDF page (`p.3`) citation.
    public let citation: String
    public let snippet: String
    public let score: Double
    public let sourceURL: URL?
    public let passage: String

    public init(relativePath: String, citation: String, snippet: String, score: Double, sourceURL: URL? = nil, passage: String? = nil) {
        self.relativePath = relativePath
        self.citation = citation
        self.snippet = snippet
        self.score = score
        self.sourceURL = sourceURL
        self.passage = passage ?? snippet
    }

    public var formattedHeader: String {
        citation.isEmpty ? relativePath : "\(relativePath) (\(citation))"
    }

    public var pageIndex: Int? {
        guard citation.hasPrefix("p."), let page = Int(citation.dropFirst(2).prefix(while: \.isNumber)), page > 0 else { return nil }
        return page - 1
    }

    /// Recheck the text at its saved location before highlighting the original.
    public func sourceRange(in text: String) -> NSRange? {
        let ns = text as NSString
        guard !passage.isEmpty else { return nil }
        if pageIndex != nil {
            let part = citation.components(separatedBy: " · passage ").dropFirst().first.flatMap(Int.init) ?? 1
            let passages = LocalFolderRAGIndex.pdfPassageRanges(text)
            guard part > 0, part <= passages.count else { return nil }
            let search = NSRange(passages[part - 1], in: text)
            let found = ns.range(of: passage, options: .literal, range: search)
            return found.location == NSNotFound ? nil : found
        }
        guard citation.hasPrefix("L"), let first = Int(citation.dropFirst().prefix(while: \.isNumber)), first > 0 else { return nil }
        let lines = text.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline)
        guard first <= lines.count else { return nil }
        let last = citation.components(separatedBy: "-L").last.flatMap(Int.init) ?? first
        guard last >= first, last <= lines.count else { return nil }
        let range = NSRange(lines[first - 1].startIndex..<lines[last - 1].endIndex, in: text)
        let found = ns.range(of: passage, options: .literal, range: range)
        return found.location == NSNotFound ? nil : found
    }
}

public enum LocalLibraryOriginal {
    case pdf(PDFDocument, PDFSelection)
    case text(String, NSRange)

    public static func read(_ hit: LocalFolderRAGHit, folders: [String]?) -> Self? {
        guard let url = hit.sourceURL?.standardizedFileURL, LocalFolderRAGIndex.isAllowedFile(url),
              let data = sourceBytes(url, folders: folders) else { return nil }
        if let index = hit.pageIndex {
            guard let pdf = PDFDocument(data: data), let page = pdf.page(at: index), let text = page.string,
                  let range = hit.sourceRange(in: text), let selection = page.selection(for: range) else { return nil }
            return .pdf(pdf, selection)
        }
        guard let text = String(data: data, encoding: .utf8), let range = hit.sourceRange(in: text) else { return nil }
        return .text(text, range)
    }

    // Validate the open descriptor so changing a path between the scope check and extraction
    // cannot substitute a different file. PDFKit and the text reader use those same bytes.
    fileprivate static func sourceBytes(_ url: URL, folders: [String]?) -> Data? {
        let fd = open(url.path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK)
        guard fd >= 0 else { return nil }
        let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? file.close() }
        var details = stat()
        var buffer = [CChar](repeating: 0, count: Int(MAXPATHLEN))
        guard fstat(fd, &details) == 0, details.st_mode & S_IFMT == S_IFREG,
              details.st_size > 0, details.st_size <= LocalFolderRAGIndex.maxFileBytes,
              fcntl(fd, F_GETPATH, &buffer) == 0 else { return nil }
        let actual = String(decoding: buffer.prefix(while: { $0 != 0 }).map { UInt8(bitPattern: $0) }, as: UTF8.self)
        let canonicalActual = LocalFolderRAGIndex.canonicalPath(actual)
        // Resolve ancestor symlinks (e.g. /tmp -> /private/tmp, /var -> /private/var) without
        // resolving the leaf file itself, which O_NOFOLLOW already verified is not a symlink.
        let parentCanonical = url.deletingLastPathComponent().resolvingSymlinksInPath().standardizedFileURL.path
        let expected = URL(filePath: parentCanonical).appending(path: url.lastPathComponent).standardizedFileURL.path
        guard canonicalActual == expected, folders?.contains(where: {
            let root = LocalFolderRAGIndex.canonicalPath($0)
            return canonicalActual.hasPrefix(root == "/" ? root : root + "/")
        }) ?? true,
        let bytes = try? file.read(upToCount: LocalFolderRAGIndex.maxFileBytes + 1),
        bytes.count == details.st_size else { return nil }
        return bytes
    }
}

public struct LocalLibraryDocument: Sendable {
    public let sourceURL: URL
    public let relativePath: String
    public fileprivate(set) var passages: [LocalFolderRAGHit]
}

/// Snapshot of on-disk local RAG index size and coverage for Settings UI.
public struct LocalFolderRAGStats: Equatable, Sendable {
    public let fileCount: Int
    public let chunkCount: Int
    public let databaseBytes: Int64
    public let lastIndexedAt: Date?

    public static let empty = LocalFolderRAGStats(fileCount: 0, chunkCount: 0, databaseBytes: 0, lastIndexedAt: nil)

    public init(fileCount: Int, chunkCount: Int, databaseBytes: Int64, lastIndexedAt: Date?) {
        self.fileCount = fileCount
        self.chunkCount = chunkCount
        self.databaseBytes = databaseBytes
        self.lastIndexedAt = lastIndexedAt
    }
}

/// Folder readability result for Library & Settings folder checks.
public enum LocalFolderAccessStatus: Equatable, Sendable {
    case readable
    case missing
    case notDirectory
    case permissionDenied(String)
}

/// Detailed result from indexing approved folders, surfacing missing/unreadable
/// folders and skipped files without silent failures.
public struct LocalFolderRAGIndexReport: Equatable, Sendable {
    public let stats: LocalFolderRAGStats
    public let missingFolders: [String]
    public let unreadableFolders: [String]
    public let unreadableFiles: [String]
    public let skippedUnsupportedFiles: Int

    public static let empty = LocalFolderRAGIndexReport(
        stats: .empty,
        missingFolders: [],
        unreadableFolders: [],
        unreadableFiles: [],
        skippedUnsupportedFiles: 0
    )

    public var hasAccessIssues: Bool {
        !missingFolders.isEmpty || !unreadableFolders.isEmpty || !unreadableFiles.isEmpty
    }
}

/// Persistent, owner-only on-device SQLite FTS5 + BM25 + Apple `NaturalLanguage`
/// hybrid RAG index for approved local folders, repositories, and PDFs.
///
/// Privacy & security invariants:
/// - Stored strictly at `~/Library/Application Support/Regents Cloak/rag/index.sqlite`
///   with `0700`/`0600` permissions, excluded from Spotlight (`.metadata_never_index`)
///   and Time Machine (`isExcludedFromBackup`).
/// - Automatically refuses dotfiles, `.env*`, private keys (`*.pem`, `*.key`, `id_rsa`,
///   `id_ed25519`), `.cloakvault`, keystores, and credential files so secrets are never
///   ingested into the index.
/// - Incremental by `(path, mtime, size)` so unchanged repos re-verify in milliseconds.
public final class LocalFolderRAGIndex: @unchecked Sendable {
    public static let shared = LocalFolderRAGIndex()

    public static var defaultDatabaseURL: URL {
        Places.support
            .appending(path: "rag", directoryHint: .isDirectory)
            .appending(path: "index.sqlite")
    }

    private static let excludedDirectories: Set<String> = [
        ".git", ".hg", ".svn", ".obsidian", ".trash", "node_modules", ".build", "build", "DerivedData",
        "target", "_build", "deps", ".venv", "venv", "__pycache__", ".next",
        ".nuxt", "dist", "Pods", ".swiftpm", ".cache", ".gradle", "vendor",
    ]

    private static let secretExtensions: Set<String> = [
        "pem", "key", "p12", "pfx", "jks", "keystore", "cloakvault", "secret",
        "gpg", "asc", "kdbx", "age", "env",
    ]

    private static let secretFilenames: Set<String> = [
        ".env", "id_rsa", "id_ed25519", "id_ecdsa", "id_dsa", ".netrc", ".npmrc",
        ".pypirc", "credentials", "credentials.json", "secrets.json", "secrets.yaml",
        "secrets.yml", "master.key", "auth.json", "token.json",
    ]

    private static let indexableTextExtensions: Set<String> = [
        "md", "markdown", "txt", "rst", "adoc", "org",
        "swift", "rs", "go", "py", "ts", "tsx", "js", "jsx", "mjs", "cjs",
        "ex", "exs", "erl", "hrl", "rb", "java", "kt", "kts", "scala",
        "c", "h", "cc", "cpp", "hpp", "m", "mm", "zig", "sol", "vy", "tla",
        "json", "yaml", "yml", "toml", "ini", "cfg", "sql", "graphql", "proto",
        "html", "css", "scss", "xml", "csv", "tsv", "sh", "zsh", "bash", "makefile",
    ]

    fileprivate static let maxFileBytes = 2 * 1024 * 1024
    private static let maxFilesPerFolder = 4_000
    private static let maxChunksPerFile = 64
    private static let targetChunkChars = 1_100
    private static let overlapLines = 3

    private let databaseURL: URL
    private let lock = NSLock()
    private var db: OpaquePointer?
    public static func isCurrent(hit: LocalFolderRAGHit) -> Bool {
        LocalLibraryOriginal.read(hit, folders: nil) != nil
    }
    private let embedding = NLEmbedding.sentenceEmbedding(for: .english)

    public init(databaseURL: URL = LocalFolderRAGIndex.defaultDatabaseURL) {
        self.databaseURL = databaseURL
    }

    deinit {
        if let db {
            sqlite3_close_v2(db)
        }
    }

    /// Returns `true` when `url` is safe to ingest (explicitly excluding secret files,
    /// dotfiles, build artifacts, and unsupported binaries).
    public static func isAllowedFile(_ url: URL) -> Bool {
        let name = url.lastPathComponent
        let lowerName = name.lowercased()
        if lowerName.hasPrefix(".") { return false }
        if lowerName.hasPrefix(".env") || lowerName == "env" || lowerName.contains(".env.") {
            return false
        }
        if secretFilenames.contains(lowerName) { return false }
        let ext = url.pathExtension.lowercased()
        if secretExtensions.contains(ext) { return false }
        if lowerName.contains("secret") && (ext == "json" || ext == "yaml" || ext == "yml" || ext == "txt") {
            return false
        }
        if ext == "pdf" { return true }
        if indexableTextExtensions.contains(ext) { return true }
        if ext.isEmpty && ["readme", "license", "makefile", "dockerfile", "changelog"].contains(lowerName) {
            return true
        }
        return false
    }

    /// Canonical folder path resolving parent/folder symlinks without trailing slash.
    public static func canonicalPath(_ path: String) -> String {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        return URL(filePath: trimmed).resolvingSymlinksInPath().standardizedFileURL.path
    }

    /// Probes whether `path` exists as a directory and is readable without TCC / POSIX denial.
    public static func probeFolderAccess(_ path: String) -> LocalFolderAccessStatus {
        let canonical = canonicalPath(path)
        guard !canonical.isEmpty else { return .missing }
        let fm = FileManager.default
        var isDir: ObjCBool = false
        guard fm.fileExists(atPath: canonical, isDirectory: &isDir) else { return .missing }
        guard isDir.boolValue else { return .notDirectory }
        do {
            _ = try fm.contentsOfDirectory(atPath: canonical)
            return .readable
        } catch {
            return .permissionDenied(error.localizedDescription)
        }
    }

    /// Incrementally indexes every approved folder and returns detailed coverage & access issues.
    public func indexReport(folders: [String]) -> LocalFolderRAGIndexReport {
        refreshReport(folders: folders, replacingScope: true, check: {})
    }

    /// Incrementally indexes every approved folder and prunes removed files/folders.
    @discardableResult
    public func index(folders: [String]) -> LocalFolderRAGStats {
        refresh(folders: folders, replacingScope: true, check: {})
    }

    private func refresh(folders: [String], replacingScope: Bool, check: () throws -> Void) rethrows -> LocalFolderRAGStats {
        try refreshReport(folders: folders, replacingScope: replacingScope, check: check).stats
    }

    private func refreshReport(folders: [String], replacingScope: Bool, check: () throws -> Void) rethrows -> LocalFolderRAGIndexReport {
        let normalizedRoots = Self.normalizeFolders(folders)
        return try lock.withLock {
            try check()
            guard ensureOpenLocked() else { return .empty }
            let now = Date.now.timeIntervalSince1970
            let existingMeta = loadFileMetadataLocked()
            var seenPaths: Set<String> = []
            var missingFolders: [String] = []
            var unreadableFolders: [String] = []
            var unreadableFiles: [String] = []
            var skippedUnsupportedFiles = 0

            let fm = FileManager.default
            for rootPath in normalizedRoots {
                switch Self.probeFolderAccess(rootPath) {
                case .missing, .notDirectory:
                    missingFolders.append(rootPath)
                    continue
                case .permissionDenied:
                    unreadableFolders.append(rootPath)
                    continue
                case .readable:
                    break
                }
                let rootURL = URL(filePath: rootPath, directoryHint: .isDirectory)
                let rootName = rootURL.lastPathComponent
                let keys: Set<URLResourceKey> = [.isRegularFileKey, .isDirectoryKey, .isSymbolicLinkKey, .fileSizeKey, .contentModificationDateKey]
                guard let enumerator = fm.enumerator(
                    at: rootURL,
                    includingPropertiesForKeys: Array(keys),
                    options: [.skipsHiddenFiles, .skipsPackageDescendants],
                    errorHandler: { url, _ in
                        unreadableFiles.append(url.lastPathComponent)
                        return true
                    }
                ) else {
                    unreadableFolders.append(rootPath)
                    continue
                }

                var scannedInRoot = 0
                for case let fileURL as URL in enumerator {
                    try check()
                    guard let vals = try? fileURL.resourceValues(forKeys: keys) else { continue }
                    if vals.isSymbolicLink == true { continue }
                    if vals.isDirectory == true {
                        if Self.excludedDirectories.contains(fileURL.lastPathComponent) {
                            enumerator.skipDescendants()
                        }
                        continue
                    }
                    guard vals.isRegularFile == true else { continue }
                    guard Self.isAllowedFile(fileURL) else {
                        skippedUnsupportedFiles += 1
                        continue
                    }
                    guard fm.isReadableFile(atPath: fileURL.path) else {
                        unreadableFiles.append(fileURL.lastPathComponent)
                        continue
                    }
                    let fileSize = Int64(vals.fileSize ?? 0)
                    guard fileSize > 0 && fileSize <= Int64(Self.maxFileBytes) else {
                        if fileSize > Int64(Self.maxFileBytes) {
                            skippedUnsupportedFiles += 1
                        }
                        continue
                    }

                    scannedInRoot += 1
                    if scannedInRoot > Self.maxFilesPerFolder { break }

                    let fullPath = Self.canonicalPath(fileURL.path)
                    seenPaths.insert(fullPath)
                    let mtime = vals.contentModificationDate?.timeIntervalSince1970 ?? 0
                    if let cached = existingMeta[fullPath],
                       abs(cached.mtime - mtime) < 0.001,
                       cached.size == fileSize {
                        continue
                    }

                    let relSuffix: String
                    if fullPath.hasPrefix(rootPath + "/") {
                        relSuffix = String(fullPath.dropFirst(rootPath.count + 1))
                    } else {
                        relSuffix = fileURL.lastPathComponent
                    }
                    let displayPath = "\(rootName)/\(relSuffix)"
                    let chunks = Self.extractChunks(from: fileURL, folder: rootPath)
                    try check()
                    replaceFileLocked(
                        path: fullPath,
                        rootPath: rootPath,
                        relativePath: displayPath,
                        mtime: mtime,
                        size: fileSize,
                        chunks: chunks
                    )
                }
            }

            // Prune deleted files or files belonging to removed folders.
            for path in existingMeta.keys where !seenPaths.contains(path)
                && (replacingScope || normalizedRoots.contains(where: { path.hasPrefix($0 + "/") })) {
                deleteFileLocked(path: path)
            }
            setMetaLocked(key: "last_indexed_at", value: String(now))
            return LocalFolderRAGIndexReport(
                stats: readStatsLocked(),
                missingFolders: missingFolders,
                unreadableFolders: unreadableFolders,
                unreadableFiles: unreadableFiles,
                skippedUnsupportedFiles: skippedUnsupportedFiles
            )
        }
    }

    /// Searches indexed approved folders using SQLite FTS5 BM25, Apple `NaturalLanguage`
    /// semantic reranking, Markdown frontmatter/alias boosts, and optional 1-hop Obsidian
    /// `[[wikilink]]` neighbor expansion.
    public func search(
        query: String,
        folders: [String],
        limit: Int = 6,
        maxTotalCharacters: Int = 6_000,
        refreshIndex: Bool = true,
        includeWikilinkNeighbors: Bool = true
    ) -> [LocalFolderRAGHit] {
        let normalizedRoots = Self.normalizeFolders(folders)
        guard !normalizedRoots.isEmpty, limit > 0, maxTotalCharacters > 0 else { return [] }
        let terms = Self.extractQueryTerms(from: query)
        guard !terms.isEmpty else { return [] }

        if refreshIndex {
            _ = refresh(folders: normalizedRoots, replacingScope: false, check: {})
        }

        let candidates: [Candidate] = lock.withLock {
            guard ensureOpenLocked() else { return [] }
            let cap = max(limit * 4, 24)
            let exact = queryFTSLocked(terms: terms, roots: normalizedRoots, candidateLimit: cap)
            // Identifier lookups must stay exact. A natural-language question can retrieve
            // passages by meaning even when none of its keywords appear in the document.
            guard terms.count >= 2, let queryVector = vector(for: query) else { return exact }
            let semantic = queryVectorsLocked(queryVector, roots: normalizedRoots, limit: cap)
            var combined = Dictionary(uniqueKeysWithValues: exact.map { ($0.id, $0) })
            for var candidate in semantic {
                candidate.bm25 = combined[candidate.id]?.bm25 ?? 0
                combined[candidate.id] = candidate
            }
            return Array(combined.values)
        }
        guard !candidates.isEmpty else { return [] }

        let scored: [(hit: LocalFolderRAGHit, rawContent: String)] = candidates.map { item in
            // SQLite bm25() returns negative values where more negative == better match.
            let lexicalScore = max(0.05, -item.bm25)
            let semanticBoost = Double(item.similarity) * 2.5
            let lowerPath = item.relativePath.lowercased()
            var pathBoost = 0.0
            for term in terms where lowerPath.contains(term) {
                pathBoost += 0.9
            }
            // Frontmatter title / alias / tag boost for Obsidian & Markdown notes.
            var metadataBoost = 0.0
            if lowerPath.hasSuffix(".md") || lowerPath.hasSuffix(".markdown") {
                let meta = MarkdownNoteMetadata.parse(from: item.content)
                let metaTokens = ([meta.title].compactMap { $0 } + meta.aliases + meta.tags)
                    .map { $0.lowercased() }
                for term in terms {
                    if metaTokens.contains(where: { $0.contains(term) }) {
                        metadataBoost += 0.75
                    }
                }
            }
            let snippet = Self.makeFocusedSnippet(from: item.content, terms: terms, maxLength: 950)
            let hit = LocalFolderRAGHit(
                relativePath: item.relativePath,
                citation: item.citation,
                snippet: snippet,
                score: lexicalScore + semanticBoost + pathBoost + metadataBoost,
                sourceURL: URL(filePath: item.path), passage: item.content
            )
            return (hit, item.content)
        }.sorted { lhs, rhs in
            if abs(lhs.hit.score - rhs.hit.score) > 0.0001 { return lhs.hit.score > rhs.hit.score }
            return lhs.hit.id < rhs.hit.id
        }

        var selected: [LocalFolderRAGHit] = []
        var seenFiles: Set<String> = []
        var wikilinkTargets: [String] = []
        var seenTargets: Set<String> = []
        var usedChars = 0

        for entry in scored.prefix(limit) {
            let hit = entry.hit
            let cost = hit.formattedHeader.count + hit.snippet.count + 24
            if usedChars + cost > maxTotalCharacters, !selected.isEmpty { break }
            selected.append(hit)
            seenFiles.insert(hit.relativePath.lowercased())
            usedChars += cost

            if includeWikilinkNeighbors,
               (hit.relativePath.lowercased().hasSuffix(".md") || hit.relativePath.lowercased().hasSuffix(".markdown"))
            {
                let meta = MarkdownNoteMetadata.parse(from: entry.rawContent)
                for link in meta.wikilinks where seenTargets.insert(link.lowercased()).inserted {
                    wikilinkTargets.append(link)
                }
            }
        }

        // Optional 1-hop `[[wikilink]]` neighbor expansion for Obsidian / Markdown vaults.
        if includeWikilinkNeighbors, !wikilinkTargets.isEmpty, selected.count < limit {
            let baseNeighborScore = max(0.05, (selected.last?.score ?? 0.5) * 0.65)
            let neighbors: [Candidate] = lock.withLock {
                guard ensureOpenLocked() else { return [] }
                var found: [Candidate] = []
                for target in wikilinkTargets.prefix(4) {
                    if let note = queryLinkedMarkdownNoteLocked(targetName: target, roots: normalizedRoots) {
                        found.append(note)
                    }
                }
                return found
            }
            for neighbor in neighbors {
                guard selected.count < limit else { break }
                guard !seenFiles.contains(neighbor.relativePath.lowercased()) else { continue }
                let snippet = Self.makeFocusedSnippet(from: neighbor.content, terms: terms, maxLength: 750)
                let hit = LocalFolderRAGHit(
                    relativePath: neighbor.relativePath,
                    citation: neighbor.citation,
                    snippet: snippet,
                    score: baseNeighborScore, sourceURL: URL(filePath: neighbor.path), passage: neighbor.content
                )
                let cost = hit.formattedHeader.count + hit.snippet.count + 24
                if usedChars + cost > maxTotalCharacters { break }
                selected.append(hit)
                seenFiles.insert(neighbor.relativePath.lowercased())
                usedChars += cost
            }
        }

        return selected
    }

    /// Reads current index statistics without mutating disk.
    public func stats() -> LocalFolderRAGStats {
        lock.withLock {
            guard FileManager.default.fileExists(atPath: databaseURL.path) else { return .empty }
            guard ensureOpenLocked() else { return .empty }
            return readStatsLocked()
        }
    }

    /// Wipes the on-disk local RAG index completely.
    public func clear() {
        lock.withLock {
            if let db {
                sqlite3_close_v2(db)
                self.db = nil
            }
            let fm = FileManager.default
            for suffix in ["", "-wal", "-shm"] {
                try? fm.removeItem(atPath: databaseURL.path + suffix)
            }
        }
    }

    // MARK: - Chunk Extraction

    private struct Chunk {
        let citation: String
        let content: String
    }

    private static func extractChunks(from url: URL, folder: String) -> [Chunk] {
        guard let data = LocalLibraryOriginal.sourceBytes(url.standardizedFileURL, folders: [folder]) else { return [] }
        if url.pathExtension.lowercased() == "pdf" {
            return extractPDFChunks(from: data)
        }
        guard !data.prefix(4096).contains(0), // skip binary files containing NUL
              let text = String(data: data, encoding: .utf8)
        else { return [] }
        return chunkTextByLines(text)
    }

    private static func extractPDFChunks(from data: Data) -> [Chunk] {
        guard let doc = PDFDocument(data: data), doc.pageCount > 0 else { return [] }
        var out: [Chunk] = []
        for idx in 0..<doc.pageCount {
            guard let raw = doc.page(at: idx)?.string else { continue }
            let passages = pdfPassageRanges(raw)
            for (part, range) in passages.enumerated() {
                let citation = passages.count == 1 ? "p.\(idx + 1)" : "p.\(idx + 1) · passage \(part + 1)"
                out.append(Chunk(citation: citation, content: raw[range].trimmingCharacters(in: .whitespacesAndNewlines)))
            }
        }
        return out
    }

    /// Preserve the PDF's exact text in each passage so the reader can locate it on the page.
    fileprivate static func pdfPassageRanges(_ raw: String) -> [Range<String.Index>] {
        var passages: [Range<String.Index>] = []
        var start = raw.startIndex
        while start < raw.endIndex {
            var end = raw.index(start, offsetBy: targetChunkChars, limitedBy: raw.endIndex) ?? raw.endIndex
            if end < raw.endIndex {
                let nearEnd = raw.index(end, offsetBy: -200)
                if let boundary = raw[nearEnd..<end].lastIndex(where: { $0.isWhitespace }) { end = boundary }
            }
            let passage = raw[start..<end].trimmingCharacters(in: .whitespacesAndNewlines)
            if !passage.isEmpty { passages.append(start..<end) }
            if end == raw.endIndex { break }
            start = raw.index(end, offsetBy: -100)
        }
        return passages
    }

    private static func chunkTextByLines(_ text: String) -> [Chunk] {
        let lines = text.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline)
        guard !lines.isEmpty else { return [] }
        var chunks: [Chunk] = []
        var idx = 0
        while idx < lines.count && chunks.count < maxChunksPerFile {
            let startLine = idx + 1
            var length = 0
            var endIdx = idx
            while endIdx < lines.count {
                let candidate = lines[endIdx]
                if endIdx > idx && length + candidate.count + 1 > targetChunkChars {
                    break
                }
                length += candidate.count + 1
                endIdx += 1
            }
            let trimmed = text[lines[idx].startIndex..<lines[endIdx - 1].endIndex].trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty {
                let endLine = max(startLine, endIdx)
                let citation = startLine == endLine ? "L\(startLine)" : "L\(startLine)-L\(endLine)"
                chunks.append(Chunk(citation: citation, content: trimmed))
            }
            if endIdx >= lines.count { break }
            idx = max(idx + 1, endIdx - overlapLines)
        }
        return chunks
    }

    // MARK: - SQLite Internals (caller holds `lock`)

    private func ensureOpenLocked() -> Bool {
        if db != nil { return true }
        let fm = FileManager.default
        let dir = databaseURL.deletingLastPathComponent()
        do {
            try fm.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: dir.path)
            var excluded = dir
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try? excluded.setResourceValues(values)
            let neverIndex = dir.appending(path: ".metadata_never_index")
            if !fm.fileExists(atPath: neverIndex.path) {
                fm.createFile(atPath: neverIndex.path, contents: Data(), attributes: [.posixPermissions: 0o600])
            }
        } catch {
            return false
        }

        var handle: OpaquePointer?
        let flags = SQLITE_OPEN_CREATE | SQLITE_OPEN_READWRITE | SQLITE_OPEN_FULLMUTEX
        guard sqlite3_open_v2(databaseURL.path, &handle, flags, nil) == SQLITE_OK, let handle else {
            if let handle { sqlite3_close_v2(handle) }
            return false
        }
        try? fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: databaseURL.path)
        db = handle

        let schema = """
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        CREATE TABLE IF NOT EXISTS indexed_files (
            path TEXT PRIMARY KEY,
            root_path TEXT NOT NULL,
            relative_path TEXT NOT NULL,
            mtime REAL NOT NULL,
            size INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS chunks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            path TEXT NOT NULL,
            root_path TEXT NOT NULL,
            relative_path TEXT NOT NULL,
            citation TEXT NOT NULL,
            content TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_chunks_path ON chunks(path);
        CREATE INDEX IF NOT EXISTS idx_chunks_root ON chunks(root_path);
        CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(
            relative_path,
            content,
            content='chunks',
            content_rowid='id',
            tokenize='unicode61 tokenchars _'
        );
        CREATE TABLE IF NOT EXISTS rag_meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        """
        guard sqlite3_exec(handle, schema, nil, nil, nil) == SQLITE_OK else {
            sqlite3_close_v2(handle)
            db = nil
            return false
        }
        if scalarIntLocked("PRAGMA user_version") == 0 {
            // Previously indexed PDFs only held the first part of each page.
            let upgrade = """
            BEGIN IMMEDIATE;
            ALTER TABLE chunks ADD COLUMN embedding BLOB;
            UPDATE indexed_files SET mtime = -1;
            PRAGMA user_version = 1;
            COMMIT;
            """
            guard sqlite3_exec(handle, upgrade, nil, nil, nil) == SQLITE_OK else {
                sqlite3_exec(handle, "ROLLBACK", nil, nil, nil)
                sqlite3_close_v2(handle)
                db = nil
                return false
            }
        }
        if let embedding {
            let revision = Int(embedding.revision)
            if scalarIntLocked("SELECT CAST(value AS INTEGER) FROM rag_meta WHERE key='embedding_revision'") != revision {
                sqlite3_exec(handle, "UPDATE indexed_files SET mtime=-1", nil, nil, nil)
                setMetaLocked(key: "embedding_revision", value: String(revision))
            }
        }
        return true
    }

    private func loadFileMetadataLocked() -> [String: (mtime: Double, size: Int64)] {
        guard let db else { return [:] }
        var stmt: OpaquePointer?
        defer { sqlite3_finalize(stmt) }
        guard sqlite3_prepare_v2(db, "SELECT path, mtime, size FROM indexed_files", -1, &stmt, nil) == SQLITE_OK else {
            return [:]
        }
        var out: [String: (Double, Int64)] = [:]
        while sqlite3_step(stmt) == SQLITE_ROW {
            guard let cPath = sqlite3_column_text(stmt, 0) else { continue }
            let path = String(cString: cPath)
            let mtime = sqlite3_column_double(stmt, 1)
            let size = sqlite3_column_int64(stmt, 2)
            out[path] = (mtime, size)
        }
        return out
    }

    private func deleteFileLocked(path: String) {
        guard let db else { return }
        _ = sqlite3_exec(db, "BEGIN IMMEDIATE", nil, nil, nil)
        deleteChunksForPathLocked(path: path)
        var stmt: OpaquePointer?
        if sqlite3_prepare_v2(db, "DELETE FROM indexed_files WHERE path = ?", -1, &stmt, nil) == SQLITE_OK {
            bindText(stmt, index: 1, value: path)
            sqlite3_step(stmt)
        }
        sqlite3_finalize(stmt)
        _ = sqlite3_exec(db, "COMMIT", nil, nil, nil)
    }

    private func replaceFileLocked(
        path: String,
        rootPath: String,
        relativePath: String,
        mtime: Double,
        size: Int64,
        chunks: [Chunk]
    ) {
        guard let db else { return }
        _ = sqlite3_exec(db, "BEGIN IMMEDIATE", nil, nil, nil)
        deleteChunksForPathLocked(path: path)

        var fileStmt: OpaquePointer?
        if sqlite3_prepare_v2(
            db,
            "INSERT OR REPLACE INTO indexed_files(path, root_path, relative_path, mtime, size) VALUES (?, ?, ?, ?, ?)",
            -1, &fileStmt, nil
        ) == SQLITE_OK {
            bindText(fileStmt, index: 1, value: path)
            bindText(fileStmt, index: 2, value: rootPath)
            bindText(fileStmt, index: 3, value: relativePath)
            sqlite3_bind_double(fileStmt, 4, mtime)
            sqlite3_bind_int64(fileStmt, 5, size)
            sqlite3_step(fileStmt)
        }
        sqlite3_finalize(fileStmt)

        var chunkStmt: OpaquePointer?
        var ftsStmt: OpaquePointer?
        let chunkSQL = "INSERT INTO chunks(path, root_path, relative_path, citation, content, embedding) VALUES (?, ?, ?, ?, ?, ?)"
        let ftsSQL = "INSERT INTO chunks_fts(rowid, relative_path, content) VALUES (?, ?, ?)"
        if sqlite3_prepare_v2(db, chunkSQL, -1, &chunkStmt, nil) == SQLITE_OK,
           sqlite3_prepare_v2(db, ftsSQL, -1, &ftsStmt, nil) == SQLITE_OK {
            for chunk in chunks {
                sqlite3_reset(chunkStmt)
                sqlite3_clear_bindings(chunkStmt)
                bindText(chunkStmt, index: 1, value: path)
                bindText(chunkStmt, index: 2, value: rootPath)
                bindText(chunkStmt, index: 3, value: relativePath)
                bindText(chunkStmt, index: 4, value: chunk.citation)
                bindText(chunkStmt, index: 5, value: chunk.content)
                if let embedding = vector(for: chunk.content) {
                    _ = embedding.withUnsafeBytes { raw in
                        sqlite3_bind_blob(chunkStmt, 6, raw.baseAddress, Int32(raw.count), unsafeBitCast(-1, to: sqlite3_destructor_type.self))
                    }
                }
                if sqlite3_step(chunkStmt) == SQLITE_DONE {
                    let rowID = sqlite3_last_insert_rowid(db)
                    sqlite3_reset(ftsStmt)
                    sqlite3_clear_bindings(ftsStmt)
                    sqlite3_bind_int64(ftsStmt, 1, rowID)
                    bindText(ftsStmt, index: 2, value: relativePath)
                    bindText(ftsStmt, index: 3, value: chunk.content)
                    sqlite3_step(ftsStmt)
                }
            }
        }
        sqlite3_finalize(chunkStmt)
        sqlite3_finalize(ftsStmt)
        _ = sqlite3_exec(db, "COMMIT", nil, nil, nil)
    }

    private func deleteChunksForPathLocked(path: String) {
        guard let db else { return }
        var selectStmt: OpaquePointer?
        var deleteFTSStmt: OpaquePointer?
        if sqlite3_prepare_v2(db, "SELECT id, relative_path, content FROM chunks WHERE path = ?", -1, &selectStmt, nil) == SQLITE_OK,
           sqlite3_prepare_v2(db, "INSERT INTO chunks_fts(chunks_fts, rowid, relative_path, content) VALUES('delete', ?, ?, ?)", -1, &deleteFTSStmt, nil) == SQLITE_OK {
            bindText(selectStmt, index: 1, value: path)
            while sqlite3_step(selectStmt) == SQLITE_ROW {
                let rowID = sqlite3_column_int64(selectStmt, 0)
                let rel = sqlite3_column_text(selectStmt, 1).map { String(cString: $0) } ?? ""
                let content = sqlite3_column_text(selectStmt, 2).map { String(cString: $0) } ?? ""
                sqlite3_reset(deleteFTSStmt)
                sqlite3_clear_bindings(deleteFTSStmt)
                sqlite3_bind_int64(deleteFTSStmt, 1, rowID)
                bindText(deleteFTSStmt, index: 2, value: rel)
                bindText(deleteFTSStmt, index: 3, value: content)
                sqlite3_step(deleteFTSStmt)
            }
        }
        sqlite3_finalize(selectStmt)
        sqlite3_finalize(deleteFTSStmt)

        var delStmt: OpaquePointer?
        if sqlite3_prepare_v2(db, "DELETE FROM chunks WHERE path = ?", -1, &delStmt, nil) == SQLITE_OK {
            bindText(delStmt, index: 1, value: path)
            sqlite3_step(delStmt)
        }
        sqlite3_finalize(delStmt)
    }

    private struct Candidate {
        let id: Int64
        let path: String
        let relativePath: String
        let citation: String
        let content: String
        var similarity: Float
        var bm25: Double

        init(_ statement: OpaquePointer?, similarity: Float = 0, bm25: Double = 0) {
            id = sqlite3_column_int64(statement, 0)
            path = String(cString: sqlite3_column_text(statement, 1))
            relativePath = String(cString: sqlite3_column_text(statement, 2))
            citation = String(cString: sqlite3_column_text(statement, 3))
            content = String(cString: sqlite3_column_text(statement, 4))
            self.similarity = similarity
            self.bm25 = bm25
        }
    }

    private func vector(for text: String) -> [Float]? {
        guard let values = embedding?.vector(for: String(text.prefix(Self.targetChunkChars))) else { return nil }
        let norm = sqrt(vDSP.sumOfSquares(values))
        return norm.isFinite && norm > 0 ? values.map { Float($0 / norm) } : nil
    }

    private func queryVectorsLocked(_ query: [Float], roots: [String], limit: Int) -> [Candidate] {
        let sql = """
        SELECT id, path, relative_path, citation, content, embedding FROM chunks
        WHERE \(Self.scope("path", roots)) AND embedding IS NOT NULL
        """
        var stmt: OpaquePointer?
        defer { sqlite3_finalize(stmt) }
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK else { return [] }
        for (i, root) in roots.enumerated() { bindText(stmt, index: Int32(i + 1), value: root) }
        var best: [Candidate] = []
        while sqlite3_step(stmt) == SQLITE_ROW {
            guard sqlite3_column_bytes(stmt, 5) == query.count * MemoryLayout<Float>.stride,
                  let blob = sqlite3_column_blob(stmt, 5) else { continue }
            var similarity: Float = 0
            vDSP_dotpr(query, 1, blob.assumingMemoryBound(to: Float.self), 1, &similarity, vDSP_Length(query.count))
            guard similarity >= 0.50, best.count < limit || similarity > best[best.count-1].similarity else { continue }
            let pos = best.firstIndex { $0.similarity < similarity } ?? best.endIndex
            best.insert(Candidate(stmt, similarity: similarity), at: pos)
            if best.count > limit { best.removeLast() }
        }
        return best
    }

    /// Includes supported documents whose text could not be extracted; the recipe can report those gaps.
    public func documents(folders: [String]) -> [LocalLibraryDocument] {
        documents(folders: folders, check: {})
    }

    public func documents(folders: [String], check: () throws -> Void) rethrows -> [LocalLibraryDocument] {
        let roots = Self.normalizeFolders(folders)
        guard !roots.isEmpty else { return [] }
        _ = try refresh(folders: roots, replacingScope: false, check: check)
        return try lock.withLock {
            try check()
            let sql = """
            SELECT f.path, f.relative_path, c.citation, c.content FROM indexed_files AS f
            LEFT JOIN chunks AS c ON f.path = c.path WHERE \(Self.scope("f.path", roots))
            ORDER BY f.path, c.id
            """
            var stmt: OpaquePointer?
            defer { sqlite3_finalize(stmt) }
            guard ensureOpenLocked(), sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK else { return [] }
            for (i, root) in roots.enumerated() { bindText(stmt, index: Int32(i + 1), value: root) }
            var docs: [LocalLibraryDocument] = []
            while sqlite3_step(stmt) == SQLITE_ROW {
                try check()
                let url = URL(filePath: String(cString: sqlite3_column_text(stmt, 0)))
                let relative = String(cString: sqlite3_column_text(stmt, 1))
                if docs.last?.sourceURL != url {
                    docs.append(LocalLibraryDocument(sourceURL: url, relativePath: relative, passages: []))
                }
                if let cite = sqlite3_column_text(stmt, 2), let txt = sqlite3_column_text(stmt, 3) {
                    let passage = String(cString: txt)
                    docs[docs.count - 1].passages.append(LocalFolderRAGHit(relativePath: relative, citation: String(cString: cite),
                        snippet: passage, score: 0, sourceURL: url))
                }
            }
            return docs
        }
    }

    private func queryFTSLocked(
        terms: [String],
        roots: [String],
        candidateLimit: Int
    ) -> [Candidate] {
        guard let db, !roots.isEmpty else { return [] }
        let matchExpr = terms.map { "\"\($0.replacingOccurrences(of: "\"", with: ""))\"" }.joined(separator: " OR ")
        let sql = """
        SELECT c.id, c.path, c.relative_path, c.citation, c.content, bm25(chunks_fts, 3.0, 1.0) AS rank
        FROM chunks_fts
        JOIN chunks c ON c.id = chunks_fts.rowid
        WHERE chunks_fts MATCH ? AND \(Self.scope("c.path", roots))
        ORDER BY rank
        LIMIT ?
        """
        var stmt: OpaquePointer?
        defer { sqlite3_finalize(stmt) }
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK else { return [] }
        bindText(stmt, index: 1, value: matchExpr)
        for (i, root) in roots.enumerated() {
            bindText(stmt, index: Int32(2 + i), value: root)
        }
        sqlite3_bind_int(stmt, Int32(2 + roots.count), Int32(candidateLimit))

        var out: [Candidate] = []
        while sqlite3_step(stmt) == SQLITE_ROW {
            out.append(Candidate(stmt, bm25: sqlite3_column_double(stmt, 5)))
        }
        return out
    }

    /// Resolves an Obsidian `[[targetName]]` wikilink to the opening chunk of a matching
    /// Markdown note inside `roots` (matching either `<targetName>.md`, `/<targetName>.md`,
    /// or `<targetName>.markdown` case-insensitively).
    private func queryLinkedMarkdownNoteLocked(
        targetName: String,
        roots: [String]
    ) -> Candidate? {
        guard let db, !roots.isEmpty else { return nil }
        let cleaned = targetName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleaned.isEmpty else { return nil }
        let stem = cleaned.lowercased().hasSuffix(".md") ? String(cleaned.dropLast(3)) : cleaned
        let sql = """
        SELECT id, path, relative_path, citation, content
        FROM chunks
        WHERE \(Self.scope("path", roots))
          AND (
            lower(relative_path) LIKE ? ESCAPE '\\'
            OR lower(relative_path) = ?
            OR lower(relative_path) LIKE ? ESCAPE '\\'
          )
        ORDER BY id ASC
        LIMIT 1
        """
        var stmt: OpaquePointer?
        defer { sqlite3_finalize(stmt) }
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK else { return nil }
        let escapedStem = stem.lowercased()
            .replacingOccurrences(of: "\\", with: "\\\\")
            .replacingOccurrences(of: "%", with: "\\%")
            .replacingOccurrences(of: "_", with: "\\_")
        for (i, root) in roots.enumerated() {
            bindText(stmt, index: Int32(1 + i), value: root)
        }
        let base = Int32(1 + roots.count)
        bindText(stmt, index: base, value: "%/\(escapedStem).md")
        bindText(stmt, index: base + 1, value: "\(stem.lowercased()).md")
        bindText(stmt, index: base + 2, value: "%/\(escapedStem).markdown")

        guard sqlite3_step(stmt) == SQLITE_ROW else { return nil }
        return Candidate(stmt)
    }

    // A document may first be indexed through a parent grant and later requested through
    // a narrower project. Check the full path against today's roots, including its separator.
    private static func scope(_ column: String, _ roots: [String]) -> String {
        "(" + Array(repeating: "instr(\(column), rtrim(?, '/') || '/') = 1", count: roots.count)
            .joined(separator: " OR ") + ")"
    }

    private func setMetaLocked(key: String, value: String) {
        guard let db else { return }
        var stmt: OpaquePointer?
        defer { sqlite3_finalize(stmt) }
        if sqlite3_prepare_v2(db, "INSERT OR REPLACE INTO rag_meta(key, value) VALUES (?, ?)", -1, &stmt, nil) == SQLITE_OK {
            bindText(stmt, index: 1, value: key)
            bindText(stmt, index: 2, value: value)
            sqlite3_step(stmt)
        }
    }

    private func readStatsLocked() -> LocalFolderRAGStats {
        guard let db else { return .empty }
        let files = scalarIntLocked("SELECT COUNT(*) FROM indexed_files")
        let chunks = scalarIntLocked("SELECT COUNT(*) FROM chunks")
        var lastDate: Date?
        var stmt: OpaquePointer?
        if sqlite3_prepare_v2(db, "SELECT value FROM rag_meta WHERE key = 'last_indexed_at'", -1, &stmt, nil) == SQLITE_OK {
            if sqlite3_step(stmt) == SQLITE_ROW, let c = sqlite3_column_text(stmt, 0),
               let ts = Double(String(cString: c)), ts > 0 {
                lastDate = Date(timeIntervalSince1970: ts)
            }
        }
        sqlite3_finalize(stmt)

        let fm = FileManager.default
        var bytes: Int64 = 0
        for suffix in ["", "-wal", "-shm"] {
            if let attrs = try? fm.attributesOfItem(atPath: databaseURL.path + suffix),
               let size = attrs[.size] as? NSNumber {
                bytes += size.int64Value
            }
        }
        return LocalFolderRAGStats(fileCount: files, chunkCount: chunks, databaseBytes: bytes, lastIndexedAt: lastDate)
    }

    private func scalarIntLocked(_ sql: String) -> Int {
        guard let db else { return 0 }
        var stmt: OpaquePointer?
        defer { sqlite3_finalize(stmt) }
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK,
              sqlite3_step(stmt) == SQLITE_ROW
        else { return 0 }
        return Int(sqlite3_column_int64(stmt, 0))
    }

    private func bindText(_ stmt: OpaquePointer?, index: Int32, value: String) {
        let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
        _ = value.withCString { cstr in
            sqlite3_bind_text(stmt, index, cstr, -1, transient)
        }
    }

    // MARK: - Query Normalization

    private static let stopWords: Set<String> = [
        "the", "and", "for", "with", "that", "this", "from", "have", "what", "when",
        "where", "which", "who", "whom", "whose", "why", "how", "into", "onto", "about",
        "your", "you", "are", "was", "were", "will", "would", "could", "should", "can",
        "does", "did", "not", "but", "all", "any", "some", "more", "most", "out", "use",
    ]

    private static func normalizeFolders(_ folders: [String]) -> [String] {
        var seen: Set<String> = []
        var out: [String] = []
        for raw in folders {
            let canonical = canonicalPath(raw)
            guard !canonical.isEmpty else { continue }
            if seen.insert(canonical).inserted {
                out.append(canonical)
            }
        }
        return out
    }

    private static func extractQueryTerms(from query: String) -> [String] {
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "_"))
        let tokens = query.lowercased().components(separatedBy: allowed.inverted)
        var unique: [String] = []
        for tok in tokens where tok.count >= 2 && !stopWords.contains(tok) {
            if !unique.contains(tok) {
                unique.append(tok)
            }
            if unique.count >= 12 { break }
        }
        return unique
    }

    private static func makeFocusedSnippet(from content: String, terms: [String], maxLength: Int) -> String {
        let trimmed = content.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count > maxLength else { return trimmed }
        let lower = trimmed.lowercased()
        var firstRange: Range<String.Index>?
        for term in terms {
            if let range = lower.range(of: term) {
                if firstRange.map({ range.lowerBound < $0.lowerBound }) ?? true {
                    firstRange = range
                }
            }
        }
        guard let range = firstRange else {
            return String(trimmed.prefix(maxLength)) + "…"
        }
        let offset = lower.distance(from: lower.startIndex, to: range.lowerBound)
        let startOffset = max(0, offset - 180)
        let startIdx = trimmed.index(trimmed.startIndex, offsetBy: min(startOffset, trimmed.count))
        let endIdx = trimmed.index(startIdx, offsetBy: min(maxLength, trimmed.distance(from: startIdx, to: trimmed.endIndex)))
        let prefix = startOffset > 0 ? "…" : ""
        let suffix = endIdx < trimmed.endIndex ? "…" : ""
        return prefix + String(trimmed[startIdx..<endIdx]).trimmingCharacters(in: .whitespacesAndNewlines) + suffix
    }
}

/// Event-driven, zero-polling macOS `FSEvents` directory watcher that incrementally updates
/// `LocalFolderRAGIndex` whenever approved Obsidian vaults, notes, or code folders change.
public final class LocalFolderRAGWatcher: @unchecked Sendable {
    private let index: LocalFolderRAGIndex
    private let debounceSeconds: Double
    private let queue = DispatchQueue(label: "sh.regents.cloak.rag-watcher", qos: .utility)
    private let lock = NSLock()
    private var stream: FSEventStreamRef?
    private var watchedFolders: [String] = []
    private var pendingWorkItem: DispatchWorkItem?
    private var onReindexed: (@Sendable (LocalFolderRAGStats) -> Void)?

    public init(
        index: LocalFolderRAGIndex = .shared,
        debounceSeconds: Double = 0.6
    ) {
        self.index = index
        self.debounceSeconds = max(0.05, debounceSeconds)
    }

    deinit {
        stop()
    }

    /// Starts (or updates) event-driven `FSEvents` watching on `folders`.
    /// Passing an empty list stops the watcher cleanly with zero background resources.
    public func watch(
        folders: [String],
        onReindexed: (@Sendable (LocalFolderRAGStats) -> Void)? = nil
    ) {
        let normalized = Array(Set(
            folders
                .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                .filter { !$0.isEmpty }
                .map { URL(filePath: $0).standardizedFileURL.path }
        )).sorted()

        lock.lock()
        defer { lock.unlock() }

        self.onReindexed = onReindexed
        if normalized == watchedFolders && (stream != nil || normalized.isEmpty) {
            return
        }
        stopLocked()
        watchedFolders = normalized
        guard !normalized.isEmpty else { return }

        var context = FSEventStreamContext(
            version: 0,
            info: Unmanaged.passUnretained(self).toOpaque(),
            retain: nil,
            release: nil,
            copyDescription: nil
        )
        let paths = normalized as CFArray
        let flags = FSEventStreamCreateFlags(
            kFSEventStreamCreateFlagUseCFTypes
                | kFSEventStreamCreateFlagFileEvents
                | kFSEventStreamCreateFlagNoDefer
        )
        guard let created = FSEventStreamCreate(
            kCFAllocatorDefault,
            { _, info, _, _, _, _ in
                guard let info else { return }
                let watcher = Unmanaged<LocalFolderRAGWatcher>.fromOpaque(info).takeUnretainedValue()
                watcher.scheduleIncrementalReindex()
            },
            &context,
            paths,
            FSEventStreamEventId(kFSEventStreamEventIdSinceNow),
            0.25,
            flags
        ) else { return }

        FSEventStreamSetDispatchQueue(created, queue)
        FSEventStreamStart(created)
        stream = created
    }

    /// Stops watching immediately and cancels any pending debounced reindex.
    public func stop() {
        lock.lock()
        defer { lock.unlock() }
        stopLocked()
        watchedFolders = []
        onReindexed = nil
    }

    private func stopLocked() {
        pendingWorkItem?.cancel()
        pendingWorkItem = nil
        if let stream {
            FSEventStreamStop(stream)
            FSEventStreamInvalidate(stream)
            FSEventStreamRelease(stream)
            self.stream = nil
        }
    }

    private func scheduleIncrementalReindex() {
        lock.lock()
        pendingWorkItem?.cancel()
        let folders = watchedFolders
        let callback = onReindexed
        let item = DispatchWorkItem { [weak self] in
            guard let self, !folders.isEmpty else { return }
            let stats = self.index.index(folders: folders)
            callback?(stats)
        }
        pendingWorkItem = item
        lock.unlock()
        queue.asyncAfter(deadline: .now() + debounceSeconds, execute: item)
    }
}
