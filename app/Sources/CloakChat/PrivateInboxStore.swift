import CloakControl
import Foundation

/// One incoming personal capture stored locally in Cloak's Private Inbox before triage
/// into Portable AI Profile (Review Queue), Memory (`MEMORY.md`), or an approved Library folder.
/// Never uploaded, never indexed by Spotlight, never shared with external agents until promoted.
public struct PrivateInboxItem: Identifiable, Codable, Equatable, Hashable, Sendable {
    public enum Source: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
        case note
        case clipboard
        case file
        case pdf
        case imageOCR = "image_ocr"
        case audioTranscript = "audio_transcript"

        public var label: String {
            switch self {
            case .note: "Note"
            case .clipboard: "Clipboard"
            case .file: "Document"
            case .pdf: "PDF"
            case .imageOCR: "Image OCR"
            case .audioTranscript: "Audio Transcript"
            }
        }

        public var symbol: String {
            switch self {
            case .note: "note.text"
            case .clipboard: "doc.on.clipboard"
            case .file: "doc.text"
            case .pdf: "doc.richtext"
            case .imageOCR: "photo.on.rectangle"
            case .audioTranscript: "waveform"
            }
        }
    }

    public enum Status: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
        case inbox
        case triaged
        case archived

        public var label: String {
            switch self {
            case .inbox: "Inbox"
            case .triaged: "Triaged"
            case .archived: "Archived"
            }
        }
    }

    public let id: UUID
    public let createdAt: Date
    public var updatedAt: Date
    public var title: String
    public var body: String
    public let source: Source
    public let sourceName: String?
    public let detailBadge: String?
    public var status: Status
    public var promotedTo: [String]

    public static let maxTitleLength = 140
    public static let maxBodyLength = 40_000

    public init(
        id: UUID = UUID(),
        createdAt: Date = .now,
        updatedAt: Date = .now,
        title: String,
        body: String,
        source: Source,
        sourceName: String? = nil,
        detailBadge: String? = nil,
        status: Status = .inbox,
        promotedTo: [String] = []
    ) {
        self.id = id
        self.createdAt = createdAt
        self.updatedAt = updatedAt
        let trimmedBody = body.trimmingCharacters(in: .whitespacesAndNewlines)
        self.body = trimmedBody.count > Self.maxBodyLength ? String(trimmedBody.prefix(Self.maxBodyLength)) : trimmedBody
        let trimmedTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedTitle = trimmedTitle.isEmpty ? Self.derivedTitle(from: self.body, fallback: source.label) : trimmedTitle
        self.title = resolvedTitle.count > Self.maxTitleLength ? String(resolvedTitle.prefix(Self.maxTitleLength)) : resolvedTitle
        self.source = source
        let cleanSourceName = sourceName?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.sourceName = (cleanSourceName?.isEmpty == false) ? cleanSourceName : nil
        let cleanBadge = detailBadge?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.detailBadge = (cleanBadge?.isEmpty == false) ? cleanBadge : nil
        self.status = status
        self.promotedTo = promotedTo
    }

    /// Converts this inbox capture into a single-turn user `ImportedConversation` so local
    /// AI Profile extraction (Apple Intelligence, `vmlx-swift`, or `llama.cpp`) applies identical
    /// secret scrubbing, verbatim quote verification, and mandatory Review Queue staging.
    public func asImportedConversation() -> ImportedConversation {
        ImportedConversation(
            id: "inbox-\(id.uuidString)",
            provider: .privateInbox,
            title: title,
            createdAt: createdAt,
            updatedAt: updatedAt,
            messages: [.init(role: .user, text: body, timestamp: createdAt)]
        )
    }

    private static func derivedTitle(from body: String, fallback: String) -> String {
        let firstLine = body
            .components(separatedBy: .newlines)
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first(where: { !$0.isEmpty }) ?? ""
        let stripped = firstLine
            .replacingOccurrences(of: #"^#+\s*"#, with: "", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !stripped.isEmpty else { return fallback }
        return stripped.count > 72 ? String(stripped.prefix(72)) + "…" : stripped
    }
}

public struct PrivateInboxError: LocalizedError, Equatable, Sendable {
    public let message: String
    public init(_ message: String) { self.message = message }
    public var errorDescription: String? { message }
}

/// Owner-only local persistence & triage engine for Cloak's Private Inbox.
public final class PrivateInboxStore: @unchecked Sendable {
    public static let shared = PrivateInboxStore()

    public static var defaultFolder: URL {
        Places.support.appending(path: "private-inbox", directoryHint: .isDirectory)
    }

    public let folder: URL
    private var fileURL: URL { folder.appending(path: "items.json") }
    private let lock = NSLock()

