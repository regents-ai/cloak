import CloakControl
import CloakFFI
import Foundation

public enum SmartPrivatePreset: String, CaseIterable, Identifiable, Codable, Sendable {
    case fast, coding, reasoning
    public var id: Self { self }
    public var title: String { switch self { case .fast: "Suggested for quick replies"; case .coding: "Suggested for coding"; case .reasoning: "Suggested for reasoning" } }
    public var shortTitle: String { switch self { case .fast: "Quick"; case .coding: "Coding"; case .reasoning: "Reasoning" } }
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
    public init(nearReady: Bool = false, veniceReady: Bool = false, surplusReady: Bool = false, boundlessReady: Bool = false, zkapiReady: Bool = false) {
        self.nearReady = nearReady; self.veniceReady = veniceReady; self.surplusReady = surplusReady; self.boundlessReady = boundlessReady; self.zkapiReady = zkapiReady
    }
    public var anyReady: Bool { nearReady || veniceReady || surplusReady || boundlessReady || zkapiReady }
}

public enum PrivateCloudRail: String, CaseIterable, Hashable, Equatable, Sendable {
    case near, venice, surplus, boundless, zkapi
    public var title: String { switch self { case .near: "NEAR AI"; case .venice: "Venice · Base"; case .surplus: "Surplus · Base"; case .boundless: "Boundless · Tempo"; case .zkapi: "Anon Inference" } }
    public var privacyBadge: String {
        switch self {
        case .near: "Hardware-attested"; case .venice: "Zero-retention · Base USDC"; case .surplus: "Order-book · Base USDC x402"
        case .boundless: "Local rewrite · Tempo USDC.e"; case .zkapi: "Unlinkable ZK proofs · Tor"
        }
    }
    public func isAllowed(in profile: SecurityProfile) -> Bool {
        switch self { case .near: profile.allowsNear; case .venice, .surplus, .boundless: profile.allowsTokenInference; case .zkapi: profile.allowsZkAPI }
    }
    var doorRouteRaw: String { self == .boundless ? "tempo" : rawValue }
    static func fromDoorRoute(_ raw: String) -> PrivateCloudRail? { raw == "tempo" ? .boundless : PrivateCloudRail(rawValue: raw) }
}

public enum NormalizedRoutingOutcomeKind: String, Codable, Equatable, Sendable {
    case temporarilyBusy, unavailable, fundingRequired, unsupportedCapabilityOrContext, authOrAuthorizationFailure, userCancelled, acceptedOutcomeUncertain
}

public enum CancellationStage: String, Codable, Equatable, Sendable {
    case streamStopped, workerCancelRequested, workerConfirmedStopped
}

public struct NormalizedRoutingOutcome: Codable, Equatable, Sendable {
    public let kind: NormalizedRoutingOutcomeKind
    public let cooldownSecs: UInt64
    public let modelScopedCooldown, allowsFallback, penalizesProviderHealth, requiresReconciliation: Bool
    public let vendorDetail: String?
    public init(kind: NormalizedRoutingOutcomeKind, cooldownSecs: UInt64, modelScopedCooldown: Bool, allowsFallback: Bool, penalizesProviderHealth: Bool, requiresReconciliation: Bool, vendorDetail: String? = nil) {
        self.kind = kind; self.cooldownSecs = cooldownSecs; self.modelScopedCooldown = modelScopedCooldown
        self.allowsFallback = allowsFallback; self.penalizesProviderHealth = penalizesProviderHealth
        self.requiresReconciliation = requiresReconciliation; self.vendorDetail = vendorDetail
    }
    public var failureKind: SmartRouterFailureKind? {
        switch kind {
        case .temporarilyBusy: .rateLimited
        case .fundingRequired: .insufficientFunds
        case .unavailable where cooldownSecs > 0: .providerOutage
        default: nil
        }
    }
}

public enum SmartRouterFailureKind: String, Equatable, Sendable {
    case rateLimited, providerOutage, insufficientFunds
    public var cooldownSeconds: TimeInterval { switch self { case .rateLimited: 60; case .providerOutage: 120; case .insufficientFunds: 300 } }
    public var reasonLabel: String { switch self { case .rateLimited: "Temporarily busy (cooling down)"; case .providerOutage: "Temporarily unavailable"; case .insufficientFunds: "Funding required" } }
    public static func classify(errorCode: String) -> SmartRouterFailureKind? {
        SmartPrivateRouter.classifyOutcome(rail: .near, errorCode: errorCode).failureKind
    }
}

