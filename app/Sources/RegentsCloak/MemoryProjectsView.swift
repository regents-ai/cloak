import AppKit
import CloakChat
import SwiftUI

/// Unified Memory (`USER.md` / `MEMORY.md` + Hermes sync), Saved Projects, and Version History inside Library.
struct MemoryProjectsView: View {
    @Bindable var settings: AppSettings
    private let memoryStore = LocalMemoryStore()

    @State private var memory = LocalMemoryDraft()
    @State private var recentSnapshots: [LocalKnowledgeSnapshot] = []
    @State private var editingProfile: ProjectProfile?; @State private var creatingProject = false
    @State private var deletingProfile: ProjectProfile?; @State private var showingHistory = false
    @State private var checkpointNotice: String?; @State private var restoringSnapshot: LocalKnowledgeSnapshot?
    @State private var reloadGeneration: UInt64 = 0

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                headerRow
                projectsSection
                memorySection
                snapshotsSection
            }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
        }
        .onAppear { reloadAll() }
        .onReceive(NotificationCenter.default.publisher(for: KnowledgeSnapshotCoordinator.notification)) { _ in reloadAll() }
        .sheet(isPresented: $creatingProject) {
            ProjectProfileEditorSheet(profile: nil) { saved in
                KnowledgeSnapshotCoordinator.capture(reason: "Before creating project \(saved.name)", settings: settings)
                settings.saveProjectProfile(saved); settings.activateProjectProfile(saved.id)
                KnowledgeSnapshotCoordinator.capture(reason: "Created project \(saved.name)", settings: settings)
            }
        }
        .sheet(item: $editingProfile) { profile in
            ProjectProfileEditorSheet(profile: profile) { saved in
                KnowledgeSnapshotCoordinator.capture(reason: "Before editing project \(saved.name)", settings: settings)
                settings.saveProjectProfile(saved)
                KnowledgeSnapshotCoordinator.capture(reason: "Edited project \(saved.name)", settings: settings)
            }
        }
        .sheet(isPresented: $showingHistory) {
            KnowledgeHistorySheet(settings: settings, onRestored: showRestoredMemory)
        }
        .confirmationDialog("Delete “\(deletingProfile?.name ?? "")”", isPresented: Binding(get: { deletingProfile != nil }, set: { if !$0 { deletingProfile = nil } }), presenting: deletingProfile) { target in
            Button("Delete Project", role: .destructive) {
                KnowledgeSnapshotCoordinator.capture(reason: "Before deleting project \(target.name)", settings: settings)
                settings.deleteProjectProfile(target.id)
                KnowledgeSnapshotCoordinator.capture(reason: "Deleted project \(target.name)", settings: settings)
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in Text("Removes this project profile from Cloak. None of your files or chats are deleted.") }
        .confirmationDialog("Restore “\(restoringSnapshot?.reason ?? "snapshot")”?", isPresented: Binding(get: { restoringSnapshot != nil }, set: { if !$0 { restoringSnapshot = nil } }), presenting: restoringSnapshot) { snap in
            Button("Restore Snapshot") { restoreSnapshot(snap) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in Text("Restores your AI Profile, Memory, and Projects to this point. Cloak saves a backup checkpoint of your current state first.") }
    }

    private var headerRow: some View {
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Text("Memory & Projects").font(.title.weight(.semibold))
                    if let active = settings.activeProjectProfile { StatusPill(active.name, .ready, symbol: "folder.badge.gearshape") }
                }
                Text("Keep per-project folders, Firewall words, and Hermes-compatible Memory in one place with version rollback.").font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            if let checkpointNotice { StatusPill(checkpointNotice, .ready) }
            Button("Save Checkpoint") {
                if KnowledgeSnapshotCoordinator.capture(reason: "Manual checkpoint", settings: settings, force: true) != nil {
                    checkpointNotice = "Saved · \(Date.now.formatted(date: .omitted, time: .standard))"
                    memory.status = ("Checkpoint saved", .ready)
                } else {
                    memory.status = ("Checkpoint failed", .attention)
                }
            }
            Button("History…") { showingHistory = true }.buttonStyle(.cloakProminent)
        }
    }

    private var projectsSection: some View {
        SectionGroup("Projects") {
            Button("New Project") { creatingProject = true }.controlSize(.small)
        } content: {
            VStack(spacing: 4) {
                projectRadioRow(title: "No Project", subtitle: "Uses your global approved Library folders and Firewall words.", active: settings.activeProjectProfileID == nil) {
                    settings.activateProjectProfile(nil)
                }
                ForEach(settings.projectProfiles) { profile in
                    Divider()
                    let active = settings.activeProjectProfileID == profile.id
                    HStack(spacing: 8) {
                        projectRadioRow(title: profile.name, subtitle: profile.summaryParts.isEmpty ? "No folders or shielded words yet" : profile.summaryParts.joined(separator: " · "), active: active) {
                            settings.activateProjectProfile(profile.id)
                        }
                        Button("Edit") { editingProfile = profile }.controlSize(.small)
                        Button(role: .destructive) { deletingProfile = profile } label: {
                            Label("Delete project", systemImage: "trash").labelStyle(.iconOnly).foregroundStyle(.red)
                        }.buttonStyle(.borderless).accessibilityLabel("Delete project \(profile.name)").tip("Delete \(profile.name)")
                    }
                }
            }.padding(10).background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
        }
    }

    private func projectRadioRow(title: String, subtitle: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Image(systemName: active ? "largecircle.fill.circle" : "circle").foregroundStyle(active ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary)).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).fontWeight(active ? .semibold : .regular)
                    Text(subtitle).font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
            }.padding(.vertical, 4).contentShape(.rect)
        }.buttonStyle(.plain).accessibilityAddTraits(active ? .isSelected : [])
    }

    private var memorySection: some View {
        SectionGroup("Memory") {
            StatusPill(settings.localUseMemory ? "Shared with Local" : "Off", settings.localUseMemory ? .ready : .off)
            Toggle("Use in Local Chat", isOn: $settings.localUseMemory).toggleStyle(.switch).controlSize(.small)
            Toggle("Hermes sync", isOn: $settings.localSyncHermesMemory).toggleStyle(.switch).controlSize(.small)
        } content: {
            Text(LocalMemoryStore.storageNotice).font(.caption).foregroundStyle(.secondary)
            LocalMemoryEditor(settings: settings, store: memoryStore, draft: $memory, compact: false) {
                reloadAll(includeMemory: false)
            }
            .padding(10).background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
        }
    }

    private var snapshotsSection: some View {
        SectionGroup("Recent Snapshots") {
            Button("Browse All (\(recentSnapshots.count))…") { showingHistory = true }.controlSize(.small)
        } content: {
            if recentSnapshots.isEmpty {
                Text("Snapshots appear here automatically whenever you edit Memory, Projects, or your AI Profile.")
                    .font(.caption).foregroundStyle(.secondary).padding(10).frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
            } else {
                VStack(spacing: 6) {
                    ForEach(recentSnapshots.prefix(3)) { snap in
                        HStack(spacing: 8) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(snap.reason).font(.callout.weight(.medium))
                                Text("\(snap.createdAt.formatted(date: .abbreviated, time: .shortened)) · \(snap.summary)").font(.caption2).foregroundStyle(.secondary)
                            }
                            Spacer()
                            Button("Restore") { restoringSnapshot = snap }.controlSize(.small)
                        }.padding(8).background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                    }
                }
            }
        }
    }

    private func reloadAll(includeMemory: Bool = true) {
        reloadGeneration &+= 1
        let gen = reloadGeneration
        let store = memoryStore, syncHermes = settings.localSyncHermesMemory
        Task {
            let (loaded, snaps) = await Task.detached(priority: .userInitiated) {
                (includeMemory ? store.load(syncHermes: syncHermes) : nil, LocalKnowledgeHistoryStore.shared.list())
            }.value
            guard reloadGeneration == gen else { return }
            recentSnapshots = snaps
            if let loaded { memory.loaded = loaded }
        }
    }

    private func showRestoredMemory(_ snapshot: LocalKnowledgeSnapshot) {
        memory.loaded = snapshot.memoryContents
        memory.status = memory.isDirty ? ("Unsaved edits kept", .attention) : ("Restored", .ready)
        reloadAll(includeMemory: false)
    }

    private func restoreSnapshot(_ snap: LocalKnowledgeSnapshot) {
        do { showRestoredMemory(try KnowledgeSnapshotCoordinator.restore(snapshotID: snap.id, settings: settings)) }
        catch { memory.status = ("Restore failed", .blocked) }
    }
}
