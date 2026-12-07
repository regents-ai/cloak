import AppKit
import Carbon.HIToolbox
import CloakChat
import Observation
import SwiftUI

/// Anywhere-on-macOS 2-ring Radial Command Wheel (`⌥⇧Space` hold-flick or click,
/// or right-click on Cloak's menu bar icon).
///
/// Design invariants:
/// - **Zero-lag open:** Triggered by a shortcut or cursor gesture, Ring 1 appears immediately
///   at `NSEvent.mouseLocation` (no slow zoom-in delay), clamped safely inside the active display's
///   `visibleFrame`.
/// - **True 2-ring marking menu:** Move outward into one of the 4 cardinal wedges (`ASK`,
///   `POSTURE`, `PROTECT`, `OPEN`) to fan out its 4 outer actions (`Ring 2`), then release the
///   shortcut or click to fire in one motion. Release in the center hub or press `Esc` to cancel.
/// - **Trackpad haptics + accessibility:** Subtle Force Touch `.alignment` haptic when crossing
///   wedge boundaries; full keyboard navigation (`↑→↓←` / `WASD` + `1–4` + `Esc`) and VoiceOver
///   labels; respects `accessibilityReduceMotion` and `accessibilityReduceTransparency`.
@MainActor
final class CommandWheelController {
    private let snapshotProvider: @MainActor () -> CommandWheelSnapshot
    private let onAction: @MainActor (CommandWheelActionID) -> Void

    private let model = WheelSessionState()
    private let hotKey = CommandWheelHotKey()
    private var madePanel: CommandWheelPanel?
    private var madeHosting: NSHostingController<CommandWheelView>?
    private var mouseMoveMonitor: Any?
    private var globalMouseMoveMonitor: Any?
    private var mouseClickMonitor: Any?
    private var globalClickMonitor: Any?
    private var keyMonitor: Any?
    private var isOpen = false
    private var openedAt: ContinuousClock.Instant?
    private var openedByHotKeyHold = false

    init(
        snapshot: @escaping @MainActor () -> CommandWheelSnapshot,
        onAction: @escaping @MainActor (CommandWheelActionID) -> Void
    ) {
        self.snapshotProvider = snapshot
        self.onAction = onAction

        hotKey.pressed = { [weak self] in
            self?.handleHotKeyPressed()
        }
        hotKey.released = { [weak self] in
            self?.handleHotKeyReleased()
        }
        _ = hotKey.registerDefault()
    }

    var isVisible: Bool { isOpen }

    func presentAtCursor(holdMode: Bool = false) {
        if isOpen {
            dismiss()
            return
        }
        let cursor = NSEvent.mouseLocation
        present(at: cursor, holdMode: holdMode)
    }

    func present(at screenCursor: NSPoint, holdMode: Bool = false) {
        let (panel, _) = ensurePanel()
        model.snapshot = snapshotProvider()
        model.hit = .center
        model.lockedQuadrant = nil
        openedByHotKeyHold = holdMode
        openedAt = .now
        isOpen = true

        let size = NSSize(
            width: CommandWheelGeometry.panelDiameter,
            height: CommandWheelGeometry.panelDiameter
        )
        let screen = NSScreen.screens.first { $0.frame.contains(screenCursor) } ?? NSScreen.main
        let visibleFrame = screen?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        let origin = CommandWheelGeometry.clampedPanelOrigin(
            cursor: screenCursor,
            panelSize: size,
            visibleFrame: visibleFrame
        )
        panel.setFrame(NSRect(origin: origin, size: size), display: true)
        panel.orderFrontRegardless()
        panel.makeKey()
        installMonitors()
        updateHitFromScreenPoint(NSEvent.mouseLocation)
    }

    func dismiss() {
        guard isOpen else { return }
        isOpen = false
        openedByHotKeyHold = false
        openedAt = nil
        removeMonitors()
        madePanel?.orderOut(nil)
        model.hit = .center
        model.lockedQuadrant = nil
    }

    private func handleHotKeyPressed() {
        if isOpen {
            dismiss()
        } else {
            present(at: NSEvent.mouseLocation, holdMode: true)
        }
    }

    private func handleHotKeyReleased() {
        guard isOpen, openedByHotKeyHold else { return }
        // Quick tap (< 220ms) while still in center hub converts cleanly to sticky click/keyboard mode.
        if case .center = model.hit,
           let openedAt,
           openedAt.duration(to: .now) < .milliseconds(220)
        {
            openedByHotKeyHold = false
            return
        }
        commitCurrentSelectionOrDismiss()
    }

