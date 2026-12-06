import CloakChat
import SwiftUI

struct VoiceSuggestionRow: View {
    let suggestion: VoiceNote.Suggestion
    let title: String
    let review: (String, VoiceNote.ReviewState) -> Void
    let openTranscript: () -> Void
    @State private var edit: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let edit {
                TextField("Suggestion", text: Binding(get: { self.edit ?? edit }, set: { self.edit = $0 }), axis: .vertical)
                    .accessibilityLabel("Edit suggested task")
            } else {
                Text(suggestion.text).textSelection(.enabled)
            }
            HStack {
                Button(title, action: openTranscript).buttonStyle(.link)
                    .accessibilityLabel("Open transcript for \(title)")
                Spacer()
                if suggestion.state == .pending {
                    Button(edit == nil ? "Edit" : "Cancel edit") {
                        edit = edit == nil ? suggestion.text : nil
                    }
                    Button("Dismiss") { review(edit ?? suggestion.text, .dismissed) }
                    Button("Save task") { review(edit ?? suggestion.text, .saved) }
                        .disabled((edit ?? suggestion.text).trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }.controlSize(.small)
        }.padding(.vertical, 3)
    }
}

struct VoiceTranscriptSource: Identifiable {
    let note: VoiceNote
    let quote: String?
    var id: UUID { note.id }
}

struct VoiceTranscriptView: View {
    let source: VoiceTranscriptSource
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text(source.note.title).font(.headline)
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
            if let quote = source.quote {
                Text("Source passage").font(.subheadline.weight(.semibold))
                Text(quote).textSelection(.enabled)
                Divider()
            }
            Text("Transcript").font(.subheadline.weight(.semibold))
            ScrollView {
                Text(source.note.transcript).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }.padding(20).frame(minWidth: 480, minHeight: 320)
    }
}
