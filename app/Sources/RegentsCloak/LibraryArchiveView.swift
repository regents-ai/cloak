import AppKit
import CloakChat
import Observation
import os
import SwiftUI
import UniformTypeIdentifiers

struct LibraryArchiveView: View {
    let settings: AppSettings
    @State private var selection = ""; @State private var includeDocuments = false
    @State private var pass = ""; @State private var confirmation = ""
    @State private var working = false; @State private var message = ""
    @State private var messageTone: Tone = .off; @State private var restoredFolder: URL?

    private var folders: [String] { settings.localContextOptions.approvedFolders }
    private var selectedFolder: String { folders.contains(selection) ? selection : folders.first ?? "" }
    private var archiveType: UTType { UTType(filenameExtension: "cloaklibrary") ?? .data }

    var body: some View {
        Form {
            Section("Passphrase") {
                SecureField("Archive passphrase (12+ characters)", text: $pass)
                SecureField("Confirm passphrase for export", text: $confirmation)
                Text("Cloak encrypts archives locally with AES-GCM and PBKDF2. Keep this passphrase to open the backup on another Mac.").font(.caption).foregroundStyle(.secondary)
            }.disabled(working)

            Section("Intelligence backup") {
                Text("Bundles your Portable AI Profile, Memory (USER.md & MEMORY.md), saved Projects, and saved Recipes into one encrypted .cloaklibrary archive.").font(.callout).foregroundStyle(.secondary)
                if !folders.isEmpty {
                    Toggle("Also include an approved Library folder", isOn: $includeDocuments)
                    if includeDocuments { folderPicker }
                }
                let exportTip: String = pass.count < 12 ? "Enter a passphrase of at least 12 characters." : (pass != confirmation ? "Passphrase confirmation doesn't match." : "Export an AES-GCM encrypted .cloaklibrary archive.")
                HStack(spacing: 10) {
                    Button("Export intelligence backup…", action: exportIntelligence).buttonStyle(.borderedProminent).disabled(pass.count < 12 || pass != confirmation).tip(exportTip)
                    Button("Restore archive…", action: restoreArchive).disabled(pass.isEmpty).tip(pass.isEmpty ? "Enter your archive passphrase above first." : "Decrypt and restore a .cloaklibrary archive.")
                }
            }.disabled(working)

            Section("Collection only") {
                if folders.isEmpty {
                    Text("Approve a folder in Library to export its indexed documents as a standalone collection archive.").foregroundStyle(.secondary)
                } else {
                    folderPicker
                    Button("Export collection…", action: exportCollection).disabled(selectedFolder.isEmpty || pass.count < 12 || pass != confirmation)
                        .tip(selectedFolder.isEmpty ? "Choose an approved folder first." : (pass.count < 12 ? "Enter a passphrase of at least 12 characters above." : (pass != confirmation ? "Passphrase confirmation doesn't match." : "Export this folder as an encrypted archive.")))
                }
            }.disabled(working)

            if working { ProgressView("Processing encrypted archive…") }
            if !message.isEmpty {
                Section {
                    HStack(spacing: 8) { StatusPill(messageTone == .blocked ? "Error" : "Archive", messageTone); Text(message).textSelection(.enabled) }
                    if let restoredFolder { Button("Show restored folder") { NSWorkspace.shared.open(restoredFolder) } }
                }
            }
        }.formStyle(.grouped)
    }

    private var folderPicker: some View {
        Picker("Approved folder", selection: Binding(get: { selectedFolder }, set: { selection = $0 })) {
            ForEach(folders, id: \.self) { Text("\(URL(filePath: $0).lastPathComponent) — \(abbreviateHomePath($0))").tag($0) }
        }
    }

    private func runArchiveTask(_ work: @escaping () async throws -> String) {
        working = true; message = ""; restoredFolder = nil
        Task {
            defer { working = false; pass = ""; confirmation = "" }
            do { message = try await work(); messageTone = .ready }
            catch { message = error.localizedDescription; messageTone = .blocked }
        }
    }

