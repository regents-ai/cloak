import CloakControl
import Foundation

public struct LocalKnowledgeSnapshot: Identifiable, Codable, Equatable, Sendable {
    public let id: UUID
    public let createdAt: Date
    public let reason: String
    public let profile: PortableAIProfile
    public let userMemory, notesMemory: String
    public let projects: [ProjectProfile]
    public let activeProjectID: UUID?

    public init(
        id: UUID = UUID(), createdAt: Date = .now, reason: String, profile: PortableAIProfile,
        userMemory: String, notesMemory: String, projects: [ProjectProfile], activeProjectID: UUID?
    ) {
        self.id = id; self.createdAt = createdAt; self.reason = reason.trimmingCharacters(in: .whitespacesAndNewlines)
        self.profile = profile; self.userMemory = userMemory; self.notesMemory = notesMemory
        self.projects = projects; self.activeProjectID = activeProjectID
    }

    public var memoryContents: LocalMemoryStore.Contents { LocalMemoryStore.Contents(user: userMemory, memory: notesMemory) }

    public func hasSamePayload(as other: LocalKnowledgeSnapshot) -> Bool {
        guard userMemory == other.userMemory, notesMemory == other.notesMemory, activeProjectID == other.activeProjectID,
              profile.items.count == other.profile.items.count, projects.count == other.projects.count else { return false }
        let itemsEqual = zip(profile.items, other.profile.items).allSatisfy { l, r in
            l.id == r.id && l.category == r.category && l.text == r.text && l.isEnabled == r.isEnabled
                && l.reviewState == r.reviewState && l.provenance.kind == r.provenance.kind
                && l.provenance.sourceTitle == r.provenance.sourceTitle
                && l.provenance.quote == r.provenance.quote && l.provenance.flags == r.provenance.flags
        }
        guard itemsEqual else { return false }
        return zip(projects, other.projects).allSatisfy { l, r in
            l.id == r.id && l.name == r.name && l.approvedFolders == r.approvedFolders
                && l.privateTerms == r.privateTerms && l.route == r.route
                && l.doorModelOverride == r.doorModelOverride && l.localNotes == r.localNotes
        }
    }

    public var summary: String {
        var parts: [String] = []
        let approved = profile.approvedCount, pending = profile.pendingCount
        if approved > 0 { parts.append(approved == 1 ? "1 profile item" : "\(approved.formatted()) profile items") }
        if pending > 0 { parts.append("\(pending.formatted()) pending") }
        if !memoryContents.isEmpty { parts.append("Memory") }
        if !projects.isEmpty { parts.append(projects.count == 1 ? "1 project" : "\(projects.count.formatted()) projects") }
        return parts.isEmpty ? "Empty state" : parts.joined(separator: " · ")
    }

    public func changes(from older: LocalKnowledgeSnapshot) -> [String] {
        var deltas: [String] = []
        let d = profile.approvedCount - older.profile.approvedCount
        if d > 0 { deltas.append("+\(d.formatted()) approved profile \(d == 1 ? "item" : "items")") }
        else if d < 0 { deltas.append("\(d.formatted()) approved profile \(abs(d) == 1 ? "item" : "items")") }
        else if profile.items != older.profile.items { deltas.append("Profile updated") }
        if userMemory != older.userMemory || notesMemory != older.notesMemory { deltas.append("Memory updated") }
        if projects.count != older.projects.count { deltas.append("Projects: \(older.projects.count.formatted()) → \(projects.count.formatted())") }
        else if projects != older.projects || activeProjectID != older.activeProjectID { deltas.append("Projects updated") }
        return deltas
    }
}

public final class LocalKnowledgeHistoryStore: @unchecked Sendable {
    public static let shared = LocalKnowledgeHistoryStore()
    public static let defaultMaxSnapshots = 50
    public static var defaultFolder: URL { Places.support.appending(path: "history/snapshots", directoryHint: .isDirectory) }

    public let folder: URL
    public let maxSnapshots: Int
    private let lock = NSLock()

