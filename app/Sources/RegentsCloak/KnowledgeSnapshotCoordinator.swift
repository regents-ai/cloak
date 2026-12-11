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

    @discardableResult
    static func restoreAsync(
        snapshotID: UUID, settings: AppSettings,
        profileStore: PortableAIProfileStore = .shared, memoryStore: LocalMemoryStore = LocalMemoryStore(),
        historyStore: LocalKnowledgeHistoryStore = .shared
    ) async throws -> LocalKnowledgeSnapshot {
        let projects = settings.projectProfiles
        let activeID = settings.activeProjectProfileID
        let syncHermes = settings.localSyncHermesMemory
        let restored = try await Task.detached(priority: .userInitiated) {
            try historyStore.restore(
                id: snapshotID, currentProfile: profileStore.load(), currentMemory: memoryStore.load(syncHermes: false),
                currentProjects: projects, currentActiveProjectID: activeID,
                profileStore: profileStore, memoryStore: memoryStore, syncHermes: syncHermes)
        }.value
        settings.projectProfiles = restored.projects
        settings.activateProjectProfile(restored.activeProjectID.flatMap { id in restored.projects.contains { $0.id == id } ? id : nil })
        NotificationCenter.default.post(name: notification, object: nil)
        return restored
    }
}

struct KnowledgeHistorySheet: View {
    let settings: AppSettings; let onRestored: (LocalKnowledgeSnapshot) -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @ScaledMetric(relativeTo: .caption2) private var categoryWidth: CGFloat = 96
    @State private var snapshots: [LocalKnowledgeSnapshot] = []; @State private var selectedID: UUID?
    @State private var statusText = ""; @State private var statusTone: Tone = .off
    @State private var projectsLimit = 20
    @State private var restoring = false
    private var selectedSnapshot: LocalKnowledgeSnapshot? { snapshots.first { $0.id == selectedID } ?? snapshots.first }

    private func displayReason(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? "Untitled checkpoint" : trimmed
    }

