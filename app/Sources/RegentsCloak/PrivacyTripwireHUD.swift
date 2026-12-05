import AppKit
import CloakDoor
import Observation
import SwiftUI

/// Non-activating Liquid Glass floating HUD anchored below the macOS menu bar
/// when `CloakDoor`'s secret check catches credentials or private keys in a
/// Connected App request ("Little Snitch for AI").
///
/// Safety invariants:
/// - Never steals keyboard focus from the user's editor/terminal (`nonactivatingPanel`).
/// - Always fails closed to `.block` when the countdown expires, Escape is pressed,
///   or the panel is dismissed.
/// - Queues concurrent prompts cleanly so rapid agent tool calls never drop a decision.
@MainActor
final class PrivacyTripwireHUDController {
    static let shared = PrivacyTripwireHUDController()

    @MainActor
    @Observable
    final class State {
        var prompt: Door.TripwirePrompt?
        var remainingSeconds: Double = 8
        var totalSeconds: Double = 8
    }

    private struct PendingRequest {
        let prompt: Door.TripwirePrompt
        let continuation: CheckedContinuation<Door.TripwireDecision, Never>
    }

    private let state = State()
    private let panel: TripwirePanel
    private let hosting: NSHostingController<TripwireHUDView>
    private var queue: [PendingRequest] = []
    private var active: PendingRequest?
    private var countdownTask: Task<Void, Never>?

    private init() {
        panel = TripwirePanel()
        hosting = NSHostingController(rootView: TripwireHUDView(state: state, decide: { _ in }))
        hosting.rootView = TripwireHUDView(state: state) { [weak self] decision in
            self?.resolveActive(with: decision)
        }
        hosting.sizingOptions = [.preferredContentSize]
        hosting.view.wantsLayer = true
        hosting.view.layer?.backgroundColor = NSColor.clear.cgColor

        let glass = NSGlassEffectView()
        glass.cornerRadius = 16
        glass.wantsLayer = true
        glass.layer?.cornerRadius = 16
        glass.layer?.cornerCurve = .continuous
        glass.layer?.masksToBounds = true
        glass.contentView = hosting.view
        panel.contentView = glass
        panel.onEscape = { [weak self] in
            self?.resolveActive(with: .block)
        }
    }

    /// Presents the floating HUD for `prompt` and awaits the user's decision
    /// (failing closed to `.block` on timeout).
    func decide(for prompt: Door.TripwirePrompt) async -> Door.TripwireDecision {
        await withCheckedContinuation { continuation in
            queue.append(PendingRequest(prompt: prompt, continuation: continuation))
            if active == nil {
                presentNext()
            }
        }
    }

    /// Shows a non-blocking preview HUD so users can test how Tripwire behaves
    /// from Settings → Connected Apps → Firewall.
    func preview() {
        Task { @MainActor in
            let sample = Door.TripwirePrompt(
                appName: "Claude Code",
                destination: "Venice",
                secretKinds: ["OpenAI API Key", "Env Secret"],
                canRerouteLocal: true,
                timeoutSeconds: 8
            )
            _ = await decide(for: sample)
        }
    }

    private func presentNext() {
        countdownTask?.cancel()
        countdownTask = nil

        guard !queue.isEmpty else {
            active = nil
            state.prompt = nil
            hidePanel()
            return
        }

        let next = queue.removeFirst()
        active = next
        let total = max(next.prompt.timeoutSeconds, 2)
        state.prompt = next.prompt
        state.totalSeconds = total
        state.remainingSeconds = total

        showPanel()

        let promptID = next.prompt.id
        countdownTask = Task { [weak self] in
            let start = ContinuousClock.now
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(80))
                guard let self, self.active?.prompt.id == promptID else { return }
                let elapsed = start.duration(to: .now)
                let elapsedSec = Double(elapsed.components.seconds) + Double(elapsed.components.attoseconds) / 1e18
                let left = max(0, total - elapsedSec)
                self.state.remainingSeconds = left
                if left <= 0 {
                    self.resolveActive(with: .block)
                    return
                }
            }
        }
    }

    private func resolveActive(with decision: Door.TripwireDecision) {
        guard let current = active else { return }
        countdownTask?.cancel()
        countdownTask = nil
        active = nil
        current.continuation.resume(returning: decision)
        presentNext()
    }

    private func showPanel() {
        let width: CGFloat = 376
        let fitting = hosting.sizeThatFits(in: CGSize(width: width, height: 320))
        let size = NSSize(width: width, height: min(max(fitting.height, 148), 300))
        panel.setContentSize(size)

        let mouseScreen = NSScreen.screens.first { $0.frame.contains(NSEvent.mouseLocation) }
        let screen = mouseScreen ?? NSScreen.main
        let visible = screen?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        let origin = NSPoint(
            x: visible.maxX - size.width - 16,
            y: visible.maxY - size.height - 12
        )
        panel.setFrameOrigin(origin)
        panel.alphaValue = 0
        panel.orderFrontRegardless()
        NSAnimationContext.runAnimationGroup { ctx in
            ctx.duration = 0.16
            panel.animator().alphaValue = 1
        }
    }

    private func hidePanel() {
        guard panel.isVisible else { return }
        NSAnimationContext.runAnimationGroup { ctx in
            ctx.duration = 0.12
            panel.animator().alphaValue = 0
        } completionHandler: { [weak self] in
            MainActor.assumeIsolated {
                guard let self, self.active == nil else { return }
                self.panel.orderOut(nil)
                self.panel.alphaValue = 1
            }
        }
    }
}

