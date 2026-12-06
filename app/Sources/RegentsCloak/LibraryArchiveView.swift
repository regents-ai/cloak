import AppKit
import CloakChat
import Observation
import SwiftUI
import os
import UniformTypeIdentifiers

struct LibraryArchiveView: View {
    let settings: AppSettings
    @State private var selection = ""
    @State private var pass = ""
    @State private var confirmation = ""
    @State private var working = false
    @State private var message = ""
    @State private var restored: URL?
    private var folders: [String] { settings.localContextOptions.approvedFolders }
    private var selectedFolder: String { folders.contains(selection) ? selection : folders.first ?? "" }

    var body: some View {
        Form {
            Section("Encrypted collection") {
                if folders.isEmpty { Text("Approve a folder in Library to export its indexed documents.") }
                else {
                    Picker("Approved folder", selection: Binding(get: { selectedFolder }, set: { selection = $0 })) {
                        ForEach(folders, id: \.self) { Text($0).tag($0) }
                    }
                }
                SecureField("Archive passphrase", text: $pass)
                SecureField("Confirm passphrase for export", text: $confirmation)
                Text("The archive contains the indexed source files in the selected folder. Restore creates a new folder. Keep the passphrase to open it on another device.")
                    .font(.callout).foregroundStyle(.secondary)
                HStack {
                    Button("Export collection…", action: export).disabled(selectedFolder.isEmpty || pass.count < 12 || pass != confirmation)
                    Button("Restore collection…", action: restore).disabled(pass.isEmpty)
                }
            }.disabled(working)
            if working { ProgressView("Processing the collection…") }
            if !message.isEmpty { Text(message).textSelection(.enabled) }
            if let restored { Button("Show restored folder") { NSWorkspace.shared.open(restored) } }
        }.formStyle(.grouped)
    }

    private func export() {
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
        panel.nameFieldStringValue = "Collection.cloaklibrary"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        working = true; message = ""; restored = nil
        Task {
            defer { working = false; pass = ""; confirmation = "" }
            do {
                try check()
                guard scope.2.contains(folder) else { throw CocoaError(.userCancelled) }
                let data = try await Task.detached {
                    let files = try LibraryArchive.contents(folder: URL(filePath: folder), check: check)
                    try check()
                    return try LibraryArchive.seal(files, password: password)
                }.value
                try check()
                guard settings.securityProfile == scope.0, settings.activeProjectProfileID == scope.1,
                      folders == scope.2, selectedFolder == folder else { throw CocoaError(.userCancelled) }
                try data.write(to: url, options: .atomic)
                message = "Exported \(url.lastPathComponent)."
            } catch { message = error.localizedDescription }
        }
    }

    private func restore() {
        let file = NSOpenPanel()
        file.allowedContentTypes = [UTType(filenameExtension: "cloaklibrary") ?? .data]
        guard file.runModal() == .OK, let url = file.url else { return }
        let folder = NSOpenPanel()
        folder.canChooseFiles = false; folder.canChooseDirectories = true
        folder.prompt = "Restore here"
        guard folder.runModal() == .OK, let destination = folder.url else { return }
        working = true; restored = nil; message = ""
        let password = pass
        Task {
            defer { working = false; pass = ""; confirmation = "" }
            do {
                let result = try await Task.detached {
                    let handle = try FileHandle(forReadingFrom: url)
                    defer { try? handle.close() }
                    guard let data = try handle.read(upToCount: LibraryArchive.archiveLimit + 1) else { throw CocoaError(.fileReadCorruptFile) }
                    return try LibraryArchive.restore(data, password: password, into: destination)
                }.value
                restored = result
                message = "Restored \(result.lastPathComponent). Choose it in Library to approve it for search."
            } catch { message = error.localizedDescription }
        }
    }
}
