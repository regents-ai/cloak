import AppKit
import CloakChat
import CloakSupervisor
import SwiftUI
import UniformTypeIdentifiers

/// 100% offline Voice Notes & Meeting Transcription powered by Apple `SpeechAnalyzer`
/// and local Apple Silicon summarization. Audio and transcripts never leave this Mac.
struct VoiceNotesView: View {
    let supervisor: Supervisor; let downloads: [ModelDownload]
    let openInChat: (String) -> Void; let openModels: () -> Void

    @State private var voice = LocalVoice(); @State private var notes: [VoiceNote] = []
    @State private var searchQuery = ""; @State private var liveTranscript = ""
    @State private var recordingStartedAt: Date?; @State private var isImportingAudio = false
    @State private var summarizingNoteID: UUID?; @State private var expandedTranscriptIDs: Set<UUID> = []
    @State private var statusMessage: String?; @State private var errorMessage: String?
    @State private var transcriptSource: VoiceTranscriptSource?
    @State private var deletingNote: VoiceNote?

    private var filteredNotes: [VoiceNote] {
        let terms = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().split(whereSeparator: \.isWhitespace).map(String.init)
        guard !terms.isEmpty else { return notes }
        return notes.filter { note in
            let hay = ([note.title, note.transcript, note.summary ?? ""] + note.suggestions.filter { $0.state != .dismissed }.map(\.text)).joined(separator: "\n").lowercased()
            return terms.allSatisfy(hay.contains)
        }
    }

    private var readyLocalModel: Manifest.Model? {
        let installed = downloads.filter { !$0.rewords && $0.state == .installed }
        return installed.first { $0.model.name == AppSettings.standard.answerModel }?.model ?? installed.first?.model
    }

