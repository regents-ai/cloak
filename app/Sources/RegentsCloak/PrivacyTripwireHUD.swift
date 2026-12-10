import AppKit
import CloakDoor
import Observation
import SwiftUI

/// Coordinates vertical stacking of simultaneous top-right floating HUD panels so
/// transient toasts never obscure live interactive countdown prompts (Tripwire / Permissions).
@MainActor
private final class HUDStackCoordinator {
    static let shared = HUDStackCoordinator()
    private static let topMargin: CGFloat = 12
    private static let rightMargin: CGFloat = 16
    private static let verticalGap: CGFloat = 10

    private struct Entry {
        weak var panel: FloatingGlassHUDPanel?
        var priority: FloatingGlassHUDPanel.StackPriority
        var size: NSSize
    }

    private var entries: [Entry] = []

    func register(_ panel: FloatingGlassHUDPanel, size: NSSize, priority: FloatingGlassHUDPanel.StackPriority, screen: NSScreen?) {
        entries.removeAll { $0.panel == nil || $0.panel === panel }
        entries.append(Entry(panel: panel, priority: priority, size: size))
        entries.sort { $0.priority.rawValue < $1.priority.rawValue }
        relayout(anchorScreen: screen, animatePanelsExcept: panel)
    }

    func unregister(_ panel: FloatingGlassHUDPanel) {
        let had = entries.contains { $0.panel === panel }
        entries.removeAll { $0.panel == nil || $0.panel === panel }
        if had { relayout(anchorScreen: panel.screen ?? NSScreen.main, animatePanelsExcept: nil) }
    }

    private func relayout(anchorScreen: NSScreen?, animatePanelsExcept immediatePanel: FloatingGlassHUDPanel?) {
        let visible = (anchorScreen ?? NSScreen.main)?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        var nextTop = visible.maxY - Self.topMargin
        for entry in entries {
            guard let p = entry.panel else { continue }
            let size = entry.size
            let targetY = max(visible.minY + Self.topMargin, nextTop - size.height)
            let origin = NSPoint(x: visible.maxX - size.width - Self.rightMargin, y: targetY)
            if p === immediatePanel || !p.isVisible {
                p.setFrameOrigin(origin)
            } else {
                NSAnimationContext.runAnimationGroup { ctx in
                    ctx.duration = 0.16
                    p.animator().setFrameOrigin(origin)
                }
            }
            nextTop = targetY - Self.verticalGap
        }
    }
}

/// Shared non-activating Liquid Glass floating HUD panel anchored below the macOS
/// menu bar (used by `PrivacyTripwireHUDController`, `PermissionPromptHUDController`, and `CommandActionHUD`).
final class FloatingGlassHUDPanel: NSPanel {
    enum StackPriority: Int {
        case interactive = 0
        case toast = 1
    }

    var onEscape: (() -> Void)?

    init(width: CGFloat, height: CGFloat) {
        super.init(
            contentRect: NSRect(x: 0, y: 0, width: width, height: height),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: true
        )
        isFloatingPanel = true
        level = .popUpMenu
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient]
        hidesOnDeactivate = false
        isReleasedWhenClosed = false
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
    }

    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
    override func cancelOperation(_ sender: Any?) { onEscape?() }

    func installGlassContent<V: View>(_ hosting: NSHostingController<V>, cornerRadius: CGFloat = 16, onEscape: (() -> Void)? = nil) {
        hosting.sizingOptions = [.preferredContentSize]
        hosting.view.wantsLayer = true
        hosting.view.layer?.backgroundColor = NSColor.clear.cgColor
        let glass = NSGlassEffectView()
        glass.cornerRadius = cornerRadius
        glass.wantsLayer = true
        glass.layer?.cornerRadius = cornerRadius
        glass.layer?.cornerCurve = .continuous
        glass.layer?.masksToBounds = true
        glass.contentView = hosting.view
        contentView = glass
        self.onEscape = onEscape
    }

    func presentTopRight<V: View>(
        hosting: NSHostingController<V>, width: CGFloat, minHeight: CGFloat, maxHeight: CGFloat,
        fitHeight: CGFloat, fadeIn: TimeInterval = 0.16, priority: StackPriority = .interactive
    ) {
        let fitting = hosting.sizeThatFits(in: CGSize(width: width, height: fitHeight))
        let size = NSSize(width: width, height: min(max(fitting.height, minHeight), maxHeight))
        setContentSize(size)
        let screen = NSScreen.screens.first { $0.frame.contains(NSEvent.mouseLocation) } ?? NSScreen.main
        HUDStackCoordinator.shared.register(self, size: size, priority: priority, screen: screen)
        alphaValue = 0
        orderFrontRegardless()
        NSAnimationContext.runAnimationGroup { ctx in ctx.duration = fadeIn; animator().alphaValue = 1 }
    }

    func fadeOutIfVisible(isStillInactive: @escaping @MainActor () -> Bool) {
        HUDStackCoordinator.shared.unregister(self)
        guard isVisible else { return }
        NSAnimationContext.runAnimationGroup { ctx in
            ctx.duration = 0.12
            animator().alphaValue = 0
        } completionHandler: { [weak self] in
            MainActor.assumeIsolated {
                guard let self, isStillInactive() else { return }
                self.orderOut(nil)
                self.alphaValue = 1
            }
        }
    }
}