    private func commitCurrentSelectionOrDismiss() {
        switch model.hit {
        case .ring2(let quadrant, let idx):
            if let item = model.snapshot.item(for: quadrant, sliceIndex: idx), item.isEnabled {
                let actionID = item.id
                dismiss()
                onAction(actionID)
                return
            }
            dismiss()
        case .center, .ring1:
            dismiss()
        }
    }

    private func triggerDirect(_ actionID: CommandWheelActionID) {
        let items = model.snapshot.items[actionID.quadrant] ?? []
        guard let item = items.first(where: { $0.id == actionID }), item.isEnabled else {
            NSSound.beep()
            return
        }
        NSHapticFeedbackManager.defaultPerformer.perform(.generic, performanceTime: .now)
        dismiss()
        onAction(actionID)
    }

    private func ensurePanel() -> (CommandWheelPanel, NSHostingController<CommandWheelView>) {
        if let madePanel, let madeHosting {
            return (madePanel, madeHosting)
        }
        let panel = CommandWheelPanel()
        let hosting = NSHostingController(
            rootView: CommandWheelView(
                state: model,
                onSelectQuadrant: { [weak self] quadrant in
                    self?.selectQuadrantKeyboard(quadrant)
                },
                onTriggerAction: { [weak self] actionID in
                    self?.triggerDirect(actionID)
                },
                onCancel: { [weak self] in
                    self?.dismiss()
                }
            )
        )
        hosting.view.wantsLayer = true
        hosting.view.layer?.backgroundColor = NSColor.clear.cgColor
        panel.contentView = hosting.view
        panel.onEscape = { [weak self] in
            self?.dismiss()
        }
        panel.onResignKey = { [weak self] in
            guard let self, self.isOpen, !self.openedByHotKeyHold else { return }
            if let openedAt = self.openedAt, openedAt.duration(to: .now) < .milliseconds(200) {
                return
            }
            self.dismiss()
        }
        self.madePanel = panel
        self.madeHosting = hosting
        return (panel, hosting)
    }

    private func selectQuadrantKeyboard(_ quadrant: CommandWheelQuadrant) {
        let previous = model.hit
        model.lockedQuadrant = quadrant
        model.hit = .ring1(quadrant)
        if previous != model.hit {
            NSHapticFeedbackManager.defaultPerformer.perform(.alignment, performanceTime: .now)
        }
    }

    private func updateHitFromScreenPoint(_ screenPoint: NSPoint) {
        guard isOpen, let panel = madePanel else { return }
        let frame = panel.frame
        let centerX = frame.midX
        let centerY = frame.midY
        // AppKit screen Y points UP; SwiftUI local Y points DOWN.
        let dx = screenPoint.x - centerX
        let dy = centerY - screenPoint.y
        let next = CommandWheelGeometry.hitTest(
            offset: CGVector(dx: dx, dy: dy),
            activeQuadrant: model.lockedQuadrant
        )
        if next != model.hit {
            let crossedBoundary = (next.activeQuadrant != model.hit.activeQuadrant)
                || (next.ring2SliceIndex != model.hit.ring2SliceIndex)
            model.hit = next
            model.lockedQuadrant = next.activeQuadrant
            if crossedBoundary && next != .center {
                NSHapticFeedbackManager.defaultPerformer.perform(.alignment, performanceTime: .now)
            }
        }
    }

