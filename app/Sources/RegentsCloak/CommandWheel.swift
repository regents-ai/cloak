import AppKit
import Carbon.HIToolbox
import CloakChat
import Observation
import SwiftUI

/// Anywhere-on-macOS 2-ring Radial Command Wheel (`⌥⇧Space` hold-flick or tap sticky mode,
/// or right-click on Cloak's menu bar icon). Respects `reduceMotion` and `reduceTransparency`.
@MainActor
final class CommandWheelController {
    private let snapshotProvider: @MainActor () -> CommandWheelSnapshot
    private let onAction: @MainActor (CommandWheelActionID) -> Void
    private let model = WheelSessionState()
    private let hotKey = CommandWheelHotKey()
    private var madePanel: CommandWheelPanel?
    private var madeHosting: NSHostingController<CommandWheelView>?
    private var monitors: [Any] = []
    private var isOpen = false
    private var openedAt: ContinuousClock.Instant?
    private var openedByHotKeyHold = false

    init(snapshot: @escaping @MainActor () -> CommandWheelSnapshot, onAction: @escaping @MainActor (CommandWheelActionID) -> Void) {
        self.snapshotProvider = snapshot; self.onAction = onAction
        hotKey.pressed = { [weak self] in self?.handleHotKeyPressed() }
        hotKey.released = { [weak self] in self?.handleHotKeyReleased() }
        _ = hotKey.registerDefault()
    }

    var isVisible: Bool { isOpen }

    func presentAtCursor(holdMode: Bool = false) {
        if isOpen { dismiss(); return }
        present(at: NSEvent.mouseLocation, holdMode: holdMode)
    }

    func present(at screenCursor: NSPoint, holdMode: Bool = false) {
        let (panel, _) = ensurePanel()
        model.snapshot = snapshotProvider(); model.hit = .center; model.lockedQuadrant = nil
        openedByHotKeyHold = holdMode; openedAt = .now; isOpen = true

        let size = NSSize(width: CommandWheelGeometry.panelDiameter, height: CommandWheelGeometry.panelDiameter)
        let screen = NSScreen.screens.first { $0.frame.contains(screenCursor) } ?? NSScreen.main
        let origin = CommandWheelGeometry.clampedPanelOrigin(
            cursor: screenCursor, panelSize: size,
            visibleFrame: screen?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        )
        panel.setFrame(NSRect(origin: origin, size: size), display: true)
        panel.orderFrontRegardless(); panel.makeKey()
        installMonitors(); updateHitFromScreenPoint(NSEvent.mouseLocation)
    }

    func dismiss() {
        guard isOpen else { return }
        isOpen = false; openedByHotKeyHold = false; openedAt = nil
        removeMonitors(); madePanel?.orderOut(nil)
        model.hit = .center; model.lockedQuadrant = nil
    }

    private func handleHotKeyPressed() {
        if isOpen { dismiss() } else { present(at: NSEvent.mouseLocation, holdMode: true) }
    }

    private func handleHotKeyReleased() {
        guard isOpen, openedByHotKeyHold else { return }
        if case .center = model.hit, let openedAt, openedAt.duration(to: .now) < .milliseconds(220) {
            openedByHotKeyHold = false; return
        }
        commitCurrentSelectionOrDismiss()
    }

    private func commitCurrentSelectionOrDismiss() {
        if case .ring2(let q, let idx) = model.hit, let item = model.snapshot.item(for: q, sliceIndex: idx), item.isEnabled {
            let id = item.id; dismiss(); onAction(id); return
        }
        dismiss()
    }

    private func triggerDirect(_ actionID: CommandWheelActionID) {
        guard let item = (model.snapshot.items[actionID.quadrant] ?? []).first(where: { $0.id == actionID }), item.isEnabled else {
            NSSound.beep(); return
        }
        NSHapticFeedbackManager.defaultPerformer.perform(.generic, performanceTime: .now)
        dismiss(); onAction(actionID)
    }

    private func ensurePanel() -> (CommandWheelPanel, NSHostingController<CommandWheelView>) {
        if let madePanel, let madeHosting { return (madePanel, madeHosting) }
        let panel = CommandWheelPanel()
        let hosting = NSHostingController(rootView: CommandWheelView(
            state: model,
            onSelectQuadrant: { [weak self] in self?.selectQuadrantKeyboard($0) },
            onTriggerAction: { [weak self] in self?.triggerDirect($0) },
            onCancel: { [weak self] in self?.dismiss() }
        ))
        hosting.view.wantsLayer = true; hosting.view.layer?.backgroundColor = NSColor.clear.cgColor
        panel.contentView = hosting.view
        panel.onEscape = { [weak self] in self?.dismiss() }
        panel.onResignKey = { [weak self] in
            guard let self, self.isOpen, !self.openedByHotKeyHold else { return }
            if let openedAt = self.openedAt, openedAt.duration(to: .now) < .milliseconds(200) { return }
            self.dismiss()
        }
        madePanel = panel; madeHosting = hosting
        return (panel, hosting)
    }

