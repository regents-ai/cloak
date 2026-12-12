import CloakChat
import SwiftUI

struct ProjectProfileEditorSheet: View {
    let existing: ProjectProfile?; let onSave: (ProjectProfile) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var name: String; @State private var route: ProjectProfile.RoutePreference
    @State private var doorModelOverride: String; @State private var privateTerms: String
    @State private var approvedFolders: [String]; @State private var localNotes: String

    init(profile: ProjectProfile?, onSave: @escaping (ProjectProfile) -> Void) {
        self.existing = profile; self.onSave = onSave
        _name = State(initialValue: profile?.name ?? "")
        _route = State(initialValue: profile?.route ?? .keepCurrent)
        _doorModelOverride = State(initialValue: profile?.doorModelOverride ?? "")
        _privateTerms = State(initialValue: profile?.privateTerms ?? "")
        _approvedFolders = State(initialValue: profile?.approvedFolders ?? [])
        _localNotes = State(initialValue: profile?.localNotes ?? "")
    }

    private var hasUnsavedChanges: Bool {
        if let existing {
            return name != existing.name ||
                route != existing.route ||
                doorModelOverride != existing.doorModelOverride ||
                privateTerms != existing.privateTerms ||
                approvedFolders != existing.approvedFolders ||
                localNotes != existing.localNotes
        }
        return !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ||
            route != .keepCurrent ||
            !doorModelOverride.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ||
            !privateTerms.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ||
            !approvedFolders.isEmpty ||
            !localNotes.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private func clampedBinding(_ source: Binding<String>, limit: Int) -> Binding<String> {
        Binding(get: { source.wrappedValue }, set: { source.wrappedValue = ProjectProfile.clampLength($0, limit: limit) })
    }

    var body: some View {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        ActionSheetChrome(title: existing == nil ? "New Project" : "Edit Project", width: 520, minWidth: 320, minHeight: 420, height: 560) {
            Form {
                Section {
                    TextField("Project name", text: clampedBinding($name, limit: ProjectProfile.nameLimit), prompt: Text("e.g. Acme Client Audit"))
                    SettingsMenuRow("Preferred route", value: route.title, selection: $route) {
                        ForEach(ProjectProfile.RoutePreference.allCases) { Text($0.title).tag($0) }
                    }
                    LabeledContent("Model override") {
                        TextField("Model override", text: clampedBinding($doorModelOverride, limit: ProjectProfile.doorModelOverrideLimit), prompt: Text("Auto (optional)"))
                            .labelsHidden().font(.callout.monospaced())
                    }
                } header: { Text("Basics") } footer: { Text("The model override applies to Connected Apps.").font(.caption).foregroundStyle(.secondary) }
                Section {
                    TextField("Private words", text: clampedBinding($privateTerms, limit: ProjectProfile.privateTermsLimit), prompt: Text("e.g. Acme Corp, cedar-relay, alice.eth"), axis: .vertical).lineLimit(2...4)
                } header: { Text("Private Words") } footer: { Text("Names, companies or repositories, separated by commas or lines. The Firewall masks them while this project is on.").font(.caption).foregroundStyle(.secondary) }
                Section("Folders") {
                    ApprovedFoldersRows(folders: $approvedFolders, emptyText: "No folders yet.")
                    Button("Add Folder…") {
                        pickLocalFolders(title: "Add Folder", message: "Only Local reads this folder, and only while this project is on.", existing: approvedFolders) { approvedFolders = $0 }
                    }
                }
                Section {
                    TextEditor(text: clampedBinding($localNotes, limit: ProjectProfile.localNotesLimit))
                        .font(.system(.caption, design: .monospaced)).frame(minHeight: 72, maxHeight: 110).padding(4)
                        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
                } header: {
                    HStack {
                        Text("Notes"); Spacer()
                        Text("\(localNotes.count.formatted()) / \(ProjectProfile.localNotesLimit.formatted())")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(localNotes.count >= ProjectProfile.localNotesLimit ? .orange : .secondary)
                    }
                }
            }.formStyle(.grouped)
        } footer: {
            Spacer()
            Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).fixedSize()
            Button(existing == nil ? "Create Project" : "Save") {
                guard !trimmed.isEmpty else { return }
                onSave(ProjectProfile(id: existing?.id ?? UUID(), name: trimmed, approvedFolders: approvedFolders, privateTerms: privateTerms, route: route, doorModelOverride: doorModelOverride, localNotes: localNotes, createdAt: existing?.createdAt ?? .now, updatedAt: .now))
                dismiss()
            }.buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).disabled(trimmed.isEmpty).fixedSize()
        }
        .modalEditingGuard(hasUnsavedChanges)
    }
}
