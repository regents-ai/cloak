import SwiftUI

/// What a state word means, and so its colour: the same five everywhere in
/// the app, so a colour never has to be learned twice.
enum Tone: Sendable {
    /// Done, working as it should, safe to use.
    case ready
    /// Under way: downloading, starting, sending.
    case working
    /// Usable, but something wants the person's attention or a choice.
    case attention
    /// Stopped or refused until something is fixed.
    case blocked
    /// Not set up, not chosen, turned off.
    case off

    var color: Color {
        switch self {
        case .ready: .green
        case .working: .blue
        case .attention: .orange
        case .blocked: .red
        case .off: .gray
        }
    }

    /// The shape that says the same thing to someone who cannot tell the
    /// colours apart.
    var symbol: String {
        switch self {
        case .ready: "checkmark.circle.fill"
        case .working: "arrow.triangle.2.circlepath"
        case .attention: "exclamationmark.triangle.fill"
        case .blocked: "xmark.octagon.fill"
        case .off: "minus.circle"
        }
    }
}

/// A state word on a faint tint of its own colour: "Ready", "Downloading",
/// "Not set up". One or two words, never a sentence.
struct StatusPill: View {
    private let text: String
    private let tone: Tone
    private let symbol: String?

    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityDifferentiateWithoutColor) private var withoutColor

    /// `symbol` draws before the word; with none, the tone's own shape is
    /// drawn only for people who asked macOS not to rely on colour.
    init(_ text: String, _ tone: Tone, symbol: String? = nil) {
        self.text = text
        self.tone = tone
        self.symbol = symbol
    }

    var body: some View {
        HStack(spacing: 4) {
            if let shown = symbol ?? (withoutColor ? tone.symbol : nil) {
                Image(systemName: shown)
                    .imageScale(.small)
                    .accessibilityHidden(true)
            }
            Text(text)
                .lineLimit(1)
        }
        .font(.caption.weight(.medium))
        .foregroundStyle(tone.ink(in: scheme))
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .background(tone.color.opacity(scheme == .dark ? 0.22 : 0.14), in: Capsule())
        .fixedSize()
        .accessibilityElement(children: .combine)
    }
}

extension Tone {
    /// The word's own colour: the system colour deepened on a light
    /// background, where the plain one is too pale to read, and lightened on
    /// a dark one.
    func ink(in scheme: ColorScheme) -> Color {
        switch (self, scheme) {
        case (.off, _): .secondary
        case (_, .dark): color.mix(with: .white, by: 0.25)
        default: color.mix(with: .black, by: 0.38)
        }
    }
}

#Preview {
    VStack(alignment: .leading, spacing: 8) {
        StatusPill("Ready", .ready)
        StatusPill("Downloading", .working)
        StatusPill("Key missing", .attention)
        StatusPill("Blocked", .blocked)
        StatusPill("Not set up", .off)
    }
    .padding()
}