    private func selectQuadrantKeyboard(_ quadrant: CommandWheelQuadrant) {
        let previous = model.hit
        model.lockedQuadrant = quadrant; model.hit = .ring1(quadrant)
        if previous != model.hit { NSHapticFeedbackManager.defaultPerformer.perform(.alignment, performanceTime: .now) }
    }

    private func updateHitFromScreenPoint(_ screenPoint: NSPoint) {
        guard isOpen, let frame = madePanel?.frame else { return }
        let next = CommandWheelGeometry.hitTest(offset: CGVector(dx: screenPoint.x - frame.midX, dy: frame.midY - screenPoint.y), activeQuadrant: model.lockedQuadrant)
        guard next != model.hit else { return }
        let crossed = next.activeQuadrant != model.hit.activeQuadrant || next.ring2SliceIndex != model.hit.ring2SliceIndex
        model.hit = next; model.lockedQuadrant = next.activeQuadrant
        if crossed && next != .center { NSHapticFeedbackManager.defaultPerformer.perform(.alignment, performanceTime: .now) }
    }

    private func installMonitors() {
        removeMonitors()
        let moveMask: NSEvent.EventTypeMask = [.mouseMoved, .leftMouseDragged, .rightMouseDragged]
        monitors = [
            NSEvent.addLocalMonitorForEvents(matching: moveMask) { [weak self] e in self?.updateHitFromScreenPoint(NSEvent.mouseLocation); return e },
            NSEvent.addGlobalMonitorForEvents(matching: moveMask) { [weak self] _ in MainActor.assumeIsolated { self?.updateHitFromScreenPoint(NSEvent.mouseLocation) } },
            NSEvent.addLocalMonitorForEvents(matching: [.leftMouseUp, .rightMouseUp]) { [weak self] e in
                guard let self, self.isOpen else { return e }
                if let openedAt = self.openedAt, openedAt.duration(to: .now) < .milliseconds(160) { return e }
                self.updateHitFromScreenPoint(NSEvent.mouseLocation)
                switch self.model.hit {
                case .ring2: self.commitCurrentSelectionOrDismiss()
                case .center: self.dismiss()
                case .ring1(let q): self.model.lockedQuadrant = q
                }
                return nil
            },
            NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self] _ in
                MainActor.assumeIsolated {
                    guard let self, self.isOpen else { return }
                    if let panel = self.madePanel, panel.frame.contains(NSEvent.mouseLocation) { return }
                    self.dismiss()
                }
            },
            NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] e in
                guard let self, self.isOpen else { return e }
                if e.keyCode == 53 { self.dismiss(); return nil }
                if let q: CommandWheelQuadrant = [126: .north, 124: .east, 125: .south, 123: .west][e.keyCode] { self.selectQuadrantKeyboard(q); return nil }
                if let ch = e.charactersIgnoringModifiers?.lowercased() {
                    if let q: CommandWheelQuadrant = ["w": .north, "d": .east, "s": .south, "a": .west][ch] { self.selectQuadrantKeyboard(q); return nil }
                    if let idx = Int(ch), (1...4).contains(idx), let q = self.model.lockedQuadrant,
                       let item = self.model.snapshot.item(for: q, sliceIndex: idx - 1) {
                        self.triggerDirect(item.id); return nil
                    }
                }
                return e
            },
        ].compactMap(\.self)
    }

    private func removeMonitors() { monitors.forEach(NSEvent.removeMonitor); monitors.removeAll() }
}

@MainActor @Observable
private final class WheelSessionState {
    var snapshot: CommandWheelSnapshot = .build(profile: .privateCloud, localReady: true, connectedAppsCount: 0, appsPaused: false)
    var hit: CommandWheelHit = .center
    var lockedQuadrant: CommandWheelQuadrant?
}

@MainActor
private final class CommandWheelHotKey {
    var pressed: () -> Void = {}; var released: () -> Void = {}
    private var registered: EventHotKeyRef?

    private static let hotKeySignature = OSType(0x434C_4B57)
    private static let hotKeyID: UInt32 = 2