    var body: some View {
        ActionSheetChrome(title: "Version History", width: 720, minWidth: 420, height: 500, onDismissRequest: { if !restoring { dismiss() } }) {
            Button("Save Checkpoint", action: saveCheckpoint).controlSize(.small).fixedSize().disabled(restoring)
            Button("Done") { dismiss() }.keyboardShortcut(.cancelAction).fixedSize().disabled(restoring)
        } content: {
            if snapshots.isEmpty {
                ContentUnavailableView { Label("No Snapshots", systemImage: "clock.arrow.circlepath") } description: {
                    Text("Cloak saves automatic snapshots before changes to your AI Profile, Memory, and Projects. Save a checkpoint anytime to mark a known state.")
                } actions: { Button("Save Checkpoint", action: saveCheckpoint).buttonStyle(.cloakProminent).disabled(restoring) }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                HSplitView {
                    List(selection: $selectedID) {
                        ForEach(Array(snapshots.enumerated()), id: \.element.id) { index, snap in
                            let deltas = index + 1 < snapshots.count ? snap.changes(from: snapshots[index + 1]) : []
                            let reason = displayReason(snap.reason)
                            VStack(alignment: .leading, spacing: 3) {
                                Text(reason).font(.callout.weight(.medium)).lineLimit(2).help(reason)
                                Text(snap.createdAt.formatted(date: .abbreviated, time: .shortened)).font(.caption2).foregroundStyle(.secondary).monospacedDigit()
                                Text(deltas.isEmpty ? snap.summary : deltas.joined(separator: " · ")).font(.caption2).foregroundStyle(.secondary).monospacedDigit().lineLimit(2)
                            }.padding(.vertical, 3).tag(snap.id)
                        }
                    }.listStyle(.sidebar).frame(minWidth: 160, idealWidth: 270, maxWidth: 320)
                    snapshotInspector.frame(minWidth: 240, maxWidth: .infinity, maxHeight: .infinity)
                }
            }
        } footer: {
            if !statusText.isEmpty {
                StatusPill(statusTone == .ready ? "Saved" : "Notice", statusTone).fixedSize().layoutPriority(1)
                Text(statusText).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail).help(statusText)
            }
            Spacer()
        }
        .modalEditingGuard(restoring)
        .onAppear { reload() }
        .onChange(of: selectedID) { projectsLimit = 20 }
    }

    @ViewBuilder private var snapshotInspector: some View {
        if let snap = selectedSnapshot {
            let reason = displayReason(snap.reason)
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    ViewThatFits(in: .horizontal) {
                        HStack(alignment: .top, spacing: 10) {
                            VStack(alignment: .leading, spacing: 3) {
                                Text(reason).font(.title3.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                                Text(snap.createdAt.formatted(date: .complete, time: .standard)).font(.caption).foregroundStyle(.secondary).monospacedDigit().fixedSize(horizontal: false, vertical: true)
                            }.frame(minWidth: 160, alignment: .leading)
                            Spacer(minLength: 8)
                            restoreButton(for: snap)
                        }
                        VStack(alignment: .leading, spacing: 8) {
                            VStack(alignment: .leading, spacing: 3) {
                                Text(reason).font(.title3.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                                Text(snap.createdAt.formatted(date: .complete, time: .standard)).font(.caption).foregroundStyle(.secondary).monospacedDigit().fixedSize(horizontal: false, vertical: true)
                            }
                            restoreButton(for: snap)
                        }
                    }
                    Text("Restoring saves a fresh checkpoint of your current state first, so you can undo any rollback.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    Divider()
                    VStack(alignment: .leading, spacing: 6) {
                        Text("AI Profile (\(snap.profile.approvedCount.formatted()) approved · \(snap.profile.pendingCount.formatted()) pending)")
                            .font(.subheadline.weight(.semibold)).monospacedDigit()
                        if snap.profile.approvedItems().isEmpty { Text("No approved profile items in this snapshot.").font(.caption).foregroundStyle(.secondary) }
                        else {
                            ForEach(snap.profile.approvedItems().prefix(12)) { item in
                                if dynamicTypeSize.isAccessibilitySize {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(item.category.title).font(.caption2.weight(.semibold)).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                        Text(item.text).font(.caption).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                                    }
                                } else {
                                    HStack(alignment: .top, spacing: 6) {
                                        Text(item.category.title).font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                                            .frame(width: categoryWidth, alignment: .leading).fixedSize(horizontal: false, vertical: true)
                                        Text(item.text).font(.caption).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                                    }
                                }
                            }
                            if snap.profile.approvedCount > 12 {
                                let rem = snap.profile.approvedCount - 12
                                Text("+\(rem.formatted()) more \(rem == 1 ? "item" : "items")").font(.caption2).foregroundStyle(.secondary).monospacedDigit()
                            }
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
                        Text("Projects (\(snap.projects.count.formatted()))").font(.subheadline.weight(.semibold)).monospacedDigit()
                        if snap.projects.isEmpty { Text("No saved projects in this snapshot.").font(.caption).foregroundStyle(.secondary) }
                        else {
                            LazyVStack(alignment: .leading, spacing: 6) {
                                ForEach(snap.projects.prefix(projectsLimit)) { p in
                                    let rawName = p.name.trimmingCharacters(in: .whitespacesAndNewlines)
                                    let projectName = rawName.isEmpty ? "Untitled project" : rawName
                                    let summary = p.summaryParts.joined(separator: " · ")
                                    HStack(spacing: 6) {
                                        Text(projectName).font(.caption.weight(.medium)).lineLimit(1).truncationMode(.tail).help(projectName)
                                        if p.id == snap.activeProjectID { StatusPill("Active", .ready).fixedSize().layoutPriority(1) }
                                        Spacer(minLength: 6)
                                        if !summary.isEmpty {
                                            Text(summary).font(.caption2).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail).help(summary)
                                        }
                                    }
                                }
                            }
                            if snap.projects.count > projectsLimit {
                                let remaining = snap.projects.count - projectsLimit
                                Button("Show \(min(50, remaining).formatted()) more (\(remaining.formatted()) remaining)") {
                                    projectsLimit += 50
                                }.controlSize(.small).buttonStyle(.link).monospacedDigit()
                            }
                        }
                    }
                }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } else { Text("Select a snapshot to inspect its contents.").foregroundStyle(.secondary) }
    }

    private func restoreButton(for snap: LocalKnowledgeSnapshot) -> some View {
        Button {
            restore(snap)
        } label: {
            if restoring {
                HStack(spacing: 5) { ProgressView().controlSize(.mini); Text("Restoring…") }.fixedSize()
            } else {
                Text("Restore Snapshot").fixedSize()
            }
        }
        .buttonStyle(.cloakProminent).fixedSize().layoutPriority(1).disabled(restoring)
    }

    @ViewBuilder private func memoryBlock(_ title: String, _ text: String) -> some View {
        if !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            let isLong = text.count > 600 || text.components(separatedBy: .newlines).count > 8
            Text(title).font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
            if isLong {
                ScrollView {
                    Text(text).font(.system(.caption, design: .monospaced)).textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true).padding(8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(height: 160)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
            } else {
                Text(text).font(.system(.caption, design: .monospaced)).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true).padding(8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
            }
        }
    }

    private func reload() {
        snapshots = LocalKnowledgeHistoryStore.shared.list()
        if selectedID == nil || !snapshots.contains(where: { $0.id == selectedID }) { selectedID = snapshots.first?.id }
    }

    private func saveCheckpoint() {
        guard !restoring else { return }
        if let saved = KnowledgeSnapshotCoordinator.capture(reason: "Manual checkpoint", settings: settings, force: true) {
            reload(); selectedID = saved.id; statusText = "Checkpoint saved on this Mac."; statusTone = .ready
        } else {
            statusText = "Couldn't save checkpoint to disk."; statusTone = .blocked
        }
    }

    private func restore(_ snapshot: LocalKnowledgeSnapshot) {
        guard !restoring else { return }
        restoring = true
        Task {
            defer { restoring = false }
            do {
                let restored = try await KnowledgeSnapshotCoordinator.restoreAsync(snapshotID: snapshot.id, settings: settings)
                reload()
                statusText = "Restored “\(displayReason(restored.reason))”. Previous state saved in History."
                statusTone = .ready
                onRestored(restored)
            } catch {
                statusText = error.localizedDescription; statusTone = .blocked
            }
        }
    }
}
