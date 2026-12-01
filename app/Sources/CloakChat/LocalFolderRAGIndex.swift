import CloakControl
import Foundation
import NaturalLanguage
import PDFKit
import SQLite3

/// A single line-cited or page-cited match returned by `LocalFolderRAGIndex`.
public struct LocalFolderRAGHit: Equatable, Sendable, Identifiable {
    public var id: String { "\(relativePath)#\(citation)" }
    public let relativePath: String
    /// Exact line range (`L42-L78`) or PDF page (`p.3`) citation.
    public let citation: String
    public let snippet: String
    public let score: Double

    public init(relativePath: String, citation: String, snippet: String, score: Double) {
        self.relativePath = relativePath
        self.citation = citation
        self.snippet = snippet
        self.score = score
    }

    public var formattedHeader: String {
        citation.isEmpty ? relativePath : "\(relativePath) (\(citation))"
    }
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
        ".git", ".hg", ".svn", "node_modules", ".build", "build", "DerivedData",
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

    private static let maxFileBytes = 2 * 1024 * 1024
    private static let maxFilesPerFolder = 4_000
    private static let maxChunksPerFile = 64
    private static let targetChunkChars = 1_100
    private static let overlapLines = 3

    private let databaseURL: URL
    private let lock = NSLock()
    private var db: OpaquePointer?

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

