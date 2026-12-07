import Accelerate
import CloakControl
import CloakFFI
import CoreServices
import Foundation
import NaturalLanguage
import PDFKit
import SQLite3
import Synchronization

/// Extracted Obsidian / Markdown PKM metadata backed by `cloak-core::rag`.
public struct MarkdownNoteMetadata: Equatable, Sendable {
    public let title: String?, tags: [String], aliases: [String], wikilinks: [String]
    public init(title: String? = nil, tags: [String] = [], aliases: [String] = [], wikilinks: [String] = []) {
        self.title = title; self.tags = tags; self.aliases = aliases; self.wikilinks = wikilinks
    }

    private struct ParseReq: Encodable { let markdown: String }
    private struct ParseRes: Decodable { let title: String?; let tags: [String]; let aliases: [String]; let wikilinks: [String] }

    public static func parse(from markdown: String) -> MarkdownNoteMetadata {
        (try? CloakFFI.invoke("rag.parse_markdown_metadata", params: ParseReq(markdown: markdown)) as ParseRes)
            .map { MarkdownNoteMetadata(title: $0.title, tags: $0.tags, aliases: $0.aliases, wikilinks: $0.wikilinks) } ?? MarkdownNoteMetadata()
    }
}

public struct LocalFolderRAGHit: Equatable, Sendable, Identifiable {
    public var id: String { "\(sourceURL?.path ?? relativePath)#\(citation)" }
    public let relativePath: String, citation: String, snippet: String, score: Double, sourceURL: URL?, passage: String

    public init(relativePath: String, citation: String, snippet: String, score: Double, sourceURL: URL? = nil, passage: String? = nil) {
        self.relativePath = relativePath; self.citation = citation; self.snippet = snippet
        self.score = score; self.sourceURL = sourceURL; self.passage = passage ?? snippet
    }

    public var formattedHeader: String { citation.isEmpty ? relativePath : "\(relativePath) (\(citation))" }
    public var pageIndex: Int? {
        guard citation.hasPrefix("p."), let page = Int(citation.dropFirst(2).prefix(while: \.isNumber)), page > 0 else { return nil }
        return page - 1
    }

    public func sourceRange(in text: String) -> NSRange? {
        guard !passage.isEmpty else { return nil }
        let ns = text as NSString
        if pageIndex != nil {
            let part = citation.components(separatedBy: " · passage ").dropFirst().first.flatMap(Int.init) ?? 1
            let passages = LocalFolderRAGIndex.pdfPassageRanges(text)
            guard part > 0, part <= passages.count else { return nil }
            let found = ns.range(of: passage, options: .literal, range: NSRange(passages[part - 1], in: text))
            return found.location == NSNotFound ? nil : found
        }
        guard citation.hasPrefix("L"), let first = Int(citation.dropFirst().prefix(while: \.isNumber)), first > 0 else { return nil }
        let lines = text.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline)
        let last = citation.components(separatedBy: "-L").last.flatMap(Int.init) ?? first
        guard first <= lines.count, last >= first, last <= lines.count else { return nil }
        let found = ns.range(of: passage, options: .literal, range: NSRange(lines[first - 1].startIndex..<lines[last - 1].endIndex, in: text))
        return found.location == NSNotFound ? nil : found
    }
}

public enum LocalLibraryOriginal {
    case pdf(PDFDocument, PDFSelection), text(String, NSRange)

    public static func read(_ hit: LocalFolderRAGHit, folders: [String]?) -> Self? {
        guard let url = hit.sourceURL?.standardizedFileURL, LocalFolderRAGIndex.isAllowedFile(url), let data = sourceBytes(url, folders: folders) else { return nil }
        if let index = hit.pageIndex {
            guard let pdf = PDFDocument(data: data), let page = pdf.page(at: index), let text = page.string,
                  let range = hit.sourceRange(in: text), let selection = page.selection(for: range) else { return nil }
            return .pdf(pdf, selection)
        }
        guard let text = String(data: data, encoding: .utf8), let range = hit.sourceRange(in: text) else { return nil }
        return .text(text, range)
    }

    fileprivate static func sourceBytes(_ url: URL, folders: [String]?) -> Data? {
        let fd = open(url.path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK); guard fd >= 0 else { return nil }
        let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true); defer { try? file.close() }
        var details = stat(), buffer = [CChar](repeating: 0, count: Int(MAXPATHLEN))
        guard fstat(fd, &details) == 0, details.st_mode & S_IFMT == S_IFREG, details.st_size > 0,
              details.st_size <= LocalFolderRAGIndex.maxFileBytes, fcntl(fd, F_GETPATH, &buffer) == 0 else { return nil }
        let canonicalActual = LocalFolderRAGIndex.canonicalPath(String(decoding: buffer.prefix(while: { $0 != 0 }).map(UInt8.init(bitPattern:)), as: UTF8.self))
        let parentCanonical = url.deletingLastPathComponent().resolvingSymlinksInPath().standardizedFileURL.path
        let expected = URL(filePath: parentCanonical).appending(path: url.lastPathComponent).standardizedFileURL.path
        guard canonicalActual == expected, folders?.contains(where: {
            let root = LocalFolderRAGIndex.canonicalPath($0); return canonicalActual.hasPrefix(root == "/" ? root : root + "/")
        }) ?? true, let bytes = try? file.read(upToCount: LocalFolderRAGIndex.maxFileBytes + 1), bytes.count == details.st_size else { return nil }
        return bytes
    }
}