public struct SmartRouterCooldown: Equatable, Sendable {
    public let rail: PrivateCloudRail; public let kind: SmartRouterFailureKind; public let until: Date
    public init(rail: PrivateCloudRail, kind: SmartRouterFailureKind, until: Date) { self.rail = rail; self.kind = kind; self.until = until }
    public func isActive(at now: Date) -> Bool { until > now }
}

public struct SmartRouterHealthSnapshot: Equatable, Sendable {
    public let cooldowns: [PrivateCloudRail: SmartRouterCooldown]
    public static let healthy = SmartRouterHealthSnapshot(cooldowns: [:])
    public init(cooldowns: [PrivateCloudRail: SmartRouterCooldown] = [:]) { self.cooldowns = cooldowns }
    public func activeCooldown(for rail: PrivateCloudRail, at now: Date) -> SmartRouterCooldown? { cooldowns[rail].flatMap { $0.isActive(at: now) ? $0 : nil } }
}

public final class SmartRouterHealthTracker: @unchecked Sendable {
    public static let shared = SmartRouterHealthTracker()
    private let lock = NSLock()
    private var cooldowns: [PrivateCloudRail: SmartRouterCooldown] = [:]
    private var modelBusyUntil: [String: Date] = [:]
    public init() {}
    public func recordSuccess(for rail: PrivateCloudRail, modelID: String? = nil) {
        lock.withLock {
            _ = cooldowns.removeValue(forKey: rail)
            if let modelID { modelBusyUntil.removeValue(forKey: "\(rail.rawValue)::\(modelID)") }
        }
    }
    public func recordFailure(for rail: PrivateCloudRail, kind: SmartRouterFailureKind, now: Date = .now) {
        lock.withLock { cooldowns[rail] = SmartRouterCooldown(rail: rail, kind: kind, until: now.addingTimeInterval(kind.cooldownSeconds)) }
    }
    public func recordOutcome(for rail: PrivateCloudRail, modelID: String? = nil, outcome: NormalizedRoutingOutcome, now: Date = .now) {
        guard outcome.cooldownSecs > 0 else { return }
        let until = now.addingTimeInterval(TimeInterval(outcome.cooldownSecs))
        lock.withLock {
            if outcome.modelScopedCooldown, let m = modelID?.trimmingCharacters(in: .whitespacesAndNewlines), !m.isEmpty {
                modelBusyUntil["\(rail.rawValue)::\(m)"] = until
            } else if let kind = outcome.failureKind {
                cooldowns[rail] = SmartRouterCooldown(rail: rail, kind: kind, until: until)
            }
        }
    }
    public func isModelBusy(rail: PrivateCloudRail, modelID: String, at now: Date = .now) -> Bool {
        lock.withLock { modelBusyUntil["\(rail.rawValue)::\(modelID)"].map { $0 > now } ?? false }
    }
    public func reset() { lock.withLock { cooldowns.removeAll(); modelBusyUntil.removeAll() } }
    public func snapshot(now: Date = .now) -> SmartRouterHealthSnapshot {
        lock.withLock { cooldowns = cooldowns.filter { $0.value.isActive(at: now) }; return SmartRouterHealthSnapshot(cooldowns: cooldowns) }
    }
}

public struct SmartPrivatePlan: Equatable, Sendable {
    public let preset: SmartPrivatePreset; public let profile: SecurityProfile
    public let orderedRails: [PrivateCloudRail]; public let degradedReasons: [PrivateCloudRail: String]
    public var primary: PrivateCloudRail? { orderedRails.first }
    public var fallbacks: [PrivateCloudRail] { Array(orderedRails.dropFirst()) }
    public init(preset: SmartPrivatePreset, profile: SecurityProfile, orderedRails: [PrivateCloudRail], degradedReasons: [PrivateCloudRail: String] = [:]) {
        self.preset = preset; self.profile = profile; self.orderedRails = orderedRails; self.degradedReasons = degradedReasons
    }
}

