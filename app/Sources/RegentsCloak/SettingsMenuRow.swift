import SwiftUI

struct SettingsMenuRow<Selection: Hashable, Options: View>: View {
    let title, value: String; @Binding var selection: Selection; let note: String?; let enabled: Bool; let options: Options

    init(_ title: String, value: String, selection: Binding<Selection>, note: String? = nil, enabled: Bool = true, @ViewBuilder options: () -> Options) {
        self.title = title; self.value = value; self._selection = selection; self.note = note; self.enabled = enabled; self.options = options()
    }

    var body: some View {
        HStack(spacing: 6) {
            Menu {
                Picker(title, selection: $selection) { options }.pickerStyle(.inline).labelsHidden()
            } label: {
                HStack(spacing: 8) {
                    Text(title).layoutPriority(1); Spacer(minLength: 4)
                    Text(value).lineLimit(1).foregroundStyle(.secondary).help(value)
                    Image(systemName: "chevron.up.chevron.down").font(.caption2.weight(.semibold)).foregroundStyle(.secondary).accessibilityHidden(true)
                }.frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 4).contentShape(.rect)
            }
            .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).hover(RoundedRectangle(cornerRadius: 6, style: .continuous), outset: 4).contentShape(.rect)
            .accessibilityLabel(title).accessibilityValue(value).accessibilityHint(note ?? "").disabled(!enabled)
            if let note { InfoButton("About \(title)", note: note) }
        }
    }
}

struct SettingsDisclosureButton: View {
    let title: String; @Binding var isExpanded: Bool
    var body: some View { DisclosureHeader(title, isExpanded: $isExpanded).padding(.vertical, 2) }
}
