import AppKit
import CloakChat
import CloakSupervisor
import SwiftUI
import UniformTypeIdentifiers

/// 100% offline Voice Notes & Meeting Transcription powered by Apple macOS 26
/// `SpeechAnalyzer` + Cloak's local Apple Silicon models for summarization and
/// action-item extraction. Audio and transcripts never leave this Mac.
struct VoiceNotesView: View {
    let supervisor: Supervisor
    let downloads: [ModelDownload]
    let openInChat: (String) -> Void

    @State private var voice = LocalVoice()
    @State private var notes: [VoiceNote] = []
    @State private var searchQuery = ""
    @State private var liveTranscript = ""
    @State private var recordingStartedAt: Date?
    @State private var isImportingAudio = false
    @State private var summarizingNoteID: UUID?
    @State private var expandedTranscriptIDs: Set<UUID> = []
    @State private var statusMessage: String?
    @State private var errorMessage: String?
    @State private var transcriptSource: VoiceTranscriptSource?

    private var filteredNotes: [VoiceNote] {
        let trimmed = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return notes }
        let terms = trimmed.lowercased().split(whereSeparator: { $0.isWhitespace }).map(String.init)
        return notes.filter { note in
            let haystack = ([note.title, note.transcript, note.summary ?? ""] + note.suggestions.filter { $0.state != .dismissed }.map(\.text))
                .joined(separator: "\n")
                .lowercased()
            return terms.allSatisfy { haystack.contains($0) }
        }
    }

    private var readyLocalModel: Manifest.Model? {
        let installed = downloads.filter { !$0.rewords && $0.state == .installed }
        let preferred = AppSettings.standard.answerModel
        return installed.first { $0.model.name == preferred }?.model ?? installed.first?.model
    }

    var body: some View {
        Form {
            captureSection
            suggestionsSection(.pending)
            suggestionsSection(.saved)
            librarySection
        }
        .onAppear {
            notes = VoiceNotesStore.shared.loadAll()
        }
        .onDisappear {
            if voice.isListening {
                stopAndSaveRecording()
            }
        }
        .sheet(item: $transcriptSource) { source in
            VoiceTranscriptView(source: source)
        }
    }

    @ViewBuilder
    private func suggestionsSection(_ state: VoiceNote.ReviewState) -> some View {
        let matching = notes.filter { note in note.suggestions.contains { $0.state == state } }
        if !matching.isEmpty {
            Section(state == .saved ? "Saved tasks" : "Voice Inbox · Review suggestions") {
                ForEach(matching) { note in
                    ForEach(note.suggestions.filter { $0.state == state }) { suggestion in
                        VoiceSuggestionRow(suggestion: suggestion, title: note.title) { text, decision in
                            do {
                                notes = try VoiceNotesStore.shared.review(noteID: note.id, suggestionID: suggestion.id, text: text, state: decision)
                            } catch { errorMessage = error.localizedDescription }
                        } openTranscript: {
                            transcriptSource = VoiceTranscriptSource(note: note, quote: note.actionSources?[suggestion.id])
                        }
                    }
                }
            }
        }
    }

    // MARK: - 1. Record / Import Offline

    @ViewBuilder
    private var captureSection: some View {
        Section {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 10) {
                    if voice.isListening {
                        Button {
                            stopAndSaveRecording()
                        } label: {
                            Label("Stop & Save Note", systemImage: "stop.circle.fill")
                        }
                        .buttonStyle(.borderedProminent)
                        .tint(.red)
                        .controlSize(.regular)

                        VoiceLevelBars(level: voice.level)

                        if let started = recordingStartedAt {
                            Text(timerInterval: started...Date.distantFuture, countsDown: false)
                                .font(.callout.monospacedDigit())
                                .foregroundStyle(.secondary)
                        }
                    } else {
                        Button {
                            startLiveRecording()
                        } label: {
                            Label("Record Offline Voice Note", systemImage: "mic.fill")
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.regular)
                        .disabled(isImportingAudio)

                        Button {
                            importAudioFile()
                        } label: {
                            Label(isImportingAudio ? "Transcribing…" : "Import Audio / Video…", systemImage: "waveform.badge.plus")
                        }
                        .controlSize(.regular)
                        .disabled(isImportingAudio)
                    }

                    Spacer()

                    Button {
                        try? FileManager.default.createDirectory(at: VoiceNotesStore.shared.folder, withIntermediateDirectories: true)
                        NSWorkspace.shared.open(VoiceNotesStore.shared.folder)
                    } label: {
                        Image(systemName: "folder")
                    }
                    .buttonStyle(.borderless)
                    .tip("Open local voice notes folder in Finder (owner-only, excluded from iCloud & Spotlight).")
                }

                if voice.isListening {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(voice.statusTitle)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.secondary)
                        ScrollView {
                            Text(liveTranscript.isEmpty ? "Speak naturally — live transcript appears here 100% on-device…" : liveTranscript)
                                .font(.callout)
                                .foregroundStyle(liveTranscript.isEmpty ? .tertiary : .primary)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .textSelection(.enabled)
                        }
                        .frame(minHeight: 56, maxHeight: 140)
                        .padding(8)
                        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                    }
                }

                if isImportingAudio {
                    HStack(spacing: 8) {
                        ProgressView()
                            .controlSize(.small)
                        Text("Transcribing audio strictly on this Mac via SpeechAnalyzer…")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }

                if let voiceErr = voice.errorInfo {
                    HStack(spacing: 8) {
                        Text(voiceErr.message)
                            .font(.caption)
                            .foregroundStyle(.orange)
                        if let pane = voiceErr.settingsPane {
                            Button(pane.buttonTitle) {
                                voice.openSettings(pane)
                            }
                            .controlSize(.mini)
                        }
                    }
                }

                if let errorMessage {
                    Text(errorMessage)
                        .font(.caption)
                        .foregroundStyle(.orange)
                }

                if let statusMessage {
                    Text(statusMessage)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            .padding(.vertical, 4)
        } header: {
            Text("Offline Voice Notes & Meeting Transcription")
        } footer: {
            Text("Powered by Apple macOS 26 offline SpeechAnalyzer and your local Apple Silicon models. Audio, transcripts, and summaries stay strictly on this Mac (0600, excluded from Spotlight & Time Machine).")
        }
    }

    // MARK: - 2. Searchable Library

    @ViewBuilder
    private var librarySection: some View {
        Section {
            if !notes.isEmpty {
                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass")
                        .foregroundStyle(.secondary)
                    TextField("Search transcripts, summaries, and action items…", text: $searchQuery)
                        .textFieldStyle(.plain)
                    if !searchQuery.isEmpty {
                        Button {
                            searchQuery = ""
                        } label: {
                            Image(systemName: "xmark.circle.fill")
                                .foregroundStyle(.secondary)
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 5)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
            }

            if filteredNotes.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text(notes.isEmpty ? "No offline voice notes yet." : "No voice notes match \"\(searchQuery)\".")
                        .font(.callout.weight(.medium))
                    Text(notes.isEmpty
                        ? "Record a live meeting or voice memo above, or import an .m4a / .mp3 / .wav / .mov recording to transcribe and summarize locally."
                        : "Try a shorter keyword or clear the search box.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .padding(.vertical, 4)
            } else {
                ForEach(filteredNotes) { note in
                    voiceNoteRow(note)
                }
            }
        } header: {
            HStack {
                Text("Saved Notes (\(filteredNotes.count))")
                Spacer()
            }
        }
    }

    @ViewBuilder
    private func voiceNoteRow(_ note: VoiceNote) -> some View {
        let isSummarizing = summarizingNoteID == note.id
        let isExpanded = expandedTranscriptIDs.contains(note.id)

        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: note.source == .liveMic ? "mic.circle.fill" : "waveform.circle.fill")
                    .foregroundStyle(Color.accentColor)
                VStack(alignment: .leading, spacing: 2) {
                    Text(note.title)
                        .font(.callout.weight(.semibold))
                    HStack(spacing: 6) {
                        Text(note.createdAt, format: .dateTime.month(.abbreviated).day().hour().minute())
                        Text("·")
                        Text(note.source.label)
                        if note.durationSeconds > 0 {
                            Text("·")
                            Text(note.formattedDuration)
                                .monospacedDigit()
                        }
                    }
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                }
                Spacer(minLength: 8)
                Button(isSummarizing ? "Summarizing…" : (note.summary == nil ? "Summarize Locally" : "Re-summarize")) {
                    summarizeNote(note)
                }
                .controlSize(.small)
                .disabled(isSummarizing || readyLocalModel == nil)
                .tip(readyLocalModel == nil
                    ? "Download a local model under Settings → Local Models → Models to summarize offline."
                    : "Generate a summary and action items 100% locally on this Mac.")

                Button("Open in Chat") {
                    let prompt = "Here is my offline voice note transcript (\"\(note.title)\"):\n\n\(note.transcript)\n\n"
                    openInChat(prompt)
                }
                .controlSize(.small)

                Button {
                    copyNote(note)
                } label: {
                    Image(systemName: "doc.on.doc")
                }
                .buttonStyle(.borderless)
                .tip("Copy summary and transcript")

                Button(role: .destructive) {
                    deleteNote(note.id)
                } label: {
                    Image(systemName: "trash")
                }
                .buttonStyle(.borderless)
                .tip("Delete voice note permanently")
            }

            if isSummarizing {
                HStack(spacing: 6) {
                    ProgressView()
                        .controlSize(.small)
                    Text("Summarizing locally on Apple Silicon…")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }

            if let summary = note.summary, !summary.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Text("Local Summary")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.green)
                        if let modelUsed = note.modelUsed {
                            Text("· \(modelUsed)")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                    }
                    Text(summary)
                        .font(.callout)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.green.opacity(0.07), in: RoundedRectangle(cornerRadius: 8))
            }

            VStack(alignment: .leading, spacing: 4) {
                Button {
                    if isExpanded {
                        expandedTranscriptIDs.remove(note.id)
                    } else {
                        expandedTranscriptIDs.insert(note.id)
                    }
                } label: {
                    Label(
                        isExpanded ? "Hide Transcript" : "Show Transcript (\(note.transcript.count) chars)",
                        systemImage: isExpanded ? "chevron.down" : "chevron.right"
                    )
                    .font(.caption.weight(.medium))
                    .foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)

                if isExpanded {
                    Text(note.transcript)
                        .font(.caption)
                        .foregroundStyle(.primary)
                        .textSelection(.enabled)
                        .padding(8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                }
            }
        }
        .padding(.vertical, 4)
    }

    // MARK: - Actions

    private func startLiveRecording() {
        errorMessage = nil
        statusMessage = nil
        liveTranscript = ""
        recordingStartedAt = .now
        voice.startDictation(
            currentDraft: { liveTranscript },
            onUpdate: { text in
                liveTranscript = text
            }
        )
    }

    private func stopAndSaveRecording() {
        let elapsed = recordingStartedAt.map { Date.now.timeIntervalSince($0) } ?? 0
        voice.stopDictation()
        recordingStartedAt = nil
        let text = liveTranscript.trimmingCharacters(in: .whitespacesAndNewlines)
        liveTranscript = ""
        guard !text.isEmpty else {
            statusMessage = "Recording stopped with no speech detected."
            return
        }
        let formatter = DateFormatter()
        formatter.dateFormat = "MMM d, HH:mm"
        let title = "Voice Note — \(formatter.string(from: .now))"
        let note = VoiceNote(
            title: title,
            durationSeconds: elapsed,
            source: .liveMic,
            transcript: text
        )
        do {
            notes = try VoiceNotesStore.shared.save(note)
            expandedTranscriptIDs.insert(note.id)
            statusMessage = "Saved offline voice note locally."
        } catch {
            errorMessage = "Couldn't save voice note: \(error.localizedDescription)"
        }
    }

    private func importAudioFile() {
        let panel = NSOpenPanel()
        panel.title = "Import Audio or Video for Offline Transcription"
        panel.message = "Transcribed 100% locally on this Mac using Apple SpeechAnalyzer. Audio never leaves your Mac."
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        panel.allowedContentTypes = [.audio, .movie, .mpeg4Audio, .mp3, .wav, .aiff]
        guard panel.runModal() == .OK, let url = panel.url else { return }

        errorMessage = nil
        statusMessage = nil
        isImportingAudio = true
        Task {
            defer { isImportingAudio = false }
            do {
                let attachment = try await LocalAttachment.fromAsync(url: url)
                let note = VoiceNote(
                    title: url.deletingPathExtension().lastPathComponent,
                    durationSeconds: attachment.durationSeconds ?? 0,
                    source: .importedAudio,
                    transcript: attachment.text
                )
                notes = try VoiceNotesStore.shared.save(note)
                expandedTranscriptIDs.insert(note.id)
                statusMessage = "Transcribed \"\(note.title)\" offline on this Mac."
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }

    private func summarizeNote(_ note: VoiceNote) {
        guard let model = readyLocalModel else {
            errorMessage = "Download a local model first to summarize offline."
            return
        }
        summarizingNoteID = note.id
        errorMessage = nil
        statusMessage = nil
        let prompt = VoiceNoteSummarizer.prompt(for: note.transcript, title: note.title)
        Task {
            defer { summarizingNoteID = nil }
            do {
                let answer = try await supervisor.answer(
                    [.user(prompt)],
                    with: model,
                    reasoningEffort: .fast
                )
                let parsed = VoiceNoteSummarizer.parse(response: answer.text)
                let modelLabel = LocalModelCatalog.builtInRecord(for: model.name)?.name ?? model.name
                notes = try VoiceNotesStore.shared.updateSummary(
                    id: note.id,
                    summary: parsed.summary,
                    actionItems: parsed.actionItems,
                    modelUsed: modelLabel, sources: parsed.sources
                )
                statusMessage = "Summarized locally with \(modelLabel)."
            } catch {
                errorMessage = "Local summary failed: \(error.localizedDescription)"
            }
        }
    }

    private func copyNote(_ note: VoiceNote) {
        var sections: [String] = ["# \(note.title)"]
        if let summary = note.summary, !summary.isEmpty {
            sections.append("## Summary\n\(summary)")
        }
        let saved = note.suggestions.filter { $0.state == .saved }
        let pending = note.suggestions.filter { $0.state == .pending }
        if !saved.isEmpty {
            sections.append("## Saved tasks\n" + saved.map { "- \($0.text)" }.joined(separator: "\n"))
        }
        if !pending.isEmpty {
            sections.append("## Suggestions to review\n" + pending.map { "- \($0.text)" }.joined(separator: "\n"))
        }
        sections.append("## Transcript\n\(note.transcript)")
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(sections.joined(separator: "\n\n"), forType: .string)
        statusMessage = "Copied \"\(note.title)\" to clipboard."
    }

    private func deleteNote(_ id: UUID) {
        do {
            notes = try VoiceNotesStore.shared.delete(id: id)
            expandedTranscriptIDs.remove(id)
        } catch {
            errorMessage = "Couldn't delete note: \(error.localizedDescription)"
        }
    }
}