    private func exportIntelligence() {
        let password = pass, folder = includeDocuments ? selectedFolder : ""
        let memory = LocalMemoryStore().load(syncHermes: false), inbox = PrivateInboxStore.shared.loadAll()
        let bundle = LibraryArchive.IntelligenceBundle(
            profile: PortableAIProfileStore.shared.load(), userMemory: memory.user, notesMemory: memory.memory,
            projects: settings.projectProfiles, recipes: (try? RenewalRecipeShelf().load()) ?? [], inboxItems: inbox.isEmpty ? nil : inbox)
        let panel = NSSavePanel(); panel.allowedContentTypes = [archiveType]; panel.nameFieldStringValue = "Cloak Intelligence.cloaklibrary"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        runArchiveTask {
            let data = try await Task.detached(priority: .userInitiated) {
                let files = folder.isEmpty ? [] : try LibraryArchive.contents(folder: URL(filePath: folder))
                return try LibraryArchive.sealIntelligence(bundle, files: files, password: password)
            }.value
            try data.write(to: url, options: .atomic)
            return "Exported encrypted intelligence backup \(url.lastPathComponent)."
        }
    }

    private func exportCollection() {
        let folder = selectedFolder, password = pass
        let revoked = OSAllocatedUnfairLock(initialState: false)
        let scope = withObservationTracking { (settings.securityProfile, settings.activeProjectProfileID, folders) } onChange: { revoked.withLock { $0 = true } }
        let check: @Sendable () throws -> Void = { if revoked.withLock({ $0 }) { throw CocoaError(.userCancelled) } }
        let panel = NSSavePanel(); panel.allowedContentTypes = [archiveType]; panel.nameFieldStringValue = "\(URL(filePath: folder).lastPathComponent).cloaklibrary"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        runArchiveTask {
            try check()
            guard scope.2.contains(folder) else { throw CocoaError(.userCancelled) }
            let data = try await Task.detached {
                let files = try LibraryArchive.contents(folder: URL(filePath: folder), check: check); try check()
                return try LibraryArchive.seal(files, password: password)
            }.value
            try check()
            guard settings.securityProfile == scope.0, settings.activeProjectProfileID == scope.1, folders == scope.2, selectedFolder == folder else { throw CocoaError(.userCancelled) }
            try data.write(to: url, options: .atomic)
            return "Exported \(url.lastPathComponent)."
        }
    }

    private func restoreArchive() {
        let file = NSOpenPanel(); file.allowedContentTypes = [archiveType]
        guard file.runModal() == .OK, let url = file.url else { return }
        let folder = NSOpenPanel(); folder.canChooseFiles = false; folder.canChooseDirectories = true
        folder.message = "Choose a destination folder if this archive includes document files."; folder.prompt = "Restore here"
        let destination: URL? = (folder.runModal() == .OK) ? folder.url : nil
        let password = pass
        runArchiveTask {
            let outcome = try await Task.detached(priority: .userInitiated) {
                let handle = try FileHandle(forReadingFrom: url); defer { try? handle.close() }
                guard let data = try handle.read(upToCount: LibraryArchive.archiveLimit + 1) else { throw CocoaError(.fileReadCorruptFile) }
                return try LibraryArchive.open(data, password: password, into: destination)
            }.value
            var parts: [String] = []
            if let intel = outcome.intelligence {
                KnowledgeSnapshotCoordinator.capture(reason: "Before restoring archive \(url.lastPathComponent)", settings: settings, force: true)
                try PortableAIProfileStore.shared.save(intel.profile)
                try LocalMemoryStore().save(.init(user: intel.userMemory, memory: intel.notesMemory), syncHermes: settings.localSyncHermesMemory)
                settings.projectProfiles = intel.projects
                try RenewalRecipeShelf().replaceAll(intel.recipes)
                if let inboxItems = intel.inboxItems { try PrivateInboxStore.shared.replaceAll(inboxItems) }
                KnowledgeSnapshotCoordinator.capture(reason: "Restored archive \(url.lastPathComponent)", settings: settings, force: true)
                parts.append("Restored AI Profile (\(intel.profile.approvedCount) items), Memory, \(intel.projects.count) projects, and \(intel.recipes.count) recipes")
            }
            if let folderURL = outcome.restoredFolder {
                restoredFolder = folderURL
                parts.append("Extracted documents to \(folderURL.lastPathComponent). Add it in Library to approve it for search")
            }
            return parts.isEmpty ? "Archive restored." : parts.joined(separator: ". ") + "."
        }
    }
}
