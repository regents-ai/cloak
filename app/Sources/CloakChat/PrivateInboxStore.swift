import CloakControl
import CloakFFI
import Foundation
import os

public struct PrivateInboxItem: Identifiable, Codable, Equatable, Hashable, Sendable {
    public enum Source: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
        case note, clipboard, file, pdf, imageOCR = "image_ocr", audioTranscript = "audio_transcript"
        public var label: String { meta.0 }
        public var symbol: String { meta.1 }
        private var meta: (String, String) {
            switch self {
            case .note: ("Note", "note.text"); case .clipboard: ("Clipboard", "doc.on.clipboard"); case .file: ("Document", "doc.text")
            case .pdf: ("PDF", "doc.richtext"); case .imageOCR: ("Image OCR", "photo.on.rectangle"); case .audioTranscript: ("Audio Transcript", "waveform")
            }
        }
    }

    public enum Status: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
        case inbox, triaged, archived
        public var label: String { switch self { case .inbox: "Inbox"; case .triaged: "Triaged"; case .archived: "Archived" } }
    }

    public let id: UUID; public let createdAt: Date; public var updatedAt: Date
    public var title, body: String; public let source: Source; public let sourceName, detailBadge: String?
    public var status: Status; public var promotedTo: [String]
    public static let maxTitleLength = 140, maxBodyLength = 40_000

    public init(id: UUID = UUID(), createdAt: Date = .now, updatedAt: Date = .now, title: String, body: String,
                source: Source, sourceName: String? = nil, detailBadge: String? = nil, status: Status = .inbox, promotedTo: [String] = []) {
        self.id = id; self.createdAt = createdAt; self.updatedAt = updatedAt
        let tb = body.trimmingCharacters(in: .whitespacesAndNewlines)
        self.body = tb.count > Self.maxBodyLength ? String(tb.prefix(Self.maxBodyLength)) : tb
        let tt = title.trimmingCharacters(in: .whitespacesAndNewlines), resolved = tt.isEmpty ? Self.derivedTitle(from: self.body, fallback: source.label) : tt
        self.title = resolved.count > Self.maxTitleLength ? String(resolved.prefix(Self.maxTitleLength)) : resolved
        self.source = source
        let cs = sourceName?.trimmingCharacters(in: .whitespacesAndNewlines); self.sourceName = (cs?.isEmpty == false) ? cs : nil
        let cb = detailBadge?.trimmingCharacters(in: .whitespacesAndNewlines); self.detailBadge = (cb?.isEmpty == false) ? cb : nil
        self.status = status; self.promotedTo = promotedTo
    }

    public func asImportedConversation() -> ImportedConversation {
        ImportedConversation(id: "inbox-\(id.uuidString)", provider: .privateInbox, title: title, createdAt: createdAt, updatedAt: updatedAt, messages: [.init(role: .user, text: body, timestamp: createdAt)])
    }

    private static func derivedTitle(from body: String, fallback: String) -> String {
        let first = body.components(separatedBy: .newlines).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty } ?? ""
        let stripped = first.replacingOccurrences(of: #"^#+\s*"#, with: "", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines)
        return stripped.isEmpty ? fallback : (stripped.count > 72 ? String(stripped.prefix(72)) + "…" : stripped)
    }
}

public struct PrivateInboxError: LocalizedError, Equatable, Sendable {
    public let message: String; public init(_ message: String) { self.message = message }; public var errorDescription: String? { message }
}

public struct PrivateStoreError: LocalizedError, Equatable, Sendable {
    public let message: String, quarantinedFile: URL?
    public init(message: String, quarantinedFile: URL? = nil) { self.message = message; self.quarantinedFile = quarantinedFile }
    public var errorDescription: String? { message }
}

enum PrivateJSONDirectory {
    private static let logger = Logger(subsystem: "sh.regents.cloak.chat", category: "private-json")

