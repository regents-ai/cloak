import CloakChat
import CloakControl
import SwiftUI

/// Saved Project Profiles (free and unlocked during beta): keeps each client or
/// codebase isolated across approved Local folders, Firewall private words,
/// preferred route, and Connected Apps model override.
struct ProjectsPane: View {
    @Bindable var settings: AppSettings
    @State private var editingProfile: ProjectProfile?
    @State private var creatingNew = false
    @State private var deletingProfile: ProjectProfile?

    var body: some View {
        Form {
            Section {
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: "folder.badge.gearshape")
                        .font(.title3)
                        .foregroundStyle(.tint)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 3) {
                        Text("Projects")
                            .font(.subheadline.weight(.semibold))
                        Text("Keep each client or repository separate. A project switches folders, Firewall words and route.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.vertical, 2)
            }

            Section {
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
                            Text("Uses your usual folders and Firewall words.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                    }
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(settings.activeProjectProfileID == nil ? .isSelected : [])

                ForEach(settings.projectProfiles) { profile in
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
                                        ? "No folders or words yet"
                                        : profile.summaryParts.joined(separator: " · ")
                                    Text(summary)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                Spacer()
                            }
                            .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(active ? .isSelected : [])

                        Button("Edit") {
                            editingProfile = profile
                        }
                        .controlSize(.small)

                        Button(role: .destructive) {
                            deletingProfile = profile
                        } label: {
                            Label("Delete", systemImage: "trash")
                                .labelStyle(.iconOnly)
                                .foregroundStyle(.red)
                        }
                        .buttonStyle(.borderless)
                        .tip("Delete \(profile.name)")
                    }
                }
            } header: {
                HStack {
                    Text("Profiles")
                    Spacer()
                    Button("Open in Library") {
                        AppDelegate.current?.showLocalWorkspace()
                    }
                    .controlSize(.small)
                    SymbolButton("New Project", symbol: "plus") {
                        creatingNew = true
                    }
                }
            } footer: {
                Text("Folders and notes stay on this Mac and only Local uses them. Private words join the Firewall while the project is on.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .sheet(isPresented: $creatingNew) {
            ProjectProfileEditorSheet(profile: nil) { saved in
                KnowledgeSnapshotCoordinator.capture(reason: "Before creating project \(saved.name)", settings: settings)
                settings.saveProjectProfile(saved)
                settings.activateProjectProfile(saved.id)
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
        .confirmationDialog(
            "Delete “\(deletingProfile?.name ?? "")”",
            isPresented: Binding(get: { deletingProfile != nil }, set: { if !$0 { deletingProfile = nil } }),
            presenting: deletingProfile
        ) { target in
            Button("Delete Project", role: .destructive) {
                KnowledgeSnapshotCoordinator.capture(reason: "Before deleting project \(target.name)", settings: settings)
                settings.deleteProjectProfile(target.id)
                KnowledgeSnapshotCoordinator.capture(reason: "Deleted project \(target.name)", settings: settings)
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("Removes this saved profile from Cloak. None of your files or chats are deleted.")
        }
    }
}

struct ProjectProfileEditorSheet: View {
    let existing: ProjectProfile?
    let onSave: (ProjectProfile) -> Void
    @Environment(\.dismiss) private var dismiss

    @State private var name: String
    @State private var route: ProjectProfile.RoutePreference
    @State private var doorModelOverride: String
    @State private var privateTerms: String
    @State private var approvedFolders: [String]
    @State private var localNotes: String

    init(profile: ProjectProfile?, onSave: @escaping (ProjectProfile) -> Void) {
        self.existing = profile
        self.onSave = onSave
        _name = State(initialValue: profile?.name ?? "")
        _route = State(initialValue: profile?.route ?? .keepCurrent)
        _doorModelOverride = State(initialValue: profile?.doorModelOverride ?? "")
        _privateTerms = State(initialValue: profile?.privateTerms ?? "")
        _approvedFolders = State(initialValue: profile?.approvedFolders ?? [])
        _localNotes = State(initialValue: profile?.localNotes ?? "")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(existing == nil ? "New Project" : "Edit Project")
                .font(.headline)
                .padding(.horizontal, 20)
                .padding(.vertical, 16)
            Divider()
            Form {
                Section {
                    TextField("Project name", text: $name, prompt: Text("e.g. Acme Client Audit"))
                    SettingsMenuRow("Preferred route", value: route.title, selection: $route) {
                        ForEach(ProjectProfile.RoutePreference.allCases) { option in
                            Text(option.title).tag(option)
                        }
                    }
                    TextField("Model override", text: $doorModelOverride, prompt: Text("Auto (optional)"))
                        .font(.callout.monospaced())
                } header: {
                    Text("Basics")
                } footer: {
                    Text("The model override applies to Connected Apps.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Section {
                    TextField(
                        "Private words",
                        text: $privateTerms,
                        prompt: Text("e.g. Acme Corp, cedar-relay, alice.eth"),
                        axis: .vertical
                    )
                    .lineLimit(2...4)
                } header: {
                    Text("Private Words")
                } footer: {
                    Text("Names, companies or repositories, separated by commas or lines. The Firewall masks them while this project is on.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Section {
                    ApprovedFoldersRows(
                        folders: $approvedFolders,
                        emptyText: "No folders yet.")
                    Button("Add Folder…") {
                        pickLocalFolders(
                            title: "Add Folder",
                            message: "Only Local reads this folder, and only while this project is on.",
                            existing: approvedFolders
                        ) { approvedFolders = $0 }
                    }
                } header: {
                    Text("Folders")
                }
                Section {
                    TextEditor(text: Binding(
                        get: { localNotes },
                        set: { localNotes = ProjectProfile.clampedNotes($0) }))
                        .font(.system(.caption, design: .monospaced))
                        .frame(minHeight: 72, maxHeight: 110)
                        .padding(4)
                        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
                } header: {
                    HStack {
                        Text("Notes")
                        Spacer()
                        Text("\(localNotes.count) / \(ProjectProfile.localNotesLimit)")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                }
            }
            .formStyle(.grouped)
            Divider()
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button(existing == nil ? "Create Project" : "Save") {
                    let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !trimmed.isEmpty else { return }
                    let saved = ProjectProfile(
                        id: existing?.id ?? UUID(),
                        name: trimmed,
                        approvedFolders: approvedFolders,
                        privateTerms: privateTerms,
                        route: route,
                        doorModelOverride: doorModelOverride,
                        localNotes: localNotes,
                        createdAt: existing?.createdAt ?? .now,
                        updatedAt: .now)
                    onSave(saved)
                    dismiss()
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 14)
        }
        .frame(width: 520, height: 560)
    }
}
