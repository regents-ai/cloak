import CloakControl
import Foundation

public struct PrivateInboxItem: Identifiable, Codable, Equatable, Hashable, Sendable {
    public enum Source: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
        case note, clipboard, file, pdf
        case imageOCR = "image_ocr"
        case audioTranscript = "audio_transcript"

        public var label: String {
            switch self {
            case .note: "Note"; case .clipboard: "Clipboard"; case .file: "Document"
            case .pdf: "PDF"; case .imageOCR: "Image OCR"; case .audioTranscript: "Audio Transcript"
            }
        }
        public var symbol: String {
            switch self {
            case .note: "note.text"; case .clipboard: "doc.on.clipboard"; case .file: "doc.text"
            case .pdf: "doc.richtext"; case .imageOCR: "photo.on.rectangle"; case .audioTranscript: "waveform"
            }
        }
    }

    public enum Status: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
        case inbox, triaged, archived
        public var label: String {
            switch self { case .inbox: "Inbox"; case .triaged: "Triaged"; case .archived: "Archived" }
        }
    }

    public let id: UUID
    public let createdAt: Date
    public var updatedAt: Date
    public var title, body: String
    public let source: Source
    public let sourceName, detailBadge: String?
    public var status: Status
    public var promotedTo: [String]

    public static let maxTitleLength = 140
    public static let maxBodyLength = 40_000

    public init(
        id: UUID = UUID(), createdAt: Date = .now, updatedAt: Date = .now, title: String, body: String,
        source: Source, sourceName: String? = nil, detailBadge: String? = nil, status: Status = .inbox, promotedTo: [String] = []
    ) {
        self.id = id; self.createdAt = createdAt; self.updatedAt = updatedAt
        let trimmedBody = body.trimmingCharacters(in: .whitespacesAndNewlines)
        self.body = trimmedBody.count > Self.maxBodyLength ? String(trimmedBody.prefix(Self.maxBodyLength)) : trimmedBody
        let trimmedTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolved = trimmedTitle.isEmpty ? Self.derivedTitle(from: self.body, fallback: source.label) : trimmedTitle
        self.title = resolved.count > Self.maxTitleLength ? String(resolved.prefix(Self.maxTitleLength)) : resolved
        self.source = source
        let cleanSrc = sourceName?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.sourceName = (cleanSrc?.isEmpty == false) ? cleanSrc : nil
        let cleanBadge = detailBadge?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.detailBadge = (cleanBadge?.isEmpty == false) ? cleanBadge : nil
        self.status = status; self.promotedTo = promotedTo
    }

    public func asImportedConversation() -> ImportedConversation {
        ImportedConversation(
            id: "inbox-\(id.uuidString)", provider: .privateInbox, title: title,
            createdAt: createdAt, updatedAt: updatedAt, messages: [.init(role: .user, text: body, timestamp: createdAt)])
    }

    private static func derivedTitle(from body: String, fallback: String) -> String {
        let firstLine = body.components(separatedBy: .newlines).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty } ?? ""
        let stripped = firstLine.replacingOccurrences(of: #"^#+\s*"#, with: "", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !stripped.isEmpty else { return fallback }
        return stripped.count > 72 ? String(stripped.prefix(72)) + "…" : stripped
    }
}

public struct PrivateInboxError: LocalizedError, Equatable, Sendable {
    public let message: String
    public init(_ message: String) { self.message = message }
    public var errorDescription: String? { message }
}

/// Shared owner-only (`0o700`/`0o600`, backup + Spotlight excluded) ISO-8601 JSON storage helper.
enum PrivateJSONDirectory {
    static func prepare(_ folder: URL) throws {
        let fm = FileManager.default
        try fm.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
        var excluded = folder; var values = URLResourceValues(); values.isExcludedFromBackup = true
        try? excluded.setResourceValues(values)
        let neverIndex = folder.appending(path: ".metadata_never_index")
        if !fm.fileExists(atPath: neverIndex.path) {
            fm.createFile(atPath: neverIndex.path, contents: Data(), attributes: [.posixPermissions: 0o600])
        }
    }