public struct SmartPrivateDecision: Equatable, Sendable {
    public let preset: SmartPrivatePreset; public let rail: PrivateCloudRail; public let ready: Bool; public let summary: String; public let fallbacks: [PrivateCloudRail]
    public init(preset: SmartPrivatePreset, rail: PrivateCloudRail, ready: Bool, summary: String, fallbacks: [PrivateCloudRail] = []) {
        self.preset = preset; self.rail = rail; self.ready = ready; self.summary = summary; self.fallbacks = fallbacks
    }
}

public struct SmartAutoRouteDecision: Codable, Equatable, Sendable {
    public let bucket, recommendedRoute, reason: String
    public let estimatedUsdcSavedMicroUsd: UInt64
}

public enum SmartPrivateRouter {
    private struct SelectReq: Encodable {
        let preset, profile: String; let prompt: String?; let localReady: Bool; let readyRoutes: [String]?; let decisionUrl: String?
    }
    private struct SelectRes: Decodable { let routes: [String]; let decision: SmartAutoRouteDecision? }
    private struct ClassifyReq: Encodable { let route, errorCode: String; let retryAfterSecs: UInt64?; let acceptedPaidWork: Bool }

    /// Classifies an error code using Rust `failover.classify_outcome` for 1:1 Swift/Rust outcome parity.
    public static func classifyOutcome(
        rail: PrivateCloudRail, errorCode: String, retryAfterSeconds: UInt64? = nil, acceptedPaidWork: Bool = false
    ) -> NormalizedRoutingOutcome {
        if let res: NormalizedRoutingOutcome = try? CloakFFI.invoke(
            "failover.classify_outcome",
            params: ClassifyReq(route: rail.doorRouteRaw, errorCode: errorCode, retryAfterSecs: retryAfterSeconds, acceptedPaidWork: acceptedPaidWork)
        ) {
            return res
        }
        let l = errorCode.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let detail = l.isEmpty ? nil : String(errorCode.trimmingCharacters(in: .whitespacesAndNewlines).prefix(120))
        if acceptedPaidWork || ["accepted_outcome_uncertain", "payment_outcome_uncertain", "settlement_ambiguous"].contains(where: l.contains) {
            return .init(kind: .acceptedOutcomeUncertain, cooldownSecs: 0, modelScopedCooldown: false, allowsFallback: false, penalizesProviderHealth: false, requiresReconciliation: true, vendorDetail: detail)
        }
        if ["user_cancelled", "user_canceled", "request_cancelled", "client_disconnected", "aborted", "cancelled", "canceled"].contains(where: l.contains) {
            return .init(kind: .userCancelled, cooldownSecs: 0, modelScopedCooldown: false, allowsFallback: false, penalizesProviderHealth: false, requiresReconciliation: false, vendorDetail: detail)
        }
        if ["unauthorized", "invalid_api_key", "forbidden", "permission_denied", "security_profile_blocked", "401", "403"].contains(where: l.contains) {
            return .init(kind: .authOrAuthorizationFailure, cooldownSecs: 0, modelScopedCooldown: false, allowsFallback: false, penalizesProviderHealth: false, requiresReconciliation: false, vendorDetail: detail)
        }
        if ["insufficient_funds", "funding_required", "no_funds", "no_deposit", "no_wallet", "402", "payment_required"].contains(where: l.contains) {
            return .init(kind: .fundingRequired, cooldownSecs: 300, modelScopedCooldown: false, allowsFallback: true, penalizesProviderHealth: false, requiresReconciliation: false, vendorDetail: detail)
        }
        if ["context_length_exceeded", "context_overflow", "unsupported_capability", "model_not_found", "400", "404", "422"].contains(where: l.contains) {
            return .init(kind: .unsupportedCapabilityOrContext, cooldownSecs: 0, modelScopedCooldown: false, allowsFallback: false, penalizesProviderHealth: false, requiresReconciliation: false, vendorDetail: detail)
        }
        if ["429", "rate_limit", "too_many", "temporarily_busy", "overloaded", "529"].contains(where: l.contains) {
            return .init(kind: .temporarilyBusy, cooldownSecs: min(180, max(5, retryAfterSeconds ?? 60)), modelScopedCooldown: true, allowsFallback: true, penalizesProviderHealth: false, requiresReconciliation: false, vendorDetail: detail)
        }
        if ["unavailable", "timed_out", "timeout", "tor_down", "tor_exit_blocked", "unreachable", "failed", "502", "503", "504"].contains(where: l.contains) {
            return .init(kind: .unavailable, cooldownSecs: 120, modelScopedCooldown: false, allowsFallback: true, penalizesProviderHealth: true, requiresReconciliation: false, vendorDetail: detail)
        }
        return .init(kind: .unavailable, cooldownSecs: 0, modelScopedCooldown: false, allowsFallback: true, penalizesProviderHealth: false, requiresReconciliation: false, vendorDetail: detail)
    }