public struct LocalLibraryDocument: Sendable {
    public let sourceURL: URL, relativePath: String
    public fileprivate(set) var passages: [LocalFolderRAGHit]
}

public struct LocalFolderRAGStats: Equatable, Sendable {
    public let fileCount: Int, chunkCount: Int, databaseBytes: Int64, lastIndexedAt: Date?
    public static let empty = LocalFolderRAGStats(fileCount: 0, chunkCount: 0, databaseBytes: 0, lastIndexedAt: nil)
    public init(fileCount: Int, chunkCount: Int, databaseBytes: Int64, lastIndexedAt: Date?) {
        self.fileCount = fileCount; self.chunkCount = chunkCount; self.databaseBytes = databaseBytes; self.lastIndexedAt = lastIndexedAt
    }
}

public enum LocalFolderAccessStatus: Equatable, Sendable { case readable, missing, notDirectory, permissionDenied(String) }

public struct LocalFolderRAGIndexReport: Equatable, Sendable {
    public let stats: LocalFolderRAGStats, missingFolders: [String], unreadableFolders: [String], unreadableFiles: [String], skippedUnsupportedFiles: Int
    public static let empty = LocalFolderRAGIndexReport(stats: .empty, missingFolders: [], unreadableFolders: [], unreadableFiles: [], skippedUnsupportedFiles: 0)
    public var hasAccessIssues: Bool { !missingFolders.isEmpty || !unreadableFolders.isEmpty || !unreadableFiles.isEmpty }
}

/// Persistent, owner-only on-device SQLite FTS5 + BM25 + Apple `NaturalLanguage` hybrid RAG index.
public final class LocalFolderRAGIndex: @unchecked Sendable {
    public static let shared = LocalFolderRAGIndex()
    public static var defaultDatabaseURL: URL { Places.support.appending(path: "rag", directoryHint: .isDirectory).appending(path: "index.sqlite") }

    private static let excludedDirectories: Set<String> = [
        ".git", ".hg", ".svn", ".obsidian", ".trash", "node_modules", ".build", "build", "DerivedData", "target", "_build", "deps", ".venv", "venv", "__pycache__", ".next", ".nuxt", "dist", "Pods", ".swiftpm", ".cache", ".gradle", "vendor",
    ]
    private static let secretExtensions: Set<String> = ["pem", "key", "p12", "pfx", "jks", "keystore", "cloakvault", "secret", "gpg", "asc", "kdbx", "age", "env"]
    private static let secretFilenames: Set<String> = [
        ".env", "id_rsa", "id_ed25519", "id_ecdsa", "id_dsa", ".netrc", ".npmrc", ".pypirc", "credentials", "credentials.json", "secrets.json", "secrets.yaml", "secrets.yml", "master.key", "auth.json", "token.json",
    ]
    private static let indexableTextExtensions: Set<String> = [
        "md", "markdown", "txt", "rst", "adoc", "org", "swift", "rs", "go", "py", "ts", "tsx", "js", "jsx", "mjs", "cjs", "ex", "exs", "erl", "hrl", "rb", "java", "kt", "kts", "scala", "c", "h", "cc", "cpp", "hpp", "m", "mm", "zig", "sol", "vy", "tla", "json", "yaml", "yml", "toml", "ini", "cfg", "sql", "graphql", "proto", "html", "css", "scss", "xml", "csv", "tsv", "sh", "zsh", "bash", "makefile",
    ]
    private static let stopWords: Set<String> = [
        "the", "and", "for", "with", "that", "this", "from", "have", "what", "when", "where", "which", "who", "whom", "whose", "why", "how", "into", "onto", "about", "your", "you", "are", "was", "were", "will", "would", "could", "should", "can", "does", "did", "not", "but", "all", "any", "some", "more", "most", "out", "use",
    ]

