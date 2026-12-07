import CloakChat
import SwiftUI

/// Bridges `LocalKnowledgeHistoryStore` with AI Profile, Memory, and `AppSettings`.
@MainActor
enum KnowledgeSnapshotCoordinator {
    static let notification = Notification.Name("sh.regents.cloak.knowledgeDidChange")

    @discardableResult
    static func capture(
        reason: String, settings: AppSettings,
        profileStore: PortableAIProfileStore = .shared, memoryStore: LocalMemoryStore = LocalMemoryStore(),
        historyStore: LocalKnowledgeHistoryStore = .shared, force: Bool = false
    ) -> LocalKnowledgeSnapshot? {
        let saved = try? historyStore.record(
            reason: reason, profile: profileStore.load(), memory: memoryStore.load(syncHermes: false),
            projects: settings.projectProfiles, activeProjectID: settings.activeProjectProfileID, force: force)
        NotificationCenter.default.post(name: notification, object: nil)
        return saved
    }

    @discardableResult
    static func restore(
        snapshotID: UUID, settings: AppSettings,
        profileStore: PortableAIProfileStore = .shared, memoryStore: LocalMemoryStore = LocalMemoryStore(),
        historyStore: LocalKnowledgeHistoryStore = .shared
    ) throws -> LocalKnowledgeSnapshot {
        let restored = try historyStore.restore(
            id: snapshotID, currentProfile: profileStore.load(), currentMemory: memoryStore.load(syncHermes: false),
            currentProjects: settings.projectProfiles, currentActiveProjectID: settings.activeProjectProfileID,
            profileStore: profileStore, memoryStore: memoryStore, syncHermes: settings.localSyncHermesMemory)
        settings.projectProfiles = restored.projects
        settings.activateProjectProfile(restored.activeProjectID.flatMap { id in restored.projects.contains { $0.id == id } ? id : nil })
        NotificationCenter.default.post(name: notification, object: nil)
        return restored
    }
}

struct KnowledgeHistorySheet: View {
    let settings: AppSettings; let onRestored: (LocalKnowledgeSnapshot) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var snapshots: [LocalKnowledgeSnapshot] = []; @State private var selectedID: UUID?
    @State private var statusText = ""; @State private var statusTone: Tone = .off
    private var selectedSnapshot: LocalKnowledgeSnapshot? { snapshots.first { $0.id == selectedID } ?? snapshots.first }

    var body: some View {
        ActionSheetChrome(title: "Version History", width: 720, height: 500) {
            Button("Save Checkpoint", action: saveCheckpoint).controlSize(.small)
            Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
        } content: {
            if snapshots.isEmpty {
                ContentUnavailableView { Label("No Snapshots", systemImage: "clock.arrow.circlepath") } description: {
                    Text("Cloak saves automatic snapshots before changes to your AI Profile, Memory, and Projects. Save a checkpoint anytime to mark a known state.")
                } actions: { Button("Save Checkpoint", action: saveCheckpoint).buttonStyle(.borderedProminent) }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                HSplitView {
                    List(selection: $selectedID) {
                        ForEach(Array(snapshots.enumerated()), id: \.element.id) { index, snap in
                            let deltas = index + 1 < snapshots.count ? snap.changes(from: snapshots[index + 1]) : []
                            VStack(alignment: .leading, spacing: 3) {
                                Text(snap.reason).font(.callout.weight(.medium)).lineLimit(2)
                                Text(snap.createdAt.formatted(date: .abbreviated, time: .shortened)).font(.caption2).foregroundStyle(.secondary)
                                Text(deltas.isEmpty ? snap.summary : deltas.joined(separator: " · ")).font(.caption2).foregroundStyle(.secondary).lineLimit(2)
                            }.padding(.vertical, 3).tag(snap.id)
                        }
                    }.listStyle(.sidebar).frame(minWidth: 240, idealWidth: 270, maxWidth: 320)
                    snapshotInspector.frame(minWidth: 360, maxWidth: .infinity, maxHeight: .infinity)
                }
            }
        } footer: {
            if !statusText.isEmpty { StatusPill(statusTone == .ready ? "Saved" : "Notice", statusTone); Text(statusText).font(.caption).foregroundStyle(.secondary) }
            Spacer()
        }
        .onAppear { reload() }
    }