/// Non-activating Liquid Glass floating HUD when `CloakDoor` catches secrets in
/// a Connected App request. Fails closed to `.block` on timeout or Escape.
@MainActor
final class PrivacyTripwireHUDController {
    static let shared = PrivacyTripwireHUDController()

    @MainActor
    @Observable
    final class State {
        var prompt: Door.TripwirePrompt?
        var isPreview = false
        var remainingSeconds: Double = 8
        var totalSeconds: Double = 8
    }

    private struct PendingRequest {
        let prompt: Door.TripwirePrompt
        let isPreview: Bool
        let continuation: CheckedContinuation<Door.TripwireDecision, Never>
    }

    private let state = State()
    private let panel = FloatingGlassHUDPanel(width: 376, height: 170)
    private let hosting: NSHostingController<TripwireHUDView>
    private var queue: [PendingRequest] = []
    private var active: PendingRequest?
    private var countdownTask: Task<Void, Never>?

    private init() {
        hosting = NSHostingController(rootView: TripwireHUDView(state: state, decide: { _ in }))
        hosting.rootView = TripwireHUDView(state: state) { [weak self] in self?.resolveActive(with: $0) }
        panel.installGlassContent(hosting) { [weak self] in self?.resolveActive(with: .block) }
    }

    func decide(for prompt: Door.TripwirePrompt, isPreview: Bool = false) async -> Door.TripwireDecision {
        await withCheckedContinuation { continuation in
            queue.append(PendingRequest(prompt: prompt, isPreview: isPreview, continuation: continuation))
            if active == nil { presentNext() }
        }
    }

    func preview() {
        guard active?.isPreview != true, !queue.contains(where: \.isPreview) else { return }
        Task { @MainActor in
            let sample = Door.TripwirePrompt(
                appName: "Claude Code", destination: "Venice",
                secretKinds: ["OpenAI API Key", "Env Secret"], canRerouteLocal: true, timeoutSeconds: 8)
            _ = await decide(for: sample, isPreview: true)
        }
    }

    private func presentNext() {
        countdownTask?.cancel(); countdownTask = nil
        guard !queue.isEmpty else {
            active = nil; state.prompt = nil; state.isPreview = false
            panel.fadeOutIfVisible { [weak self] in self?.active == nil }
            return
        }
        let next = queue.removeFirst()
        active = next
        let total = max(next.prompt.timeoutSeconds, 2)
        state.prompt = next.prompt; state.isPreview = next.isPreview; state.totalSeconds = total; state.remainingSeconds = total
        panel.presentTopRight(hosting: hosting, width: 376, minHeight: 148, maxHeight: 300, fitHeight: 320)

        let promptID = next.prompt.id
        countdownTask = Task { [weak self] in
            let start = ContinuousClock.now
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(80))
                guard let self, self.active?.prompt.id == promptID else { return }
                let elapsed = start.duration(to: .now)
                let left = max(0, total - (Double(elapsed.components.seconds) + Double(elapsed.components.attoseconds) / 1e18))
                self.state.remainingSeconds = left
                if left <= 0 { self.resolveActive(with: .block); return }
            }
        }
    }

    private func resolveActive(with decision: Door.TripwireDecision) {
        guard let current = active else { return }
        countdownTask?.cancel(); countdownTask = nil; active = nil
        current.continuation.resume(returning: decision)
        presentNext()
    }
}

private struct TripwireHUDView: View {
    let state: PrivacyTripwireHUDController.State
    let decide: (Door.TripwireDecision) -> Void
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @ScaledMetric(relativeTo: .callout) private var shieldSize: CGFloat = 16

