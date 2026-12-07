import CloakControl
import Foundation

public enum SmartPrivatePreset: String, CaseIterable, Identifiable, Codable, Sendable {
    case fast, coding, reasoning
    public var id: Self { self }

    public var title: String {
        switch self {
        case .fast: "Suggested for quick replies"
        case .coding: "Suggested for coding"
        case .reasoning: "Suggested for reasoning"
        }
    }
    public var shortTitle: String {
        switch self { case .fast: "Quick"; case .coding: "Coding"; case .reasoning: "Reasoning" }
    }
    public var summary: String {
        switch self {
        case .fast: "Suggested low-latency cloud provider among your configured routes."
        case .coding: "Suggested for coding among your configured cloud providers."
        case .reasoning: "Suggested for multi-step reasoning among your configured cloud providers."
        }
    }
}

public struct PrivateCloudAvailability: Equatable, Sendable {
    public var nearReady, veniceReady, surplusReady, boundlessReady, zkapiReady: Bool

    public init(
        nearReady: Bool = false, veniceReady: Bool = false, surplusReady: Bool = false,
        boundlessReady: Bool = false, zkapiReady: Bool = false
    ) {
        self.nearReady = nearReady; self.veniceReady = veniceReady; self.surplusReady = surplusReady
        self.boundlessReady = boundlessReady; self.zkapiReady = zkapiReady
    }

    public var anyReady: Bool { nearReady || veniceReady || surplusReady || boundlessReady || zkapiReady }
}

public enum PrivateCloudRail: String, CaseIterable, Hashable, Equatable, Sendable {
    case near, venice, surplus, boundless, zkapi