    @ViewBuilder private var snapshotInspector: some View {
        if let snap = selectedSnapshot {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    HStack(alignment: .top, spacing: 10) {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(snap.reason).font(.title3.weight(.semibold))
                            Text(snap.createdAt.formatted(date: .complete, time: .standard)).font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer()
                        Button("Restore Snapshot") { restore(snap) }.buttonStyle(.borderedProminent)
                    }
                    Text("Restoring saves a fresh checkpoint of your current state first, so you can undo any rollback.").font(.caption).foregroundStyle(.secondary)
                    Divider()
                    VStack(alignment: .leading, spacing: 6) {
                        Text("AI Profile (\(snap.profile.approvedCount) approved · \(snap.profile.pendingCount) pending)").font(.subheadline.weight(.semibold))
                        if snap.profile.approvedItems().isEmpty { Text("No approved profile items in this snapshot.").font(.caption).foregroundStyle(.secondary) }
                        else {
                            ForEach(snap.profile.approvedItems().prefix(12)) { item in
                                HStack(alignment: .top, spacing: 6) {
                                    Text(item.category.title).font(.caption2.weight(.semibold)).foregroundStyle(.secondary).frame(width: 96, alignment: .leading)
                                    Text(item.text).font(.caption).textSelection(.enabled)
                                }
                            }
                            if snap.profile.approvedCount > 12 { Text("+\(snap.profile.approvedCount - 12) more items").font(.caption2).foregroundStyle(.secondary) }
                        }
                    }
                    Divider()
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Memory").font(.subheadline.weight(.semibold))
                        if snap.memoryContents.isEmpty { Text("Empty in this snapshot.").font(.caption).foregroundStyle(.secondary) }
                        else {
                            memoryBlock("USER.md", snap.userMemory)
                            memoryBlock("MEMORY.md", snap.notesMemory)
                        }
                    }
                    Divider()
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Projects (\(snap.projects.count))").font(.subheadline.weight(.semibold))
                        if snap.projects.isEmpty { Text("No saved projects in this snapshot.").font(.caption).foregroundStyle(.secondary) }
                        else {
                            ForEach(snap.projects) { p in
                                HStack(spacing: 6) {
                                    Text(p.name).font(.caption.weight(.medium))
                                    if p.id == snap.activeProjectID { StatusPill("Active", .ready) }
                                    Spacer()
                                    Text(p.summaryParts.joined(separator: " · ")).font(.caption2).foregroundStyle(.secondary)
                                }
                            }
                        }
                    }
                }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } else { Text("Select a snapshot to inspect its contents.").foregroundStyle(.secondary) }
    }

    @ViewBuilder private func memoryBlock(_ title: String, _ text: String) -> some View {
        if !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            Text(title).font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
            Text(text).font(.system(.caption, design: .monospaced)).textSelection(.enabled).padding(8)
                .frame(maxWidth: .infinity, alignment: .leading).background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
        }
    }

    private func reload() {
        snapshots = LocalKnowledgeHistoryStore.shared.list()
        if selectedID == nil || !snapshots.contains(where: { $0.id == selectedID }) { selectedID = snapshots.first?.id }
    }

    private func saveCheckpoint() {
        if let saved = KnowledgeSnapshotCoordinator.capture(reason: "Manual checkpoint", settings: settings, force: true) {
            reload(); selectedID = saved.id; statusText = "Checkpoint saved on this Mac."; statusTone = .ready
        } else {
            statusText = "Couldn't save checkpoint to disk."; statusTone = .blocked
        }
    }

    private func restore(_ snapshot: LocalKnowledgeSnapshot) {
        do {
            let restored = try KnowledgeSnapshotCoordinator.restore(snapshotID: snapshot.id, settings: settings)
            reload(); statusText = "Restored “\(restored.reason)”. Previous state saved in History."; statusTone = .ready; onRestored(restored)
        } catch { statusText = error.localizedDescription; statusTone = .blocked }
    }
}
