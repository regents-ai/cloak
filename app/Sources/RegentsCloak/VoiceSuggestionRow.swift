import CloakChat
import SwiftUI

struct VoiceSuggestionRow: View {
    let suggestion: VoiceNote.Suggestion; let title: String
    let review: (String, VoiceNote.ReviewState) -> Void; let openTranscript: () -> Void
    @State private var edit: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let edit {
                TextField("Suggestion", text: Binding(get: { self.edit ?? edit }, set: { self.edit = $0 }), axis: .vertical)
                    .accessibilityLabel("Edit suggested task")
            } else { Text(suggestion.text).textSelection(.enabled) }
            HStack {
                Button(title, action: openTranscript).buttonStyle(.link).accessibilityLabel("Open transcript for \(title)")
                Spacer()
                if suggestion.state == .pending {
                    Button(edit == nil ? "Edit" : "Cancel edit") { edit = edit == nil ? suggestion.text : nil }
                    Button("Dismiss") { review(edit ?? suggestion.text, .dismissed) }
                    Button("Save task") { review(edit ?? suggestion.text, .saved) }
                        .disabled((edit ?? suggestion.text).trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }.controlSize(.small)
        }.padding(.vertical, 3)
    }
}

struct VoiceTranscriptSource: Identifiable {
    let note: VoiceNote; let quote: String?
    var id: UUID { note.id }
}

struct VoiceTranscriptView: View {
    let source: VoiceTranscriptSource
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let rawTitle = source.note.title.trimmingCharacters(in: .whitespacesAndNewlines)
        let displayTitle = rawTitle.isEmpty ? "Untitled Voice Note" : rawTitle
        let trimmedQuote = source.quote?.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedTranscript = source.note.transcript.trimmingCharacters(in: .whitespacesAndNewlines)
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Text(displayTitle)
                    .font(.headline)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(displayTitle)
                Spacer(minLength: 8)
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction).fixedSize().layoutPriority(1)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let quote = trimmedQuote, !quote.isEmpty {
                        Text("Source passage").font(.subheadline.weight(.semibold))
                        Text(quote).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        Divider()
                    }
                    Text("Transcript").font(.subheadline.weight(.semibold))
                    if trimmedTranscript.isEmpty {
                        Text("No transcript recorded.").foregroundStyle(.secondary)
                    } else {
                        Text(source.note.transcript).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(20)
        .frame(minWidth: 420, idealWidth: 560, minHeight: 320, idealHeight: 460)
        .dismissOnSheetRequest()
    }
}