    static func load<T: Decodable>(_ type: T.Type, from file: URL, default fallback: T) -> T {
        guard let data = try? Data(contentsOf: file) else { return fallback }
        let decoder = JSONDecoder(); decoder.dateDecodingStrategy = .iso8601
        return (try? decoder.decode(T.self, from: data)) ?? fallback
    }

    static func save<T: Encodable>(_ value: T, to file: URL, in folder: URL) throws {
        try prepare(folder)
        let encoder = JSONEncoder(); encoder.dateEncodingStrategy = .iso8601; encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        try Places.writeOwnerOnlyAtomically(try encoder.encode(value), to: file, excludeFromBackup: true)
    }
}

public final class PrivateInboxStore: @unchecked Sendable {
    public static let shared = PrivateInboxStore()
    public static var defaultFolder: URL { Places.support.appending(path: "private-inbox", directoryHint: .isDirectory) }

    public let folder: URL
    private var fileURL: URL { folder.appending(path: "items.json") }
    private let lock = NSLock()

    public init(folder: URL = PrivateInboxStore.defaultFolder) { self.folder = folder }
    public func loadAll() -> [PrivateInboxItem] { lock.withLock { PrivateJSONDirectory.load([PrivateInboxItem].self, from: fileURL, default: []) } }
    public func pendingCount() -> Int { loadAll().count { $0.status == .inbox } }

