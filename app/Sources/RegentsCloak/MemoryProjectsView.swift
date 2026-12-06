import AppKit
import CloakChat
import SwiftUI

/// Unified Memory (`USER.md` / `MEMORY.md` + Hermes sync), Saved Projects, and local
/// Version History (Time Machine) inside Library. Stays synchronized with Settings.
struct MemoryProjectsView: View {
    @Bindable var settings: AppSettings
    private let memoryStore = LocalMemoryStore()

    @State private var userMemory = ""
    @State private var notesMemory = ""
    @State private var memoryDirty = false
    @State private var memoryStatus: (text: String, tone: Tone)?
    @State private var recentSnapshots: [LocalKnowledgeSnapshot] = []
    @State private var editingProfile: ProjectProfile?
    @State private var creatingProject = false
    @State private var deletingProfile: ProjectProfile?
    @State private var showingHistory = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                headerRow
                projectsSection
                memorySection
                snapshotsSection
            }
            .padding(18)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .onAppear { reloadAll() }
        .onReceive(NotificationCenter.default.publisher(for: KnowledgeSnapshotCoordinator.notification)) { _ in
            reloadAll()
        }
        .sheet(isPresented: $creatingProject) {
            ProjectProfileEditorSheet(profile: nil) { saved in
                KnowledgeSnapshotCoordinator.capture(reason: "Before creating project \(saved.name)", settings: settings)
                settings.saveProjectProfile(saved)
                settings.activateProjectProfile(saved.id)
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
            KnowledgeHistorySheet(settings: settings) { restored in
                reloadAll()
                memoryStatus = ("Restored", .ready)
                _ = restored
            }
        }
        .confirmationDialog(
            "Delete “\(deletingProfile?.name ?? "")”",
            isPresented: Binding(get: { deletingProfile != nil }, set: { if !$0 { deletingProfile = nil } }),
            presenting: deletingProfile
        ) { target in
            Button("Delete Project", role: .destructive) {
                KnowledgeSnapshotCoordinator.capture(reason: "Before deleting project \(target.name)", settings: settings)
                settings.deleteProjectProfile(target.id)
                KnowledgeSnapshotCoordinator.capture(reason: "Deleted project \(target.name)", settings: settings)
                reloadSnapshots()
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("Removes this project profile from Cloak. None of your files or chats are deleted.")
        }
    }

    // MARK: - Header

    private var headerRow: some View {
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Text("Memory & Projects")
                        .font(.title.weight(.semibold))
                    if let active = settings.activeProjectProfile {
                        StatusPill(active.name, .ready, symbol: "folder.badge.gearshape")
                    }
                }
                Text("Keep per-project folders, Firewall words, and Hermes-compatible Memory in one place with version rollback.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Button("Save Checkpoint") {
                KnowledgeSnapshotCoordinator.capture(reason: "Manual checkpoint", settings: settings, force: true)
                reloadSnapshots()
                memoryStatus = ("Checkpoint saved", .ready)
            }
            Button("History…") { showingHistory = true }
                .buttonStyle(.borderedProminent)
        }
    }

    // MARK: - Projects

    private var projectsSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Projects")
                    .font(.headline)
                Spacer()
                Button("New Project") { creatingProject = true }
                    .controlSize(.small)
            }

            VStack(spacing: 4) {
                Button {
                    settings.activateProjectProfile(nil)
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: settings.activeProjectProfileID == nil ? "largecircle.fill.circle" : "circle")
                            .foregroundStyle(settings.activeProjectProfileID == nil ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text("No Project")
                                .fontWeight(settings.activeProjectProfileID == nil ? .semibold : .regular)
                            Text("Uses your global approved Library folders and Firewall words.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                    }
                    .padding(.vertical, 4)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(settings.activeProjectProfileID == nil ? .isSelected : [])

                ForEach(settings.projectProfiles) { profile in
                    Divider()
                    let active = settings.activeProjectProfileID == profile.id
                    HStack(spacing: 8) {
                        Button {
                            settings.activateProjectProfile(profile.id)
                        } label: {
                            HStack(spacing: 8) {
                                Image(systemName: active ? "largecircle.fill.circle" : "circle")
                                    .foregroundStyle(active ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                                    .accessibilityHidden(true)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(profile.name)
                                        .fontWeight(active ? .semibold : .regular)
                                    let summary = profile.summaryParts.isEmpty
                                        ? "No folders or shielded words yet"
                                        : profile.summaryParts.joined(separator: " · ")
                                    Text(summary)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                Spacer()
                            }
                            .padding(.vertical, 4)
                            .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(active ? .isSelected : [])

                        Button("Edit") { editingProfile = profile }
                            .controlSize(.small)

                        Button(role: .destructive) {
                            deletingProfile = profile
                        } label: {
                            Label("Delete project", systemImage: "trash")
                                .labelStyle(.iconOnly)
                                .foregroundStyle(.red)
                        }
                        .buttonStyle(.borderless)
                        .accessibilityLabel("Delete project \(profile.name)")
                        .tip("Delete \(profile.name)")
                    }
                }
            }
            .padding(10)
            .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
        }
    }

    // MARK: - Local Memory (USER.md & MEMORY.md)

    private var memorySection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                Text("Memory")
                    .font(.headline)
                StatusPill(settings.localUseMemory ? "Shared with Local" : "Off", settings.localUseMemory ? .ready : .off)
                Spacer()
                Toggle("Use in Local Chat", isOn: $settings.localUseMemory)
                    .toggleStyle(.switch)
                    .controlSize(.small)
                Toggle("Hermes sync", isOn: $settings.localSyncHermesMemory)
                    .toggleStyle(.switch)
                    .controlSize(.small)
            }

            Text("Hermes-compatible USER.md and MEMORY.md, stored owner-only on this Mac and excluded from Spotlight and Time Machine. Cloud modes never read them.")
                .font(.caption)
                .foregroundStyle(.secondary)

            VStack(alignment: .leading, spacing: 10) {
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text("About You (USER.md)")
                            .font(.caption.weight(.semibold))
                        Spacer()
                        Text("\(userMemory.count) / \(LocalMemoryStore.userLimit)")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(userMemory.count >= LocalMemoryStore.userLimit ? .orange : .secondary)
                    }
                    TextEditor(text: Binding(
                        get: { userMemory },
                        set: {
                            userMemory = LocalMemoryStore.clamped($0, limit: LocalMemoryStore.userLimit)
                            memoryDirty = true
                            memoryStatus = nil
                        }
                    ))
                    .font(.system(.caption, design: .monospaced))
                    .frame(minHeight: 84, maxHeight: 120)
                    .padding(4)
                    .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
                    .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
                }

                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text("Notes (MEMORY.md)")
                            .font(.caption.weight(.semibold))
                        Spacer()
                        Text("\(notesMemory.count) / \(LocalMemoryStore.memoryLimit)")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(notesMemory.count >= LocalMemoryStore.memoryLimit ? .orange : .secondary)
                    }
                    TextEditor(text: Binding(
                        get: { notesMemory },
                        set: {
                            notesMemory = LocalMemoryStore.clamped($0, limit: LocalMemoryStore.memoryLimit)
                            memoryDirty = true
                            memoryStatus = nil
                        }
                    ))
                    .font(.system(.caption, design: .monospaced))
                    .frame(minHeight: 100, maxHeight: 160)
                    .padding(4)
                    .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
                    .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
                }

                HStack(spacing: 8) {
                    Button("Save Memory") { saveMemory() }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                        .disabled(!memoryDirty)
                    if memoryStore.hasHermesMemories {
                        Button("Import Hermes") { importHermes() }
                            .controlSize(.small)
                    }
                    Button("Open Folder") { openMemoryFolder() }
                        .controlSize(.small)
                    Spacer()
                    if let memoryStatus {
                        StatusPill(memoryStatus.text, memoryStatus.tone)
                    }
                }
            }
            .padding(10)
            .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
        }
    }

    // MARK: - Recent Time Machine Snapshots

    private var snapshotsSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Recent Snapshots")
                    .font(.headline)
                Spacer()
                Button("Browse All (\(recentSnapshots.count))…") { showingHistory = true }
                    .controlSize(.small)
            }

            if recentSnapshots.isEmpty {
                Text("Snapshots appear here automatically whenever you edit Memory, Projects, or your AI Profile.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
            } else {
                VStack(spacing: 6) {
                    ForEach(recentSnapshots.prefix(3)) { snap in
                        HStack(spacing: 8) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(snap.reason)
                                    .font(.callout.weight(.medium))
                                Text("\(snap.createdAt.formatted(date: .abbreviated, time: .shortened)) · \(snap.summary)")
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            Button("Restore") { restoreSnapshot(snap) }
                                .controlSize(.small)
                        }
                        .padding(8)
                        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                    }
                }
            }
        }
    }

    // MARK: - Helpers

    private func reloadAll() {
        let store = memoryStore
        let syncHermes = settings.localSyncHermesMemory
        Task {
            let (loaded, snaps) = await Task.detached(priority: .userInitiated) {
                (store.load(syncHermes: syncHermes), LocalKnowledgeHistoryStore.shared.list())
            }.value
            userMemory = loaded.user
            notesMemory = loaded.memory
            memoryDirty = false
            recentSnapshots = snaps
        }
    }

    private func reloadSnapshots() {
        Task {
            let snaps = await Task.detached(priority: .userInitiated) {
                LocalKnowledgeHistoryStore.shared.list()
            }.value
            recentSnapshots = snaps
        }
    }

    private func saveMemory() {
        do {
            KnowledgeSnapshotCoordinator.capture(reason: "Before editing Memory", settings: settings)
            try memoryStore.save(
                LocalMemoryStore.Contents(user: userMemory, memory: notesMemory),
                syncHermes: settings.localSyncHermesMemory
            )
            memoryDirty = false
            KnowledgeSnapshotCoordinator.capture(reason: "Saved Memory", settings: settings)
            reloadSnapshots()
            memoryStatus = (settings.localSyncHermesMemory ? "Synced" : "Saved", .ready)
        } catch {
            memoryStatus = ("Not saved", .attention)
        }
    }

    private func importHermes() {
        do {
            KnowledgeSnapshotCoordinator.capture(reason: "Before importing Hermes Memory", settings: settings)
            if let imported = try memoryStore.importFromHermes() {
                userMemory = imported.user
                notesMemory = imported.memory
                memoryDirty = false
                KnowledgeSnapshotCoordinator.capture(reason: "Imported Hermes Memory", settings: settings)
                reloadSnapshots()
                memoryStatus = ("Imported", .ready)
            } else {
                memoryStatus = ("No Hermes files", .off)
            }
        } catch {
            memoryStatus = ("Import failed", .attention)
        }
    }

    private func restoreSnapshot(_ snap: LocalKnowledgeSnapshot) {
        do {
            _ = try KnowledgeSnapshotCoordinator.restore(snapshotID: snap.id, settings: settings)
            reloadAll()
            memoryStatus = ("Restored", .ready)
        } catch {
            memoryStatus = ("Restore failed", .blocked)
        }
    }

    private func openMemoryFolder() {
        try? FileManager.default.createDirectory(at: memoryStore.folder, withIntermediateDirectories: true)
        NSWorkspace.shared.open(memoryStore.folder)
    }
}
