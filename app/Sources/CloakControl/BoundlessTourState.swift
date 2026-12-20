import Foundation

/// Interactive guided-tour tracks for Boundless payment rails.
public enum BoundlessTourTrack: String, CaseIterable, Codable, Identifiable, Sendable {
    case baseX402 = "base_x402"
    case tempoMPP = "tempo_mpp"

    public var id: Self { self }

    public var title: String {
        switch self {
        case .baseX402: "Base x402"
        case .tempoMPP: "Tempo MPP"
        }
    }

    public var subtitle: String {
        switch self {
        case .baseX402: "Pay-per-request USDC on Base · upfront quote, automatic refund & verifiable receipt"
        case .tempoMPP: "Prepaid USDC.e channel · rapid multi-turn & per-app allowances"
        }
    }

    public var shortBadge: String {
        switch self {
        case .baseX402: "Pay per request"
        case .tempoMPP: "Prepaid channel"
        }
    }

    public var previewTrail: String {
        switch self {
        case .baseX402: "Rail & Models → Quote → Apps → Wallet & Cap → Receipts"
        case .tempoMPP: "Prepaid Rail → Channel → Allowances → Chat → Privacy"
        }
    }

    public var counterpart: Self {
        self == .baseX402 ? .tempoMPP : .baseX402
    }

    public var stops: [BoundlessTourStop] {
        switch self {
        case .baseX402:
            [
                BoundlessTourStop(
                    id: "base-0-rail",
                    track: .baseX402,
                    index: 0,
                    title: "Rail Choice & Model Browser",
                    summary: "Switch between Base x402, Tempo MPP, and API Key in one click. "
                        + "Browse live Boundless models and token pricing before setting up a wallet.",
                    anchor: .boundlessRailPicker,
                    destination: .cloudBoundlessBase
                ),
                BoundlessTourStop(
                    id: "base-1-quote",
                    track: .baseX402,
                    index: 1,
                    title: "Upfront Quote & Cost Preview",
                    summary: "Every Base x402 turn shows the exact upfront USDC hold and estimated cost before signing. "
                        + "Edit your prompt or change models before paying, and unused hold refunds automatically on-chain.",
                    anchor: .chatBoundlessControls,
                    destination: .chat
                ),
                BoundlessTourStop(
                    id: "base-2-apps",
                    track: .baseX402,
                    index: 2,
                    title: "Connected Apps Task Limits",
                    summary: "Approve 1-request or 1-hour task budgets on Base for Claude Code, Codex, and local agents. "
                        + "Active 1-hour task sessions survive ⌘H and stop immediately with one click.",
                    anchor: .connectedAppsBoundlessTask,
                    destination: .connectedApps
                ),
                BoundlessTourStop(
                    id: "base-3-wallet",
                    track: .baseX402,
                    index: 3,
                    title: "Base USDC Wallet & Daily Spend Cap",
                    summary: "Your live Base USDC balance sits next to Cloak’s durable local SpendLedger daily cap. "
                        + "Confirmed on-chain refunds automatically credit back your remaining daily budget.",
                    anchor: .boundlessWalletCap,
                    destination: .cloudBoundlessBase
                ),
                BoundlessTourStop(
                    id: "base-4-receipts",
                    track: .baseX402,
                    index: 4,
                    title: "On-Chain Receipts & Recovery",
                    summary: "Searchable payment and refund receipts stay durable even if you delete a chat. "
                        + "BaseScan links open through Cloak’s confirmation sheet, with inline tx-hash verification.",
                    anchor: .boundlessActivity,
                    destination: .cloudBoundlessBase
                ),
            ]
        case .tempoMPP:
            [
                BoundlessTourStop(
                    id: "tempo-0-rail",
                    track: .tempoMPP,
                    index: 0,
                    title: "Tempo MPP Prepaid Rail",
                    summary: "Tempo MPP opens a prepaid USDC.e session channel for rapid multi-turn chat "
                        + "without signing an individual Base payment on every message.",
                    anchor: .boundlessRailPicker,
                    destination: .cloudBoundlessTempo
                ),
                BoundlessTourStop(
                    id: "tempo-1-channel",
                    track: .tempoMPP,
                    index: 1,
                    title: "Channel Balance & Funding",
                    summary: "Monitor your Tempo USDC.e wallet balance, open or close your channel deposit to reclaim "
                        + "unused funds, and control Tor routing from one place.",
                    anchor: .tempoChannelBalance,
                    destination: .cloudBoundlessTempo
                ),
                BoundlessTourStop(
                    id: "tempo-2-allowances",
                    track: .tempoMPP,
                    index: 2,
                    title: "Per-App TempoAllowance",
                    summary: "Set independent per-app Tempo spending limits for connected personal agents and coding CLIs. "
                        + "Requests pause automatically the moment an app reaches its budget.",
                    anchor: .connectedAppsTempoAllowance,
                    destination: .connectedApps
                ),
                BoundlessTourStop(
                    id: "tempo-3-chat",
                    track: .tempoMPP,
                    index: 3,
                    title: "Fast Multi-Turn Chat & Cost Clarity",
                    summary: "Stream multi-turn replies smoothly from your Tempo channel while Cloak tracks "
                        + "per-turn cost, model selection, and local receipts in real time.",
                    anchor: .chatBoundlessControls,
                    destination: .chat
                ),
                BoundlessTourStop(
                    id: "tempo-4-privacy",
                    track: .tempoMPP,
                    index: 4,
                    title: "Instant Privacy & Teardown",
                    summary: "Switching to Local Only, Offline Session, or Paranoid Mode — or locking Cloak — "
                        + "cancels active cloud turns and tears down open payment sessions right away.",
                    anchor: .firewallTeardown,
                    destination: .connectedAppsFirewall
                ),
            ]
        }
    }
}