    private func installMonitors() {
        removeMonitors()
        mouseMoveMonitor = NSEvent.addLocalMonitorForEvents(matching: [.mouseMoved, .leftMouseDragged, .rightMouseDragged]) { [weak self] event in
            self?.updateHitFromScreenPoint(NSEvent.mouseLocation)
            return event
        }
        globalMouseMoveMonitor = NSEvent.addGlobalMonitorForEvents(matching: [.mouseMoved, .leftMouseDragged, .rightMouseDragged]) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.updateHitFromScreenPoint(NSEvent.mouseLocation)
            }
        }
        mouseClickMonitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseUp, .rightMouseUp]) { [weak self] event in
            guard let self, self.isOpen else { return event }
            if let openedAt = self.openedAt, openedAt.duration(to: .now) < .milliseconds(160) {
                return event
            }
            self.updateHitFromScreenPoint(NSEvent.mouseLocation)
            switch self.model.hit {
            case .ring2:
                self.commitCurrentSelectionOrDismiss()
                return nil
            case .center:
                self.dismiss()
                return nil
            case .ring1(let quadrant):
                // Clicking a Ring 1 quadrant locks it open so users can pick a Ring 2 wedge.
                self.model.lockedQuadrant = quadrant
                return nil
            }
        }
        globalClickMonitor = NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.isOpen else { return }
                if let panel = self.madePanel, panel.frame.contains(NSEvent.mouseLocation) {
                    return
                }
                self.dismiss()
            }
        }
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, self.isOpen else { return event }
            if event.keyCode == 53 { // Escape
                self.dismiss()
                return nil
            }
            switch event.keyCode {
            case 126: // Up arrow
                self.selectQuadrantKeyboard(.north)
                return nil
            case 124: // Right arrow
                self.selectQuadrantKeyboard(.east)
                return nil
            case 125: // Down arrow
                self.selectQuadrantKeyboard(.south)
                return nil
            case 123: // Left arrow
                self.selectQuadrantKeyboard(.west)
                return nil
            default:
                break
            }
            if let chars = event.charactersIgnoringModifiers?.lowercased() {
                switch chars {
                case "w":
                    self.selectQuadrantKeyboard(.north)
                    return nil
                case "d":
                    self.selectQuadrantKeyboard(.east)
                    return nil
                case "s":
                    self.selectQuadrantKeyboard(.south)
                    return nil
                case "a":
                    self.selectQuadrantKeyboard(.west)
                    return nil
                case "1", "2", "3", "4":
                    if let idx = Int(chars), let q = self.model.lockedQuadrant,
                       let item = self.model.snapshot.item(for: q, sliceIndex: idx - 1)
                    {
                        self.triggerDirect(item.id)
                        return nil
                    }
                default:
                    break
                }
            }
            return event
        }
    }

    private func removeMonitors() {
        if let m = mouseMoveMonitor { NSEvent.removeMonitor(m); mouseMoveMonitor = nil }
        if let m = globalMouseMoveMonitor { NSEvent.removeMonitor(m); globalMouseMoveMonitor = nil }
        if let m = mouseClickMonitor { NSEvent.removeMonitor(m); mouseClickMonitor = nil }
        if let m = globalClickMonitor { NSEvent.removeMonitor(m); globalClickMonitor = nil }
        if let m = keyMonitor { NSEvent.removeMonitor(m); keyMonitor = nil }
    }
}

@MainActor
@Observable
private final class WheelSessionState {
    var snapshot: CommandWheelSnapshot = .build(
        profile: .privateCloud,
        localReady: true,
        connectedAppsCount: 0,
        appsPaused: false
    )
    var hit: CommandWheelHit = .center
    var lockedQuadrant: CommandWheelQuadrant?
}

/// Carbon global hotkey supporting BOTH press and release for 1-flick marking-menu gestures.
@MainActor
private final class CommandWheelHotKey {
    var pressed: () -> Void = {}
    var released: () -> Void = {}
    private var registered: EventHotKeyRef?

    init() {
        var specs = [
            EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed)),
            EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyReleased)),
        ]
        _ = InstallEventHandler(
            GetApplicationEventTarget(),
            { _, event, context in
                guard let event, let context else { return noErr }
                let kind = GetEventKind(event)
                MainActor.assumeIsolated {
                    let owner = Unmanaged<CommandWheelHotKey>.fromOpaque(context).takeUnretainedValue()
                    if kind == UInt32(kEventHotKeyPressed) {
                        owner.pressed()
                    } else if kind == UInt32(kEventHotKeyReleased) {
                        owner.released()
                    }
                }
                return noErr
            },
            specs.count,
            &specs,
            Unmanaged.passUnretained(self).toOpaque(),
            nil
        )
    }

    /// Registers `⌥⇧Space` system-wide (distinct from Quick Bar's `⌥Space`).
    func registerDefault() -> Bool {
        var made: EventHotKeyRef?
        let id = EventHotKeyID(signature: OSType(0x434C_4B57), id: 2) // "CLKW"
        let status = RegisterEventHotKey(
            UInt32(kVK_Space),
            UInt32(optionKey | shiftKey),
            id,
            GetApplicationEventTarget(),
            0,
            &made
        )
        guard status == noErr else { return false }
        clear()
        registered = made
        return true
    }

    func clear() {
        if let registered { UnregisterEventHotKey(registered) }
        registered = nil
    }
}

private final class CommandWheelPanel: NSPanel {
    var onResignKey: (() -> Void)?
    var onEscape: (() -> Void)?

