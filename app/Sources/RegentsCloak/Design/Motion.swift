import Observation
import SwiftUI

/// The app's two speeds. A press, hover or switch answers at `quick`;
/// anything that appears, leaves or changes size moves at `settle`.
enum Motion {
    static let quick = Animation.snappy(duration: 0.15)
    static let settle = Animation.smooth(duration: 0.25)
}

/// Destination cues fired by the 16 Command Wheel actions and deep-link buttons
/// so the resulting screen highlights the matching CTA once on arrival.
enum ArrivalTarget: String, CaseIterable, Hashable, Sendable {
    case quickBarInput
    case localChatComposer
    case cloudChatComposer
    case voiceNoteRecord
    case activityTimeline
    case trustProofsVerify
    case connectedAppsPrimary
    case cloudAndFundsOverview
    case libraryAddOrSearch
    case settingsConnections
    case firewallRules
    case advancedPort
}

/// Coordinates 1-time arrival glow pulses and direct sheet launches across windows.
@MainActor
@Observable
final class ArrivalCueStore {
    static let shared = ArrivalCueStore()

    private(set) var activeTarget: ArrivalTarget?
    private(set) var activeToken: UInt64 = 0
    private(set) var activeFiredAt: Date = .distantPast
    private(set) var firewallTestToken: UInt64 = 0
    private(set) var firewallTestFiredAt: Date = .distantPast
    private var clearTask: Task<Void, Never>?

    func pulse(_ target: ArrivalTarget) {
        activeToken &+= 1
        activeTarget = target
        activeFiredAt = .now
        let token = activeToken
        clearTask?.cancel()
        clearTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(2.4))
            guard let self, self.activeToken == token else { return }
            self.activeTarget = nil
        }
    }

    func requestFirewallTest() {
        firewallTestToken &+= 1
        firewallTestFiredAt = .now
    }

    func isFresh(_ target: ArrivalTarget, maxAge: TimeInterval = 2.0) -> Bool {
        activeTarget == target && Date.now.timeIntervalSince(activeFiredAt) <= maxAge
    }

    func hasFreshFirewallTestRequest(since handledToken: UInt64, maxAge: TimeInterval = 2.5) -> Bool {
        firewallTestToken > handledToken && Date.now.timeIntervalSince(firewallTestFiredAt) <= maxAge
    }
}

/// Renders a single, restrained 1-time accent halo pulse on arrival so the user
/// immediately spots the matching CTA without looping or shifting layout.
private struct ArrivalPulseModifier: ViewModifier {
    let target: ArrivalTarget
    let cornerRadius: CGFloat
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var handledToken: UInt64 = 0
    @State private var intensity: Double = 0
    @State private var pulseTask: Task<Void, Never>?

    func body(content: Content) -> some View {
        let store = ArrivalCueStore.shared
        let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        content
            .scaleEffect(reduceMotion ? 1.0 : (1.0 + 0.018 * intensity))
            .overlay {
                shape.strokeBorder(Color.accentColor.opacity(0.92 * intensity), lineWidth: 2)
                    .shadow(color: Color.accentColor.opacity(reduceMotion ? 0 : 0.45 * intensity), radius: 9)
                    .allowsHitTesting(false)
            }
            .onAppear { triggerIfNeeded(store) }
            .onChange(of: store.activeToken) { _, _ in triggerIfNeeded(store) }
            .onDisappear { pulseTask?.cancel(); intensity = 0 }
    }

    private func triggerIfNeeded(_ store: ArrivalCueStore) {
        guard store.isFresh(target), store.activeToken != handledToken else { return }
        handledToken = store.activeToken
        pulseTask?.cancel()
        pulseTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(70))
            guard !Task.isCancelled else { return }
            withAnimation(reduceMotion ? .easeOut(duration: 0.14) : .snappy(duration: 0.22)) { intensity = 1 }
            try? await Task.sleep(for: .milliseconds(420))
            guard !Task.isCancelled else { return }
            withAnimation(.easeOut(duration: 0.65)) { intensity = 0 }
        }
    }
}

extension View {
    func arrivalPulse(_ target: ArrivalTarget, cornerRadius: CGFloat = 10) -> some View {
        modifier(ArrivalPulseModifier(target: target, cornerRadius: cornerRadius))
    }
}

/// The small green tick that marks something finishing: a download landing,
/// a message sent. It bounces once as it appears, and only appears for
/// people who asked macOS to reduce motion.
struct DoneTick: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var landed = false

    var body: some View {
        Image(systemName: "checkmark.circle.fill")
            .foregroundStyle(Tone.ready.color)
            .symbolEffect(.bounce, options: .nonRepeating, value: landed)
            .transition(reduceMotion ? .opacity : .scale(scale: 0.6).combined(with: .opacity))
            .onAppear { if !reduceMotion { landed = true } }
            .accessibilityLabel("Done")
    }
}
