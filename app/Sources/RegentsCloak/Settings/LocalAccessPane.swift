import AppKit
import CloakChat
import CloakControl
import SwiftUI

/// Opt-in offline context and macOS Personal Data connectors, used only by Local.
/// Nothing configured here is ever sent to NEAR, Venice, Boundless, or Anon V.
struct LocalAccessPane: View {
    @Bindable var settings: AppSettings
    private let memoryStore = LocalMemoryStore()

    @State private var userMemory = ""
    @State private var notesMemory = ""
    @State private var memoryDirty = false
    @State private var memoryStatus: (text: String, tone: Tone)?
    @State private var ragStats = LocalFolderRAGStats.empty
    @State private var isReindexingRAG = false
    @State private var hasHermesMemories = false
    @State private var calendarStatus: PersonalDataConnectors.AccessStatus = .notDetermined
    @State private var remindersStatus: PersonalDataConnectors.AccessStatus = .notDetermined
    @State private var contactsStatus: PersonalDataConnectors.AccessStatus = .notDetermined

    var body: some View {
        Form {
            Section {
                HStack {
                    Label("Only Local chats use what you turn on here. NEAR AI, Private Cloud and Anon Inference never read it.", systemImage: "checkmark.shield.fill")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button("Open Library…") {
                        AppDelegate.current?.showLocalWorkspace()
                    }
                    .controlSize(.small)
                }
            }

            Section("Context") {
                Row(
                    "Mac info",
                    note: "Shares the date, time, timezone, Mac model, chip, RAM, macOS version and free disk space with Local. Never serial numbers, usernames or network addresses."
                ) {
                    Switch("Mac info", isOn: $settings.localShareMacInfo)
                }

                Row(
                    "Portable AI Profile",
                    note: "Shares approved items from selected AI Profile categories with Local chats. Manage items, ChatGPT/Claude imports, and Version History in Library."
                ) {
                    Switch("Portable AI Profile", isOn: $settings.localUseAIProfile)
                }

                let fmStatus = AppleFoundationEngine.currentStatus()
                Row(
                    "Apple Foundation Models",
                    note: fmStatus.explanation
                ) {
                    HStack(spacing: 8) {
                        StatusPill(
                            fmStatus.pillLabel,
                            fmStatus.isAvailable ? .ready : (fmStatus == .modelNotReady ? .working : .off)
                        )
                        Switch("Apple Foundation Models", isOn: $settings.localUseAppleFoundationModels)
                    }
                }

                Row(
                    "Memory",
                    note: "Hermes-compatible memory (USER.md and MEMORY.md), readable only by you on this Mac and kept out of Spotlight and Time Machine. Only Local uses it."
                ) {
                    Switch("Memory", isOn: $settings.localUseMemory)
                }

                if settings.localUseMemory {
                    Row(
                        "Hermes sync",
                        note: "Mirrors USER.md and MEMORY.md with ~/.hermes/memories, so Hermes Agent and Local share the same memory."
                    ) {
                        Switch("Hermes sync", isOn: $settings.localSyncHermesMemory)
                    }

                    VStack(alignment: .leading, spacing: 10) {
                        VStack(alignment: .leading, spacing: 4) {
                            HStack {
                                Text("About You")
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
                                }))
                                .font(.system(.caption, design: .monospaced))
                                .frame(minHeight: 74, maxHeight: 110)
                                .padding(4)
                                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
                                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
                        }

                        VStack(alignment: .leading, spacing: 4) {
                            HStack {
                                Text("Notes")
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
                                }))
                                .font(.system(.caption, design: .monospaced))
                                .frame(minHeight: 90, maxHeight: 140)
                                .padding(4)
                                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
                                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
                        }

                        HStack(spacing: 8) {
                            Button("Save Memory") { saveMemory() }
                                .buttonStyle(.borderedProminent)
                                .controlSize(.small)
                                .disabled(!memoryDirty)
                            if hasHermesMemories {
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
                    .padding(.vertical, 4)
                }
            }

            Section {
                if let project = settings.activeProjectProfile {
                    HStack(spacing: 6) {
                        StatusPill("Project: \(project.name)", .ready, symbol: "folder.badge.gearshape")
                        Text("Library and Local use this project’s folders instead of the list below.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                ApprovedFoldersRows(
                    folders: $settings.localApprovedFolders,
                    emptyText: "No folders yet. Local and the Quick Bar can search text, PDFs and code in folders you add.")
                HStack {
                    Button("Add Folder…") {
                        pickLocalFolders(
                            title: "Add Folder",
                            message: "Cloak reads text, PDFs and code in this folder on this Mac. Nothing is uploaded.",
                            existing: settings.localApprovedFolders
                        ) {
                            settings.localApprovedFolders = $0
                            reindexApprovedFolders()
                        }
                    }
                    Spacer()
                    Text("Hidden files and private keys are always skipped.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                if !settings.localApprovedFolders.isEmpty || ragStats.chunkCount > 0 {
                    HStack(spacing: 8) {
                        if isReindexingRAG {
                            StatusPill("Indexing", .working)
                        } else {
                            let sizeText = ByteCountFormatter.string(fromByteCount: ragStats.databaseBytes, countStyle: .file)
                            Text("Index: \(ragStats.fileCount) files · \(sizeText)")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .monospacedDigit()
                        }
                        Spacer()
                        Button("Re-index") {
                            reindexApprovedFolders()
                        }
                        .controlSize(.small)
                        .disabled(isReindexingRAG || settings.localApprovedFolders.isEmpty)
                        if ragStats.chunkCount > 0 {
                            Button("Clear Index") {
                                clearRAGIndex()
                            }
                            .controlSize(.small)
                            .disabled(isReindexingRAG)
                        }
                    }
                }
            } header: {
                Text("Folders")
            } footer: {
                Text("Indexed on this Mac, out of Spotlight and Time Machine. Quick Bar questions to the cloud pass the Firewall first.")
            }

            Section {
                connectorRow(
                    title: "Calendar",
                    note: "Local can read your Calendar events for the next 7 days. macOS asks for permission when you switch this on.",
                    status: calendarStatus,
                    privacyPane: "Privacy_Calendars",
                    isOn: permissionBinding(
                        \.localUseCalendar,
                        request: PersonalDataConnectors.requestCalendarAccess,
                        refresh: { calendarStatus = PersonalDataConnectors.calendarStatus() }))

                connectorRow(
                    title: "Reminders",
                    note: "Local can read your open Reminders. macOS asks for permission when you switch this on.",
                    status: remindersStatus,
                    privacyPane: "Privacy_Reminders",
                    isOn: permissionBinding(
                        \.localUseReminders,
                        request: PersonalDataConnectors.requestRemindersAccess,
                        refresh: { remindersStatus = PersonalDataConnectors.remindersStatus() }))

                connectorRow(
                    title: "Contacts",
                    note: "Local looks up a contact only when you name them in a Local chat. It never loads your whole address book.",
                    status: contactsStatus,
                    privacyPane: "Privacy_Contacts",
                    isOn: permissionBinding(
                        \.localUseContacts,
                        request: PersonalDataConnectors.requestContactsAccess,
                        refresh: { contactsStatus = PersonalDataConnectors.contactsStatus() }))
            } header: {
                Text("Personal Data")
            } footer: {
                Text("You can also attach files, photos, audio and video to a Local chat.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .onAppear {
            loadMemory()
            refreshStatuses()
            refreshRAGStats()
        }
        .onReturn {
            refreshStatuses()
            refreshRAGStats()
        }
        .onChange(of: settings.localApprovedFolders) {
            reindexApprovedFolders()
        }
    }

    @ViewBuilder
    private func connectorRow(
        title: String,
        note: String,
        status: PersonalDataConnectors.AccessStatus,
        privacyPane: String,
        isOn: Binding<Bool>
    ) -> some View {
        Row(title, note: note) {
            VStack(alignment: .trailing, spacing: 4) {
                Switch(title, isOn: isOn)
                if status == .denied || status == .restricted {
                    HStack(spacing: 4) {
                        StatusPill(status.label, .blocked)
                        Button("Open Settings") {
                            if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(privacyPane)") {
                                NSWorkspace.shared.open(url)
                            }
                        }
                        .controlSize(.mini)
                    }
                }
            }
        }
    }

    private func loadMemory() {
        let store = memoryStore
        let syncHermes = settings.localSyncHermesMemory
        Task {
            let (loaded, hermes) = await Task.detached(priority: .userInitiated) {
                (store.load(syncHermes: syncHermes), store.hasHermesMemories)
            }.value
            userMemory = loaded.user
            notesMemory = loaded.memory
            hasHermesMemories = hermes
            memoryDirty = false
        }
    }

    private func saveMemory() {
        do {
            KnowledgeSnapshotCoordinator.capture(reason: "Before editing Memory", settings: settings)
            try memoryStore.save(
                LocalMemoryStore.Contents(user: userMemory, memory: notesMemory),
                syncHermes: settings.localSyncHermesMemory)
            memoryDirty = false
            KnowledgeSnapshotCoordinator.capture(reason: "Saved Memory", settings: settings)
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
                memoryStatus = ("Imported", .ready)
            } else {
                memoryStatus = ("No Hermes files", .off)
            }
        } catch {
            memoryStatus = ("Import failed", .attention)
        }
    }

    private func openMemoryFolder() {
        try? FileManager.default.createDirectory(at: memoryStore.folder, withIntermediateDirectories: true)
        NSWorkspace.shared.open(memoryStore.folder)
    }

    private func refreshRAGStats() {
        Task {
            let stats = await Task.detached(priority: .utility) {
                LocalFolderRAGIndex.shared.stats()
            }.value
            ragStats = stats
        }
    }

    private func reindexApprovedFolders() {
        let folders = settings.localApprovedFolders
        guard !isReindexingRAG else { return }
        isReindexingRAG = true
        Task {
            let updated = await Task.detached(priority: .utility) {
                LocalFolderRAGIndex.shared.index(folders: folders)
            }.value
            ragStats = updated
            isReindexingRAG = false
        }
    }

    private func clearRAGIndex() {
        Task {
            await Task.detached(priority: .utility) {
                LocalFolderRAGIndex.shared.clear()
            }.value
            ragStats = .empty
        }
    }

    private func permissionBinding(
        _ keyPath: ReferenceWritableKeyPath<AppSettings, Bool>,
        request: @escaping @Sendable () async -> Bool,
        refresh: @escaping @MainActor () -> Void
    ) -> Binding<Bool> {
        let appSettings = settings
        return Binding(
            get: { MainActor.assumeIsolated { appSettings[keyPath: keyPath] } },
            set: { enable in
                MainActor.assumeIsolated {
                    guard enable else {
                        appSettings[keyPath: keyPath] = false
                        return
                    }
                    Task { @MainActor in
                        let granted = await request()
                        refresh()
                        appSettings[keyPath: keyPath] = granted
                    }
                }
            })
    }

    private func refreshStatuses() {
        Task {
            let (cal, rem, con) = await Task.detached(priority: .userInitiated) {
                (
                    PersonalDataConnectors.calendarStatus(),
                    PersonalDataConnectors.remindersStatus(),
                    PersonalDataConnectors.contactsStatus()
                )
            }.value
            calendarStatus = cal
            remindersStatus = rem
            contactsStatus = con
            if calendarStatus != .authorized && settings.localUseCalendar { settings.localUseCalendar = false }
            if remindersStatus != .authorized && settings.localUseReminders { settings.localUseReminders = false }
            if contactsStatus != .authorized && settings.localUseContacts { settings.localUseContacts = false }
        }
    }
}

struct ApprovedFoldersRows: View {
    @Binding var folders: [String]
    let emptyText: String

    var body: some View {
        if folders.isEmpty {
            Text(emptyText)
                .font(.caption)
                .foregroundStyle(.secondary)
        } else {
            ForEach(folders, id: \.self) { path in
                HStack(spacing: 8) {
                    Image(systemName: "folder")
                        .foregroundStyle(.secondary)
                        .accessibilityHidden(true)
                    Text(abbreviateHomePath(path))
                        .font(.callout)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer()
                    Button("Remove", role: .destructive) {
                        folders.removeAll { $0 == path }
                    }
                    .controlSize(.small)
                }
            }
        }
    }
}

@MainActor
func pickLocalFolders(
    title: String,
    message: String,
    existing: [String],
    onUpdate: @escaping ([String]) -> Void
) {
    let panel = NSOpenPanel()
    panel.title = title
    panel.message = message
    panel.canChooseFiles = false
    panel.canChooseDirectories = true
    panel.allowsMultipleSelection = true
    let apply: (NSApplication.ModalResponse) -> Void = { response in
        guard response == .OK else { return }
        var updated = existing
        for url in panel.urls {
            let path = url.standardizedFileURL.path
            if !updated.contains(path) {
                updated.append(path)
            }
        }
        onUpdate(updated)
    }
    if let window = NSApp.keyWindow {
        panel.beginSheetModal(for: window, completionHandler: apply)
    } else {
        panel.begin(completionHandler: apply)
    }
}

func abbreviateHomePath(_ path: String) -> String {
    let home = FileManager.default.homeDirectoryForCurrentUser.path
    return path.hasPrefix(home) ? "~" + path.dropFirst(home.count) : path
}