    public init(folder: URL = LocalKnowledgeHistoryStore.defaultFolder, maxSnapshots: Int = LocalKnowledgeHistoryStore.defaultMaxSnapshots) {
        self.folder = folder; self.maxSnapshots = max(2, maxSnapshots)
    }

    public func list() -> [LocalKnowledgeSnapshot] { lock.withLock { listLocked() } }
    public func snapshot(id: UUID) -> LocalKnowledgeSnapshot? { lock.withLock { listLocked().first { $0.id == id } } }

    @discardableResult
    public func record(
        reason: String, profile: PortableAIProfile, memory: LocalMemoryStore.Contents,
        projects: [ProjectProfile], activeProjectID: UUID?, force: Bool = false, now: Date = .now
    ) throws -> LocalKnowledgeSnapshot {
        try lock.withLock {
            let candidate = LocalKnowledgeSnapshot(
                createdAt: now, reason: reason, profile: profile, userMemory: memory.user,
                notesMemory: memory.memory, projects: projects, activeProjectID: activeProjectID)
            if !force, let latest = listLocked().first, latest.hasSamePayload(as: candidate) { return latest }
            try PrivateJSONDirectory.save(candidate, to: snapshotURL(for: candidate), in: folder)
            pruneOverflowLocked()
            return candidate
        }
    }

    public func delete(id: UUID) throws {
        try lock.withLock {
            let fm = FileManager.default
            guard let files = try? fm.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil) else { return }
            let suffix = "-\(id.uuidString).json"
            for url in files where url.lastPathComponent.hasSuffix(suffix) { try fm.removeItem(at: url) }
        }
    }

    @discardableResult
    public func restore(
        id: UUID, currentProfile: PortableAIProfile, currentMemory: LocalMemoryStore.Contents,
        currentProjects: [ProjectProfile], currentActiveProjectID: UUID?,
        profileStore: PortableAIProfileStore = .shared, memoryStore: LocalMemoryStore = LocalMemoryStore(), syncHermes: Bool = false
    ) throws -> LocalKnowledgeSnapshot {
        let target: LocalKnowledgeSnapshot = try lock.withLock {
            guard let found = listLocked().first(where: { $0.id == id }) else { throw CocoaError(.fileNoSuchFile) }
            return found
        }
        _ = try record(
            reason: "Before restoring “\(target.reason)”", profile: currentProfile, memory: currentMemory,
            projects: currentProjects, activeProjectID: currentActiveProjectID, force: true)
        try profileStore.save(target.profile)
        try memoryStore.save(target.memoryContents, syncHermes: syncHermes)
        return target
    }

    private func listLocked() -> [LocalKnowledgeSnapshot] {
        guard let urls = try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: [.isRegularFileKey], options: [.skipsHiddenFiles])
        else { return [] }
        let decoder = JSONDecoder(); decoder.dateDecodingStrategy = .iso8601
        return urls.compactMap { url -> LocalKnowledgeSnapshot? in
            guard url.pathExtension.lowercased() == "json", let data = try? Data(contentsOf: url) else { return nil }
            return try? decoder.decode(LocalKnowledgeSnapshot.self, from: data)
        }.sorted { $0.createdAt != $1.createdAt ? $0.createdAt > $1.createdAt : $0.id.uuidString > $1.id.uuidString }
    }

    private func snapshotURL(for snapshot: LocalKnowledgeSnapshot) -> URL {
        folder.appending(path: "\(Int64((snapshot.createdAt.timeIntervalSince1970 * 1000).rounded()))-\(snapshot.id.uuidString).json")
    }

    private func pruneOverflowLocked() {
        let ordered = listLocked()
        guard ordered.count > maxSnapshots else { return }
        let removeIDs = Set(ordered.dropFirst(maxSnapshots).map(\.id))
        guard let urls = try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil) else { return }
        for url in urls where removeIDs.contains(where: { url.lastPathComponent.hasSuffix("-\($0.uuidString).json") }) {
            try? FileManager.default.removeItem(at: url)
        }
    }
}
