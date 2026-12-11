import AppKit
import AVFoundation
import CloakChat
import Observation
import SwiftUI

struct MediaLibraryView: View {
    @State private var settings = AppSettings.standard
    @State private var selection = ""; @State private var phrase = ""; @State private var message = ""
    @State private var matches: [LocalMediaMatch] = []; @State private var preview: LocalMediaMatch?
    @State private var worker: LocalMediaSearch?; @State private var task: Task<Void, Never>?
    @State private var index = LocalMediaSearch.Index()

    private var folders: [String] { settings.localContextOptions.approvedFolders }
    private var collection: String { folders.contains(selection) ? selection : folders.first ?? "" }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Media Search").font(.title.weight(.semibold))
            Text("Find screenshots by what they show and short recordings by how they sound. Search runs on this Mac.").foregroundStyle(.secondary)
            if folders.isEmpty {
                ContentUnavailableView("Choose a folder in Library", systemImage: "folder", description: Text("Approved folders in your current project appear here."))
            } else {
                Picker("Collection", selection: Binding(get: { collection }, set: { selection = $0 })) {
                    ForEach(folders, id: \.self) { Text($0).tag($0) }
                }
                HStack {
                    TextField("Describe a screenshot or sound", text: $phrase).onSubmit(search)
                    if worker != nil { Button("Cancel", action: reset) }
                    else { Button("Search media", action: search).disabled(phrase.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) }
                }
                if worker != nil { ProgressView("Searching screenshots and recordings…").controlSize(.small) }
                if !message.isEmpty { Text(message).foregroundStyle(.secondary) }
                if !matches.isEmpty {
                    List(matches) { hit in
                        Button { preview = hit } label: { Label(hit.relativePath, systemImage: hit.url.pathExtension.lowercased() == "wav" ? "waveform" : "photo") }.buttonStyle(.link)
                    }
                }
            }
            Spacer(minLength: 0)
        }.padding()
        .sheet(item: $preview) { MediaSourceView(hit: $0, folder: URL(filePath: collection)) }
        .onChange(of: folders) { clearCollection() }.onChange(of: selection) { clearCollection() }
        .onChange(of: settings.activeProjectProfileID) { clearCollection() }.onChange(of: settings.securityProfile) { clearCollection() }
        .onChange(of: phrase) { reset() }.onDisappear { clearCollection() }
    }

    private func clearCollection() { reset(); index.clear() }
    private func reset() { task?.cancel(); worker?.cancel(); worker = nil; matches = []; preview = nil; message = "" }

    private func search() {
        guard worker == nil, !collection.isEmpty, !phrase.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        reset()
        let searcher = LocalMediaSearch(index: index), root = collection, project = settings.activeProjectProfileID, profile = settings.securityProfile, query = phrase
        worker = searcher
        task = Task {
            do {
                let result = try await Task.detached(priority: .userInitiated) { try searcher.run(query: query, folder: URL(filePath: root)) }.value
                guard !Task.isCancelled, root == collection, project == settings.activeProjectProfileID, profile == settings.securityProfile, query == phrase else { return }
                matches = result.matches; message = "\(matches.count) ranked sources" + (result.skipped == 0 ? "" : " · \(result.skipped) skipped")
            } catch { if !Task.isCancelled { message = error.localizedDescription } }
            worker = nil
        }
    }
}

private final class MediaAudioDelegate: NSObject, AVAudioPlayerDelegate, @unchecked Sendable {
    private weak var owner: MediaAudioController?
    init(owner: MediaAudioController) { self.owner = owner }
    func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        let owner = self.owner
        Task { @MainActor in owner?.handleFinished() }
    }
    func audioPlayerDecodeErrorDidOccur(_ player: AVAudioPlayer, error: (any Error)?) {
        let owner = self.owner
        Task { @MainActor in owner?.handleFinished() }
    }
}

@MainActor
@Observable
private final class MediaAudioController {
    private var player: AVAudioPlayer?
    private var delegate: MediaAudioDelegate?
    private(set) var hasPlayer = false
    private(set) var isPlaying = false
    private(set) var duration: TimeInterval = 0

    func load(_ data: Data) throws {
        reset()
        let p = try AVAudioPlayer(data: data)
        let d = MediaAudioDelegate(owner: self)
        p.delegate = d
        delegate = d
        player = p
        duration = p.duration
        hasPlayer = true
    }

    func playFromStart() {
        guard let player else { return }
        player.currentTime = 0
        isPlaying = player.play()
    }

    func stop() {
        player?.stop()
        isPlaying = false
    }

    func reset() {
        player?.stop()
        player?.delegate = nil
        player = nil
        delegate = nil
        hasPlayer = false
        isPlaying = false
        duration = 0
    }

    func handleFinished() {
        isPlaying = false
    }
}

private struct MediaSourceView: View {
    let hit: LocalMediaMatch; let folder: URL
    @Environment(\.dismiss) private var dismiss
    @State private var picture: NSImage?
    @State private var audio = MediaAudioController()
    @State private var error = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Text(hit.relativePath)
                    .font(.headline)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(hit.relativePath)
                    .textSelection(.enabled)
                Spacer(minLength: 8)
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction).fixedSize().layoutPriority(1)
            }
            if let picture {
                Image(nsImage: picture)
                    .resizable()
                    .scaledToFit()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                    .accessibilityLabel("Original screenshot")
            } else if audio.hasPlayer {
                VStack(alignment: .leading, spacing: 12) {
                    Text("Original recording · \(audio.duration.formatted(.number.precision(.fractionLength(1)))) seconds")
                        .monospacedDigit()
                        .fixedSize(horizontal: false, vertical: true)
                    HStack(spacing: 8) {
                        Button(audio.isPlaying ? "Restart" : "Play recording") { audio.playFromStart() }.fixedSize()
                        Button("Stop") { audio.stop() }.fixedSize().disabled(!audio.isPlaying)
                    }
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            } else if !error.isEmpty {
                Text(error)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            } else {
                ProgressView("Loading…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .padding()
        .frame(minWidth: 420, idealWidth: 640, maxWidth: 960, minHeight: 240, idealHeight: 520, maxHeight: 760)
        .dismissOnSheetRequest()
        .task(id: hit.id) {
            picture = nil; audio.reset(); error = ""
            let target = hit, root = folder
            do {
                let bytes = try await Task.detached { try target.sourceBytes(in: root) }.value
                try Task.checkCancellation()
                if target.url.pathExtension.lowercased() == "wav" { try audio.load(bytes) }
                else if let img = NSImage(data: bytes) { picture = img }
                else { throw CocoaError(.fileReadCorruptFile) }
            } catch is CancellationError { return }
            catch {
                guard !Task.isCancelled else { return }
                self.error = error.localizedDescription
            }
        }
        .onDisappear { audio.stop() }
    }
}
