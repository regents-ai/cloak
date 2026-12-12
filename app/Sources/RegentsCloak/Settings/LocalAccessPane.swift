import AppKit
import CloakChat
import CloakControl
import SwiftUI

/// An untouched field inherits the disk value, even when the other field was edited before loading.
struct LocalMemoryDraft {
    let id = UUID()
    var loaded: LocalMemoryStore.Contents?
    private var editedUser: String?, editedNotes: String?

    init(_ loaded: LocalMemoryStore.Contents? = nil) { self.loaded = loaded }
    var isDirty: Bool { editedUser != nil || editedNotes != nil }
    var user: String {
        get { editedUser ?? loaded?.user ?? "" }
        set { editedUser = newValue }
    }
    var notes: String {
        get { editedNotes ?? loaded?.memory ?? "" }
        set { editedNotes = newValue }
    }

    mutating func save(to store: LocalMemoryStore, syncHermes: Bool) throws {
        if loaded == nil { loaded = store.load(syncHermes: syncHermes) }
        let contents = LocalMemoryStore.Contents(user: user, memory: notes)
        try store.save(contents, syncHermes: syncHermes)
        self = LocalMemoryDraft(contents)
    }
}

/// Opt-in offline context and macOS Personal Data connectors, used only by Local.
struct LocalAccessPane: View {
    @Bindable var settings: AppSettings
    private let memoryStore = LocalMemoryStore()

    @State private var memory = LocalMemoryDraft()
    @State private var memoryStatus: (text: String, tone: Tone)?
    @State private var ragStats = LocalFolderRAGStats.empty; @State private var isReindexingRAG = false
    @State private var statsRead: Task<Void, Never>?
    @State private var confirmingClearIndex = false
    @State private var hasHermesMemories = false
    @State private var calendarStatus: PersonalDataConnectors.AccessStatus = .notDetermined
    @State private var remindersStatus: PersonalDataConnectors.AccessStatus = .notDetermined
    @State private var contactsStatus: PersonalDataConnectors.AccessStatus = .notDetermined