    public var title: String {
        switch self {
        case .near: "NEAR AI"; case .venice: "Venice · Base"; case .surplus: "Surplus · Base"
        case .boundless: "Boundless · Tempo"; case .zkapi: "Anon Inference"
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

public enum SmartRouterFailureKind: String, Equatable, Sendable {
    case rateLimited, providerOutage, insufficientFunds

    public var cooldownSeconds: TimeInterval {
        switch self { case .rateLimited: 90; case .providerOutage: 120; case .insufficientFunds: 300 }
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
        if ["429", "rate_limit", "too_many"].contains(where: lower.contains) { return .rateLimited }
        if ["no_funds", "no_deposit", "no_wallet", "insufficient", "402"].contains(where: lower.contains) { return .insufficientFunds }
        if ["unavailable", "timed_out", "tor_down", "tor_exit_blocked", "failed", "502", "503"].contains(where: lower.contains) { return .providerOutage }
        return nil
    }
}

public struct SmartRouterCooldown: Equatable, Sendable {
    public let rail: PrivateCloudRail
    public let kind: SmartRouterFailureKind
    public let until: Date

    public init(rail: PrivateCloudRail, kind: SmartRouterFailureKind, until: Date) {
        self.rail = rail; self.kind = kind; self.until = until
    }
    public func isActive(at now: Date) -> Bool { until > now }
}

public struct SmartRouterHealthSnapshot: Equatable, Sendable {
    public let cooldowns: [PrivateCloudRail: SmartRouterCooldown]
    public static let healthy = SmartRouterHealthSnapshot(cooldowns: [:])
    public init(cooldowns: [PrivateCloudRail: SmartRouterCooldown] = [:]) { self.cooldowns = cooldowns }

    public func activeCooldown(for rail: PrivateCloudRail, at now: Date) -> SmartRouterCooldown? {
        guard let entry = cooldowns[rail], entry.isActive(at: now) else { return nil }
        return entry
    }
}

public final class SmartRouterHealthTracker: @unchecked Sendable {
    public static let shared = SmartRouterHealthTracker()
    private let lock = NSLock()
    private var cooldowns: [PrivateCloudRail: SmartRouterCooldown] = [:]

    public init() {}
    public func recordSuccess(for rail: PrivateCloudRail) { lock.withLock { _ = cooldowns.removeValue(forKey: rail) } }
    public func recordFailure(for rail: PrivateCloudRail, kind: SmartRouterFailureKind, now: Date = .now) {
        lock.withLock { cooldowns[rail] = SmartRouterCooldown(rail: rail, kind: kind, until: now.addingTimeInterval(kind.cooldownSeconds)) }
    }
    public func reset() { lock.withLock { cooldowns.removeAll() } }
    public func snapshot(now: Date = .now) -> SmartRouterHealthSnapshot {
        lock.withLock {
            cooldowns = cooldowns.filter { $0.value.isActive(at: now) }
            return SmartRouterHealthSnapshot(cooldowns: cooldowns)
        }
    }
}

public struct SmartPrivatePlan: Equatable, Sendable {
    public let preset: SmartPrivatePreset
    public let profile: SecurityProfile
    public let orderedRails: [PrivateCloudRail]
    public let degradedReasons: [PrivateCloudRail: String]
    public var primary: PrivateCloudRail? { orderedRails.first }
    public var fallbacks: [PrivateCloudRail] { Array(orderedRails.dropFirst()) }

    public init(preset: SmartPrivatePreset, profile: SecurityProfile, orderedRails: [PrivateCloudRail], degradedReasons: [PrivateCloudRail: String] = [:]) {
        self.preset = preset; self.profile = profile; self.orderedRails = orderedRails; self.degradedReasons = degradedReasons
    }
}

public struct SmartPrivateDecision: Equatable, Sendable {
    public let preset: SmartPrivatePreset
    public let rail: PrivateCloudRail
    public let ready: Bool
    public let summary: String
    public let fallbacks: [PrivateCloudRail]

    public init(preset: SmartPrivatePreset, rail: PrivateCloudRail, ready: Bool, summary: String, fallbacks: [PrivateCloudRail] = []) {
        self.preset = preset; self.rail = rail; self.ready = ready; self.summary = summary; self.fallbacks = fallbacks
    }
}

public enum SmartPrivateRouter {
    public static func preferredOrder(for preset: SmartPrivatePreset) -> [PrivateCloudRail] {
        switch preset {
        case .fast: [.near, .venice, .surplus, .boundless, .zkapi]
        case .coding: [.near, .boundless, .surplus, .venice, .zkapi]
        case .reasoning: [.zkapi, .near, .boundless, .surplus, .venice]
        }
    }

    public static func plan(
        preset: SmartPrivatePreset, availability: PrivateCloudAvailability,
        profile: SecurityProfile = .privateCloud, health: SmartRouterHealthSnapshot = .healthy, now: Date = .now
    ) -> SmartPrivatePlan {
        guard profile.allowsAnyCloud else { return SmartPrivatePlan(preset: preset, profile: profile, orderedRails: []) }
        var healthy: [PrivateCloudRail] = [], cooled: [PrivateCloudRail] = [], reasons: [PrivateCloudRail: String] = [:]
        for rail in preferredOrder(for: preset) where rail.isAllowed(in: profile) && isReady(rail, in: availability) {
            if let cd = health.activeCooldown(for: rail, at: now) { reasons[rail] = cd.kind.reasonLabel; cooled.append(rail) }
            else { healthy.append(rail) }
        }
        return SmartPrivatePlan(preset: preset, profile: profile, orderedRails: healthy + cooled, degradedReasons: reasons)
    }

    public static func resolve(
        preset: SmartPrivatePreset, availability: PrivateCloudAvailability,
        profile: SecurityProfile = .privateCloud, health: SmartRouterHealthSnapshot = .healthy, now: Date = .now
    ) -> SmartPrivateDecision {
        let routed = plan(preset: preset, availability: availability, profile: profile, health: health, now: now)
        if let primary = routed.primary {
            let suffix = routed.fallbacks.isEmpty ? "" : " · \(routed.fallbacks.count) failover \(routed.fallbacks.count == 1 ? "rail" : "rails") ready"
            return SmartPrivateDecision(
                preset: preset, rail: primary, ready: true,
                summary: "\(preset.title): \(primary.title) (\(primary.privacyBadge))\(suffix)", fallbacks: routed.fallbacks)
        }
        let suggested: PrivateCloudRail = profile == .anonCloud ? .zkapi : (preset == .reasoning ? .near : .venice)
        return SmartPrivateDecision(
            preset: preset, rail: suggested, ready: false,
            summary: profile == .localOnly ? "Cloud routing is off under Local only."
                : "Add funds or a NEAR API key to use \(preset.shortTitle.lowercased()) cloud routing.")
    }

    private static func isReady(_ rail: PrivateCloudRail, in a: PrivateCloudAvailability) -> Bool {
        switch rail { case .near: a.nearReady; case .venice: a.veniceReady; case .surplus: a.surplusReady; case .boundless: a.boundlessReady; case .zkapi: a.zkapiReady }
    }
}