private final class TripwirePanel: NSPanel {
    var onEscape: (() -> Void)?

    init() {
        super.init(
            contentRect: NSRect(x: 0, y: 0, width: 376, height: 170),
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

    override func cancelOperation(_ sender: Any?) {
        onEscape?()
    }
}

private struct TripwireHUDView: View {
    let state: PrivacyTripwireHUDController.State
    let decide: (Door.TripwireDecision) -> Void
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    /// The shield, which grows with the title beside it.
    @ScaledMetric(relativeTo: .callout) private var shieldSize: CGFloat = 16

    var body: some View {
        if let prompt = state.prompt {
            let progress = state.totalSeconds > 0 ? max(0, min(1, state.remainingSeconds / state.totalSeconds)) : 0
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .center, spacing: 8) {
                    Image(systemName: "shield.lefthalf.filled.badge.checkmark")
                        .font(.system(size: shieldSize, weight: .semibold))
                        .foregroundStyle(.orange)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 1) {
                        Text("Secret Detected — \(prompt.appName)")
                            .font(.callout.weight(.semibold))
                            .lineLimit(1)
                            .minimumScaleFactor(0.8)
                        Text("Outbound to \(prompt.destination) paused by the Firewall")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .minimumScaleFactor(0.8)
                    }
                    Spacer(minLength: 6)
                    Text("\(Int(ceil(state.remainingSeconds)))s")
                        .font(.caption.monospacedDigit().weight(.semibold))
                        .foregroundStyle(.orange)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Color.orange.opacity(0.14), in: Capsule())
                }

                // Detected secret kind pills (never displays the secret value itself)
                HStack(spacing: 5) {
                    ForEach(prompt.secretKinds.prefix(3), id: \.self) { kind in
                        Text(kind)
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(.red)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(Color.red.opacity(0.13), in: Capsule())
                    }
                    if prompt.secretKinds.count > 3 {
                        Text("+\(prompt.secretKinds.count - 3)")
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 0)
                }

                // Smooth countdown bar (fails closed to Block at 0s)
                GeometryReader { geo in
                    ZStack(alignment: .leading) {
                        Capsule()
                            .fill(Color.primary.opacity(0.10))
                        Capsule()
                            .fill(Color.orange)
                            .frame(width: geo.size.width * progress)
                    }
                }
                .frame(height: 3)

                HStack(spacing: 7) {
                    HUDActionPill(
                        title: "Block",
                        symbol: "hand.raised.fill",
                        foreground: .white,
                        fill: Color.red.opacity(0.88),
                        stroke: Color.red
                    ) {
                        decide(.block)
                    }

                    HUDActionPill(
                        title: "Scrub & Send",
                        symbol: "eraser.line.dashed",
                        foreground: .primary,
                        fill: Color.primary.opacity(0.11),
                        stroke: Color.primary.opacity(0.18)
                    ) {
                        decide(.scrubAndSend)
                    }

                    if prompt.canRerouteLocal {
                        HUDActionPill(
                            title: "Reroute Local",
                            symbol: "laptopcomputer",
                            foreground: .green,
                            fill: Color.green.opacity(0.16),
                            stroke: Color.green.opacity(0.35)
                        ) {
                            decide(.rerouteLocal)
                        }
                    }
                    Spacer(minLength: 0)
                }
            }
            .padding(14)
            .frame(width: 376)
            .background(reduceTransparency ? Color(nsColor: .windowBackgroundColor) : Color.clear)
            .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        }
    }
}

private struct HUDActionPill: View {
    let title: String
    let symbol: String
    let foreground: Color
    let fill: Color
    let stroke: Color
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            Label(title, systemImage: symbol)
                .font(.caption.weight(.semibold))
                .foregroundStyle(foreground)
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(hovering ? fill.opacity(1.15) : fill, in: Capsule())
                .overlay(Capsule().strokeBorder(stroke, lineWidth: 1))
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
    }
}
