import SwiftUI

/// Five semantic state tones shared across the app.
enum Tone: Sendable {
    case ready, working, attention, blocked, off

    var color: Color {
        switch self {
        case .ready: .green
        case .working: .blue
        case .attention: .orange
        case .blocked: .red
        case .off: .gray
        }
    }

    var symbol: String {
        switch self {
        case .ready: "checkmark.circle.fill"
        case .working: "arrow.triangle.2.circlepath"
        case .attention: "exclamationmark.triangle.fill"
        case .blocked: "xmark.octagon.fill"
        case .off: "minus.circle"
        }
    }

    func ink(in scheme: ColorScheme) -> Color {
        switch (self, scheme) {
        case (.off, _): .secondary
        case (_, .dark): color.mix(with: .white, by: 0.25)
        default: color.mix(with: .black, by: 0.38)
        }
    }
}

/// Compact state pill with automatic differentiate-without-color symbol fallback.
struct StatusPill: View {
    private let text: String; private let tone: Tone; private let symbol: String?
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityDifferentiateWithoutColor) private var withoutColor

    init(_ text: String, _ tone: Tone, symbol: String? = nil) {
        self.text = text; self.tone = tone; self.symbol = symbol
    }

    var body: some View {
        HStack(spacing: 4) {
            if let shown = symbol ?? (withoutColor ? tone.symbol : nil) {
                Image(systemName: shown).imageScale(.small).accessibilityHidden(true)
            }
            Text(text).monospacedDigit().lineLimit(1).truncationMode(.tail)
        }
        .font(.caption.weight(.medium))
        .foregroundStyle(tone.ink(in: scheme))
        .padding(.horizontal, 8).padding(.vertical, 3)
        .background(tone.color.opacity(scheme == .dark ? 0.22 : 0.14), in: Capsule())
        .fixedSize(horizontal: false, vertical: true)
        .help(text)
        .accessibilityElement(children: .combine)
    }
}
