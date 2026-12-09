import AppKit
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

/// Tactile button style for custom `.plain` / `.borderless` controls, icon buttons,
/// pills, menu rows, and tab items: adds smooth pointer-over highlight and subtle press feedback.
struct TactileButtonStyle<S: Shape>: ButtonStyle {
    let shape: S
    let pressScale: CGFloat
    let hoverOpacity: Double
    let outset: CGFloat
    let suppressHover: Bool

    init(
        _ shape: S,
        pressScale: CGFloat = 0.97,
        hoverOpacity: Double = 0.08,
        outset: CGFloat = 0,
        suppressHover: Bool = false
    ) {
        self.shape = shape
        self.pressScale = pressScale
        self.hoverOpacity = hoverOpacity
        self.outset = outset
        self.suppressHover = suppressHover
    }

    func makeBody(configuration: Configuration) -> some View {
        TactileButtonBody(
            configuration: configuration,
            shape: shape,
            pressScale: pressScale,
            hoverOpacity: hoverOpacity,
            outset: outset,
            suppressHover: suppressHover
        )
    }
}

private struct TactileButtonBody<S: Shape>: View {
    let configuration: ButtonStyle.Configuration
    let shape: S
    let pressScale: CGFloat
    let hoverOpacity: Double
    let outset: CGFloat
    let suppressHover: Bool

    @State private var hovering = false
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let pressed = configuration.isPressed && isEnabled
        let showHover = hovering && isEnabled && !suppressHover && hoverOpacity > 0
        configuration.label
            .background {
                if hoverOpacity > 0 {
                    shape.fill(Color.primary.opacity(pressed ? hoverOpacity * 1.45 : hoverOpacity))
                        .padding(-outset)
                        .opacity(showHover || pressed ? 1 : 0)
                        .animation(reduceMotion ? nil : .hover, value: showHover)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
            .contentShape(shape)
            .scaleEffect(pressed && !reduceMotion ? pressScale : 1.0)
            .opacity(pressed ? 0.86 : 1.0)
            .animation(reduceMotion ? .easeOut(duration: 0.08) : Motion.quick, value: pressed)
            .onHover { hovering = $0 }
    }
}

/// Native-proportioned macOS push button style with pointer-hover highlight and tactile press.
struct CloakPushButtonStyle: ButtonStyle {
    let prominent: Bool

    init(prominent: Bool = false) {
        self.prominent = prominent
    }

    func makeBody(configuration: Configuration) -> some View {
        CloakPushButtonBody(configuration: configuration, prominent: prominent)
    }
}

private struct CloakPushButtonBody: View {
    let configuration: ButtonStyle.Configuration
    let prominent: Bool

    @State private var hovering = false
    @Environment(\.controlSize) private var controlSize
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var metrics: (font: Font, hPad: CGFloat, vPad: CGFloat, radius: CGFloat) {
        switch controlSize {
        case .mini: (.caption2.weight(prominent ? .semibold : .medium), 7, 2, 5)
        case .small: (.caption.weight(prominent ? .semibold : .medium), 9, 3.5, 6)
        case .large: (.body.weight(.semibold), 14, 6.5, 8)
        default: (.callout.weight(prominent ? .semibold : .medium), 11, 4.5, 7)
        }
    }

    var body: some View {
        let m = metrics
        let shape = RoundedRectangle(cornerRadius: m.radius, style: .continuous)
        let destructive = configuration.role == .destructive
        let pressed = configuration.isPressed && isEnabled
        let hot = hovering && isEnabled

        configuration.label
            .font(m.font)
            .foregroundStyle(foreground(destructive: destructive))
            .padding(.horizontal, m.hPad)
            .padding(.vertical, m.vPad)
            .background { background(shape: shape, destructive: destructive, hot: hot, pressed: pressed) }
            .overlay { border(shape: shape, destructive: destructive, hot: hot) }
            .contentShape(shape)
            .scaleEffect(pressed && !reduceMotion ? 0.97 : 1.0)
            .opacity(isEnabled ? (pressed ? 0.88 : 1.0) : 0.48)
            .animation(reduceMotion ? nil : .hover, value: hot)
            .animation(reduceMotion ? .easeOut(duration: 0.08) : Motion.quick, value: pressed)
            .onHover { hovering = $0 }
    }

