import CloakControl
import Foundation

/// Plain-English Private Cloud intent presets that hide underlying payment/provider
/// plumbing (`NEAR AI`, `Venice Base USDC`, `Boundless Tempo`, `zkAPI`)
/// while always remaining transparent about which verified rail was selected.
public enum SmartPrivatePreset: String, CaseIterable, Identifiable, Codable, Sendable {
    case fast
    case coding
    case reasoning

    public var id: Self { self }

    public var title: String {
        switch self {
        case .fast: "Suggested for quick replies"
        case .coding: "Suggested for coding"
        case .reasoning: "Suggested for reasoning"
        }
    }

    public var shortTitle: String {
        switch self {
        case .fast: "Quick"
        case .coding: "Coding"
        case .reasoning: "Reasoning"
        }
    }

    public var summary: String {
        switch self {
        case .fast: "Suggested low-latency cloud provider among your configured routes."
        case .coding: "Suggested for coding among your configured cloud providers."
        case .reasoning: "Suggested for multi-step reasoning among your configured cloud providers."
        }
    }
}

/// Snapshot of which Private Cloud rails are currently funded or configured on this Mac.
public struct PrivateCloudAvailability: Equatable, Sendable {
    public var nearReady: Bool
    public var veniceReady: Bool
    public var surplusReady: Bool
    public var boundlessReady: Bool
    public var zkapiReady: Bool

    public init(
        nearReady: Bool = false,
        veniceReady: Bool = false,
        surplusReady: Bool = false,
        boundlessReady: Bool = false,
        zkapiReady: Bool = false
    ) {
        self.nearReady = nearReady
        self.veniceReady = veniceReady
        self.surplusReady = surplusReady
        self.boundlessReady = boundlessReady
        self.zkapiReady = zkapiReady
    }

    public var anyReady: Bool { nearReady || veniceReady || surplusReady || boundlessReady || zkapiReady }
}

/// The concrete Private Cloud rail resolved by `SmartPrivateRouter`.
public enum PrivateCloudRail: String, CaseIterable, Hashable, Equatable, Sendable {
    case near
    case venice
    case surplus
    case boundless
    case zkapi

    public var title: String {
        switch self {
        case .near: "NEAR AI"
        case .venice: "Venice · Base"
        case .surplus: "Surplus · Base"
        case .boundless: "Boundless · Tempo"
        case .zkapi: "Anon Inference"
        }
    }

    public var privacyBadge: String {
        switch self {
        case .near: "Hardware-attested"
        case .venice: "Zero-retention · Base USDC"
        case .surplus: "Order-book · Base USDC x402"
        case .boundless: "Local rewrite · Tempo USDC.e"
        case .zkapi: "Unlinkable ZK proofs · Tor"
        }
    }

    public func isAllowed(in profile: SecurityProfile) -> Bool {
        switch self {
        case .near: profile.allowsNear
        case .venice, .surplus, .boundless: profile.allowsTokenInference
        case .zkapi: profile.allowsZkAPI
        }
    }
}

/// Runtime failure signal that puts a Private Cloud rail into a temporary cooldown
/// so subsequent requests fail over cleanly to the next healthy funded rail.
public enum SmartRouterFailureKind: String, Equatable, Sendable {
    case rateLimited
    case providerOutage
    case insufficientFunds

    public var cooldownSeconds: TimeInterval {
        switch self {
        case .rateLimited: 90
        case .providerOutage: 120
        case .insufficientFunds: 300
        }
    }

    public var reasonLabel: String {
        switch self {
        case .rateLimited: "Rate limited (cooling down)"
        case .providerOutage: "Temporarily unavailable"
        case .insufficientFunds: "Balance depleted"
        }
    }

    public static func classify(errorCode: String) -> SmartRouterFailureKind? {
        let lower = errorCode.lowercased()
        if lower.contains("429") || lower.contains("rate_limit") || lower.contains("too_many") {
            return .rateLimited
        }
        if lower.contains("no_funds") || lower.contains("no_deposit") || lower.contains("no_wallet")
            || lower.contains("insufficient") || lower.contains("402")
        {
            return .insufficientFunds
        }
        if lower.contains("unavailable") || lower.contains("timed_out") || lower.contains("tor_down")
            || lower.contains("tor_exit_blocked") || lower.contains("failed") || lower.contains("502")
            || lower.contains("503")
        {
            return .providerOutage
        }
        return nil
    }
}