    var body: some View {
        if let prompt = state.prompt {
            let progress = state.totalSeconds > 0 ? max(0, min(1, state.remainingSeconds / state.totalSeconds)) : 0
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .center, spacing: 8) {
                    Image(systemName: "shield.lefthalf.filled.badge.checkmark")
                        .font(.system(size: shieldSize, weight: .semibold)).foregroundStyle(.orange).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 1) {
                        HStack(spacing: 6) {
                            Text("Secret Detected — \(prompt.appName)").font(.callout.weight(.semibold)).lineLimit(1).minimumScaleFactor(0.8)
                            if state.isPreview { StatusPill("PREVIEW", .attention) }
                        }
                        Text("Outbound to \(prompt.destination) paused by Private Data Mask").font(.caption2).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.8)
                    }
                    Spacer(minLength: 6)
                    Text("\(Int(ceil(state.remainingSeconds)))s")
                        .font(.caption.monospacedDigit().weight(.semibold)).foregroundStyle(.orange)
                        .padding(.horizontal, 6).padding(.vertical, 2).background(Color.orange.opacity(0.14), in: Capsule())
                }
                HStack(spacing: 5) {
                    ForEach(prompt.secretKinds.prefix(3), id: \.self) { kind in
                        Text(kind).font(.caption2.weight(.medium)).foregroundStyle(.red)
                            .padding(.horizontal, 7).padding(.vertical, 2).background(Color.red.opacity(0.13), in: Capsule())
                    }
                    if prompt.secretKinds.count > 3 {
                        Text("+\(prompt.secretKinds.count - 3)").font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 0)
                }
                GeometryReader { geo in
                    ZStack(alignment: .leading) {
                        Capsule().fill(Color.primary.opacity(0.10))
                        Capsule().fill(Color.orange).frame(width: geo.size.width * progress)
                    }
                }
                .frame(height: 3)
                HStack(spacing: 7) {
                    HUDActionPill(title: "Block", symbol: "hand.raised.fill", foreground: .white, fill: Color.red.opacity(0.88), stroke: .red) { decide(.block) }
                    HUDActionPill(title: "Scrub & Send", symbol: "eraser.line.dashed", foreground: .primary, fill: Color.primary.opacity(0.11), stroke: Color.primary.opacity(0.18)) { decide(.scrubAndSend) }
                    if prompt.canRerouteLocal {
                        HUDActionPill(title: "Reroute Local", symbol: "laptopcomputer", foreground: .green, fill: Color.green.opacity(0.16), stroke: Color.green.opacity(0.35)) { decide(.rerouteLocal) }
                    }
                    Spacer(minLength: 0)
                }
            }
            .padding(14).frame(width: 376)
            .background(reduceTransparency ? Color(nsColor: .windowBackgroundColor) : Color.clear)
            .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        }
    }
}

private struct HUDActionPill: View {
    let title: String; let symbol: String; let foreground: Color; let fill: Color; let stroke: Color; let action: () -> Void
    @State private var hovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        Button(action: action) {
            Label(title, systemImage: symbol)
                .font(.caption.weight(.semibold)).foregroundStyle(foreground)
                .padding(.horizontal, 10).padding(.vertical, 5)
                .background(hovering ? fill.opacity(1.15) : fill, in: Capsule())
                .overlay(Capsule().strokeBorder(stroke, lineWidth: 1))
                .animation(reduceMotion ? nil : .hover, value: hovering)
        }
        .buttonStyle(.tactile(Capsule(), pressScale: 0.96, hoverOpacity: 0)).onHover { hovering = $0 }
    }
}

/// Compact transient Liquid Glass confirmation pill for in-place Command Wheel
/// actions (posture switches, pause apps, clipboard scrub, blocked cloud notice).
@MainActor
final class CommandActionHUD {
    static let shared = CommandActionHUD()

    @MainActor @Observable
    final class State {
        var symbol = "checkmark.circle.fill"
        var tint: Color = .green
        var title = ""
        var detail = ""
        var visible = false
    }

    private let state = State()
    private let panel = FloatingGlassHUDPanel(width: 344, height: 64)
    private let hosting: NSHostingController<CommandActionHUDView>
    private var dismissTask: Task<Void, Never>?

    private init() {
        hosting = NSHostingController(rootView: CommandActionHUDView(state: state, dismiss: {}))
        hosting.rootView = CommandActionHUDView(state: state) { [weak self] in self?.hide() }
        panel.installGlassContent(hosting, cornerRadius: 14) { [weak self] in self?.hide() }
    }

    func show(symbol: String, tint: Color, title: String, detail: String, duration: Duration = .seconds(2.1)) {
        dismissTask?.cancel()
        state.symbol = symbol; state.tint = tint; state.title = title; state.detail = detail; state.visible = true
        panel.presentTopRight(hosting: hosting, width: 344, minHeight: 54, maxHeight: 92, fitHeight: 96, fadeIn: 0.14, priority: .toast)
        AccessibilityNotification.Announcement("\(title). \(detail)").post()
        dismissTask = Task { [weak self] in
            try? await Task.sleep(for: duration)
            guard !Task.isCancelled else { return }
            self?.hide()
        }
    }

    func hide() {
        dismissTask?.cancel(); dismissTask = nil
        state.visible = false
        panel.fadeOutIfVisible { [weak self] in self?.state.visible == false }
    }
}

private struct CommandActionHUDView: View {
    let state: CommandActionHUD.State
    let dismiss: () -> Void
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: state.symbol)
                .font(.system(size: 16, weight: .semibold)).foregroundStyle(state.tint).frame(width: 22).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(state.title).font(.callout.weight(.semibold)).lineLimit(1)
                if !state.detail.isEmpty {
                    Text(state.detail).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                }
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 14).padding(.vertical, 10).frame(width: 344, alignment: .leading)
        .background(reduceTransparency ? Color(nsColor: .windowBackgroundColor) : Color.clear)
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        .contentShape(Rectangle()).onTapGesture(perform: dismiss)
    }
}