    var body: some View {
        Form {
            Section {
                HStack {
                    Label("Only Local chats use what you turn on here. NEAR AI, Private Cloud and Anon Inference never read it.", systemImage: "checkmark.shield.fill")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button("Open Library…") { AppDelegate.current?.showLocalWorkspace(page: .library) }.controlSize(.small)
                }
            }

            Section("Context") {
                Row("Mac info", note: "Shares the date, time, timezone, Mac model, chip, RAM, macOS version and free disk space with Local. Never serial numbers, usernames or network addresses.") {
                    Switch("Mac info", isOn: $settings.localShareMacInfo)
                }
                Row("Portable AI Profile", note: "Shares approved items from selected AI Profile categories with Local chats. Manage items, ChatGPT/Claude imports, and Version History in Library.") {
                    Switch("Portable AI Profile", isOn: $settings.localUseAIProfile)
                }
                let fmStatus = AppleFoundationEngine.currentStatus()
                Row("Apple Foundation Models", note: fmStatus.explanation) {
                    HStack(spacing: 8) {
                        StatusPill(fmStatus.pillLabel, fmStatus.isAvailable ? .ready : (fmStatus == .modelNotReady ? .working : .off))
                        Switch("Apple Foundation Models", isOn: $settings.localUseAppleFoundationModels)
                    }
                }
                Row("Memory", note: "Hermes-compatible memory (USER.md and MEMORY.md), readable only by you on this Mac and kept out of Spotlight and Time Machine. Only Local uses it.") {
                    Switch("Memory", isOn: $settings.localUseMemory)
                }

                if settings.localUseMemory {
                    Row("Hermes sync", note: "Mirrors USER.md and MEMORY.md with ~/.hermes/memories, so Hermes Agent and Local share the same memory.") {
                        Switch("Hermes sync", isOn: $settings.localSyncHermesMemory)
                    }
                    VStack(alignment: .leading, spacing: 10) {
                        memoryEditor(title: "About You", text: $memory.user, limit: LocalMemoryStore.userLimit, minH: 74, maxH: 110)
                        memoryEditor(title: "Notes", text: $memory.notes, limit: LocalMemoryStore.memoryLimit, minH: 90, maxH: 140)
                        HStack(spacing: 8) {
                            Button("Save Memory", action: saveMemory).buttonStyle(.cloakProminent).controlSize(.small).disabled(!memory.isDirty)
                            if hasHermesMemories { Button("Import Hermes", action: importHermes).controlSize(.small) }
                            Button("Open Folder", action: openMemoryFolder).controlSize(.small)
                            Spacer()
                            if let memoryStatus { StatusPill(memoryStatus.text, memoryStatus.tone) }
                        }
                    }.padding(.vertical, 4)
                }
            }

            Section {
                if let project = settings.activeProjectProfile {
                    HStack(spacing: 6) {
                        StatusPill("Project: \(project.name)", .ready, symbol: "folder.badge.gearshape")
                        Text("Library and Local use this project’s folders instead of the list below.").font(.caption).foregroundStyle(.secondary)
                    }
                }
                ApprovedFoldersRows(folders: $settings.localApprovedFolders, emptyText: "No folders yet. Local and the Quick Bar can search text, PDFs and code in folders you add.")
                HStack {
                    Button("Add Folder…") {
                        pickLocalFolders(title: "Add Folder", message: "Cloak reads text, PDFs and code in this folder on this Mac. Nothing is uploaded.", existing: settings.localApprovedFolders) {
                            settings.localApprovedFolders = $0
                        }
                    }
                    Spacer()
                    Text("Hidden files and private keys are always skipped.").font(.caption).foregroundStyle(.secondary)
                }
                if isReindexingRAG || !settings.localApprovedFolders.isEmpty || ragStats.chunkCount > 0 {
                    HStack(spacing: 8) {
                        if isReindexingRAG { StatusPill("Indexing", .working) }
                        else {
                            Text("Index: \(ragStats.fileCount.formatted()) \(ragStats.fileCount == 1 ? "file" : "files") · \(CloakByteFormat.string(ragStats.databaseBytes))")
                                .font(.caption).foregroundStyle(.secondary).monospacedDigit()
                        }
                        Spacer()
                        Button("Re-index") { updateIndex() }.controlSize(.small).disabled(isReindexingRAG || settings.localApprovedFolders.isEmpty)
                        if ragStats.chunkCount > 0 { Button("Clear Index") { confirmingClearIndex = true }.controlSize(.small).disabled(isReindexingRAG) }
                    }
                }
            } header: { Text("Folders") } footer: {
                Text("Indexed on this Mac, out of Spotlight and Time Machine. Quick Bar questions to the cloud pass the Firewall first.")
            }

            Section {
                connectorRow(title: "Calendar", note: "Local can read your Calendar events for the next 7 days. macOS asks for permission when you switch this on.", status: calendarStatus, privacyPane: "Privacy_Calendars",
                             isOn: permissionBinding(\.localUseCalendar, request: PersonalDataConnectors.requestCalendarAccess, refresh: { calendarStatus = PersonalDataConnectors.calendarStatus() }))
                connectorRow(title: "Reminders", note: "Local can read your open Reminders. macOS asks for permission when you switch this on.", status: remindersStatus, privacyPane: "Privacy_Reminders",
                             isOn: permissionBinding(\.localUseReminders, request: PersonalDataConnectors.requestRemindersAccess, refresh: { remindersStatus = PersonalDataConnectors.remindersStatus() }))
                connectorRow(title: "Contacts", note: "Local looks up a contact only when you name them in a Local chat. It never loads your whole address book.", status: contactsStatus, privacyPane: "Privacy_Contacts",
                             isOn: permissionBinding(\.localUseContacts, request: PersonalDataConnectors.requestContactsAccess, refresh: { contactsStatus = PersonalDataConnectors.contactsStatus() }))
            } header: { Text("Personal Data") } footer: {
                Text("You can also attach files, photos, audio and video to a Local chat.").font(.caption).foregroundStyle(.secondary)
            }
        }
        .task { await loadMemory() }
        .onAppear { refreshStatuses(); refreshRAGStats() }
        .onReturn { refreshStatuses(); refreshRAGStats() }
        .onChange(of: settings.localApprovedFolders) { updateIndex() }
        .confirmationDialog("Clear Local Search Index?", isPresented: $confirmingClearIndex) {
            Button("Clear Index", role: .destructive) { updateIndex(clear: true) }
            Button("Cancel", role: .cancel) {}
        } message: { Text("Removes cached search passages from Cloak's local database. Your files stay untouched and can be re-indexed anytime.") }
    }