/// Unique live UI anchor identifiers shared between SwiftUI surfaces and the spotlight overlay.
public enum BoundlessTourAnchor: String, CaseIterable, Codable, Hashable, Sendable {
    case boundlessRailPicker
    case chatBoundlessControls
    case connectedAppsBoundlessTask
    case boundlessWalletCap
    case boundlessActivity
    case tempoChannelBalance
    case connectedAppsTempoAllowance
    case firewallTeardown

    public var scrollID: String { "boundless-tour-\(rawValue)" }
}

/// Read-only main-window navigation target for each tour stop.
public enum BoundlessTourDestination: String, Codable, Equatable, Sendable {
    case cloudBoundlessBase
    case cloudBoundlessTempo
    case chat
    case connectedApps
    case connectedAppsFirewall
}

/// One stop in an interactive Boundless UI tour.
public struct BoundlessTourStop: Equatable, Identifiable, Sendable {
    public let id: String
    public let track: BoundlessTourTrack
    public let index: Int
    public let title: String
    public let summary: String
    public let anchor: BoundlessTourAnchor
    public let destination: BoundlessTourDestination

    public init(
        id: String,
        track: BoundlessTourTrack,
        index: Int,
        title: String,
        summary: String,
        anchor: BoundlessTourAnchor,
        destination: BoundlessTourDestination
    ) {
        self.id = id
        self.track = track
        self.index = index
        self.title = title
        self.summary = summary
        self.anchor = anchor
        self.destination = destination
    }
}

/// Pure, deterministic state machine driving the Boundless x402 & Tempo MPP tour.
public struct BoundlessTourState: Equatable, Sendable {
    public private(set) var activeTrack: BoundlessTourTrack?
    public private(set) var stepIndex: Int = 0

    public init(activeTrack: BoundlessTourTrack? = nil, stepIndex: Int = 0) {
        self.activeTrack = activeTrack
        if let activeTrack {
            let maxIndex = max(0, activeTrack.stops.count - 1)
            self.stepIndex = min(max(0, stepIndex), maxIndex)
        } else {
            self.stepIndex = 0
        }
    }

    public var isActive: Bool { activeTrack != nil }
    public var stops: [BoundlessTourStop] { activeTrack?.stops ?? [] }

    public var currentStop: BoundlessTourStop? {
        guard let activeTrack else { return nil }
        let items = activeTrack.stops
        guard items.indices.contains(stepIndex) else { return items.first }
        return items[stepIndex]
    }

    public var stepCount: Int { stops.count }
    public var stepNumber: Int { isActive ? stepIndex + 1 : 0 }
    public var canGoBack: Bool { isActive && stepIndex > 0 }
    public var isLastStep: Bool { isActive && stepIndex >= max(0, stops.count - 1) }

    public mutating func start(_ track: BoundlessTourTrack) {
        activeTrack = track
        stepIndex = 0
    }

    public mutating func next() {
        guard let activeTrack else { return }
        stepIndex = min(stepIndex + 1, max(0, activeTrack.stops.count - 1))
    }

    /// Advances to the next stop or dismisses when already on the last stop.
    @discardableResult
    public mutating func advanceOrFinish() -> Bool {
        guard isActive else { return false }
        if isLastStep {
            dismiss()
            return true
        }
        next()
        return false
    }

    public mutating func back() {
        guard isActive else { return }
        stepIndex = max(0, stepIndex - 1)
    }

    public mutating func jump(to index: Int) {
        guard let activeTrack else { return }
        stepIndex = min(max(0, index), max(0, activeTrack.stops.count - 1))
    }

    public mutating func switchTrack(_ track: BoundlessTourTrack) {
        activeTrack = track
        stepIndex = 0
    }

    public mutating func dismiss() {
        activeTrack = nil
        stepIndex = 0
    }

    /// Auto-dismisses immediately on Lock, clearSensitiveState, emergency lockdown, or posture drop.
    public mutating func handleSecurityInterrupt() {
        dismiss()
    }
}
