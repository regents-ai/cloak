import CloakControl
import Foundation

/// One immutable point-in-time snapshot of the user's local personal intelligence:
/// Portable AI Profile, Hermes-compatible Memory (`USER.md` / `MEMORY.md`), and saved Projects.
public struct LocalKnowledgeSnapshot: Identifiable, Codable, Equatable, Sendable {
    public let id: UUID
    public let createdAt: Date
    public let reason: String
    public let profile: PortableAIProfile
    public let userMemory: String
    public let notesMemory: String
    public let projects: [ProjectProfile]
    public let activeProjectID: UUID?

    public init(
        id: UUID = UUID(),
        createdAt: Date = .now,
        reason: String,
        profile: PortableAIProfile,
        userMemory: String,
        notesMemory: String,
        projects: [ProjectProfile],
        activeProjectID: UUID?
    ) {
        self.id = id
        self.createdAt = createdAt
        self.reason = reason.trimmingCharacters(in: .whitespacesAndNewlines)
        self.profile = profile
        self.userMemory = userMemory
        self.notesMemory = notesMemory
        self.projects = projects
        self.activeProjectID = activeProjectID
    }

    public var memoryContents: LocalMemoryStore.Contents {
        LocalMemoryStore.Contents(user: userMemory, memory: notesMemory)
    }

    /// True when the stored knowledge payload matches another snapshot, ignoring metadata
    /// (`id`, `createdAt`, `reason`) and sub-second timestamp quantization.
    public func hasSamePayload(as other: LocalKnowledgeSnapshot) -> Bool {
        guard userMemory == other.userMemory,
              notesMemory == other.notesMemory,
              activeProjectID == other.activeProjectID,
              profile.items.count == other.profile.items.count,
              projects.count == other.projects.count
        else { return false }

        let itemsEqual = zip(profile.items, other.profile.items).allSatisfy { lhs, rhs in
            lhs.id == rhs.id
                && lhs.category == rhs.category
                && lhs.text == rhs.text
                && lhs.isEnabled == rhs.isEnabled
                && lhs.reviewState == rhs.reviewState
                && lhs.provenance.kind == rhs.provenance.kind
                && lhs.provenance.sourceTitle == rhs.provenance.sourceTitle
                && lhs.provenance.quote == rhs.provenance.quote
                && lhs.provenance.flags == rhs.provenance.flags
        }
        guard itemsEqual else { return false }

        return zip(projects, other.projects).allSatisfy { lhs, rhs in
            lhs.id == rhs.id
                && lhs.name == rhs.name
                && lhs.approvedFolders == rhs.approvedFolders
                && lhs.privateTerms == rhs.privateTerms
                && lhs.route == rhs.route
                && lhs.doorModelOverride == rhs.doorModelOverride
                && lhs.localNotes == rhs.localNotes
        }
    }

    /// Compact summary of what this snapshot holds.
    public var summary: String {
        var parts: [String] = []
        let approved = profile.approvedCount
        if approved > 0 {
            parts.append(approved == 1 ? "1 profile item" : "\(approved) profile items")
        }
        let pending = profile.pendingCount
        if pending > 0 {
            parts.append("\(pending) pending")
        }
        if !memoryContents.isEmpty {
            parts.append("Memory")
        }
        if !projects.isEmpty {
            parts.append(projects.count == 1 ? "1 project" : "\(projects.count) projects")
        }
        return parts.isEmpty ? "Empty state" : parts.joined(separator: " · ")
    }

    /// Plain-language differences between an older snapshot and this snapshot.
    public func changes(from older: LocalKnowledgeSnapshot) -> [String] {
        var deltas: [String] = []
        let profileDelta = profile.approvedCount - older.profile.approvedCount
        if profileDelta > 0 {
            deltas.append("+\(profileDelta) approved profile \(profileDelta == 1 ? "item" : "items")")
        } else if profileDelta < 0 {
            deltas.append("\(profileDelta) approved profile \(abs(profileDelta) == 1 ? "item" : "items")")
        } else if profile.items != older.profile.items {
            deltas.append("Profile updated")
        }

        if userMemory != older.userMemory || notesMemory != older.notesMemory {
            deltas.append("Memory updated")
        }

        if projects.count != older.projects.count {
            deltas.append("Projects: \(older.projects.count) → \(projects.count)")
        } else if projects != older.projects || activeProjectID != older.activeProjectID {
            deltas.append("Projects updated")
        }

        return deltas
    }
}

/// Owner-only local version history ("Personal data time machine") for Portable AI Profile,
/// Memory (`USER.md` / `MEMORY.md`), and saved Projects, with bounded retention and reversible rollback.
public final class LocalKnowledgeHistoryStore: @unchecked Sendable {
    public static let shared = LocalKnowledgeHistoryStore()
    public static let defaultMaxSnapshots = 50

    public static var defaultFolder: URL {
        Places.support.appending(path: "history/snapshots", directoryHint: .isDirectory)
    }

    public let folder: URL
    public let maxSnapshots: Int
    private let lock = NSLock()

