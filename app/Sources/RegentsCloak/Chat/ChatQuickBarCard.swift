import CloakControl
import SwiftUI

/// The Quick Bar, offered once under the first answer (`Chat.quickBarOffer`):
/// its shortcut, drawn as keys, and Settings' own two switches for it, each
/// as it is now. Nothing turns on but by its switch; Done, close or leaving
/// the chat puts the card away for good.
struct QuickBarCard: View {
    let chat: Chat
    @Environment(QuickPrompt.self) private var prompt
    @State private var login = LoginItem.stage

    var body: some View {
        let shortcut = chat.settings.shortcut ?? .optionSpace
        Card {
            HStack(alignment: .top, spacing: 10) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Quick Bar")
                        .font(.headline)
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
                    Image(systemName: "xmark")
                        .foregroundStyle(.secondary)
                        .frame(width: 22, height: 22)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .hover(Circle())
                .tip("Close")
                .accessibilityLabel("Close")
            }
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text("Quick Bar shortcut")
                        .accessibilityHidden(true)
                    Spacer(minLength: 8)
                    Toggle(
                        "Quick Bar shortcut",
                        isOn: Binding(get: { chat.settings.shortcut != nil }, set: { prompt.choose($0 ? .optionSpace : nil) })
                    )
                    .labelsHidden()
                }
                if let refusal = prompt.refusal {
                    Text(refusal)
                        .font(.caption)
                        .foregroundStyle(.red)
                }
                HStack {
                    Text("Launch at login")
                        .accessibilityHidden(true)
                    Spacer(minLength: 8)
                    Toggle("Launch at login", isOn: Binding(get: { login.isOn }, set: { login = LoginItem.set($0) }))
                        .labelsHidden()
                }
                if let words = login.words {
                    HStack(spacing: 2) {
                        Text(words)
                            .font(.caption)
                            .foregroundStyle(login == .needsApproval ? Color.secondary : Color.red)
                        SymbolButton("Open Login Items", symbol: "arrow.up.forward.app", action: LoginItem.openSettings)
                            .overhanging()
                    }
                }
            }
            .toggleStyle(.switch)
            .controlSize(.small)
            HStack {
                Spacer()
                Button("Done", action: chat.closeQuickBarOffer)
                    .buttonStyle(.borderedProminent)
            }
        }
        .task { login = await LoginItem.fresh() }
        .onReturn { Task { login = await LoginItem.fresh() } }
    }

    /// The shortcut's keys as `Shortcut.title` writes them: each of its
    /// modifiers, then its key.
    private static func keys(of shortcut: Shortcut) -> [String] {
        let modifiers = shortcut.title.prefix { "⌃⌥⇧⌘".contains($0) }
        return modifiers.map(String.init) + [String(shortcut.title.dropFirst(modifiers.count))]
    }
}

/// One key of a shortcut, drawn as a key.
private struct KeyCap: View {
    let key: String

    var body: some View {
        Text(key)
            .font(.callout.weight(.medium))
            .foregroundStyle(.primary)
            .padding(.horizontal, 6)
            .padding(.vertical, 1)
            .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 5, style: .continuous)
                    .strokeBorder(Color.primary.opacity(0.18), lineWidth: 0.75))
    }
}