    fileprivate static let maxFileBytes = 2 * 1024 * 1024
    private static let maxFilesPerFolder = 4_000, maxChunksPerFile = 64, targetChunkChars = 1_100, overlapLines = 3
    private static let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)

    private let databaseURL: URL, lock = NSLock()
    private var db: OpaquePointer?
    private let embedding = NLEmbedding.sentenceEmbedding(for: .english)

    public static func isCurrent(hit: LocalFolderRAGHit) -> Bool { LocalLibraryOriginal.read(hit, folders: nil) != nil }
    public init(databaseURL: URL = LocalFolderRAGIndex.defaultDatabaseURL) { self.databaseURL = databaseURL }
    deinit { if let db { sqlite3_close_v2(db) } }

    public static func isAllowedFile(_ url: URL) -> Bool {
        let lower = url.lastPathComponent.lowercased(), ext = url.pathExtension.lowercased()
        if lower.hasPrefix(".") || lower == "env" || lower.contains(".env.") || secretFilenames.contains(lower) || secretExtensions.contains(ext) { return false }
        if lower.contains("secret") && ["json", "yaml", "yml", "txt"].contains(ext) { return false }
        return ext == "pdf" || indexableTextExtensions.contains(ext) || (ext.isEmpty && ["readme", "license", "makefile", "dockerfile", "changelog"].contains(lower))
    }

    public static func canonicalPath(_ path: String) -> String {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? "" : URL(filePath: trimmed).resolvingSymlinksInPath().standardizedFileURL.path
    }

    public static func probeFolderAccess(_ path: String) -> LocalFolderAccessStatus {
        let canonical = canonicalPath(path); guard !canonical.isEmpty else { return .missing }
        var isDir: ObjCBool = false
        guard FileManager.default.fileExists(atPath: canonical, isDirectory: &isDir) else { return .missing }
        guard isDir.boolValue else { return .notDirectory }
        do { _ = try FileManager.default.contentsOfDirectory(atPath: canonical); return .readable } catch { return .permissionDenied(error.localizedDescription) }
    }

    public func indexReport(folders: [String]) -> LocalFolderRAGIndexReport { refreshReport(folders: folders, replacingScope: true, check: {}) }
    @discardableResult public func index(folders: [String]) -> LocalFolderRAGStats { refreshReport(folders: folders, replacingScope: true, check: {}).stats }

    private func refreshReport(folders: [String], replacingScope: Bool, check: () throws -> Void) rethrows -> LocalFolderRAGIndexReport {
        let normalizedRoots = Self.normalizeFolders(folders)
        return try lock.withLock {
            try check(); guard ensureOpenLocked() else { return .empty }
            let now = Date.now.timeIntervalSince1970, existingMeta = loadFileMetadataLocked(), fm = FileManager.default
            var seenPaths: Set<String> = [], missing: [String] = [], unreadableDirs: [String] = [], unreadableFiles: [String] = [], skipped = 0
            let keys: Set<URLResourceKey> = [.isRegularFileKey, .isDirectoryKey, .isSymbolicLinkKey, .fileSizeKey, .contentModificationDateKey]
            for rootPath in normalizedRoots {
                switch Self.probeFolderAccess(rootPath) {
                case .missing, .notDirectory: missing.append(rootPath); continue
                case .permissionDenied: unreadableDirs.append(rootPath); continue
                case .readable: break
                }
                let rootURL = URL(filePath: rootPath, directoryHint: .isDirectory), rootName = rootURL.lastPathComponent
                guard let en = fm.enumerator(at: rootURL, includingPropertiesForKeys: Array(keys), options: [.skipsHiddenFiles, .skipsPackageDescendants],
                                             errorHandler: { url, _ in unreadableFiles.append(url.lastPathComponent); return true })
                else { unreadableDirs.append(rootPath); continue }
                var scanned = 0
                for case let fileURL as URL in en {
                    try check()
                    guard let vals = try? fileURL.resourceValues(forKeys: keys), vals.isSymbolicLink != true else { continue }
                    if vals.isDirectory == true { if Self.excludedDirectories.contains(fileURL.lastPathComponent) { en.skipDescendants() }; continue }
                    guard vals.isRegularFile == true else { continue }
                    guard Self.isAllowedFile(fileURL) else { skipped += 1; continue }
                    guard fm.isReadableFile(atPath: fileURL.path) else { unreadableFiles.append(fileURL.lastPathComponent); continue }
                    let fileSize = Int64(vals.fileSize ?? 0)
                    guard fileSize > 0 && fileSize <= Int64(Self.maxFileBytes) else { if fileSize > Int64(Self.maxFileBytes) { skipped += 1 }; continue }
                    scanned += 1; if scanned > Self.maxFilesPerFolder { break }
                    let fullPath = Self.canonicalPath(fileURL.path), mtime = vals.contentModificationDate?.timeIntervalSince1970 ?? 0
                    seenPaths.insert(fullPath)
                    if let cached = existingMeta[fullPath], abs(cached.mtime - mtime) < 0.001, cached.size == fileSize { continue }
                    let relSuffix = fullPath.hasPrefix(rootPath + "/") ? String(fullPath.dropFirst(rootPath.count + 1)) : fileURL.lastPathComponent
                    let chunks = Self.extractChunks(from: fileURL, folder: rootPath); try check()
                    replaceFileLocked(path: fullPath, rootPath: rootPath, relativePath: "\(rootName)/\(relSuffix)", mtime: mtime, size: fileSize, chunks: chunks)
                }
            }
            for path in existingMeta.keys where !seenPaths.contains(path) && (replacingScope || normalizedRoots.contains(where: { path.hasPrefix($0 + "/") })) { deleteFileLocked(path: path) }
            setMetaLocked(key: "last_indexed_at", value: String(now))
            return LocalFolderRAGIndexReport(stats: readStatsLocked(), missingFolders: missing, unreadableFolders: unreadableDirs, unreadableFiles: unreadableFiles, skippedUnsupportedFiles: skipped)
        }
    }

    public func search(
        query: String, folders: [String], limit: Int = 6, maxTotalCharacters: Int = 6_000,
        refreshIndex: Bool = true, includeWikilinkNeighbors: Bool = true
    ) -> [LocalFolderRAGHit] {
        let roots = Self.normalizeFolders(folders), terms = Self.extractQueryTerms(from: query)
        guard !roots.isEmpty, limit > 0, maxTotalCharacters > 0, !terms.isEmpty else { return [] }
        if refreshIndex { _ = refreshReport(folders: roots, replacingScope: false, check: {}) }
        let candidates: [Candidate] = lock.withLock {
            guard ensureOpenLocked() else { return [] }
            let cap = max(limit * 4, 24), exact = queryFTSLocked(terms: terms, roots: roots, candidateLimit: cap)
            guard terms.count >= 2, let qVec = vector(for: query) else { return exact }
            var combined = Dictionary(uniqueKeysWithValues: exact.map { ($0.id, $0) })
            for var c in queryVectorsLocked(qVec, roots: roots, limit: cap) { c.bm25 = combined[c.id]?.bm25 ?? 0; combined[c.id] = c }
            return Array(combined.values)
        }
        guard !candidates.isEmpty else { return [] }
        let scored: [(hit: LocalFolderRAGHit, raw: String)] = candidates.map { item in
            let lowerPath = item.relativePath.lowercased(), pathBoost = terms.reduce(0.0) { $0 + (lowerPath.contains($1) ? 0.9 : 0) }
            var metaBoost = 0.0
            if lowerPath.hasSuffix(".md") || lowerPath.hasSuffix(".markdown") {
                let meta = MarkdownNoteMetadata.parse(from: item.content)
                let tokens = ([meta.title].compactMap { $0 } + meta.aliases + meta.tags).map { $0.lowercased() }
                for t in terms where tokens.contains(where: { $0.contains(t) }) { metaBoost += 0.75 }
            }
            let hit = LocalFolderRAGHit(
                relativePath: item.relativePath, citation: item.citation, snippet: Self.makeFocusedSnippet(from: item.content, terms: terms, maxLength: 950),
                score: max(0.05, -item.bm25) + Double(item.similarity) * 2.5 + pathBoost + metaBoost, sourceURL: URL(filePath: item.path), passage: item.content)
            return (hit, item.content)
        }.sorted { abs($0.hit.score - $1.hit.score) > 0.0001 ? $0.hit.score > $1.hit.score : $0.hit.id < $1.hit.id }

        var selected: [LocalFolderRAGHit] = [], seenFiles: Set<String> = [], wikilinks: [String] = [], seenTargets: Set<String> = [], used = 0
        for entry in scored.prefix(limit) {
            let cost = entry.hit.formattedHeader.count + entry.hit.snippet.count + 24
            if used + cost > maxTotalCharacters, !selected.isEmpty { break }
            selected.append(entry.hit); let lp = entry.hit.relativePath.lowercased(); seenFiles.insert(lp); used += cost
            if includeWikilinkNeighbors, lp.hasSuffix(".md") || lp.hasSuffix(".markdown") {
                for link in MarkdownNoteMetadata.parse(from: entry.raw).wikilinks where seenTargets.insert(link.lowercased()).inserted { wikilinks.append(link) }
            }
        }
        if includeWikilinkNeighbors, !wikilinks.isEmpty, selected.count < limit {
            let baseScore = max(0.05, (selected.last?.score ?? 0.5) * 0.65)
            let neighbors: [Candidate] = lock.withLock { ensureOpenLocked() ? wikilinks.prefix(4).compactMap { queryLinkedMarkdownNoteLocked(targetName: $0, roots: roots) } : [] }
            for n in neighbors where selected.count < limit && !seenFiles.contains(n.relativePath.lowercased()) {
                let hit = LocalFolderRAGHit(relativePath: n.relativePath, citation: n.citation, snippet: Self.makeFocusedSnippet(from: n.content, terms: terms, maxLength: 750),
                                            score: baseScore, sourceURL: URL(filePath: n.path), passage: n.content)
                let cost = hit.formattedHeader.count + hit.snippet.count + 24; if used + cost > maxTotalCharacters { break }
                selected.append(hit); seenFiles.insert(n.relativePath.lowercased()); used += cost
            }
        }
        return selected
    }

    public func stats() -> LocalFolderRAGStats { lock.withLock { FileManager.default.fileExists(atPath: databaseURL.path) && ensureOpenLocked() ? readStatsLocked() : .empty } }

    public func clear() {
        lock.withLock {
            if let db { sqlite3_close_v2(db); self.db = nil }
            for suffix in ["", "-wal", "-shm"] { try? FileManager.default.removeItem(atPath: databaseURL.path + suffix) }
        }
    }

    public func documents(folders: [String]) -> [LocalLibraryDocument] { documents(folders: folders, check: {}) }

    public func documents(folders: [String], check: () throws -> Void) rethrows -> [LocalLibraryDocument] {
        let roots = Self.normalizeFolders(folders); guard !roots.isEmpty else { return [] }
        _ = try refreshReport(folders: roots, replacingScope: false, check: check)
        return try lock.withLock {
            try check(); guard ensureOpenLocked() else { return [] }
            let sql = "SELECT f.path, f.relative_path, c.citation, c.content FROM indexed_files AS f LEFT JOIN chunks AS c ON f.path = c.path WHERE \(Self.scope("f.path", roots)) ORDER BY f.path, c.id"
            return try withStmt(sql) { stmt in
                bindTexts(stmt, roots)
                var docs: [LocalLibraryDocument] = []
                while sqlite3_step(stmt) == SQLITE_ROW {
                    try check()
                    let url = URL(filePath: colStr(stmt, 0)), rel = colStr(stmt, 1)
                    if docs.last?.sourceURL != url { docs.append(LocalLibraryDocument(sourceURL: url, relativePath: rel, passages: [])) }
                    if let cite = sqlite3_column_text(stmt, 2), let txt = sqlite3_column_text(stmt, 3) {
                        docs[docs.count - 1].passages.append(LocalFolderRAGHit(relativePath: rel, citation: String(cString: cite), snippet: String(cString: txt), score: 0, sourceURL: url))
                    }
                }
                return docs
            } ?? []
        }
    }

    // MARK: - Chunk Extraction

    private struct Chunk { let citation: String, content: String }

    private static func extractChunks(from url: URL, folder: String) -> [Chunk] {
        guard let data = LocalLibraryOriginal.sourceBytes(url.standardizedFileURL, folders: [folder]) else { return [] }
        if url.pathExtension.lowercased() == "pdf" { return extractPDFChunks(from: data) }
        guard !data.prefix(4096).contains(0), let text = String(data: data, encoding: .utf8) else { return [] }
        return chunkTextByLines(text)
    }

    private static func extractPDFChunks(from data: Data) -> [Chunk] {
        guard let doc = PDFDocument(data: data), doc.pageCount > 0 else { return [] }
        return (0..<doc.pageCount).flatMap { idx -> [Chunk] in
            guard let raw = doc.page(at: idx)?.string else { return [] }
            let passages = pdfPassageRanges(raw)
            return passages.enumerated().map { part, range in
                Chunk(citation: passages.count == 1 ? "p.\(idx + 1)" : "p.\(idx + 1) · passage \(part + 1)",
                      content: raw[range].trimmingCharacters(in: .whitespacesAndNewlines))
            }
        }
    }

    fileprivate static func pdfPassageRanges(_ raw: String) -> [Range<String.Index>] {
        var passages: [Range<String.Index>] = [], start = raw.startIndex
        while start < raw.endIndex {
            var end = raw.index(start, offsetBy: targetChunkChars, limitedBy: raw.endIndex) ?? raw.endIndex
            if end < raw.endIndex, let b = raw[raw.index(end, offsetBy: -200)..<end].lastIndex(where: \.isWhitespace) { end = b }
            if !raw[start..<end].trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { passages.append(start..<end) }
            if end == raw.endIndex { break }
            start = raw.index(end, offsetBy: -100)
        }
        return passages
    }

    private static func chunkTextByLines(_ text: String) -> [Chunk] {
        let lines = text.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline)
        guard !lines.isEmpty else { return [] }
        var chunks: [Chunk] = [], idx = 0
        while idx < lines.count && chunks.count < maxChunksPerFile {
            let startLine = idx + 1; var length = 0, endIdx = idx
            while endIdx < lines.count {
                if endIdx > idx && length + lines[endIdx].count + 1 > targetChunkChars { break }
                length += lines[endIdx].count + 1; endIdx += 1
            }
            let trimmed = text[lines[idx].startIndex..<lines[endIdx - 1].endIndex].trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { let endLine = max(startLine, endIdx); chunks.append(Chunk(citation: startLine == endLine ? "L\(startLine)" : "L\(startLine)-L\(endLine)", content: trimmed)) }
            if endIdx >= lines.count { break }
            idx = max(idx + 1, endIdx - overlapLines)
        }
        return chunks
    }

    // MARK: - SQLite Internals

    private func ensureOpenLocked() -> Bool {
        if db != nil { return true }
        do { try PrivateJSONDirectory.prepare(databaseURL.deletingLastPathComponent()) } catch { return false }
        var handle: OpaquePointer?
        guard sqlite3_open_v2(databaseURL.path, &handle, SQLITE_OPEN_CREATE | SQLITE_OPEN_READWRITE | SQLITE_OPEN_FULLMUTEX, nil) == SQLITE_OK, let handle else {
            if let handle { sqlite3_close_v2(handle) }; return false
        }
        try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: databaseURL.path)
        db = handle
        let schema = """
        PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;
        CREATE TABLE IF NOT EXISTS indexed_files (path TEXT PRIMARY KEY, root_path TEXT NOT NULL, relative_path TEXT NOT NULL, mtime REAL NOT NULL, size INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS chunks (id INTEGER PRIMARY KEY AUTOINCREMENT, path TEXT NOT NULL, root_path TEXT NOT NULL, relative_path TEXT NOT NULL, citation TEXT NOT NULL, content TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS idx_chunks_path ON chunks(path); CREATE INDEX IF NOT EXISTS idx_chunks_root ON chunks(root_path);
        CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(relative_path, content, content='chunks', content_rowid='id', tokenize='unicode61 tokenchars _');
        CREATE TABLE IF NOT EXISTS rag_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
        """
        guard sqlite3_exec(handle, schema, nil, nil, nil) == SQLITE_OK else { sqlite3_close_v2(handle); db = nil; return false }
        if scalarIntLocked("PRAGMA user_version") == 0 {
            guard sqlite3_exec(handle, "BEGIN IMMEDIATE; ALTER TABLE chunks ADD COLUMN embedding BLOB; UPDATE indexed_files SET mtime = -1; PRAGMA user_version = 1; COMMIT;", nil, nil, nil) == SQLITE_OK else {
                sqlite3_exec(handle, "ROLLBACK", nil, nil, nil); sqlite3_close_v2(handle); db = nil; return false
            }
        }
        if let rev = embedding.map({ Int($0.revision) }), scalarIntLocked("SELECT CAST(value AS INTEGER) FROM rag_meta WHERE key='embedding_revision'") != rev {
            sqlite3_exec(handle, "UPDATE indexed_files SET mtime=-1", nil, nil, nil); setMetaLocked(key: "embedding_revision", value: String(rev))
        }
        return true
    }

    private func withStmt<T>(_ sql: String, _ body: (OpaquePointer) throws -> T) rethrows -> T? {
        guard let db else { return nil }; var stmt: OpaquePointer?; defer { sqlite3_finalize(stmt) }
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK, let stmt else { return nil }
        return try body(stmt)
    }

    private func colStr(_ stmt: OpaquePointer, _ idx: Int32) -> String { sqlite3_column_text(stmt, idx).map { String(cString: $0) } ?? "" }
    private func bindText(_ stmt: OpaquePointer?, index: Int32, value: String) { _ = value.withCString { sqlite3_bind_text(stmt, index, $0, -1, Self.transient) } }
    private func bindTexts(_ stmt: OpaquePointer?, start: Int32 = 1, _ values: [String]) { for (i, v) in values.enumerated() { bindText(stmt, index: start + Int32(i), value: v) } }

    private func loadFileMetadataLocked() -> [String: (mtime: Double, size: Int64)] {
        withStmt("SELECT path, mtime, size FROM indexed_files") { stmt in
            var out: [String: (Double, Int64)] = [:]
            while sqlite3_step(stmt) == SQLITE_ROW {
                if let cPath = sqlite3_column_text(stmt, 0) { out[String(cString: cPath)] = (sqlite3_column_double(stmt, 1), sqlite3_column_int64(stmt, 2)) }
            }
            return out
        } ?? [:]
    }

    private func deleteFileLocked(path: String) {
        guard let db else { return }
        _ = sqlite3_exec(db, "BEGIN IMMEDIATE", nil, nil, nil); deleteChunksForPathLocked(path: path)
        _ = withStmt("DELETE FROM indexed_files WHERE path = ?") { bindText($0, index: 1, value: path); sqlite3_step($0) }
        _ = sqlite3_exec(db, "COMMIT", nil, nil, nil)
    }

    private func replaceFileLocked(path: String, rootPath: String, relativePath: String, mtime: Double, size: Int64, chunks: [Chunk]) {
        guard let db else { return }
        _ = sqlite3_exec(db, "BEGIN IMMEDIATE", nil, nil, nil); deleteChunksForPathLocked(path: path)
        _ = withStmt("INSERT OR REPLACE INTO indexed_files(path, root_path, relative_path, mtime, size) VALUES (?, ?, ?, ?, ?)") { stmt in
            bindTexts(stmt, [path, rootPath, relativePath]); sqlite3_bind_double(stmt, 4, mtime); sqlite3_bind_int64(stmt, 5, size); sqlite3_step(stmt)
        }
        _ = withStmt("INSERT INTO chunks(path, root_path, relative_path, citation, content, embedding) VALUES (?, ?, ?, ?, ?, ?)") { chunkStmt in
            _ = withStmt("INSERT INTO chunks_fts(rowid, relative_path, content) VALUES (?, ?, ?)") { ftsStmt in
                for chunk in chunks {
                    sqlite3_reset(chunkStmt); sqlite3_clear_bindings(chunkStmt)
                    bindTexts(chunkStmt, [path, rootPath, relativePath, chunk.citation, chunk.content])
                    if let emb = vector(for: chunk.content) { _ = emb.withUnsafeBytes { sqlite3_bind_blob(chunkStmt, 6, $0.baseAddress, Int32($0.count), Self.transient) } }
                    if sqlite3_step(chunkStmt) == SQLITE_DONE {
                        sqlite3_reset(ftsStmt); sqlite3_clear_bindings(ftsStmt)
                        sqlite3_bind_int64(ftsStmt, 1, sqlite3_last_insert_rowid(db)); bindTexts(ftsStmt, start: 2, [relativePath, chunk.content]); sqlite3_step(ftsStmt)
                    }
                }
            }
        }
        _ = sqlite3_exec(db, "COMMIT", nil, nil, nil)
    }

    private func deleteChunksForPathLocked(path: String) {
        _ = withStmt("SELECT id, relative_path, content FROM chunks WHERE path = ?") { sel in
            _ = withStmt("INSERT INTO chunks_fts(chunks_fts, rowid, relative_path, content) VALUES('delete', ?, ?, ?)") { del in
                bindText(sel, index: 1, value: path)
                while sqlite3_step(sel) == SQLITE_ROW {
                    sqlite3_reset(del); sqlite3_clear_bindings(del); sqlite3_bind_int64(del, 1, sqlite3_column_int64(sel, 0))
                    bindTexts(del, start: 2, [colStr(sel, 1), colStr(sel, 2)]); sqlite3_step(del)
                }
            }
        }
        _ = withStmt("DELETE FROM chunks WHERE path = ?") { bindText($0, index: 1, value: path); sqlite3_step($0) }
    }

    private struct Candidate {
        let id: Int64, path: String, relativePath: String, citation: String, content: String; var similarity: Float, bm25: Double
        init(_ s: OpaquePointer?, similarity: Float = 0, bm25: Double = 0) {
            id = sqlite3_column_int64(s, 0); path = String(cString: sqlite3_column_text(s, 1)); relativePath = String(cString: sqlite3_column_text(s, 2))
            citation = String(cString: sqlite3_column_text(s, 3)); content = String(cString: sqlite3_column_text(s, 4))
            self.similarity = similarity; self.bm25 = bm25
        }
    }

    private func vector(for text: String) -> [Float]? {
        guard let values = embedding?.vector(for: String(text.prefix(Self.targetChunkChars))) else { return nil }
        let norm = sqrt(vDSP.sumOfSquares(values))
        return norm.isFinite && norm > 0 ? values.map { Float($0 / norm) } : nil
    }

    private func queryVectorsLocked(_ query: [Float], roots: [String], limit: Int) -> [Candidate] {
        let sql = "SELECT id, path, relative_path, citation, content, embedding FROM chunks WHERE \(Self.scope("path", roots)) AND embedding IS NOT NULL"
        return withStmt(sql) { stmt in
            bindTexts(stmt, roots); var best: [Candidate] = []
            while sqlite3_step(stmt) == SQLITE_ROW {
                guard sqlite3_column_bytes(stmt, 5) == query.count * MemoryLayout<Float>.stride, let blob = sqlite3_column_blob(stmt, 5) else { continue }
                var sim: Float = 0; vDSP_dotpr(query, 1, blob.assumingMemoryBound(to: Float.self), 1, &sim, vDSP_Length(query.count))
                guard sim >= 0.50, best.count < limit || sim > best[best.count - 1].similarity else { continue }
                best.insert(Candidate(stmt, similarity: sim), at: best.firstIndex { $0.similarity < sim } ?? best.endIndex)
                if best.count > limit { best.removeLast() }
            }
            return best
        } ?? []
    }

    private func queryFTSLocked(terms: [String], roots: [String], candidateLimit: Int) -> [Candidate] {
        guard !roots.isEmpty else { return [] }
        let matchExpr = terms.map { "\"\($0.replacingOccurrences(of: "\"", with: ""))\"" }.joined(separator: " OR ")
        let sql = "SELECT c.id, c.path, c.relative_path, c.citation, c.content, bm25(chunks_fts, 3.0, 1.0) AS rank FROM chunks_fts JOIN chunks c ON c.id = chunks_fts.rowid WHERE chunks_fts MATCH ? AND \(Self.scope("c.path", roots)) ORDER BY rank LIMIT ?"
        return withStmt(sql) { stmt in
            bindText(stmt, index: 1, value: matchExpr); bindTexts(stmt, start: 2, roots); sqlite3_bind_int(stmt, Int32(2 + roots.count), Int32(candidateLimit))
            var out: [Candidate] = []; while sqlite3_step(stmt) == SQLITE_ROW { out.append(Candidate(stmt, bm25: sqlite3_column_double(stmt, 5))) }; return out
        } ?? []
    }

    private func queryLinkedMarkdownNoteLocked(targetName: String, roots: [String]) -> Candidate? {
        let cleaned = targetName.trimmingCharacters(in: .whitespacesAndNewlines); guard !roots.isEmpty, !cleaned.isEmpty else { return nil }
        let stem = (cleaned.lowercased().hasSuffix(".md") ? String(cleaned.dropLast(3)) : cleaned).lowercased()
        let esc = stem.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "%", with: "\\%").replacingOccurrences(of: "_", with: "\\_")
        let sql = "SELECT id, path, relative_path, citation, content FROM chunks WHERE \(Self.scope("path", roots)) AND (lower(relative_path) LIKE ? ESCAPE '\\' OR lower(relative_path) = ? OR lower(relative_path) LIKE ? ESCAPE '\\') ORDER BY id ASC LIMIT 1"
        return withStmt(sql) { stmt in
            bindTexts(stmt, roots); bindTexts(stmt, start: Int32(1 + roots.count), ["%/\(esc).md", "\(stem).md", "%/\(esc).markdown"])
            return sqlite3_step(stmt) == SQLITE_ROW ? Candidate(stmt) : nil
        } ?? nil
    }

    private static func scope(_ column: String, _ roots: [String]) -> String {
        "(" + Array(repeating: "instr(\(column), rtrim(?, '/') || '/') = 1", count: roots.count).joined(separator: " OR ") + ")"
    }

    private func setMetaLocked(key: String, value: String) { _ = withStmt("INSERT OR REPLACE INTO rag_meta(key, value) VALUES (?, ?)") { bindTexts($0, [key, value]); sqlite3_step($0) } }
    private func scalarIntLocked(_ sql: String) -> Int { withStmt(sql) { sqlite3_step($0) == SQLITE_ROW ? Int(sqlite3_column_int64($0, 0)) : 0 } ?? 0 }

    private func readStatsLocked() -> LocalFolderRAGStats {
        guard db != nil else { return .empty }
        let lastDate: Date? = withStmt("SELECT value FROM rag_meta WHERE key = 'last_indexed_at'") { stmt in
            sqlite3_step(stmt) == SQLITE_ROW ? Double(colStr(stmt, 0)).flatMap { $0 > 0 ? Date(timeIntervalSince1970: $0) : nil } : nil
        } ?? nil
        let bytes = ["", "-wal", "-shm"].reduce(Int64(0)) { $0 + (((try? FileManager.default.attributesOfItem(atPath: databaseURL.path + $1))?[.size] as? NSNumber)?.int64Value ?? 0) }
        return LocalFolderRAGStats(fileCount: scalarIntLocked("SELECT COUNT(*) FROM indexed_files"), chunkCount: scalarIntLocked("SELECT COUNT(*) FROM chunks"), databaseBytes: bytes, lastIndexedAt: lastDate)
    }

    private static func normalizeFolders(_ folders: [String]) -> [String] {
        var seen: Set<String> = []; return folders.map(canonicalPath).filter { !$0.isEmpty && seen.insert($0).inserted }
    }

    private static func extractQueryTerms(from query: String) -> [String] {
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "_")); var unique: [String] = []
        for tok in query.lowercased().components(separatedBy: allowed.inverted) where tok.count >= 2 && !stopWords.contains(tok) {
            if !unique.contains(tok) { unique.append(tok) }; if unique.count >= 12 { break }
        }
        return unique
    }

    private static func makeFocusedSnippet(from content: String, terms: [String], maxLength: Int) -> String {
        let trimmed = content.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count > maxLength else { return trimmed }
        let lower = trimmed.lowercased(), firstRange = terms.compactMap { lower.range(of: $0) }.min { $0.lowerBound < $1.lowerBound }
        return ApprovedFolderSearch.makeSnippet(from: trimmed, lowerContent: lower, around: firstRange, maxLength: maxLength)
    }
}