    var body: some View {
        Form {
            captureSection
            suggestionsSection(.pending)
            suggestionsSection(.saved)
            librarySection
        }
        .onAppear { notes = VoiceNotesStore.shared.loadAll() }
        .onDisappear { if voice.isListening { stopAndSaveRecording() } }
        .sheet(item: $transcriptSource) { VoiceTranscriptView(source: $0) }
        .confirmationDialog("Delete “\(deletingNote?.title ?? "voice note")”?", isPresented: Binding(get: { deletingNote != nil }, set: { if !$0 { deletingNote = nil } }), presenting: deletingNote) { note in
            Button("Delete Permanently", role: .destructive) { deleteNote(note.id) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in Text("This removes the transcript and summary from this Mac and can't be undone.") }
    }

    @ViewBuilder
    private func suggestionsSection(_ state: VoiceNote.ReviewState) -> some View {
        let matching = notes.filter { $0.suggestions.contains { $0.state == state } }
        if !matching.isEmpty {
            Section(state == .saved ? "Saved tasks" : "Voice Inbox · Review suggestions") {
                ForEach(matching) { note in
                    ForEach(note.suggestions.filter { $0.state == state }) { suggestion in
                        VoiceSuggestionRow(suggestion: suggestion, title: note.title) { text, decision in
                            do { notes = try VoiceNotesStore.shared.review(noteID: note.id, suggestionID: suggestion.id, text: text, state: decision) }
                            catch { errorMessage = error.localizedDescription }
                        } openTranscript: { transcriptSource = VoiceTranscriptSource(note: note, quote: note.actionSources?[suggestion.id]) }
                    }
                }
            }
        }
    }

    private var captureSection: some View {
        Section {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 10) {
                    if voice.isListening {
                        Button(action: stopAndSaveRecording) { Label("Stop & Save", systemImage: "stop.circle.fill") }.buttonStyle(.borderedProminent).tint(.red)
                        VoiceLevelBars(level: voice.level)
                        if let started = recordingStartedAt {
                            Text(timerInterval: started...Date.distantFuture, countsDown: false).font(.callout.monospacedDigit()).foregroundStyle(.secondary)
                        }
                    } else {
                        Button(action: startLiveRecording) { Label("Record", systemImage: "mic.fill") }
                            .buttonStyle(.borderedProminent).disabled(isImportingAudio)
                            .arrivalPulse(.voiceNoteRecord, cornerRadius: 8)
                        Button(action: importAudioFile) { Label(isImportingAudio ? "Transcribing…" : "Import Recording…", systemImage: "waveform.badge.plus") }.disabled(isImportingAudio)
                    }
                    Spacer()
                    Button {
                        try? FileManager.default.createDirectory(at: VoiceNotesStore.shared.folder, withIntermediateDirectories: true)
                        NSWorkspace.shared.open(VoiceNotesStore.shared.folder)
                    } label: { Label("Open folder", systemImage: "folder").labelStyle(.iconOnly) }
                        .buttonStyle(.borderless).tip("Show the voice notes folder in Finder. Only you can read it, and iCloud and Spotlight skip it.")
                }

                if voice.isListening {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(voice.statusTitle).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                        ScrollView {
                            Text(liveTranscript.isEmpty ? "Start speaking. The transcript appears here." : liveTranscript)
                                .font(.callout).foregroundStyle(liveTranscript.isEmpty ? .tertiary : .primary)
                                .frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled)
                        }
                        .frame(minHeight: 56, maxHeight: 140).padding(8)
                        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                    }
                }
                if isImportingAudio {
                    HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Transcribing on this Mac…").font(.caption).foregroundStyle(.secondary) }
                }
                if let voiceErr = voice.errorInfo {
                    HStack(spacing: 8) {
                        Text(voiceErr.message).font(.caption).foregroundStyle(.orange)
                        if let pane = voiceErr.settingsPane { Button(pane.buttonTitle) { voice.openSettings(pane) }.controlSize(.mini) }
                    }
                }
                if readyLocalModel == nil, !notes.isEmpty {
                    HStack(spacing: 8) {
                        Text("Summaries need a model for Local.").font(.caption).foregroundStyle(.secondary)
                        Button("Open Models", action: openModels).controlSize(.mini)
                    }
                }
                if let errorMessage { Text(errorMessage).font(.caption).foregroundStyle(.orange) }
                if let statusMessage { Text(statusMessage).font(.caption).foregroundStyle(.secondary) }
            }.padding(.vertical, 4)
        } header: { Text("Voice Notes") } footer: {
            HStack(spacing: 2) {
                Text("Audio, transcripts and summaries stay on this Mac, readable only by you.")
                InfoButton("Voice Notes", note: "macOS's offline SpeechAnalyzer transcribes, and a model you downloaded for Local summarizes. Files are owner-only (0600) and excluded from Spotlight and Time Machine.")
            }
        }
    }

    private var librarySection: some View {
        Section("Saved Notes") {
            if !notes.isEmpty {
                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass").foregroundStyle(.secondary).accessibilityHidden(true)
                    TextField("Search", text: $searchQuery).textFieldStyle(.plain)
                    if !searchQuery.isEmpty {
                        Button { searchQuery = "" } label: { Label("Clear search", systemImage: "xmark.circle.fill").labelStyle(.iconOnly).foregroundStyle(.secondary) }
                            .buttonStyle(.plain).tip("Clear search")
                    }
                }
                .padding(.horizontal, 8).padding(.vertical, 5)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
            }
            if filteredNotes.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text(notes.isEmpty ? "No voice notes yet." : "No voice notes match \"\(searchQuery)\".").font(.callout.weight(.medium))
                    Text(notes.isEmpty ? "Record a meeting or memo above, or import a recording. Everything is transcribed on this Mac." : "Try a shorter keyword or clear the search box.")
                        .font(.caption).foregroundStyle(.secondary)
                }.padding(.vertical, 4)
            } else {
                ForEach(filteredNotes) { voiceNoteRow($0) }
            }
        }
    }

    private func voiceNoteRow(_ note: VoiceNote) -> some View {
        let isSummarizing = summarizingNoteID == note.id, isExpanded = expandedTranscriptIDs.contains(note.id)
        return VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: note.source == .liveMic ? "mic.circle.fill" : "waveform.circle.fill").foregroundStyle(Color.accentColor).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(note.title).font(.callout.weight(.semibold))
                    HStack(spacing: 6) {
                        Text(note.createdAt, format: .dateTime.month(.abbreviated).day().hour().minute())
                        Text("·"); Text(note.source.label)
                        if note.durationSeconds > 0 { Text("·"); Text(note.formattedDuration).monospacedDigit() }
                    }.font(.caption2).foregroundStyle(.secondary)
                }
                Spacer(minLength: 8)
                Button(isSummarizing ? "Summarizing…" : (note.summary == nil ? "Summarize" : "Summarize Again")) { summarizeNote(note) }
                    .controlSize(.small).disabled(isSummarizing || readyLocalModel == nil)
                    .tip(readyLocalModel == nil ? "Download a model for Local in Settings to summarize." : "Writes a summary and action items on this Mac.")
                Button("Open in Chat") { openInChat("Here is my offline voice note transcript (\"\(note.title)\"):\n\n\(note.transcript)\n\n") }.controlSize(.small)
                CopyButton("Copy summary and transcript", side: 22, text: formattedNoteText(note))
                Button(role: .destructive) { deletingNote = note } label: { Label("Delete", systemImage: "trash").labelStyle(.iconOnly) }.buttonStyle(.borderless).tip("Delete voice note permanently")
            }
            if isSummarizing {
                HStack(spacing: 6) { ProgressView().controlSize(.small); Text("Summarizing on this Mac…").font(.caption).foregroundStyle(.secondary) }
            }
            if let summary = note.summary, !summary.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Text("Summary").font(.caption.weight(.semibold)).foregroundStyle(.green)
                        if let modelUsed = note.modelUsed { Text("· \(modelUsed)").font(.caption2).foregroundStyle(.secondary) }
                    }
                    Text(summary).font(.callout).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                }.padding(8).frame(maxWidth: .infinity, alignment: .leading).background(Color.green.opacity(0.07), in: RoundedRectangle(cornerRadius: 8))
            }
            VStack(alignment: .leading, spacing: 4) {
                Button {
                    if isExpanded { expandedTranscriptIDs.remove(note.id) } else { expandedTranscriptIDs.insert(note.id) }
                } label: {
                    Label(isExpanded ? "Hide Transcript" : "Show Transcript", systemImage: isExpanded ? "chevron.down" : "chevron.right")
                        .font(.caption.weight(.medium)).foregroundStyle(.secondary)
                }.buttonStyle(.plain)
                if isExpanded {
                    Text(note.transcript).font(.caption).foregroundStyle(.primary).textSelection(.enabled)
                        .padding(8).frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                }
            }
        }.padding(.vertical, 4)
    }

    private func startLiveRecording() {
        errorMessage = nil; statusMessage = nil; liveTranscript = ""; recordingStartedAt = .now
        voice.startDictation(currentDraft: { liveTranscript }, onUpdate: { liveTranscript = $0 })
    }

    private func stopAndSaveRecording() {
        let elapsed = recordingStartedAt.map { Date.now.timeIntervalSince($0) } ?? 0
        voice.stopDictation(); recordingStartedAt = nil
        let text = liveTranscript.trimmingCharacters(in: .whitespacesAndNewlines); liveTranscript = ""
        guard !text.isEmpty else { statusMessage = "No speech heard, so nothing was saved."; return }
        let f = DateFormatter(); f.dateFormat = "MMM d, HH:mm"
        let note = VoiceNote(title: "Voice Note — \(f.string(from: .now))", durationSeconds: elapsed, source: .liveMic, transcript: text)
        do { notes = try VoiceNotesStore.shared.save(note); expandedTranscriptIDs.insert(note.id); statusMessage = "Voice note saved." }
        catch { errorMessage = "Couldn't save voice note: \(error.localizedDescription)" }
    }

    private func importAudioFile() {
        let panel = NSOpenPanel()
        panel.title = "Import Recording"; panel.message = "Transcribed on this Mac. The audio never leaves it."
        panel.allowsMultipleSelection = false; panel.canChooseDirectories = false
        panel.allowedContentTypes = [.audio, .movie, .mpeg4Audio, .mp3, .wav, .aiff]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        errorMessage = nil; statusMessage = nil; isImportingAudio = true
        Task {
            defer { isImportingAudio = false }
            do {
                let attachment = try await LocalAttachment.fromAsync(url: url)
                let note = VoiceNote(title: url.deletingPathExtension().lastPathComponent, durationSeconds: attachment.durationSeconds ?? 0, source: .importedAudio, transcript: attachment.text)
                notes = try VoiceNotesStore.shared.save(note); expandedTranscriptIDs.insert(note.id)
                statusMessage = "Transcribed \"\(note.title)\" on this Mac."
            } catch { errorMessage = error.localizedDescription }
        }
    }

    private func summarizeNote(_ note: VoiceNote) {
        guard let model = readyLocalModel else { errorMessage = "Download a model for Local first to summarize."; return }
        summarizingNoteID = note.id; errorMessage = nil; statusMessage = nil
        let prompt = VoiceNoteSummarizer.prompt(for: note.transcript, title: note.title)
        Task {
            defer { summarizingNoteID = nil }
            do {
                let answer = try await supervisor.answer([.user(prompt)], with: model, reasoningEffort: .fast)
                let parsed = VoiceNoteSummarizer.parse(response: answer.text)
                let modelLabel = LocalModelCatalog.builtInRecord(for: model.name)?.name ?? model.name
                notes = try VoiceNotesStore.shared.updateSummary(id: note.id, summary: parsed.summary, actionItems: parsed.actionItems, modelUsed: modelLabel, sources: parsed.sources)
                statusMessage = "Summarized on this Mac with \(modelLabel)."
            } catch { errorMessage = "Summary failed: \(error.localizedDescription)" }
        }
    }

    private func formattedNoteText(_ note: VoiceNote) -> String {
        var sections = ["# \(note.title)"]
        if let s = note.summary, !s.isEmpty { sections.append("## Summary\n\(s)") }
        let saved = note.suggestions.filter { $0.state == .saved }, pending = note.suggestions.filter { $0.state == .pending }
        if !saved.isEmpty { sections.append("## Saved tasks\n" + saved.map { "- \($0.text)" }.joined(separator: "\n")) }
        if !pending.isEmpty { sections.append("## Suggestions to review\n" + pending.map { "- \($0.text)" }.joined(separator: "\n")) }
        sections.append("## Transcript\n\(note.transcript)")
        return sections.joined(separator: "\n\n")
    }

    private func deleteNote(_ id: UUID) {
        do { notes = try VoiceNotesStore.shared.delete(id: id); expandedTranscriptIDs.remove(id) }
        catch { errorMessage = "Couldn't delete note: \(error.localizedDescription)" }
    }
}