    public init(folder: URL = PrivateInboxStore.defaultFolder) {
        self.folder = folder
    }

    public func loadAll() -> [PrivateInboxItem] {
        lock.withLock { loadLocked() }
    }

    public func pendingCount() -> Int {
        loadAll().count { $0.status == .inbox }
    }

    @discardableResult
    public func capture(
        title: String = "",
        body: String,
        source: PrivateInboxItem.Source,
        sourceName: String? = nil,
        detailBadge: String? = nil
    ) throws -> PrivateInboxItem {
        let trimmed = body.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw PrivateInboxError("Enter or paste text before saving to Private Inbox.")
        }
        let item = PrivateInboxItem(
            title: title,
            body: trimmed,
            source: source,
            sourceName: sourceName,
            detailBadge: detailBadge
        )
        try lock.withLock {
            var items = loadLocked()
            items.insert(item, at: 0)
            try persistLocked(items)
        }
        return item
    }

    /// Reads any supported local document, PDF, image (Vision OCR), rich doc, or audio/video file
    /// strictly on this Mac via `LocalAttachment.fromAsync(url:)` and stores the extracted text in
    /// Private Inbox for triage. Refuses hidden credential/secret files such as `.env` or `.pem`.
    @discardableResult
    public func captureFile(url: URL) async throws -> PrivateInboxItem {
        let name = url.lastPathComponent
        let lower = name.lowercased()
        let ext = url.pathExtension.lowercased()
        if lower == ".env" || lower.hasPrefix(".env.") || ["pem", "key", "p12", "pfx", "keystore", "jks"].contains(ext) {
            throw PrivateInboxError("Cloak does not import credential or key files (\(name)) into Private Inbox.")
        }
        let attachment = try await LocalAttachment.fromAsync(url: url)
        let extracted = attachment.text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !extracted.isEmpty else {
            throw PrivateInboxError("No readable text could be extracted from \(name).")
        }
        let source: PrivateInboxItem.Source = switch attachment.kind {
        case .pdf: .pdf
        case .image: .imageOCR
        case .audio, .video: .audioTranscript
        case .file, .document: .file
        }
        let cleanTitle = url.deletingPathExtension().lastPathComponent
        return try capture(
            title: cleanTitle.isEmpty ? name : cleanTitle,
            body: extracted,
            source: source,
            sourceName: name,
            detailBadge: attachment.detailBadge
        )
    }

    public func setStatus(id: UUID, status: PrivateInboxItem.Status) throws {
        try lock.withLock {
            var items = loadLocked()
            guard let idx = items.firstIndex(where: { $0.id == id }) else { return }
            items[idx].status = status
            items[idx].updatedAt = .now
            try persistLocked(items)
        }
    }

    public func recordPromotion(id: UUID, destination: String, markTriaged: Bool = true) throws {
        let trimmed = destination.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        try lock.withLock {
            var items = loadLocked()
            guard let idx = items.firstIndex(where: { $0.id == id }) else { return }
            if !items[idx].promotedTo.contains(trimmed) {
                items[idx].promotedTo.append(trimmed)
            }
            if markTriaged && items[idx].status == .inbox {
                items[idx].status = .triaged
            }
            items[idx].updatedAt = .now
            try persistLocked(items)
        }
    }

    public func delete(id: UUID) throws {
        try lock.withLock {
            var items = loadLocked()
            items.removeAll { $0.id == id }
            try persistLocked(items)
        }
    }

    public func replaceAll(_ items: [PrivateInboxItem]) throws {
        try lock.withLock {
            let sorted = items.sorted { $0.createdAt > $1.createdAt }
            try persistLocked(sorted)
        }
    }

    /// Stages one curated note from Private Inbox directly into the Portable AI Profile **Review Queue**
    /// (`.pending`, never auto-approved) with explicit `"Private Inbox"` source provenance.
    @discardableResult
    public func stageInProfileReviewQueue(
        item: PrivateInboxItem,
        category: AIProfileCategory,
        text: String,
        profileStore: PortableAIProfileStore = .shared
    ) throws -> AIProfileItem {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else {
            throw PrivateInboxError("Enter profile text before sending to the Review Queue.")
        }
        let quote = String(item.body.prefix(AIProfileItem.maxQuoteLength))
        let candidate = AIProfileItem(
            category: category,
            text: clean,
            isEnabled: true,
            reviewState: .pending,
            provenance: .init(
                kind: .privateInbox,
                sourceTitle: item.title,
                sourceDate: item.createdAt,
                quote: quote
            )
        )
        _ = try profileStore.stageCandidates([candidate])
        try recordPromotion(id: item.id, destination: "AI Profile (\(category.title))")
        return candidate
    }

    /// Appends a curated takeaway line from Private Inbox into local `MEMORY.md` without overflowing
    /// the Hermes-compatible character limit.
    public func appendToMemory(
        item: PrivateInboxItem,
        noteLine: String,
        memoryStore: LocalMemoryStore = LocalMemoryStore(),
        syncHermes: Bool = false
    ) throws {
        let clean = noteLine
            .replacingOccurrences(of: "\r\n", with: " ")
            .replacingOccurrences(of: "\n", with: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else {
            throw PrivateInboxError("Enter a concise memory bullet first.")
        }
        var current = memoryStore.load(syncHermes: syncHermes)
        let bullet = "- \(clean)"
        let nextMemory = current.memory.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? bullet
            : current.memory.trimmingCharacters(in: .whitespacesAndNewlines) + "\n" + bullet
        guard nextMemory.count <= LocalMemoryStore.memoryLimit else {
            throw PrivateInboxError("MEMORY.md is near its \(LocalMemoryStore.memoryLimit)-character Hermes limit. Trim older lines in Memory & Projects first.")
        }
        current.memory = nextMemory
        try memoryStore.save(current, syncHermes: syncHermes)
        try recordPromotion(id: item.id, destination: "Memory")
    }

    /// Saves a Private Inbox capture as a clean Markdown file inside a user-approved Library folder.
    /// Rejects any destination outside `approvedFolders` (canonical symlink-resolved check).
    @discardableResult
    public func saveToApprovedLibraryFolder(
        item: PrivateInboxItem,
        folderPath: String,
        approvedFolders: [String]
    ) throws -> URL {
        let canonicalTarget = LocalFolderRAGIndex.canonicalPath(folderPath)
        let canonicalApproved = Set(approvedFolders.map(LocalFolderRAGIndex.canonicalPath))
        guard !canonicalTarget.isEmpty, canonicalApproved.contains(canonicalTarget) else {
            throw PrivateInboxError("Choose an approved Library folder first.")
        }
        let dir = URL(filePath: canonicalTarget, directoryHint: .isDirectory)
        var isDir: ObjCBool = false
        guard FileManager.default.fileExists(atPath: dir.path, isDirectory: &isDir), isDir.boolValue else {
            throw PrivateInboxError("That approved Library folder is no longer available on disk.")
        }

        let slug = Self.safeFilenameSlug(from: item.title)
        var destination = dir.appending(path: "\(slug).md")
        var suffix = 2
        while FileManager.default.fileExists(atPath: destination.path) {
            destination = dir.appending(path: "\(slug)-\(suffix).md")
            suffix += 1
        }

        let dateString = ISO8601DateFormatter().string(from: item.createdAt)
        let sourceLine = item.sourceName.map { "\(item.source.label) (\($0))" } ?? item.source.label
        let markdown = """
        # \(item.title)

        - Captured: \(dateString)
        - Source: \(sourceLine)

        \(item.body)
        """
        try Data(markdown.utf8).write(to: destination, options: .atomic)
        try recordPromotion(id: item.id, destination: "Library: \(dir.lastPathComponent)")
        return destination
    }

    // MARK: - Private Storage Helpers

    private static func safeFilenameSlug(from title: String) -> String {
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-_ "))
        let cleaned = title.unicodeScalars
            .map { allowed.contains($0) ? Character($0) : "-" }
            .reduce(into: "") { $0.append($1) }
            .split(whereSeparator: { $0.isWhitespace || $0 == "-" })
            .joined(separator: "-")
            .lowercased()
        let trimmed = String(cleaned.prefix(64)).trimmingCharacters(in: CharacterSet(charactersIn: "-._"))
        return trimmed.isEmpty ? "inbox-note" : trimmed
    }

    private func loadLocked() -> [PrivateInboxItem] {
        guard let data = try? Data(contentsOf: fileURL) else { return [] }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return (try? decoder.decode([PrivateInboxItem].self, from: data)) ?? []
    }

    private func persistLocked(_ items: [PrivateInboxItem]) throws {
        let fm = FileManager.default
        try fm.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
        var excluded = folder
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? excluded.setResourceValues(values)
        let neverIndex = folder.appending(path: ".metadata_never_index")
        if !fm.fileExists(atPath: neverIndex.path) {
            fm.createFile(atPath: neverIndex.path, contents: Data(), attributes: [.posixPermissions: 0o600])
        }
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        let data = try encoder.encode(items)
        try Places.writeOwnerOnlyAtomically(data, to: fileURL, excludeFromBackup: true)
    }
}
