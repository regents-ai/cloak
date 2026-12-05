import SwiftUI

/// Never reword's one control, in General and in the drop-down beside a
/// Chat card's Send: off, each Chat message is reworded first; on, it goes
/// as written (decision 11 in docs/plan.md). Turning it on turns Review off
/// (`AppSettings`).
struct NeverReword: View {
    static let title = "Skip rewording (less private)"
    @Bindable var settings: AppSettings

    var body: some View {
        Toggle(Self.title, isOn: $settings.neverReword)
    }
}

/// A row's switch: the row has its name, so the switch draws none. On macOS
/// a switch whose label is hidden offers VoiceOver no press, so it was read
/// out and could not be switched (found 21 November, in every row here);
/// VoiceOver is therefore given a switch of its own in the same place,
/// with a title, which keeps the press, even an empty one, and the name.
struct Switch: View {
    let name: String
    @Binding var isOn: Bool

    init(_ name: String, isOn: Binding<Bool>) {
        self.name = name
        _isOn = isOn
    }

    var body: some View {
        Toggle(name, isOn: $isOn)
            .labelsHidden()
            .toggleStyle(.switch)
            .accessibilityRepresentation {
                Toggle("", isOn: $isOn)
                    .toggleStyle(.switch)
                    .accessibilityLabel(name)
            }
    }
}

/// A setting's row: its name, with an `info.circle` at the name's right
/// holding the note that explains it, and its control at the end, which
/// reads that note as its hint.
struct Row<Control: View>: View {
    let title: String
    /// The info button's name: "About" and this, the title unless it is
    /// long.
    let about: String
    let note: String
    let control: Control

    init(_ title: String, about: String? = nil, note: String, @ViewBuilder control: () -> Control) {
        self.title = title
        self.about = about ?? title
        self.note = note
        self.control = control()
    }

    var body: some View {
        LabeledContent {
            // Each control hides its own label; a switch has none (`Switch`).
            control
                .accessibilityHint(note)
        } label: {
            HStack(spacing: 2) {
                Text(title)
                InfoButton("About \(about)", note: note)
            }
        }
    }
}

/// An `InfoButton` note whose words hold links, as `NoteText` lays out its
/// plain ones.
struct LinkNote: View {
    let text: LocalizedStringKey

    var body: some View {
        Text(text)
            .font(.callout)
            .fixedSize(horizontal: false, vertical: true)
            .padding(14)
            .frame(width: 300, alignment: .leading)
    }
}