public final class LocalFolderRAGWatcher: @unchecked Sendable {
    private let index: LocalFolderRAGIndex, debounceSeconds: Double
    private let queue = DispatchQueue(label: "sh.regents.cloak.rag-watcher", qos: .utility), lock = NSLock()
    private var stream: FSEventStreamRef?, watchedFolders: [String] = [], pendingWorkItem: DispatchWorkItem?, onReindexed: (@Sendable (LocalFolderRAGStats) -> Void)?

    public init(index: LocalFolderRAGIndex = .shared, debounceSeconds: Double = 0.6) { self.index = index; self.debounceSeconds = max(0.05, debounceSeconds) }
    deinit { stop() }

    public func watch(folders: [String], onReindexed: (@Sendable (LocalFolderRAGStats) -> Void)? = nil) {
        let normalized = Array(Set(folders.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.map { URL(filePath: $0).standardizedFileURL.path })).sorted()
        lock.withLock {
            self.onReindexed = onReindexed
            if normalized == watchedFolders && (stream != nil || normalized.isEmpty) { return }
            stopLocked(); watchedFolders = normalized; guard !normalized.isEmpty else { return }
            var ctx = FSEventStreamContext(version: 0, info: Unmanaged.passUnretained(self).toOpaque(), retain: nil, release: nil, copyDescription: nil)
            let flags = FSEventStreamCreateFlags(kFSEventStreamCreateFlagUseCFTypes | kFSEventStreamCreateFlagFileEvents | kFSEventStreamCreateFlagNoDefer)
            guard let created = FSEventStreamCreate(
                kCFAllocatorDefault, { _, info, _, _, _, _ in info.map { Unmanaged<LocalFolderRAGWatcher>.fromOpaque($0).takeUnretainedValue().scheduleIncrementalReindex() } },
                &ctx, normalized as CFArray, FSEventStreamEventId(kFSEventStreamEventIdSinceNow), 0.25, flags) else { return }
            FSEventStreamSetDispatchQueue(created, queue); FSEventStreamStart(created); stream = created
        }
    }

    public func stop() { lock.withLock { stopLocked(); watchedFolders = []; onReindexed = nil } }
    private func stopLocked() {
        pendingWorkItem?.cancel(); pendingWorkItem = nil
        if let stream { FSEventStreamStop(stream); FSEventStreamInvalidate(stream); FSEventStreamRelease(stream); self.stream = nil }
    }

    private func scheduleIncrementalReindex() {
        let item: DispatchWorkItem = lock.withLock {
            pendingWorkItem?.cancel(); let folders = watchedFolders, cb = onReindexed
            let work = DispatchWorkItem { [weak self] in guard let self, !folders.isEmpty else { return }; cb?(self.index.index(folders: folders)) }
            pendingWorkItem = work; return work
        }
        queue.asyncAfter(deadline: .now() + debounceSeconds, execute: item)
    }
}
