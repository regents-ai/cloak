import SwiftUI

/// A settings dropdown whose title, current value, and blank space open the menu.
struct SettingsMenuRow<Selection: Hashable, Options: View>: View {
    let title: String
    let value: String
    @Binding var selection: Selection
    let note: String?
    let enabled: Bool
    let options: Options

    init(
        _ title: String,
        value: String,
        selection: Binding<Selection>,
        note: String? = nil,
        enabled: Bool = true,
        @ViewBuilder options: () -> Options
    ) {
        self.title = title
        self.value = value
        self._selection = selection
        self.note = note
        self.enabled = enabled
        self.options = options()
    }

    var body: some View {
        HStack(spacing: 6) {
            Menu {
                Picker(title, selection: $selection) { options }
                    .pickerStyle(.inline)
                    .labelsHidden()
            } label: {
                HStack(spacing: 8) {
                    Text(title)
                        .layoutPriority(1)
                    Spacer(minLength: 4)
                    Text(value)
                        .lineLimit(1)
                        .foregroundStyle(.secondary)
                    Image(systemName: "chevron.up.chevron.down")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .accessibilityHidden(true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 4)
                .contentShape(.rect)
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
            .menuIndicator(.hidden)
            .contentShape(.rect)
            .accessibilityLabel(title)
            .accessibilityValue(value)
            .accessibilityHint(note ?? "")
            .disabled(!enabled)

            if let note {
                InfoButton("About \(title)", note: note)
            }
        }
    }
}

/// A separate Settings row so the expanded controls keep their own Form rows.
struct SettingsDisclosureButton: View {
    let title: String
    @Binding var isExpanded: Bool
    /// The chevron's column, which grows with the title.
    @ScaledMetric(relativeTo: .caption) private var chevronWidth: CGFloat = 10

    var body: some View {
        Button {
            isExpanded.toggle()
        } label: {
            HStack(spacing: 6) {
                Image(systemName: isExpanded ? "chevron.down" : "chevron.right")
                    .font(.caption.weight(.semibold))
                    .frame(width: chevronWidth)
                    .accessibilityHidden(true)
                Text(title)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 4)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityValue(isExpanded ? "Expanded" : "Collapsed")
    }
}
