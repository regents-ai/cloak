import SwiftUI

struct NeverReword: View {
    static let title = "Skip rewording (less private)"
    @Bindable var settings: AppSettings
    var body: some View { Toggle(Self.title, isOn: $settings.neverReword) }
}

/// Hidden-label switch that preserves an actionable VoiceOver toggle on macOS.
struct Switch: View {
    let name: String; @Binding var isOn: Bool
    init(_ name: String, isOn: Binding<Bool>) { self.name = name; _isOn = isOn }

    var body: some View {
        Toggle(name, isOn: $isOn).labelsHidden().toggleStyle(.switch)
            .accessibilityRepresentation { Toggle("", isOn: $isOn).toggleStyle(.switch).accessibilityLabel(name) }
    }
}

/// Settings form row with a trailing control and an inline info popover.
struct Row<Control: View>: View {
    let title, about, note: String; let control: Control

    init(_ title: String, about: String? = nil, note: String, @ViewBuilder control: () -> Control) {
        self.title = title; self.about = about ?? title; self.note = note; self.control = control()
    }

    var body: some View {
        LabeledContent {
            control.accessibilityHint(note)
        } label: {
            HStack(spacing: 2) { Text(title); InfoButton("About \(about)", note: note) }
        }
    }
}

/// Info popover text body supporting clickable markdown links.
struct LinkNote: View {
    let text: LocalizedStringKey
    var body: some View {
        Text(text).font(.callout).fixedSize(horizontal: false, vertical: true)
            .padding(14).frame(width: 300, alignment: .leading)
    }
}