/// Active cooldown entry for a degraded Private Cloud rail.
public struct SmartRouterCooldown: Equatable, Sendable {
    public let rail: PrivateCloudRail
    public let kind: SmartRouterFailureKind
    public let until: Date

    public init(rail: PrivateCloudRail, kind: SmartRouterFailureKind, until: Date) {
        self.rail = rail
        self.kind = kind
        self.until = until
    }

    public func isActive(at now: Date) -> Bool {
        until > now
    }
}

/// Immutable health snapshot passed into `SmartPrivateRouter.plan(...)`.
public struct SmartRouterHealthSnapshot: Equatable, Sendable {
    public let cooldowns: [PrivateCloudRail: SmartRouterCooldown]

    public static let healthy = SmartRouterHealthSnapshot(cooldowns: [:])

    public init(cooldowns: [PrivateCloudRail: SmartRouterCooldown] = [:]) {
        self.cooldowns = cooldowns
    }

    public func activeCooldown(for rail: PrivateCloudRail, at now: Date) -> SmartRouterCooldown? {
        guard let entry = cooldowns[rail], entry.isActive(at: now) else { return nil }
        return entry
    }
}

/// Thread-safe runtime tracker recording Private Cloud rail successes & cooldowns
/// so `CloakDoor` and Chat can fail over cleanly across funded rails without
/// retrying a rate-limited or depleted rail on every turn.
public final class SmartRouterHealthTracker: @unchecked Sendable {
    public static let shared = SmartRouterHealthTracker()

    private let lock = NSLock()
    private var cooldowns: [PrivateCloudRail: SmartRouterCooldown] = [:]

    public init() {}

    public func recordSuccess(for rail: PrivateCloudRail) {
        lock.lock()
        cooldowns.removeValue(forKey: rail)
        lock.unlock()
    }

    public func recordFailure(
        for rail: PrivateCloudRail,
        kind: SmartRouterFailureKind,
        now: Date = .now
    ) {
        let entry = SmartRouterCooldown(
            rail: rail,
            kind: kind,
            until: now.addingTimeInterval(kind.cooldownSeconds))
        lock.lock()
        cooldowns[rail] = entry
        lock.unlock()
    }

    public func reset() {
        lock.lock()
        cooldowns.removeAll()
        lock.unlock()
    }

    public func snapshot(now: Date = .now) -> SmartRouterHealthSnapshot {
        lock.lock()
        let active = cooldowns.filter { $0.value.isActive(at: now) }
        cooldowns = active
        lock.unlock()
        return SmartRouterHealthSnapshot(cooldowns: active)
    }
}

/// Ordered, Security-Profile-enforced failover plan produced by `SmartPrivateRouter.plan(...)`.
public struct SmartPrivatePlan: Equatable, Sendable {
    public let preset: SmartPrivatePreset
    public let profile: SecurityProfile
    /// Ordered list of ready, allowed rails to try (healthy first, cooled-down funded rails last).
    public let orderedRails: [PrivateCloudRail]
    /// Human-readable skip/demotion notes per cooled-down rail.
    public let degradedReasons: [PrivateCloudRail: String]

    public var primary: PrivateCloudRail? { orderedRails.first }
    public var fallbacks: [PrivateCloudRail] { Array(orderedRails.dropFirst()) }

    public init(
        preset: SmartPrivatePreset,
        profile: SecurityProfile,
        orderedRails: [PrivateCloudRail],
        degradedReasons: [PrivateCloudRail: String] = [:]
    ) {
        self.preset = preset
        self.profile = profile
        self.orderedRails = orderedRails
        self.degradedReasons = degradedReasons
    }
}

/// Deterministic routing output — never silently guesses or falls back to an unfunded rail.
public struct SmartPrivateDecision: Equatable, Sendable {
    public let preset: SmartPrivatePreset
    public let rail: PrivateCloudRail
    public let ready: Bool
    public let summary: String
    public let fallbacks: [PrivateCloudRail]

    public init(
        preset: SmartPrivatePreset,
        rail: PrivateCloudRail,
        ready: Bool,
        summary: String,
        fallbacks: [PrivateCloudRail] = []
    ) {
        self.preset = preset
        self.rail = rail
        self.ready = ready
        self.summary = summary
        self.fallbacks = fallbacks
    }
}

