import SwiftUI

/// Icon-only toolbar-style button with circular hover and tooltip.
struct SymbolButton: View {
    let title, symbol: String; let action: () -> Void
    @ScaledMetric(relativeTo: .body) private var side: CGFloat = 28

    init(_ title: String, symbol: String, action: @escaping () -> Void) {
        self.title = title; self.symbol = symbol; self.action = action
    }

    var body: some View {
        Button(action: action) {
            Label(title, systemImage: symbol).labelStyle(.iconOnly).frame(width: side, height: side).contentShape(.rect)
        }.buttonStyle(.borderless).hover(Circle()).tip(title)
    }
}

extension View {
    /// Lets a 28pt control sit inline beside form text without inflating row height.
    func overhanging() -> some View { padding(.vertical, -6) }
}

/// Circular tinted send button style scaling with Dynamic Type.
struct RoundButtonStyle: ButtonStyle {
    var diameter: CGFloat = 26
    @Environment(\.isEnabled) private var isEnabled
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    func makeBody(configuration: Configuration) -> some View {
        let side = diameter * scale
        configuration.label.labelStyle(.iconOnly)
            .font(.system(size: side / 2, weight: .semibold))
            .foregroundStyle(isEnabled ? AnyShapeStyle(.white) : AnyShapeStyle(.tertiary))
            .frame(width: side, height: side)
            .background(isEnabled ? AnyShapeStyle(.tint) : AnyShapeStyle(.quaternary), in: Circle())
            .opacity(configuration.isPressed ? 0.75 : 1)
            .hover(Circle(), outset: 3)
            .frame(width: max(side, 28), height: max(side, 28)).contentShape(.rect)
    }
}