    init() {
        var specs = [
            EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed)),
            EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyReleased)),
        ]
        _ = InstallEventHandler(GetApplicationEventTarget(), { _, event, context in
            guard let event, let context else { return OSStatus(eventNotHandledErr) }
            var hk = EventHotKeyID()
            let status = GetEventParameter(
                event,
                EventParamName(kEventParamDirectObject),
                EventParamType(typeEventHotKeyID),
                nil,
                MemoryLayout<EventHotKeyID>.size,
                nil,
                &hk
            )
            guard status == noErr, hk.signature == CommandWheelHotKey.hotKeySignature, hk.id == CommandWheelHotKey.hotKeyID else {
                return OSStatus(eventNotHandledErr)
            }
            let kind = GetEventKind(event)
            MainActor.assumeIsolated {
                let owner = Unmanaged<CommandWheelHotKey>.fromOpaque(context).takeUnretainedValue()
                if kind == UInt32(kEventHotKeyPressed) { owner.pressed() }
                else if kind == UInt32(kEventHotKeyReleased) { owner.released() }
            }
            return noErr
        }, specs.count, &specs, Unmanaged.passUnretained(self).toOpaque(), nil)
    }

    func registerDefault() -> Bool {
        var made: EventHotKeyRef?
        let id = EventHotKeyID(signature: Self.hotKeySignature, id: Self.hotKeyID)
        guard RegisterEventHotKey(UInt32(kVK_Space), UInt32(optionKey | shiftKey), id, GetApplicationEventTarget(), 0, &made) == noErr else { return false }
        clear(); registered = made; return true
    }

    func clear() { if let registered { UnregisterEventHotKey(registered) }; registered = nil }
}

private final class CommandWheelPanel: NSPanel {
    var onResignKey: (() -> Void)?; var onEscape: (() -> Void)?

    init() {
        let side = CommandWheelGeometry.panelDiameter
        super.init(contentRect: NSRect(x: 0, y: 0, width: side, height: side), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
        isFloatingPanel = true; level = .popUpMenu
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient, .ignoresCycle]
        hidesOnDeactivate = false; isReleasedWhenClosed = false; isOpaque = false; backgroundColor = .clear; hasShadow = false
    }

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
    override func resignKey() { super.resignKey(); onResignKey?() }
    override func cancelOperation(_ sender: Any?) { onEscape?() }
}

private struct AnnularWedge: Shape {
    let innerRadius, outerRadius: CGFloat
    let startDegrees, endDegrees, gapDegrees: Double

    func path(in rect: CGRect) -> Path {
        let center = CGPoint(x: rect.midX, y: rect.midY)
        let lo = min(startDegrees, endDegrees) + gapDegrees / 2.0, hi = max(startDegrees, endDegrees) - gapDegrees / 2.0
        guard hi > lo else { return Path() }
        var p = Path()
        p.addArc(center: center, radius: outerRadius, startAngle: .degrees(lo), endAngle: .degrees(hi), clockwise: false)
        p.addArc(center: center, radius: innerRadius, startAngle: .degrees(hi), endAngle: .degrees(lo), clockwise: true)
        p.closeSubpath()
        return p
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
        reduceTransparency ? Color(nsColor: .windowBackgroundColor)
            : (colorScheme == .dark ? Color(nsColor: .windowBackgroundColor).opacity(0.90) : Color.white.opacity(0.94))
    }
    private var dividerStroke: Color { colorScheme == .dark ? .white.opacity(0.14) : .black.opacity(0.10) }
    private var activeQuadrant: CommandWheelQuadrant? { state.lockedQuadrant ?? state.hit.activeQuadrant }
    private var hoveredRing2Item: CommandWheelItem? {
        if case .ring2(let q, let idx) = state.hit { return state.snapshot.item(for: q, sliceIndex: idx) }; return nil
    }

    var body: some View {
        let side = CommandWheelGeometry.panelDiameter
        ZStack {
            if let q = activeQuadrant {
                ring2Arc(for: q).transition(reduceMotion ? .opacity : .scale(scale: 0.94).combined(with: .opacity))
            }
            ZStack { ForEach(CommandWheelQuadrant.allCases) { ring1Wedge(for: $0) } }
                .shadow(color: .black.opacity(colorScheme == .dark ? 0.42 : 0.16), radius: 18, y: 6)
            centerHub
        }
        .frame(width: side, height: side)
        .animation(reduceMotion ? nil : Motion.quick, value: activeQuadrant)
        .accessibilityElement(children: .contain).accessibilityLabel("Cloak Command Wheel")
    }

