import AppKit
import CloakChat
import SwiftUI

extension LocalMemoryStore {
    static let storageNotice = "Time Machine can back up USER.md and MEMORY.md. Cloak limits file access to your Mac account and keeps Memory out of Spotlight and cloud chats."
}

/// Unified Memory (`USER.md` / `MEMORY.md` + Hermes sync), Saved Projects, and Version History inside Library.
struct MemoryProjectsView: View {
    @Bindable var settings: AppSettings
    private let memoryStore = LocalMemoryStore()

    @State private var userMemory = ""; @State private var notesMemory = ""
    @State private var memoryDirty = false; @State private var memoryStatus: (text: String, tone: Tone)?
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
                reloadSnapshots()
            }
        }
        .sheet(item: $editingProfile) { profile in
            ProjectProfileEditorSheet(profile: profile) { saved in
                KnowledgeSnapshotCoordinator.capture(reason: "Before editing project \(saved.name)", settings: settings)
                settings.saveProjectProfile(saved)
                KnowledgeSnapshotCoordinator.capture(reason: "Edited project \(saved.name)", settings: settings)
                reloadSnapshots()
            }
        }
        .sheet(isPresented: $showingHistory) {
            KnowledgeHistorySheet(settings: settings) { _ in reloadAll(force: true); memoryStatus = ("Restored", .ready) }
        }
        .confirmationDialog("Delete “\(deletingProfile?.name ?? "")”", isPresented: Binding(get: { deletingProfile != nil }, set: { if !$0 { deletingProfile = nil } }), presenting: deletingProfile) { target in
            Button("Delete Project", role: .destructive) {
                KnowledgeSnapshotCoordinator.capture(reason: "Before deleting project \(target.name)", settings: settings)
                settings.deleteProjectProfile(target.id)
                KnowledgeSnapshotCoordinator.capture(reason: "Deleted project \(target.name)", settings: settings)
                reloadSnapshots()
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
                    reloadSnapshots()
                    checkpointNotice = "Saved · \(Date.now.formatted(date: .omitted, time: .standard))"
                    memoryStatus = ("Checkpoint saved", .ready)
                } else {
                    memoryStatus = ("Checkpoint failed", .attention)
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
            VStack(alignment: .leading, spacing: 10) {
                memoryEditor("About You (USER.md)", text: $userMemory, limit: LocalMemoryStore.userLimit, minH: 84, maxH: 120)
                memoryEditor("Notes (MEMORY.md)", text: $notesMemory, limit: LocalMemoryStore.memoryLimit, minH: 100, maxH: 160)
                HStack(spacing: 8) {
                    Button("Save Memory", action: saveMemory).buttonStyle(.cloakProminent).controlSize(.small).disabled(!memoryDirty)
                    if memoryStore.hasHermesMemories { Button("Import Hermes", action: importHermes).controlSize(.small) }
                    Button("Open Folder", action: openMemoryFolder).controlSize(.small)
                    Spacer()
                    if let memoryStatus { StatusPill(memoryStatus.text, memoryStatus.tone) }
                }
            }.padding(10).background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
        }
    }

    private func memoryEditor(_ title: String, text: Binding<String>, limit: Int, minH: CGFloat, maxH: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(title).font(.caption.weight(.semibold)); Spacer()
                Text("\(text.wrappedValue.count) / \(limit)").font(.caption.monospacedDigit()).foregroundStyle(text.wrappedValue.count >= limit ? .orange : .secondary)
            }
            TextEditor(text: Binding(get: { text.wrappedValue }, set: { text.wrappedValue = LocalMemoryStore.clamped($0, limit: limit); memoryDirty = true; memoryStatus = nil }))
                .font(.system(.caption, design: .monospaced)).frame(minHeight: minH, maxHeight: maxH).padding(4)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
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

    private func reloadAll(force: Bool = false) {
        reloadGeneration &+= 1
        let gen = reloadGeneration
        let store = memoryStore, syncHermes = settings.localSyncHermesMemory
        Task {
            let (loaded, snaps) = await Task.detached(priority: .userInitiated) { (store.load(syncHermes: syncHermes), LocalKnowledgeHistoryStore.shared.list()) }.value
            guard reloadGeneration == gen else { return }
            recentSnapshots = snaps
            if force || !memoryDirty {
                userMemory = loaded.user; notesMemory = loaded.memory; memoryDirty = false
            }
        }
    }

    private func reloadSnapshots() {
        Task { recentSnapshots = await Task.detached(priority: .userInitiated) { LocalKnowledgeHistoryStore.shared.list() }.value }
    }

    private func saveMemory() {
        do {
            KnowledgeSnapshotCoordinator.capture(reason: "Before editing Memory", settings: settings)
            try memoryStore.save(.init(user: userMemory, memory: notesMemory), syncHermes: settings.localSyncHermesMemory)
            memoryDirty = false
            KnowledgeSnapshotCoordinator.capture(reason: "Saved Memory", settings: settings); reloadSnapshots()
            memoryStatus = (settings.localSyncHermesMemory ? "Synced" : "Saved", .ready)
        } catch { memoryStatus = ("Not saved", .attention) }
    }

    private func importHermes() {
        do {
            KnowledgeSnapshotCoordinator.capture(reason: "Before importing Hermes Memory", settings: settings)
            if let imported = try memoryStore.importFromHermes() {
                userMemory = imported.user; notesMemory = imported.memory; memoryDirty = false
                KnowledgeSnapshotCoordinator.capture(reason: "Imported Hermes Memory", settings: settings); reloadSnapshots()
                memoryStatus = ("Imported", .ready)
            } else { memoryStatus = ("No Hermes files", .off) }
        } catch { memoryStatus = ("Import failed", .attention) }
    }

    private func restoreSnapshot(_ snap: LocalKnowledgeSnapshot) {
        do { _ = try KnowledgeSnapshotCoordinator.restore(snapshotID: snap.id, settings: settings); reloadAll(force: true); memoryStatus = ("Restored", .ready) }
        catch { memoryStatus = ("Restore failed", .blocked) }
    }

    private func openMemoryFolder() {
        try? FileManager.default.createDirectory(at: memoryStore.folder, withIntermediateDirectories: true)
        NSWorkspace.shared.open(memoryStore.folder)
    }
}