    /// Incrementally indexes every approved folder and prunes removed files/folders.
    @discardableResult
    public func index(folders: [String]) -> LocalFolderRAGStats {
        let normalizedRoots = Self.normalizeFolders(folders)
        return lock.withLock {
            guard ensureOpenLocked() else { return .empty }
            let now = Date.now.timeIntervalSince1970
            let existingMeta = loadFileMetadataLocked()
            var seenPaths: Set<String> = []

            let fm = FileManager.default
            for rootPath in normalizedRoots {
                let rootURL = URL(filePath: rootPath, directoryHint: .isDirectory)
                guard fm.fileExists(atPath: rootURL.path) else { continue }
                let rootName = rootURL.lastPathComponent
                let keys: Set<URLResourceKey> = [.isRegularFileKey, .isDirectoryKey, .isSymbolicLinkKey, .fileSizeKey, .contentModificationDateKey]
                guard let enumerator = fm.enumerator(
                    at: rootURL,
                    includingPropertiesForKeys: Array(keys),
                    options: [.skipsHiddenFiles, .skipsPackageDescendants]
                ) else { continue }

                var scannedInRoot = 0
                for case let fileURL as URL in enumerator {
                    guard let vals = try? fileURL.resourceValues(forKeys: keys) else { continue }
                    if vals.isSymbolicLink == true { continue }
                    if vals.isDirectory == true {
                        if Self.excludedDirectories.contains(fileURL.lastPathComponent) {
                            enumerator.skipDescendants()
                        }
                        continue
                    }
                    guard vals.isRegularFile == true else { continue }
                    guard Self.isAllowedFile(fileURL) else { continue }
                    let fileSize = Int64(vals.fileSize ?? 0)
                    guard fileSize > 0 && fileSize <= Int64(Self.maxFileBytes) else { continue }

                    scannedInRoot += 1
                    if scannedInRoot > Self.maxFilesPerFolder { break }

                    let fullPath = fileURL.standardizedFileURL.path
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
                    let chunks = Self.extractChunks(from: fileURL)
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
            for path in existingMeta.keys where !seenPaths.contains(path) {
                deleteFileLocked(path: path)
            }
            setMetaLocked(key: "last_indexed_at", value: String(now))
            return readStatsLocked()
        }
    }

    /// Searches indexed approved folders using SQLite FTS5 BM25 plus optional
    /// Apple `NaturalLanguage` sentence-embedding semantic reranking.
    public func search(
        query: String,
        folders: [String],
        limit: Int = 6,
        maxTotalCharacters: Int = 6_000,
        refreshIndex: Bool = true
    ) -> [LocalFolderRAGHit] {
        let normalizedRoots = Self.normalizeFolders(folders)
        guard !normalizedRoots.isEmpty else { return [] }
        let terms = Self.extractQueryTerms(from: query)
        guard !terms.isEmpty else { return [] }

        if refreshIndex {
            _ = index(folders: normalizedRoots)
        }

        let candidates: [(relativePath: String, citation: String, content: String, bm25: Double)] = lock.withLock {
            guard ensureOpenLocked() else { return [] }
            return queryFTSLocked(terms: terms, roots: normalizedRoots, candidateLimit: max(limit * 4, 24))
        }
        guard !candidates.isEmpty else { return [] }

        // Hybrid semantic reranking via Apple's on-device NLEmbedding (when available).
        let embedding = NLEmbedding.sentenceEmbedding(for: .english)
        let queryText = query.trimmingCharacters(in: .whitespacesAndNewlines)

        let scored: [LocalFolderRAGHit] = candidates.map { item in
            // SQLite bm25() returns negative values where more negative == better match.
            let lexicalScore = max(0.05, -item.bm25)
            var semanticBoost = 0.0
            if let embedding, !queryText.isEmpty {
                let sample = String(item.content.prefix(450))
                let dist = embedding.distance(between: queryText, and: sample, distanceType: .cosine)
                if dist.isFinite && dist >= 0 && dist <= 2 {
                    let similarity = max(0.0, 1.0 - (dist / 2.0))
                    semanticBoost = similarity * 2.5
                }
            }
            let lowerPath = item.relativePath.lowercased()
            var pathBoost = 0.0
            for term in terms where lowerPath.contains(term) {
                pathBoost += 0.9
            }
            let snippet = Self.makeFocusedSnippet(from: item.content, terms: terms, maxLength: 950)
            return LocalFolderRAGHit(
                relativePath: item.relativePath,
                citation: item.citation,
                snippet: snippet,
                score: lexicalScore + semanticBoost + pathBoost
            )
        }.sorted { lhs, rhs in
            if abs(lhs.score - rhs.score) > 0.0001 { return lhs.score > rhs.score }
            return lhs.relativePath < rhs.relativePath
        }

        var selected: [LocalFolderRAGHit] = []
        var usedChars = 0
        for hit in scored.prefix(limit) {
            let cost = hit.formattedHeader.count + hit.snippet.count + 24
            if usedChars + cost > maxTotalCharacters, !selected.isEmpty { break }
            selected.append(hit)
            usedChars += cost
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

    private static func extractChunks(from url: URL) -> [Chunk] {
        if url.pathExtension.lowercased() == "pdf" {
            return extractPDFChunks(from: url)
        }
        guard let data = try? Data(contentsOf: url, options: .mappedIfSafe),
              !data.isEmpty,
              !data.prefix(4096).contains(0), // skip binary files containing NUL
              let text = String(data: data, encoding: .utf8)
        else { return [] }
        return chunkTextByLines(text)
    }

    private static func extractPDFChunks(from url: URL) -> [Chunk] {
        guard let doc = PDFDocument(url: url), doc.pageCount > 0 else { return [] }
        var out: [Chunk] = []
        let cap = min(doc.pageCount, maxChunksPerFile)
        for idx in 0..<cap {
            guard let raw = doc.page(at: idx)?.string else { continue }
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            out.append(Chunk(citation: "p.\(idx + 1)", content: String(trimmed.prefix(targetChunkChars * 2))))
        }
        return out
    }

    private static func chunkTextByLines(_ text: String) -> [Chunk] {
        let lines = text.components(separatedBy: .newlines)
        guard !lines.isEmpty else { return [] }
        var chunks: [Chunk] = []
        var idx = 0
        while idx < lines.count && chunks.count < maxChunksPerFile {
            let startLine = idx + 1
            var buffer = ""
            var endIdx = idx
            while endIdx < lines.count {
                let candidate = lines[endIdx]
                if !buffer.isEmpty && buffer.count + candidate.count + 1 > targetChunkChars {
                    break
                }
                if !buffer.isEmpty { buffer.append("\n") }
                buffer.append(candidate)
                endIdx += 1
            }
            if endIdx == idx {
                buffer = String(lines[idx].prefix(targetChunkChars))
                endIdx = idx + 1
            }
            let trimmed = buffer.trimmingCharacters(in: .whitespacesAndNewlines)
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
        let chunkSQL = "INSERT INTO chunks(path, root_path, relative_path, citation, content) VALUES (?, ?, ?, ?, ?)"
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

    private func queryFTSLocked(
        terms: [String],
        roots: [String],
        candidateLimit: Int
    ) -> [(relativePath: String, citation: String, content: String, bm25: Double)] {
        guard let db, !roots.isEmpty else { return [] }
        let matchExpr = terms.map { "\"\($0.replacingOccurrences(of: "\"", with: ""))\"" }.joined(separator: " OR ")
        let placeholders = Array(repeating: "?", count: roots.count).joined(separator: ", ")
        let sql = """
        SELECT c.relative_path, c.citation, c.content, bm25(chunks_fts, 3.0, 1.0) AS rank
        FROM chunks_fts
        JOIN chunks c ON c.id = chunks_fts.rowid
        WHERE chunks_fts MATCH ? AND c.root_path IN (\(placeholders))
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

        var out: [(String, String, String, Double)] = []
        while sqlite3_step(stmt) == SQLITE_ROW {
            guard let relC = sqlite3_column_text(stmt, 0),
                  let citC = sqlite3_column_text(stmt, 1),
                  let contentC = sqlite3_column_text(stmt, 2)
            else { continue }
            let rank = sqlite3_column_double(stmt, 3)
            out.append((String(cString: relC), String(cString: citC), String(cString: contentC), rank))
        }
        return out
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
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            let standardized = URL(filePath: trimmed).standardizedFileURL.path
            if seen.insert(standardized).inserted {
                out.append(standardized)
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
                if firstRange == nil || range.lowerBound < firstRange!.lowerBound {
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