    private func foreground(destructive: Bool) -> AnyShapeStyle {
        if prominent { return AnyShapeStyle(Color.white) }
        if destructive { return AnyShapeStyle(Color.red) }
        return AnyShapeStyle(.primary)
    }

    @ViewBuilder
    private func background(shape: RoundedRectangle, destructive: Bool, hot: Bool, pressed: Bool) -> some View {
        if prominent {
            let base: AnyShapeStyle = destructive ? AnyShapeStyle(Color.red) : AnyShapeStyle(.tint)
            shape.fill(base)
                .overlay(shape.fill(Color.white.opacity(pressed ? 0.0 : (hot ? 0.14 : 0.0))))
                .overlay(shape.fill(Color.black.opacity(pressed ? 0.14 : 0.0)))
                .shadow(color: .black.opacity(hot ? 0.18 : 0.08), radius: hot ? 4 : 1.5, y: hot ? 1.5 : 0.5)
        } else if destructive {
            shape.fill(Color.red.opacity(pressed ? 0.22 : (hot ? 0.15 : 0.09)))
        } else {
            let baseFill = colorScheme == .dark ? Color.white.opacity(pressed ? 0.15 : (hot ? 0.12 : 0.07)) : Color(nsColor: .controlBackgroundColor)
            shape.fill(baseFill)
                .overlay(colorScheme == .light ? shape.fill(Color.primary.opacity(pressed ? 0.09 : (hot ? 0.05 : 0.0))) : nil)
                .shadow(color: .black.opacity(colorScheme == .dark ? 0.22 : (hot ? 0.09 : 0.05)), radius: hot ? 2.5 : 1, y: 0.5)
        }
    }

    @ViewBuilder
    private func border(shape: RoundedRectangle, destructive: Bool, hot: Bool) -> some View {
        if prominent {
            shape.strokeBorder(Color.white.opacity(hot ? 0.24 : 0.12), lineWidth: 0.5)
        } else if destructive {
            shape.strokeBorder(Color.red.opacity(hot ? 0.45 : 0.25), lineWidth: 0.75)
        } else {
            shape.strokeBorder(Color.primary.opacity(hot ? 0.26 : 0.14), lineWidth: 0.75)
        }
    }
}

extension ButtonStyle where Self == TactileButtonStyle<RoundedRectangle> {
    static var tactile: TactileButtonStyle<RoundedRectangle> {
        TactileButtonStyle(RoundedRectangle(cornerRadius: 8, style: .continuous))
    }

    static func tactile(
        cornerRadius: CGFloat = 8,
        pressScale: CGFloat = 0.97,
        hoverOpacity: Double = 0.08,
        outset: CGFloat = 0,
        suppressHover: Bool = false
    ) -> TactileButtonStyle<RoundedRectangle> {
        TactileButtonStyle(
            RoundedRectangle(cornerRadius: cornerRadius, style: .continuous),
            pressScale: pressScale,
            hoverOpacity: hoverOpacity,
            outset: outset,
            suppressHover: suppressHover
        )
    }
}

extension ButtonStyle {
    static func tactile<S: Shape>(
        _ shape: S,
        pressScale: CGFloat = 0.97,
        hoverOpacity: Double = 0.08,
        outset: CGFloat = 0,
        suppressHover: Bool = false
    ) -> TactileButtonStyle<S> where Self == TactileButtonStyle<S> {
        TactileButtonStyle(shape, pressScale: pressScale, hoverOpacity: hoverOpacity, outset: outset, suppressHover: suppressHover)
    }
}

extension ButtonStyle where Self == CloakPushButtonStyle {
    static var cloakPush: CloakPushButtonStyle { CloakPushButtonStyle(prominent: false) }
    static var cloakProminent: CloakPushButtonStyle { CloakPushButtonStyle(prominent: true) }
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