    private func memoryEditor(title: String, text: Binding<String>, limit: Int, minH: CGFloat, maxH: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(title).font(.caption.weight(.semibold)); Spacer()
                Text("\(text.wrappedValue.count) / \(limit)").font(.caption.monospacedDigit()).foregroundStyle(text.wrappedValue.count >= limit ? .orange : .secondary)
            }
            TextEditor(text: Binding(get: { text.wrappedValue }, set: { text.wrappedValue = LocalMemoryStore.clamped($0, limit: limit); memoryStatus = nil }))
                .font(.system(.caption, design: .monospaced)).frame(minHeight: minH, maxHeight: maxH).padding(4)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
        }
    }

    private func connectorRow(title: String, note: String, status: PersonalDataConnectors.AccessStatus, privacyPane: String, isOn: Binding<Bool>) -> some View {
        Row(title, note: note) {
            VStack(alignment: .trailing, spacing: 4) {
                Switch(title, isOn: isOn)
                if status == .denied || status == .restricted {
                    HStack(spacing: 4) {
                        StatusPill(status.label, .blocked)
                        Button("Open Settings") {
                            if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(privacyPane)") { NSWorkspace.shared.open(url) }
                        }.controlSize(.mini)
                    }
                }
            }
        }
    }

    private func loadMemory() async {
        let store = memoryStore, syncHermes = settings.localSyncHermesMemory, draft = memory.id
        let (loaded, hermes) = await Task.detached(priority: .userInitiated) { (store.load(syncHermes: syncHermes), store.hasHermesMemories) }.value
        if Task.isCancelled { return }
        hasHermesMemories = hermes
        if memory.id == draft { memory.loaded = loaded }
    }

    private func saveMemory() {
        do {
            KnowledgeSnapshotCoordinator.capture(reason: "Before editing Memory", settings: settings)
            try memory.save(to: memoryStore, syncHermes: settings.localSyncHermesMemory)
            KnowledgeSnapshotCoordinator.capture(reason: "Saved Memory", settings: settings)
            memoryStatus = (settings.localSyncHermesMemory ? "Synced" : "Saved", .ready)
        } catch { memoryStatus = ("Not saved", .attention) }
    }

    private func importHermes() {
        do {
            KnowledgeSnapshotCoordinator.capture(reason: "Before importing Hermes Memory", settings: settings)
            if let imported = try memoryStore.importFromHermes() {
                memory = LocalMemoryDraft(imported)
                KnowledgeSnapshotCoordinator.capture(reason: "Imported Hermes Memory", settings: settings)
                memoryStatus = ("Imported", .ready)
            } else { memoryStatus = ("No Hermes files", .off) }
        } catch { memoryStatus = ("Import failed", .attention) }
    }

    private func openMemoryFolder() {
        try? FileManager.default.createDirectory(at: memoryStore.folder, withIntermediateDirectories: true)
        NSWorkspace.shared.open(memoryStore.folder)
    }

    private func refreshRAGStats() {
        if isReindexingRAG { return }
        statsRead?.cancel()
        statsRead = Task {
            let stats = await Task.detached(priority: .utility) { LocalFolderRAGIndex.shared.stats() }.value
            if !Task.isCancelled { ragStats = stats }
        }
    }

    private func updateIndex(clear: Bool = false) {
        guard !isReindexingRAG else { return }
        statsRead?.cancel()
        isReindexingRAG = true
        let folders = settings.localApprovedFolders
        Task {
            let stats = await Task.detached(priority: .utility) {
                let index = LocalFolderRAGIndex.shared
                if clear { index.clear(); return LocalFolderRAGStats.empty }
                return index.index(folders: folders)
            }.value
            isReindexingRAG = false
            if settings.localApprovedFolders == folders { ragStats = stats }
            else { updateIndex() }
        }
    }

    private func permissionBinding(_ keyPath: ReferenceWritableKeyPath<AppSettings, Bool>, request: @escaping @Sendable () async -> Bool, refresh: @escaping @MainActor () -> Void) -> Binding<Bool> {
        let appSettings = settings
        return Binding(
            get: { MainActor.assumeIsolated { appSettings[keyPath: keyPath] } },
            set: { enable in
                MainActor.assumeIsolated {
                    guard enable else { appSettings[keyPath: keyPath] = false; return }
                    Task { @MainActor in let granted = await request(); refresh(); appSettings[keyPath: keyPath] = granted }
                }
            })
    }

    private func refreshStatuses() {
        Task {
            let (cal, rem, con) = await Task.detached(priority: .userInitiated) {
                (PersonalDataConnectors.calendarStatus(), PersonalDataConnectors.remindersStatus(), PersonalDataConnectors.contactsStatus())
            }.value
            calendarStatus = cal; remindersStatus = rem; contactsStatus = con
            if cal != .authorized && settings.localUseCalendar { settings.localUseCalendar = false }
            if rem != .authorized && settings.localUseReminders { settings.localUseReminders = false }
            if con != .authorized && settings.localUseContacts { settings.localUseContacts = false }
        }
    }
}