    init() {
        let side = CommandWheelGeometry.panelDiameter
        super.init(
            contentRect: NSRect(x: 0, y: 0, width: side, height: side),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: true
        )
        isFloatingPanel = true
        level = .popUpMenu
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient, .ignoresCycle]
        hidesOnDeactivate = false
        isReleasedWhenClosed = false
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
    }

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }

    override func resignKey() {
        super.resignKey()
        onResignKey?()
    }

    override func cancelOperation(_ sender: Any?) {
        onEscape?()
    }
}

/// Crisp annular sector matching the 2-ring pie menu geometry.
private struct AnnularWedge: Shape {
    let innerRadius: CGFloat
    let outerRadius: CGFloat
    let startDegrees: Double
    let endDegrees: Double
    let gapDegrees: Double

    func path(in rect: CGRect) -> Path {
        let center = CGPoint(x: rect.midX, y: rect.midY)
        let lo = min(startDegrees, endDegrees) + gapDegrees / 2.0
        let hi = max(startDegrees, endDegrees) - gapDegrees / 2.0
        guard hi > lo else { return Path() }

        var path = Path()
        path.addArc(
            center: center,
            radius: outerRadius,
            startAngle: .degrees(lo),
            endAngle: .degrees(hi),
            clockwise: false
        )
        path.addArc(
            center: center,
            radius: innerRadius,
            startAngle: .degrees(hi),
            endAngle: .degrees(lo),
            clockwise: true
        )
        path.closeSubpath()
        return path
    }
}

