import CloakControl
import SwiftUI

/// One-time Quick Bar offer card shown under the first answer (`Chat.quickBarOffer`).
struct QuickBarCard: View {
    let chat: Chat
    @Environment(QuickPrompt.self) private var prompt
    @State private var login = LoginItem.stage

    var body: some View {
        let shortcut = chat.settings.shortcut ?? .optionSpace
        Card {
            HStack(alignment: .top, spacing: 10) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Quick Bar").font(.headline)
                    HStack(spacing: 4) {
                        Text("Ask from anywhere with")
                        ForEach(Self.keys(of: shortcut), id: \.self) { KeyCap(key: $0) }
                        Text(".")
                    }
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("Ask from anywhere with \(shortcut.title).")
                }
                Spacer(minLength: 8)
                Button(action: chat.closeQuickBarOffer) {
                    Image(systemName: "xmark").foregroundStyle(.secondary).frame(width: 22, height: 22).contentShape(Circle())
                }
                .buttonStyle(.plain)
                .hover(Circle())
                .tip("Close")
                .accessibilityLabel("Close")
            }
            VStack(alignment: .leading, spacing: 8) {
                switchRow("Quick Bar shortcut", isOn: Binding(get: { chat.settings.shortcut != nil }, set: { prompt.choose($0 ? .optionSpace : nil) }))
                if let refusal = prompt.refusal { Text(refusal).font(.caption).foregroundStyle(.red) }
                switchRow("Launch at login", isOn: Binding(get: { login.isOn }, set: { login = LoginItem.set($0) }))
                if let words = login.words {
                    HStack(spacing: 2) {
                        Text(words).font(.caption).foregroundStyle(login == .needsApproval ? Color.secondary : Color.red)
                        SymbolButton("Open Login Items", symbol: "arrow.up.forward.app", action: LoginItem.openSettings).overhanging()
                    }
                }
            }
            .toggleStyle(.switch)
            .controlSize(.small)
            HStack {
                Spacer()
                Button("Done", action: chat.closeQuickBarOffer).buttonStyle(.borderedProminent)
            }
        }
        .task { login = await LoginItem.fresh() }
        .onReturn { Task { login = await LoginItem.fresh() } }
    }

    private func switchRow(_ title: String, isOn: Binding<Bool>) -> some View {
        HStack {
            Text(title).accessibilityHidden(true)
            Spacer(minLength: 8)
            Toggle(title, isOn: isOn).labelsHidden()
        }
    }

    private static func keys(of shortcut: Shortcut) -> [String] {
        let modifiers = shortcut.title.prefix { "⌃⌥⇧⌘".contains($0) }
        return modifiers.map(String.init) + [String(shortcut.title.dropFirst(modifiers.count))]
    }
}

private struct KeyCap: View {
    let key: String

    var body: some View {
        Text(key)
            .font(.callout.weight(.medium))
            .foregroundStyle(.primary)
            .padding(.horizontal, 6).padding(.vertical, 1)
            .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 5, style: .continuous).strokeBorder(Color.primary.opacity(0.18), lineWidth: 0.75))
    }
}