/// Pure, deterministic router that maps a user's plain-English intent (`Fast`, `Coding`,
/// `Reasoning`) to an ordered failover plan across Cloak's funded, healthy, and
/// Security-Profile-permitted Private Cloud rails.
public enum SmartPrivateRouter {
    /// Preference order per preset across Cloak's Private Cloud rails:
    /// - `fast`: NEAR AI (direct attested speed) -> Venice (Base USDC) -> Boundless -> zkAPI
    /// - `coding`: NEAR AI -> Boundless (strong open coder catalog) -> Venice -> zkAPI
    /// - `reasoning`: zkAPI (strongest anonymity + Tier 25 reasoning) -> NEAR AI -> Boundless -> Venice
    public static func preferredOrder(for preset: SmartPrivatePreset) -> [PrivateCloudRail] {
        switch preset {
        case .fast: [.near, .venice, .surplus, .boundless, .zkapi]
        case .coding: [.near, .boundless, .surplus, .venice, .zkapi]
        case .reasoning: [.zkapi, .near, .boundless, .surplus, .venice]
        }
    }

    /// Computes a deterministic, Security-Profile-enforced, health-aware ordered rail plan.
    /// NEVER includes a rail prohibited by `profile` (e.g. `.localOnly` returns empty;
    /// `.anonCloud` can only ever include `.zkapi`).
    public static func plan(
        preset: SmartPrivatePreset,
        availability: PrivateCloudAvailability,
        profile: SecurityProfile = .privateCloud,
        health: SmartRouterHealthSnapshot = .healthy,
        now: Date = .now
    ) -> SmartPrivatePlan {
        guard profile.allowsAnyCloud else {
            return SmartPrivatePlan(preset: preset, profile: profile, orderedRails: [])
        }
        var healthyReady: [PrivateCloudRail] = []
        var cooledDownReady: [PrivateCloudRail] = []
        var degradedReasons: [PrivateCloudRail: String] = [:]

        for rail in preferredOrder(for: preset) {
            guard rail.isAllowed(in: profile), isReady(rail, in: availability) else { continue }
            if let cooldown = health.activeCooldown(for: rail, at: now) {
                degradedReasons[rail] = cooldown.kind.reasonLabel
                cooledDownReady.append(rail)
            } else {
                healthyReady.append(rail)
            }
        }
        return SmartPrivatePlan(
            preset: preset,
            profile: profile,
            orderedRails: healthyReady + cooledDownReady,
            degradedReasons: degradedReasons)
    }

    public static func resolve(
        preset: SmartPrivatePreset,
        availability: PrivateCloudAvailability,
        profile: SecurityProfile = .privateCloud,
        health: SmartRouterHealthSnapshot = .healthy,
        now: Date = .now
    ) -> SmartPrivateDecision {
        let routed = plan(preset: preset, availability: availability, profile: profile, health: health, now: now)
        if let primary = routed.primary {
            let fallbackSuffix = routed.fallbacks.isEmpty
                ? ""
                : " · \(routed.fallbacks.count) failover \(routed.fallbacks.count == 1 ? "rail" : "rails") ready"
            return SmartPrivateDecision(
                preset: preset,
                rail: primary,
                ready: true,
                summary: "\(preset.title): \(primary.title) (\(primary.privacyBadge))\(fallbackSuffix)",
                fallbacks: routed.fallbacks)
        }

        // Nothing funded/configured yet — recommend an allowed low-friction rail explicitly.
        let suggested: PrivateCloudRail = if profile == .anonCloud {
            .zkapi
        } else {
            (preset == .reasoning) ? .near : .venice
        }
        return SmartPrivateDecision(
            preset: preset,
            rail: suggested,
            ready: false,
            summary: profile == .localOnly
                ? "Cloud routing is off under Local only."
                : "Add funds or a NEAR API key to use \(preset.shortTitle.lowercased()) cloud routing.")
    }

    private static func isReady(_ rail: PrivateCloudRail, in availability: PrivateCloudAvailability) -> Bool {
        switch rail {
        case .near: availability.nearReady
        case .venice: availability.veniceReady
        case .surplus: availability.surplusReady
        case .boundless: availability.boundlessReady
        case .zkapi: availability.zkapiReady
        }
    }
}