    static func prepare(_ folder: URL) throws {
        let fm = FileManager.default
        try fm.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
        var excluded = folder; var values = URLResourceValues(); values.isExcludedFromBackup = true; try? excluded.setResourceValues(values)
        let neverIndex = folder.appending(path: ".metadata_never_index")
        if !fm.fileExists(atPath: neverIndex.path) { fm.createFile(atPath: neverIndex.path, contents: Data(), attributes: [.posixPermissions: 0o600]) }
    }
    static func loadChecked<T: Decodable>(_ type: T.Type, from file: URL, default fallback: T, label: String) -> (value: T, corruption: CorruptLedgerState?) {
        guard FileManager.default.fileExists(atPath: file.path) else { return (fallback, nil) }
        let data: Data; do { data = try Data(contentsOf: file) } catch {
            logger.error("unreadable \(file.lastPathComponent, privacy: .public): \(error.localizedDescription, privacy: .public)")
            return (fallback, CorruptLedgerState(quarantinedFile: nil, reason: "Unreadable \(label): \(error.localizedDescription)"))
        }
        let dec = JSONDecoder(); dec.dateDecodingStrategy = .iso8601
        do { return (try dec.decode(T.self, from: data), nil) } catch {
            let backup = CorruptFileQuarantine.save(data, beside: file)
            logger.error("corrupt \(file.lastPathComponent, privacy: .public) quarantined as \(backup?.lastPathComponent ?? "none", privacy: .public): \(error.localizedDescription, privacy: .public)")
            return (fallback, CorruptLedgerState(quarantinedFile: backup, reason: "Corrupt \(label) (\(data.count) bytes): \(error.localizedDescription)"))
        }
    }
    static func loadStrict<T: Decodable>(_ type: T.Type, from file: URL, default fallback: T, label: String) throws -> T {
        let (v, c) = loadChecked(type, from: file, default: fallback, label: label)
        if let c { throw PrivateStoreError(message: "\(label) file is unreadable and was preserved untouched.\(c.quarantinedFile.map { " Backup saved to \($0.lastPathComponent)." } ?? "") Repair or remove the corrupt file before saving.", quarantinedFile: c.quarantinedFile) }
        return v
    }

    static func loadForMutation<T: Decodable>(_ type: T.Type, from file: URL, default fallback: T) throws -> T {
        guard FileManager.default.fileExists(atPath: file.path) else { return fallback }
        let data = try Data(contentsOf: file)
        let dec = JSONDecoder(); dec.dateDecodingStrategy = .iso8601
        do { return try dec.decode(T.self, from: data) }
        catch {
            let backup = CorruptFileQuarantine.save(data, beside: file)
            logger.error("refusing overwrite of corrupt \(file.lastPathComponent, privacy: .public); quarantined as \(backup?.lastPathComponent ?? "none", privacy: .public)")
            let note = backup.map { " A backup was saved as \($0.lastPathComponent)." } ?? ""
            throw PrivateInboxError("Cloak couldn't read \(file.lastPathComponent) without risking data loss.\(note)")
        }
    }

    static func save<T: Encodable>(_ value: T, to file: URL, in folder: URL) throws {
        try prepare(folder)
        if FileManager.default.fileExists(atPath: file.path),
           let existing = try? Data(contentsOf: file),
           (try? JSONSerialization.jsonObject(with: existing)) == nil {
            _ = CorruptFileQuarantine.save(existing, beside: file)
        }
        let enc = JSONEncoder(); enc.dateEncodingStrategy = .iso8601; enc.outputFormatting = [.prettyPrinted, .sortedKeys]
        try Places.writeOwnerOnlyAtomically(try enc.encode(value), to: file, excludeFromBackup: true)
    }
}

public final class PrivateInboxStore: @unchecked Sendable {
    public static let shared = PrivateInboxStore()
    public static var defaultFolder: URL { Places.support.appending(path: "private-inbox", directoryHint: .isDirectory) }
    public let folder: URL; private var fileURL: URL { folder.appending(path: "items.json") }; private let lock = NSLock()