private struct CommandWheelView: View {
    @Bindable var state: WheelSessionState
    let onSelectQuadrant: (CommandWheelQuadrant) -> Void
    let onTriggerAction: (CommandWheelActionID) -> Void
    let onCancel: () -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorScheme) private var colorScheme

    private var surfaceFill: Color {
        if reduceTransparency {
            return Color(nsColor: .windowBackgroundColor)
        }
        return colorScheme == .dark
            ? Color(nsColor: .windowBackgroundColor).opacity(0.90)
            : Color.white.opacity(0.94)
    }

    private var dividerStroke: Color {
        colorScheme == .dark
            ? Color.white.opacity(0.14)
            : Color.black.opacity(0.10)
    }

    private var activeQuadrant: CommandWheelQuadrant? {
        state.lockedQuadrant ?? state.hit.activeQuadrant
    }

    private var hoveredRing2Item: CommandWheelItem? {
        guard case .ring2(let q, let idx) = state.hit else { return nil }
        return state.snapshot.item(for: q, sliceIndex: idx)
    }

    var body: some View {
        let side = CommandWheelGeometry.panelDiameter
        ZStack {
            // Ring 2: Dynamic 4-wedge outer sub-arc for the active cardinal quadrant.
            if let quadrant = activeQuadrant {
                ring2Arc(for: quadrant)
                    .transition(reduceMotion ? .opacity : .scale(scale: 0.94).combined(with: .opacity))
            }

            // Ring 1: Four cardinal pillars (ASK / POSTURE / PROTECT / OPEN).
            ZStack {
                ForEach(CommandWheelQuadrant.allCases) { quadrant in
                    ring1Wedge(for: quadrant)
                }
            }
            .shadow(color: Color.black.opacity(colorScheme == .dark ? 0.42 : 0.16), radius: 18, y: 6)

            // Center Hub: Live Cloak status dead-zone (release or click to cancel).
            centerHub
        }
        .frame(width: side, height: side)
        .animation(reduceMotion ? nil : Motion.quick, value: activeQuadrant)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Cloak Command Wheel")
    }

    @ViewBuilder
    private func ring1Wedge(for quadrant: CommandWheelQuadrant) -> some View {
        let range = quadrant.ring1RangeDegrees
        let isHighlighted = activeQuadrant == quadrant
        let wedge = AnnularWedge(
            innerRadius: CommandWheelGeometry.ring1InnerRadius,
            outerRadius: CommandWheelGeometry.ring1OuterRadius,
            startDegrees: range.start,
            endDegrees: range.end,
            gapDegrees: 1.4
        )
        let labelPos = CommandWheelGeometry.polarPoint(
            radius: (CommandWheelGeometry.ring1InnerRadius + CommandWheelGeometry.ring1OuterRadius) / 2.0,
            degrees: quadrant.centerDegrees
        )

        ZStack {
            wedge
                .fill(isHighlighted ? Color.accentColor : surfaceFill)
                .overlay(wedge.stroke(dividerStroke, lineWidth: 1))

            VStack(spacing: 4) {
                Image(systemName: quadrant.symbol)
                    .font(.system(size: 16, weight: .semibold))
                Text(quadrant.title)
                    .font(.system(size: 10.5, weight: .bold))
                    .tracking(0.6)
            }
            .foregroundStyle(isHighlighted ? Color.white : Color.primary.opacity(0.84))
            .offset(x: labelPos.x, y: labelPos.y)
        }
        .contentShape(wedge)
        .onTapGesture {
            onSelectQuadrant(quadrant)
        }
        .accessibilityAddTraits(.isButton)
        .accessibilityLabel(quadrant.title)
    }

    @ViewBuilder
    private func ring2Arc(for quadrant: CommandWheelQuadrant) -> some View {
        let slices = CommandWheelGeometry.ring2SliceAngles(for: quadrant)
        let items = state.snapshot.items[quadrant] ?? []
        ZStack {
            ForEach(Array(zip(items.indices, items)), id: \.1.id) { idx, item in
                let bounds = slices[idx]
                let isSelectedSlice = state.hit == .ring2(quadrant, idx)
                let wedge = AnnularWedge(
                    innerRadius: CommandWheelGeometry.ring2InnerRadius,
                    outerRadius: CommandWheelGeometry.ring2OuterRadius,
                    startDegrees: bounds.start,
                    endDegrees: bounds.end,
                    gapDegrees: 1.2
                )
                let midAngle = (bounds.start + bounds.end) / 2.0
                let labelPos = CommandWheelGeometry.polarPoint(
                    radius: (CommandWheelGeometry.ring2InnerRadius + CommandWheelGeometry.ring2OuterRadius) / 2.0,
                    degrees: midAngle
                )
                let fill: Color = if isSelectedSlice && item.isEnabled {
                    Color.accentColor
                } else {
                    surfaceFill
                }
                let fg: Color = if isSelectedSlice && item.isEnabled {
                    .white
                } else if !item.isEnabled {
                    .secondary.opacity(0.45)
                } else {
                    .primary.opacity(0.88)
                }

                ZStack {
                    wedge
                        .fill(fill)
                        .overlay(wedge.stroke(dividerStroke, lineWidth: 1))

                    VStack(spacing: 4) {
                        ZStack(alignment: .topTrailing) {
                            Image(systemName: item.symbol)
                                .font(.system(size: 15, weight: .medium))
                            if item.isActive {
                                Circle()
                                    .fill(isSelectedSlice ? Color.white : Color.green)
                                    .frame(width: 6, height: 6)
                                    .offset(x: 6, y: -3)
                            }
                        }
                        Text(item.title)
                            .font(.system(size: 11, weight: .semibold))
                            .multilineTextAlignment(.center)
                            .lineLimit(2)
                            .fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: 74)
                    }
                    .foregroundStyle(fg)
                    .offset(x: labelPos.x, y: labelPos.y)
                }
                .contentShape(wedge)
                .onTapGesture {
                    onTriggerAction(item.id)
                }
                .accessibilityAddTraits(.isButton)
                .accessibilityLabel(item.title)
                .accessibilityHint(item.disabledReason ?? "")
            }
        }
        .shadow(color: Color.black.opacity(colorScheme == .dark ? 0.36 : 0.14), radius: 14, y: 5)
    }

    private var centerHub: some View {
        let radius = CommandWheelGeometry.hubRadius
        let title: String = if let item = hoveredRing2Item {
            item.title
        } else if let q = activeQuadrant {
            q.title
        } else {
            state.snapshot.hubTitle
        }
        let subtitle: String = if let item = hoveredRing2Item {
            item.disabledReason ?? "Release to run"
        } else if activeQuadrant != nil {
            "Flick outward · 1–4"
        } else {
            state.snapshot.hubSubtitle
        }

        return ZStack {
            Circle()
                .fill(surfaceFill)
                .overlay(Circle().stroke(dividerStroke, lineWidth: 1))
                .frame(width: radius * 2, height: radius * 2)

            VStack(spacing: 2) {
                Text(title)
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                    .minimumScaleFactor(0.8)
                Text(subtitle)
                    .font(.system(size: 10, weight: .medium))
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                    .multilineTextAlignment(.center)
                    .minimumScaleFactor(0.8)
            }
            .padding(.horizontal, 10)
            .frame(width: radius * 1.9)
        }
        .contentShape(Circle())
        .onTapGesture { onCancel() }
        .accessibilityLabel("Cancel Command Wheel")
        .accessibilityValue("\(title), \(subtitle)")
    }
}
