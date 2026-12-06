import AppKit
import CloakChat
import Observation
import os
import SwiftUI
import UniformTypeIdentifiers

struct LibraryArchiveView: View {
    let settings: AppSettings

    @State private var selection = ""
    @State private var includeDocuments = false
    @State private var pass = ""
    @State private var confirmation = ""
    @State private var working = false
    @State private var message = ""
    @State private var messageTone: Tone = .off
    @State private var restoredFolder: URL?

    private var folders: [String] { settings.localContextOptions.approvedFolders }
    private var selectedFolder: String { folders.contains(selection) ? selection : folders.first ?? "" }

    var body: some View {
        Form {
            Section("Passphrase") {
                SecureField("Archive passphrase (12+ characters)", text: $pass)
                SecureField("Confirm passphrase for export", text: $confirmation)
                Text("Cloak encrypts archives locally with AES-GCM and PBKDF2. Keep this passphrase to open the backup on another Mac.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            .disabled(working)

            Section("Intelligence backup") {
                Text("Bundles your Portable AI Profile, Memory (USER.md & MEMORY.md), saved Projects, and saved Recipes into one encrypted .cloaklibrary archive.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                if !folders.isEmpty {
                    Toggle("Also include an approved Library folder", isOn: $includeDocuments)
                    if includeDocuments {
                        Picker("Approved folder", selection: Binding(get: { selectedFolder }, set: { selection = $0 })) {
                            ForEach(folders, id: \.self) { path in
                                Text("\(URL(filePath: path).lastPathComponent) — \(abbreviateHomePath(path))").tag(path)
                            }
                        }
                    }
                }
                HStack(spacing: 10) {
                    Button("Export intelligence backup…", action: exportIntelligence)
                        .buttonStyle(.borderedProminent)
                        .disabled(pass.count < 12 || pass != confirmation)
                    Button("Restore archive…", action: restoreArchive)
                        .disabled(pass.isEmpty)
                }
            }
            .disabled(working)

            Section("Collection only") {
                if folders.isEmpty {
                    Text("Approve a folder in Library to export its indexed documents as a standalone collection archive.")
                        .foregroundStyle(.secondary)
                } else {
                    Picker("Approved folder", selection: Binding(get: { selectedFolder }, set: { selection = $0 })) {
                        ForEach(folders, id: \.self) { path in
                            Text("\(URL(filePath: path).lastPathComponent) — \(abbreviateHomePath(path))").tag(path)
                        }
                    }
                    Button("Export collection…", action: exportCollection)
                        .disabled(selectedFolder.isEmpty || pass.count < 12 || pass != confirmation)
                }
            }
            .disabled(working)

            if working {
                ProgressView("Processing encrypted archive…")
            }

            if !message.isEmpty {
                Section {
                    HStack(spacing: 8) {
                        StatusPill(messageTone == .blocked ? "Error" : "Archive", messageTone)
                        Text(message).textSelection(.enabled)
                    }
                    if let restoredFolder {
                        Button("Show restored folder") { NSWorkspace.shared.open(restoredFolder) }
                    }
                }
            }
        }
        .formStyle(.grouped)
    }

    private func exportIntelligence() {
        let password = pass
        let folder = includeDocuments ? selectedFolder : ""
        let profile = PortableAIProfileStore.shared.load()
        let memory = LocalMemoryStore().load(syncHermes: false)
        let projects = settings.projectProfiles
        let recipes = (try? RenewalRecipeShelf().load()) ?? []
        let inbox = PrivateInboxStore.shared.loadAll()
        let bundle = LibraryArchive.IntelligenceBundle(
            profile: profile,
            userMemory: memory.user,
            notesMemory: memory.memory,
            projects: projects,
            recipes: recipes,
            inboxItems: inbox.isEmpty ? nil : inbox
        )

        let panel = NSSavePanel()
        panel.allowedContentTypes = [UTType(filenameExtension: "cloaklibrary") ?? .data]
        panel.nameFieldStringValue = "Cloak Intelligence.cloaklibrary"
        guard panel.runModal() == .OK, let url = panel.url else { return }

        working = true
        message = ""
        restoredFolder = nil
        Task {
            defer {
                working = false
                pass = ""
                confirmation = ""
            }
            do {
                let data = try await Task.detached(priority: .userInitiated) {
                    let files = folder.isEmpty ? [] : try LibraryArchive.contents(folder: URL(filePath: folder))
                    return try LibraryArchive.sealIntelligence(bundle, files: files, password: password)
                }.value
                try data.write(to: url, options: .atomic)
                message = "Exported encrypted intelligence backup \(url.lastPathComponent)."
                messageTone = .ready
            } catch {
                message = error.localizedDescription
                messageTone = .blocked
            }
        }
    }

    private func exportCollection() {
        let folder = selectedFolder, password = pass
        let revoked = OSAllocatedUnfairLock(initialState: false)
        let scope = withObservationTracking {
            (settings.securityProfile, settings.activeProjectProfileID, folders)
        } onChange: { revoked.withLock { $0 = true } }
        let check: @Sendable () throws -> Void = {
            if revoked.withLock({ $0 }) { throw CocoaError(.userCancelled) }
        }
        let panel = NSSavePanel()
        panel.allowedContentTypes = [UTType(filenameExtension: "cloaklibrary") ?? .data]
        panel.nameFieldStringValue = "\(URL(filePath: folder).lastPathComponent).cloaklibrary"
        guard panel.runModal() == .OK, let url = panel.url else { return }

        working = true
        message = ""
        restoredFolder = nil
        Task {
            defer {
                working = false
                pass = ""
                confirmation = ""
            }
            do {
                try check()
                guard scope.2.contains(folder) else { throw CocoaError(.userCancelled) }
                let data = try await Task.detached {
                    let files = try LibraryArchive.contents(folder: URL(filePath: folder), check: check)
                    try check()
                    return try LibraryArchive.seal(files, password: password)
                }.value
                try check()
                guard settings.securityProfile == scope.0,
                      settings.activeProjectProfileID == scope.1,
                      folders == scope.2,
                      selectedFolder == folder
                else { throw CocoaError(.userCancelled) }
                try data.write(to: url, options: .atomic)
                message = "Exported \(url.lastPathComponent)."
                messageTone = .ready
            } catch {
                message = error.localizedDescription
                messageTone = .blocked
            }
        }
    }

    private func restoreArchive() {
        let file = NSOpenPanel()
        file.allowedContentTypes = [UTType(filenameExtension: "cloaklibrary") ?? .data]
        guard file.runModal() == .OK, let url = file.url else { return }

        let folder = NSOpenPanel()
        folder.canChooseFiles = false
        folder.canChooseDirectories = true
        folder.message = "Choose a destination folder if this archive includes document files."
        folder.prompt = "Restore here"
        let destination: URL? = (folder.runModal() == .OK) ? folder.url : nil

        working = true
        restoredFolder = nil
        message = ""
        let password = pass

        Task {
            defer {
                working = false
                pass = ""
                confirmation = ""
            }
            do {
                let outcome = try await Task.detached(priority: .userInitiated) {
                    let handle = try FileHandle(forReadingFrom: url)
                    defer { try? handle.close() }
                    guard let data = try handle.read(upToCount: LibraryArchive.archiveLimit + 1) else {
                        throw CocoaError(.fileReadCorruptFile)
                    }
                    return try LibraryArchive.open(data, password: password, into: destination)
                }.value

                var summaryParts: [String] = []
                if let intelligence = outcome.intelligence {
                    KnowledgeSnapshotCoordinator.capture(
                        reason: "Before restoring archive \(url.lastPathComponent)",
                        settings: settings,
                        force: true
                    )
                    try PortableAIProfileStore.shared.save(intelligence.profile)
                    try LocalMemoryStore().save(
                        LocalMemoryStore.Contents(user: intelligence.userMemory, memory: intelligence.notesMemory),
                        syncHermes: settings.localSyncHermesMemory
                    )
                    settings.projectProfiles = intelligence.projects
                    try RenewalRecipeShelf().replaceAll(intelligence.recipes)
                    if let inboxItems = intelligence.inboxItems {
                        try PrivateInboxStore.shared.replaceAll(inboxItems)
                    }
                    KnowledgeSnapshotCoordinator.capture(
                        reason: "Restored archive \(url.lastPathComponent)",
                        settings: settings,
                        force: true
                    )
                    summaryParts.append(
                        "Restored AI Profile (\(intelligence.profile.approvedCount) items), Memory, \(intelligence.projects.count) projects, and \(intelligence.recipes.count) recipes"
                    )
                }
                if let folderURL = outcome.restoredFolder {
                    restoredFolder = folderURL
                    summaryParts.append("Extracted documents to \(folderURL.lastPathComponent). Add it in Library to approve it for search")
                }
                message = summaryParts.isEmpty ? "Archive restored." : summaryParts.joined(separator: ". ") + "."
                messageTone = .ready
            } catch {
                message = error.localizedDescription
                messageTone = .blocked
            }
        }
    }
}