    public init(folder: URL = PrivateInboxStore.defaultFolder) { self.folder = folder }
    public func loadChecked() -> (items: [PrivateInboxItem], corruption: CorruptLedgerState?) { lock.withLock { let r = PrivateJSONDirectory.loadChecked([PrivateInboxItem].self, from: fileURL, default: [], label: "Private Inbox"); return (r.value, r.corruption) } }
    public func loadAll() -> [PrivateInboxItem] { loadChecked().items }
    public func pendingCount() -> Int { loadAll().count { $0.status == .inbox } }

    @discardableResult
    public func capture(title: String = "", body: String, source: PrivateInboxItem.Source, sourceName: String? = nil, detailBadge: String? = nil) throws -> PrivateInboxItem {
        let trimmed = body.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw PrivateInboxError("Enter or paste text before saving to Private Inbox.") }
        let item = PrivateInboxItem(title: title, body: trimmed, source: source, sourceName: sourceName, detailBadge: detailBadge)
        try mutate { $0.insert(item, at: 0); return true }; return item
    }

    @discardableResult
    public func captureFile(url: URL) async throws -> PrivateInboxItem {
        struct PathReq: Encodable { let path: String }; struct RefusedRes: Decodable { let refused: Bool }
        let name = url.lastPathComponent
        if (try? CloakFFI.invoke("private_inbox.is_refused_secret_file", params: PathReq(path: url.path)) as RefusedRes)?.refused == true {
            throw PrivateInboxError("Cloak does not import credential or key files (\(name)) into Private Inbox.")
        }
        let att = try await LocalAttachment.fromAsync(url: url), extracted = att.text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !extracted.isEmpty else { throw PrivateInboxError("No readable text could be extracted from \(name).") }
        let source: PrivateInboxItem.Source = switch att.kind { case .pdf: .pdf; case .image: .imageOCR; case .audio, .video: .audioTranscript; case .file, .document: .file }
        let cleanTitle = url.deletingPathExtension().lastPathComponent
        return try capture(title: cleanTitle.isEmpty ? name : cleanTitle, body: extracted, source: source, sourceName: name, detailBadge: att.detailBadge)
    }

    public func setStatus(id: UUID, status: PrivateInboxItem.Status) throws {
        try mutate { items in guard let i = items.firstIndex(where: { $0.id == id }) else { return false }; items[i].status = status; items[i].updatedAt = .now; return true }
    }

    public func recordPromotion(id: UUID, destination: String, markTriaged: Bool = true) throws {
        let trimmed = destination.trimmingCharacters(in: .whitespacesAndNewlines); guard !trimmed.isEmpty else { return }
        try mutate { items in
            guard let i = items.firstIndex(where: { $0.id == id }) else { return false }
            if !items[i].promotedTo.contains(trimmed) { items[i].promotedTo.append(trimmed) }
            if markTriaged && items[i].status == .inbox { items[i].status = .triaged }; items[i].updatedAt = .now; return true
        }
    }

    public func delete(id: UUID) throws { try mutate { $0.removeAll { $0.id == id }; return true } }
    public func replaceAll(_ items: [PrivateInboxItem]) throws { try lock.withLock { _ = try PrivateJSONDirectory.loadStrict([PrivateInboxItem].self, from: fileURL, default: [], label: "Private Inbox"); try PrivateJSONDirectory.save(items.sorted { $0.createdAt > $1.createdAt }, to: fileURL, in: folder) } }

    @discardableResult
    public func stageInProfileReviewQueue(item: PrivateInboxItem, category: AIProfileCategory, text: String, profileStore: PortableAIProfileStore = .shared) throws -> AIProfileItem {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines); guard !clean.isEmpty else { throw PrivateInboxError("Enter profile text before sending to the Review Queue.") }
        let c = AIProfileItem(category: category, text: clean, isEnabled: true, reviewState: .pending,
                              provenance: .init(kind: .privateInbox, sourceTitle: item.title, sourceDate: item.createdAt, quote: String(item.body.prefix(AIProfileItem.maxQuoteLength))))
        _ = try profileStore.stageCandidates([c]); try recordPromotion(id: item.id, destination: "AI Profile (\(category.title))"); return c
    }

    public struct MemoryPromotionError: LocalizedError {
        let reason: String
        public var errorDescription: String? { "Memory saved. Couldn’t update Private Inbox. \(reason)" }
    }

    public func appendToMemory(item: PrivateInboxItem, noteLine: String, memoryStore: LocalMemoryStore = LocalMemoryStore(), syncHermes: Bool = false) throws {
        let clean = noteLine.replacingOccurrences(of: "\r\n", with: " ").replacingOccurrences(of: "\n", with: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { throw PrivateInboxError("Enter a concise memory bullet first.") }
        var current = memoryStore.load(syncHermes: syncHermes); let existing = current.memory.trimmingCharacters(in: .whitespacesAndNewlines)
        let next = existing.isEmpty ? "- \(clean)" : "\(existing)\n- \(clean)"
        guard next.count <= LocalMemoryStore.memoryLimit else { throw PrivateInboxError("MEMORY.md is near its \(LocalMemoryStore.memoryLimit)-character Hermes limit. Trim older lines in Memory & Projects first.") }
        current.memory = next
        try memoryStore.save(current, syncHermes: syncHermes)
        do { try recordPromotion(id: item.id, destination: "Memory") }
        catch { throw MemoryPromotionError(reason: error.localizedDescription) }
    }

    @discardableResult
    public func saveToApprovedLibraryFolder(item: PrivateInboxItem, folderPath: String, approvedFolders: [String]) throws -> URL {
        let target = LocalFolderRAGIndex.canonicalPath(folderPath)
        guard !target.isEmpty, Set(approvedFolders.map(LocalFolderRAGIndex.canonicalPath)).contains(target) else { throw PrivateInboxError("Choose an approved Library folder first.") }
        let dir = URL(filePath: target, directoryHint: .isDirectory); var isDir: ObjCBool = false
        guard FileManager.default.fileExists(atPath: dir.path, isDirectory: &isDir), isDir.boolValue else { throw PrivateInboxError("That approved Library folder is no longer available on disk.") }
        let slug = Self.safeFilenameSlug(from: item.title); var dest = dir.appending(path: "\(slug).md"), suffix = 2
        while FileManager.default.fileExists(atPath: dest.path) { dest = dir.appending(path: "\(slug)-\(suffix).md"); suffix += 1 }
        let sourceLine = item.sourceName.map { "\(item.source.label) (\($0))" } ?? item.source.label
        let md = "# \(item.title)\n\n- Captured: \(ISO8601DateFormatter().string(from: item.createdAt))\n- Source: \(sourceLine)\n\n\(item.body)"
        try Data(md.utf8).write(to: dest, options: .atomic); try recordPromotion(id: item.id, destination: "Library: \(dir.lastPathComponent)"); return dest
    }

    private func mutate(_ edit: (inout [PrivateInboxItem]) -> Bool) throws {
        try lock.withLock { var items = try PrivateJSONDirectory.loadStrict([PrivateInboxItem].self, from: fileURL, default: [], label: "Private Inbox"); if edit(&items) { try PrivateJSONDirectory.save(items, to: fileURL, in: folder) } }
    }

    private static func safeFilenameSlug(from title: String) -> String {
        struct Req: Encodable { let title: String }; struct Res: Decodable { let slug: String }
        let raw = (try? CloakFFI.invoke("private_inbox.safe_library_slug", params: Req(title: title)) as Res)?.slug ?? "inbox-note"
        return raw.hasSuffix(".md") ? String(raw.dropLast(3)) : raw
    }
}