    @discardableResult
    public func capture(title: String = "", body: String, source: PrivateInboxItem.Source, sourceName: String? = nil, detailBadge: String? = nil) throws -> PrivateInboxItem {
        let trimmed = body.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw PrivateInboxError("Enter or paste text before saving to Private Inbox.") }
        let item = PrivateInboxItem(title: title, body: trimmed, source: source, sourceName: sourceName, detailBadge: detailBadge)
        try mutate { $0.insert(item, at: 0); return true }
        return item
    }

    @discardableResult
    public func captureFile(url: URL) async throws -> PrivateInboxItem {
        let name = url.lastPathComponent, lower = name.lowercased(), ext = url.pathExtension.lowercased()
        if lower == ".env" || lower.hasPrefix(".env.") || ["pem", "key", "p12", "pfx", "keystore", "jks"].contains(ext) {
            throw PrivateInboxError("Cloak does not import credential or key files (\(name)) into Private Inbox.")
        }
        let attachment = try await LocalAttachment.fromAsync(url: url)
        let extracted = attachment.text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !extracted.isEmpty else { throw PrivateInboxError("No readable text could be extracted from \(name).") }
        let source: PrivateInboxItem.Source = switch attachment.kind {
        case .pdf: .pdf; case .image: .imageOCR; case .audio, .video: .audioTranscript; case .file, .document: .file
        }
        let cleanTitle = url.deletingPathExtension().lastPathComponent
        return try capture(title: cleanTitle.isEmpty ? name : cleanTitle, body: extracted, source: source, sourceName: name, detailBadge: attachment.detailBadge)
    }

    public func setStatus(id: UUID, status: PrivateInboxItem.Status) throws {
        try mutate { items in
            guard let idx = items.firstIndex(where: { $0.id == id }) else { return false }
            items[idx].status = status; items[idx].updatedAt = .now; return true
        }
    }

    public func recordPromotion(id: UUID, destination: String, markTriaged: Bool = true) throws {
        let trimmed = destination.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        try mutate { items in
            guard let idx = items.firstIndex(where: { $0.id == id }) else { return false }
            if !items[idx].promotedTo.contains(trimmed) { items[idx].promotedTo.append(trimmed) }
            if markTriaged && items[idx].status == .inbox { items[idx].status = .triaged }
            items[idx].updatedAt = .now; return true
        }
    }

    public func delete(id: UUID) throws { try mutate { $0.removeAll { $0.id == id }; return true } }

    public func replaceAll(_ items: [PrivateInboxItem]) throws {
        try lock.withLock { try PrivateJSONDirectory.save(items.sorted { $0.createdAt > $1.createdAt }, to: fileURL, in: folder) }
    }

    @discardableResult
    public func stageInProfileReviewQueue(
        item: PrivateInboxItem, category: AIProfileCategory, text: String, profileStore: PortableAIProfileStore = .shared
    ) throws -> AIProfileItem {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { throw PrivateInboxError("Enter profile text before sending to the Review Queue.") }
        let candidate = AIProfileItem(
            category: category, text: clean, isEnabled: true, reviewState: .pending,
            provenance: .init(kind: .privateInbox, sourceTitle: item.title, sourceDate: item.createdAt, quote: String(item.body.prefix(AIProfileItem.maxQuoteLength))))
        _ = try profileStore.stageCandidates([candidate])
        try recordPromotion(id: item.id, destination: "AI Profile (\(category.title))")
        return candidate
    }

    public func appendToMemory(
        item: PrivateInboxItem, noteLine: String, memoryStore: LocalMemoryStore = LocalMemoryStore(), syncHermes: Bool = false
    ) throws {
        let clean = noteLine.replacingOccurrences(of: "\r\n", with: " ").replacingOccurrences(of: "\n", with: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { throw PrivateInboxError("Enter a concise memory bullet first.") }
        var current = memoryStore.load(syncHermes: syncHermes)
        let existing = current.memory.trimmingCharacters(in: .whitespacesAndNewlines)
        let nextMemory = existing.isEmpty ? "- \(clean)" : "\(existing)\n- \(clean)"
        guard nextMemory.count <= LocalMemoryStore.memoryLimit else {
            throw PrivateInboxError("MEMORY.md is near its \(LocalMemoryStore.memoryLimit)-character Hermes limit. Trim older lines in Memory & Projects first.")
        }
        current.memory = nextMemory
        try memoryStore.save(current, syncHermes: syncHermes)
        try recordPromotion(id: item.id, destination: "Memory")
    }

    @discardableResult
    public func saveToApprovedLibraryFolder(item: PrivateInboxItem, folderPath: String, approvedFolders: [String]) throws -> URL {
        let canonicalTarget = LocalFolderRAGIndex.canonicalPath(folderPath)
        guard !canonicalTarget.isEmpty, Set(approvedFolders.map(LocalFolderRAGIndex.canonicalPath)).contains(canonicalTarget) else {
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
            destination = dir.appending(path: "\(slug)-\(suffix).md"); suffix += 1
        }
        let sourceLine = item.sourceName.map { "\(item.source.label) (\($0))" } ?? item.source.label
        let markdown = "# \(item.title)\n\n- Captured: \(ISO8601DateFormatter().string(from: item.createdAt))\n- Source: \(sourceLine)\n\n\(item.body)"
        try Data(markdown.utf8).write(to: destination, options: .atomic)
        try recordPromotion(id: item.id, destination: "Library: \(dir.lastPathComponent)")
        return destination
    }

    private func mutate(_ edit: (inout [PrivateInboxItem]) -> Bool) throws {
        try lock.withLock {
            var items = PrivateJSONDirectory.load([PrivateInboxItem].self, from: fileURL, default: [])
            if edit(&items) { try PrivateJSONDirectory.save(items, to: fileURL, in: folder) }
        }
    }

    private static func safeFilenameSlug(from title: String) -> String {
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-_ "))
        let cleaned = String(title.unicodeScalars.map { allowed.contains($0) ? Character($0) : "-" })
            .split { $0.isWhitespace || $0 == "-" }.joined(separator: "-").lowercased()
        let trimmed = String(cleaned.prefix(64)).trimmingCharacters(in: CharacterSet(charactersIn: "-._"))
        return trimmed.isEmpty ? "inbox-note" : trimmed
    }
}