    public init(
        folder: URL = LocalKnowledgeHistoryStore.defaultFolder,
        maxSnapshots: Int = LocalKnowledgeHistoryStore.defaultMaxSnapshots
    ) {
        self.folder = folder
        self.maxSnapshots = max(2, maxSnapshots)
    }

    /// Lists all snapshots newest-first.
    public func list() -> [LocalKnowledgeSnapshot] {
        lock.withLock { listLocked() }
    }

    public func snapshot(id: UUID) -> LocalKnowledgeSnapshot? {
        lock.withLock { listLocked().first { $0.id == id } }
    }

    /// Records a point-in-time snapshot. When `force` is false and the payload is identical to the
    /// most recent snapshot, returns the existing snapshot without writing a duplicate file.
    @discardableResult
    public func record(
        reason: String,
        profile: PortableAIProfile,
        memory: LocalMemoryStore.Contents,
        projects: [ProjectProfile],
        activeProjectID: UUID?,
        force: Bool = false,
        now: Date = .now
    ) throws -> LocalKnowledgeSnapshot {
        try lock.withLock {
            let candidate = LocalKnowledgeSnapshot(
                createdAt: now,
                reason: reason,
                profile: profile,
                userMemory: memory.user,
                notesMemory: memory.memory,
                projects: projects,
                activeProjectID: activeProjectID
            )
            let existing = listLocked()
            if !force, let latest = existing.first, latest.hasSamePayload(as: candidate) {
                return latest
            }
            try ensurePrivateFolderLocked()
            let fileURL = snapshotURL(for: candidate)
            let encoder = JSONEncoder()
            encoder.dateEncodingStrategy = .iso8601
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            let data = try encoder.encode(candidate)
            try Places.writeOwnerOnlyAtomically(data, to: fileURL, excludeFromBackup: true)
            pruneOverflowLocked()
            return candidate
        }
    }

    public func delete(id: UUID) throws {
        try lock.withLock {
            let fm = FileManager.default
            guard let files = try? fm.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil) else {
                return
            }
            let suffix = "-\(id.uuidString).json"
            for url in files where url.lastPathComponent.hasSuffix(suffix) {
                try fm.removeItem(at: url)
            }
        }
    }

    /// Restores the target snapshot into `profileStore` and `memoryStore`, returning the restored snapshot
    /// so the caller can apply `projects` and `activeProjectID`. Always saves a reversible safety
    /// snapshot of the current state first so rollback itself can be undone.
    @discardableResult
    public func restore(
        id: UUID,
        currentProfile: PortableAIProfile,
        currentMemory: LocalMemoryStore.Contents,
        currentProjects: [ProjectProfile],
        currentActiveProjectID: UUID?,
        profileStore: PortableAIProfileStore = .shared,
        memoryStore: LocalMemoryStore = LocalMemoryStore(),
        syncHermes: Bool = false
    ) throws -> LocalKnowledgeSnapshot {
        let target: LocalKnowledgeSnapshot = try lock.withLock {
            guard let found = listLocked().first(where: { $0.id == id }) else {
                throw CocoaError(.fileNoSuchFile)
            }
            return found
        }

        // Save a reversible pre-rollback checkpoint before mutating stores.
        _ = try record(
            reason: "Before restoring “\(target.reason)”",
            profile: currentProfile,
            memory: currentMemory,
            projects: currentProjects,
            activeProjectID: currentActiveProjectID,
            force: true
        )

        try profileStore.save(target.profile)
        try memoryStore.save(target.memoryContents, syncHermes: syncHermes)
        return target
    }

    private func listLocked() -> [LocalKnowledgeSnapshot] {
        let fm = FileManager.default
        guard let urls = try? fm.contentsOfDirectory(
            at: folder,
            includingPropertiesForKeys: [.isRegularFileKey],
            options: [.skipsHiddenFiles]
        ) else {
            return []
        }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        let snapshots = urls.compactMap { url -> LocalKnowledgeSnapshot? in
            guard url.pathExtension.lowercased() == "json",
                  let data = try? Data(contentsOf: url)
            else { return nil }
            return try? decoder.decode(LocalKnowledgeSnapshot.self, from: data)
        }
        return snapshots.sorted { lhs, rhs in
            if lhs.createdAt != rhs.createdAt { return lhs.createdAt > rhs.createdAt }
            return lhs.id.uuidString > rhs.id.uuidString
        }
    }

    private func snapshotURL(for snapshot: LocalKnowledgeSnapshot) -> URL {
        let millis = Int64((snapshot.createdAt.timeIntervalSince1970 * 1000).rounded())
        return folder.appending(path: "\(millis)-\(snapshot.id.uuidString).json")
    }

    private func ensurePrivateFolderLocked() throws {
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
    }

    private func pruneOverflowLocked() {
        let fm = FileManager.default
        let ordered = listLocked()
        guard ordered.count > maxSnapshots else { return }
        let removeIDs = Set(ordered.dropFirst(maxSnapshots).map(\.id))
        guard let urls = try? fm.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil) else { return }
        for url in urls {
            if removeIDs.contains(where: { url.lastPathComponent.hasSuffix("-\($0.uuidString).json") }) {
                try? fm.removeItem(at: url)
            }
        }
    }
}