struct ApprovedFoldersRows: View {
    @Binding var folders: [String]; let emptyText: String
    @State private var shownLimit = 20
    var body: some View {
        if folders.isEmpty {
            Text(emptyText).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        } else {
            ForEach(Array(folders.prefix(shownLimit).enumerated()), id: \.offset) { _, path in
                HStack(spacing: 8) {
                    Image(systemName: "folder").foregroundStyle(.secondary).accessibilityHidden(true)
                    Text(abbreviateHomePath(path)).font(.callout).lineLimit(1).truncationMode(.middle).help(path)
                    Spacer(minLength: 8)
                    Button("Remove", role: .destructive) { folders.removeAll { $0 == path } }.controlSize(.small).fixedSize()
                }
            }
            if folders.count > shownLimit {
                let rem = folders.count - shownLimit
                let step = min(20, rem)
                HStack(spacing: 10) {
                    Button("Show \(step.formatted()) more (\(rem.formatted()) left)") { shownLimit += 20 }
                        .buttonStyle(.link).font(.caption).monospacedDigit()
                    if shownLimit > 20 { Button("Show fewer") { shownLimit = 20 }.buttonStyle(.link).font(.caption) }
                }
            } else if folders.count > 20 && shownLimit > 20 {
                Button("Show fewer") { shownLimit = 20 }.buttonStyle(.link).font(.caption)
            }
        }
    }
}

@MainActor
func pickLocalFolders(title: String, message: String, existing: [String], onUpdate: @escaping ([String]) -> Void) {
    let panel = NSOpenPanel()
    panel.title = title; panel.message = message; panel.canChooseFiles = false; panel.canChooseDirectories = true; panel.allowsMultipleSelection = true
    let apply: (NSApplication.ModalResponse) -> Void = { response in
        guard response == .OK else { return }
        var updated = existing
        for url in panel.urls { let p = url.standardizedFileURL.path; if !updated.contains(p) { updated.append(p) } }
        onUpdate(updated)
    }
    if let window = NSApp.keyWindow { panel.beginSheetModal(for: window, completionHandler: apply) } else { panel.begin(completionHandler: apply) }
}

func abbreviateHomePath(_ path: String) -> String {
    let home = FileManager.default.homeDirectoryForCurrentUser.path
    return path.hasPrefix(home) ? "~" + path.dropFirst(home.count) : path
}