    private func ring1Wedge(for quadrant: CommandWheelQuadrant) -> some View {
        let range = quadrant.ring1RangeDegrees, highlighted = activeQuadrant == quadrant
        let wedge = AnnularWedge(innerRadius: CommandWheelGeometry.ring1InnerRadius, outerRadius: CommandWheelGeometry.ring1OuterRadius, startDegrees: range.start, endDegrees: range.end, gapDegrees: 1.4)
        let pos = CommandWheelGeometry.polarPoint(radius: (CommandWheelGeometry.ring1InnerRadius + CommandWheelGeometry.ring1OuterRadius) / 2.0, degrees: quadrant.centerDegrees)
        return ZStack {
            wedge.fill(highlighted ? Color.accentColor : surfaceFill).overlay(wedge.stroke(dividerStroke, lineWidth: 1))
            VStack(spacing: 4) {
                Image(systemName: quadrant.symbol).font(.system(size: 16, weight: .semibold))
                Text(quadrant.title).font(.system(size: 10.5, weight: .bold)).tracking(0.6)
            }.foregroundStyle(highlighted ? Color.white : Color.primary.opacity(0.84)).offset(x: pos.x, y: pos.y)
        }
        .contentShape(wedge).onTapGesture { onSelectQuadrant(quadrant) }
        .accessibilityAddTraits(.isButton).accessibilityLabel(quadrant.title)
    }

    private func ring2Arc(for quadrant: CommandWheelQuadrant) -> some View {
        let slices = CommandWheelGeometry.ring2SliceAngles(for: quadrant), items = state.snapshot.items[quadrant] ?? []
        return ZStack {
            ForEach(Array(zip(items.indices, items)), id: \.1.id) { idx, item in
                let b = slices[idx], selected = state.hit == .ring2(quadrant, idx)
                let wedge = AnnularWedge(innerRadius: CommandWheelGeometry.ring2InnerRadius, outerRadius: CommandWheelGeometry.ring2OuterRadius, startDegrees: b.start, endDegrees: b.end, gapDegrees: 1.2)
                let pos = CommandWheelGeometry.polarPoint(radius: (CommandWheelGeometry.ring2InnerRadius + CommandWheelGeometry.ring2OuterRadius) / 2.0, degrees: (b.start + b.end) / 2.0)
                let fg: Color = (selected && item.isEnabled) ? .white : (!item.isEnabled ? .secondary.opacity(0.45) : .primary.opacity(0.88))
                ZStack {
                    wedge.fill((selected && item.isEnabled) ? Color.accentColor : surfaceFill).overlay(wedge.stroke(dividerStroke, lineWidth: 1))
                    VStack(spacing: 4) {
                        ZStack(alignment: .topTrailing) {
                            Image(systemName: item.symbol).font(.system(size: 15, weight: .medium))
                            if item.isActive { Circle().fill(selected ? Color.white : Color.green).frame(width: 6, height: 6).offset(x: 6, y: -3) }
                        }
                        Text(item.title).font(.system(size: 11, weight: .semibold)).multilineTextAlignment(.center).lineLimit(2).fixedSize(horizontal: false, vertical: true).frame(maxWidth: 74)
                    }.foregroundStyle(fg).offset(x: pos.x, y: pos.y)
                }
                .contentShape(wedge).onTapGesture { onTriggerAction(item.id) }
                .accessibilityAddTraits(.isButton).accessibilityLabel(item.title).accessibilityHint(item.disabledReason ?? "")
            }
        }
        .shadow(color: .black.opacity(colorScheme == .dark ? 0.36 : 0.14), radius: 14, y: 5)
    }

    private var centerHub: some View {
        let radius = CommandWheelGeometry.hubRadius
        let title = hoveredRing2Item?.title ?? activeQuadrant?.title ?? state.snapshot.hubTitle
        let subtitle: String? = if let item = hoveredRing2Item { item.disabledReason }
            else if activeQuadrant != nil { nil }
            else { state.snapshot.hubSubtitle.isEmpty ? nil : state.snapshot.hubSubtitle }
        return ZStack {
            Circle().fill(surfaceFill).overlay(Circle().stroke(dividerStroke, lineWidth: 1)).frame(width: radius * 2, height: radius * 2)
            VStack(spacing: 2) {
                Text(title).font(.system(size: 12, weight: .semibold)).foregroundStyle(.primary).lineLimit(2).multilineTextAlignment(.center).minimumScaleFactor(0.8)
                if let subtitle {
                    Text(subtitle).font(.system(size: 10, weight: .medium)).foregroundStyle(.secondary).lineLimit(2).multilineTextAlignment(.center).minimumScaleFactor(0.8)
                }
            }.padding(.horizontal, 10).frame(width: radius * 1.9)
        }
        .contentShape(Circle()).onTapGesture { onCancel() }
        .accessibilityLabel("Cancel Command Wheel").accessibilityValue(subtitle.map { "\(title), \($0)" } ?? title)
    }
}
