import CloakChat
import CloakControl
import SwiftUI

/// Saved Project Profiles keeping each client or codebase isolated across folders, Firewall words, and route.
struct ProjectsPane: View {
    @Bindable var settings: AppSettings
    @State private var editingProfile: ProjectProfile?
    @State private var creatingNew = false
    @State private var deletingProfile: ProjectProfile?

    var body: some View {
        Form {
            Section {
                BannerBox(symbol: "folder.badge.gearshape", tint: .accentColor, title: "Projects",
                          detail: "Keep each client or repository separate. A project switches folders, Firewall words and route.")
            }
            Section {
                radioRow(title: "No Project", subtitle: "Uses your usual folders and Firewall words.", active: settings.activeProjectProfileID == nil) {
                    settings.activateProjectProfile(nil)
                }
                ForEach(settings.projectProfiles) { profile in
                    let active = settings.activeProjectProfileID == profile.id
                    HStack(spacing: 8) {
                        radioRow(title: profile.name, subtitle: profile.summaryParts.isEmpty ? "No folders or words yet" : profile.summaryParts.joined(separator: " · "), active: active) {
                            settings.activateProjectProfile(profile.id)
                        }
                        Button("Edit") { editingProfile = profile }.controlSize(.small)
                        Button(role: .destructive) { deletingProfile = profile } label: {
                            Label("Delete", systemImage: "trash").labelStyle(.iconOnly).foregroundStyle(.red)
                        }.buttonStyle(.borderless).tip("Delete \(profile.name)")
                    }
                }
            } header: {
                HStack {
                    Text("Profiles"); Spacer()
                    Button("Open in Library") { AppDelegate.current?.showLocalWorkspace(page: .memoryProjects) }.controlSize(.small)
                    SymbolButton("New Project", symbol: "plus") { creatingNew = true }
                }
            } footer: {
                Text("Folders and notes stay on this Mac and only Local uses them. Private words join the Firewall while the project is on.").font(.caption).foregroundStyle(.secondary)
            }
        }
        .sheet(isPresented: $creatingNew) {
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
        .confirmationDialog("Delete “\(deletingProfile?.name ?? "")”", isPresented: Binding(get: { deletingProfile != nil }, set: { if !$0 { deletingProfile = nil } }), presenting: deletingProfile) { target in
            Button("Delete Project", role: .destructive) {
                KnowledgeSnapshotCoordinator.capture(reason: "Before deleting project \(target.name)", settings: settings)
                settings.deleteProjectProfile(target.id)
                KnowledgeSnapshotCoordinator.capture(reason: "Deleted project \(target.name)", settings: settings)
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in Text("Removes this saved profile from Cloak. None of your files or chats are deleted.") }
    }

    private func radioRow(title: String, subtitle: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Image(systemName: active ? "largecircle.fill.circle" : "circle").foregroundStyle(active ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary)).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).fontWeight(active ? .semibold : .regular)
                    Text(subtitle).font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
            }.contentShape(.rect)
        }.buttonStyle(.plain).accessibilityAddTraits(active ? .isSelected : [])
    }
}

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