    public static func preferredOrder(for preset: SmartPrivatePreset) -> [PrivateCloudRail] {
        switch preset {
        case .fast: [.near, .venice, .surplus, .boundless, .zkapi]
        case .coding: [.near, .boundless, .surplus, .venice, .zkapi]
        case .reasoning: [.zkapi, .near, .boundless, .surplus, .venice]
        }
    }

    /// Invokes Rust `failover.select_route` (using System One Decision Engine when `prompt` / `decisionURL` is provided).
    public static func selectAutoRoute(
        preset: SmartPrivatePreset, availability: PrivateCloudAvailability, profile: SecurityProfile = .privateCloud,
        prompt: String?, localReady: Bool, decisionURL: String? = nil
    ) -> (routes: [String], decision: SmartAutoRouteDecision?) {
        let ready = preferredOrder(for: preset).filter { isReady($0, in: availability) }.map(\.doorRouteRaw)
        let req = SelectReq(preset: preset.rawValue, profile: profile.rawValue, prompt: prompt, localReady: localReady, readyRoutes: ready, decisionUrl: decisionURL)
        guard let res: SelectRes = try? CloakFFI.invoke("failover.select_route", params: req) else {
            return (profile == .localOnly ? (localReady ? ["local"] : []) : plan(preset: preset, availability: availability, profile: profile).orderedRails.map(\.doorRouteRaw), nil)
        }
        return (res.routes, res.decision)
    }

    public static func plan(
        preset: SmartPrivatePreset, availability: PrivateCloudAvailability,
        profile: SecurityProfile = .privateCloud, health: SmartRouterHealthSnapshot = .healthy, now: Date = .now
    ) -> SmartPrivatePlan {
        guard profile.allowsAnyCloud else { return SmartPrivatePlan(preset: preset, profile: profile, orderedRails: []) }
        let ready = preferredOrder(for: preset).filter { $0.isAllowed(in: profile) && isReady($0, in: availability) }
        let ffiOrder = (try? CloakFFI.invoke("failover.select_route", params: SelectReq(
            preset: preset.rawValue, profile: profile.rawValue, prompt: nil, localReady: false, readyRoutes: ready.map(\.doorRouteRaw), decisionUrl: nil)) as SelectRes)?.routes.compactMap(PrivateCloudRail.fromDoorRoute) ?? []
        var base = ffiOrder
        if ready.contains(.surplus), !base.contains(.surplus) {
            let idx = preferredOrder(for: preset).prefix { $0 != .surplus }.filter(base.contains).count
            base.insert(.surplus, at: min(idx, base.count))
        }
        if base.isEmpty { base = ready }
        var healthy: [PrivateCloudRail] = [], cooled: [PrivateCloudRail] = [], reasons: [PrivateCloudRail: String] = [:]
        for rail in base where rail.isAllowed(in: profile) && isReady(rail, in: availability) {
            if let cd = health.activeCooldown(for: rail, at: now) { reasons[rail] = cd.kind.reasonLabel; cooled.append(rail) } else { healthy.append(rail) }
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
            return SmartPrivateDecision(preset: preset, rail: primary, ready: true, summary: "\(preset.title): \(primary.title) (\(primary.privacyBadge))\(suffix)", fallbacks: routed.fallbacks)
        }
        let suggested: PrivateCloudRail = profile == .anonCloud ? .zkapi : (preset == .reasoning ? .near : .venice)
        return SmartPrivateDecision(preset: preset, rail: suggested, ready: false,
            summary: profile == .localOnly ? "Cloud routing is off under Local only." : "Add funds or a NEAR API key to use \(preset.shortTitle.lowercased()) cloud routing.")
    }

    private static func isReady(_ rail: PrivateCloudRail, in a: PrivateCloudAvailability) -> Bool {
        switch rail { case .near: a.nearReady; case .venice: a.veniceReady; case .surplus: a.surplusReady; case .boundless: a.boundlessReady; case .zkapi: a.zkapiReady }
    }
}
