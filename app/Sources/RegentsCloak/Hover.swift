import SwiftUI

/// Subtle pointer-hover fill for custom clickable controls, respecting Reduce Motion.
private struct Hover<S: Shape>: ViewModifier {
    let shape: S; let outset: CGFloat; let marked: Bool
    @State private var inside = false
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        content.contentShape(.rect).onHover { inside = $0 }
            .background {
                shape.fill(Color.primary.opacity(0.08)).padding(-outset)
                    .opacity(inside && isEnabled && !marked ? 1 : 0)
                    .animation(reduceMotion ? nil : .hover, value: inside)
                    .allowsHitTesting(false).accessibilityHidden(true)
            }
    }
}

extension View {
    func hover(_ shape: some Shape, outset: CGFloat = 0) -> some View {
        modifier(Hover(shape: shape, outset: outset, marked: false))
    }

    func sidebarHover(selected: Bool) -> some View {
        frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 6).padding(.vertical, 8)
            .modifier(Hover(shape: RoundedRectangle(cornerRadius: 8), outset: 0, marked: selected))
            .padding(.horizontal, -6).padding(.vertical, -8)
    }
}

extension Animation {
    static var hover: Animation { .easeOut(duration: 0.12) }
}
