import AppKit
import CloakChat
import SwiftUI

extension LocalMemoryStore {
    static let storageNotice = "Time Machine can back up USER.md and MEMORY.md. Cloak limits file access to your Mac account and keeps Memory out of Spotlight and cloud chats."
}

/// An untouched field inherits the disk value, even when the other field was edited before loading.
struct LocalMemoryDraft {
    let id = UUID()
    var status: (text: String, tone: Tone)?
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

struct LocalMemoryEditor: View {
    let settings: AppSettings
    let store: LocalMemoryStore
    @Binding var draft: LocalMemoryDraft
    let compact: Bool
    var cachedHermesAvailability: Bool?
    var refreshHistory: () -> Void = {}

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            field(compact ? "About You" : "About You (USER.md)", text: $draft.user,
                  limit: LocalMemoryStore.userLimit, height: compact ? 74...110 : 84...120)
            field(compact ? "Notes" : "Notes (MEMORY.md)", text: $draft.notes,
                  limit: LocalMemoryStore.memoryLimit, height: compact ? 90...140 : 100...160)
            HStack(spacing: 8) {
                Button("Save Memory", action: saveMemory).buttonStyle(.cloakProminent).controlSize(.small).disabled(!draft.isDirty)
                if cachedHermesAvailability ?? store.hasHermesMemories { Button("Import Hermes", action: importHermes).controlSize(.small) }
                Button("Open Folder", action: openMemoryFolder).controlSize(.small)
                Spacer()
                if let status = draft.status { StatusPill(status.text, status.tone) }
            }
        }
    }

    private func field(_ title: String, text: Binding<String>, limit: Int, height: ClosedRange<CGFloat>) -> some View {
        let count = text.wrappedValue.count
        return VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(title).font(.caption.weight(.semibold)); Spacer()
                Text("\(count) / \(limit)").font(.caption.monospacedDigit()).foregroundStyle(count >= limit ? .orange : .secondary)
            }
            TextEditor(text: Binding(get: { text.wrappedValue }, set: { value in
                text.wrappedValue = LocalMemoryStore.clamped(value, limit: limit)
                draft.status = nil
            }))
                .font(.system(.caption, design: .monospaced)).frame(minHeight: height.lowerBound, maxHeight: height.upperBound).padding(4)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
        }
    }

    private func saveMemory() {
        do {
            KnowledgeSnapshotCoordinator.capture(reason: "Before editing Memory", settings: settings)
            try draft.save(to: store, syncHermes: settings.localSyncHermesMemory)
            KnowledgeSnapshotCoordinator.capture(reason: "Saved Memory", settings: settings)
            refreshHistory()
            draft.status = (settings.localSyncHermesMemory ? "Synced" : "Saved", .ready)
        } catch { draft.status = ("Not saved", .attention) }
    }

    private func importHermes() {
        do {
            KnowledgeSnapshotCoordinator.capture(reason: "Before importing Hermes Memory", settings: settings)
            if let imported = try store.importFromHermes() {
                draft = LocalMemoryDraft(imported)
                KnowledgeSnapshotCoordinator.capture(reason: "Imported Hermes Memory", settings: settings)
                refreshHistory()
                draft.status = ("Imported", .ready)
            } else { draft.status = ("No Hermes files", .off) }
        } catch { draft.status = ("Import failed", .attention) }
    }

    private func openMemoryFolder() {
        try? FileManager.default.createDirectory(at: store.folder, withIntermediateDirectories: true)
        NSWorkspace.shared.open(store.folder)
    }
}
