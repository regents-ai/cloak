import AppKit
import AVFoundation
import CloakChat
import SwiftUI

struct MediaLibraryView: View {
    @State private var settings = AppSettings.standard
    @State private var selection = ""
    @State private var phrase = ""
    @State private var message = ""
    @State private var matches: [LocalMediaMatch] = []
    @State private var preview: LocalMediaMatch?
    @State private var worker: LocalMediaSearch?
    @State private var task: Task<Void, Never>?
    @State private var index = LocalMediaSearch.Index()

    private var folders: [String] { settings.localContextOptions.approvedFolders }
    private var collection: String { folders.contains(selection) ? selection : folders.first ?? "" }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Media Search").font(.title.weight(.semibold))
            Text("Find screenshots by what they show and short recordings by how they sound. Search runs on this Mac.")
                .foregroundStyle(.secondary)
            if folders.isEmpty {
                ContentUnavailableView("Choose a folder in Library", systemImage: "folder",
                                       description: Text("Approved folders in your current project appear here."))
            } else {
                Picker("Collection", selection: Binding(get: { collection }, set: { selection = $0 })) {
                    ForEach(folders, id: \.self) { path in
                        Text(path).tag(path)
                    }
                }
                HStack {
                    TextField("Describe a screenshot or sound", text: $phrase).onSubmit(search)
                    if worker != nil {
                        Button("Cancel", action: reset)
                    } else {
                        Button("Search media", action: search)
                            .disabled(phrase.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                }
                if worker != nil { ProgressView("Searching screenshots and recordings…").controlSize(.small) }
                if !message.isEmpty { Text(message).foregroundStyle(.secondary) }
                if !matches.isEmpty {
                    List(matches) { hit in
                        Button { preview = hit } label: {
                            Label(hit.relativePath, systemImage: hit.url.pathExtension.lowercased() == "wav" ? "waveform" : "photo")
                        }.buttonStyle(.link)
                    }
                }
            }
            Spacer(minLength: 0)
        }.padding()
        .sheet(item: $preview) { hit in
            MediaSourceView(hit: hit, folder: URL(filePath: collection))
        }
        .onChange(of: folders) { clearCollection() }
        .onChange(of: selection) { clearCollection() }
        .onChange(of: settings.activeProjectProfileID) { clearCollection() }
        .onChange(of: settings.securityProfile) { clearCollection() }
        .onChange(of: phrase) { reset() }
        .onDisappear { clearCollection() }
    }

    private func clearCollection() {
        reset()
        index.clear()
    }

    private func reset() {
        task?.cancel()
        worker?.cancel()
        worker = nil
        matches = []
        preview = nil
        message = ""
    }

    private func search() {
        guard worker == nil, !collection.isEmpty,
              !phrase.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        reset()
        let searcher = LocalMediaSearch(index: index)
        let root = collection
        let project = settings.activeProjectProfileID
        let profile = settings.securityProfile
        let query = phrase
        worker = searcher
        task = Task {
            do {
                let result = try await Task.detached(priority: .userInitiated) {
                    try searcher.run(query: query, folder: URL(filePath: root))
                }.value
                guard !Task.isCancelled, root == collection, project == settings.activeProjectProfileID,
                      profile == settings.securityProfile, query == phrase else { return }
                matches = result.matches
                message = "\(matches.count) ranked sources" + (result.skipped == 0 ? "" : " · \(result.skipped) skipped")
            } catch {
                guard !Task.isCancelled else { return }
                message = error.localizedDescription
            }
            worker = nil
        }
    }
}

private struct MediaSourceView: View {
    let hit: LocalMediaMatch
    let folder: URL
    @Environment(\.dismiss) private var dismiss
    @State private var picture: NSImage?
    @State private var player: AVAudioPlayer?
    @State private var error = ""
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(hit.relativePath).font(.headline).textSelection(.enabled)
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
            if let picture {
                Image(nsImage: picture).resizable().scaledToFit().accessibilityLabel("Original screenshot")
            } else if let player {
                Text("Original recording · \(player.duration.formatted(.number.precision(.fractionLength(1)))) seconds")
                HStack {
                    Button("Play recording") { player.currentTime = 0; player.play() }
                    Button("Stop") { player.stop() }
                }
            } else if !error.isEmpty {
                Text(error).foregroundStyle(.secondary)
            }
        }.padding().frame(minWidth: 420, minHeight: 180)
        .task {
            do {
                let bytes = try await Task.detached { try hit.sourceBytes(in: folder) }.value
                try Task.checkCancellation()
                if hit.url.pathExtension.lowercased() == "wav" {
                    player = try AVAudioPlayer(data: bytes)
                } else if let img = NSImage(data: bytes) {
                    picture = img
                } else {
                    throw CocoaError(.fileReadCorruptFile)
                }
            } catch { self.error = error.localizedDescription }
        }
        .onDisappear { player?.stop() }
    }
}
