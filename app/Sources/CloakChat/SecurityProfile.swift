import Foundation

/// Master app-wide Security & Privacy Profile governing which network modes,
/// Connected Apps rails, Inference Serving modes, and integrations are permitted.
/// Enforced both in UI (disabling disallowed controls) and fail-closed at routing boundaries.
public enum SecurityProfile: String, CaseIterable, Identifiable, Codable, Sendable {
    /// Zero cloud AI traffic: Local AI (built-in + loopback 127.0.0.1 servers),
    /// Local Access, Local Voice, Local CloakDoor ($0), and explicit model/offline-data downloads only.
    case localOnly
    /// Strictly anonymous cloud posture: Local AI + zkAPI Anon Inference ONLY.
    /// Forces Tor, Cover Traffic, and Local Prompt Rewriting ON; blocks account-linked or
    /// single-wallet cloud rails (NEAR, Venice, Boundless) and account-linked Network Serving.
    case anonCloud
    /// Full Private Cloud AI posture: unlocks all local + cloud rails (Local, NEAR TEE,
    /// Venice Base, Boundless Tempo, zkAPI Anon), Connected Apps on all 5 rails, and Inference Serving.
    case privateCloud

    public var id: Self { self }

    public var title: String {
        switch self {
        case .localOnly: "On this Mac only"
        case .anonCloud: "zkAPI only"
        case .privateCloud: "Cloud allowed"
        }
    }

    public var shortTitle: String {
        switch self {
        case .localOnly: "On this Mac only"
        case .anonCloud: "zkAPI only"
        case .privateCloud: "Cloud allowed"
        }
    }

    public var symbol: String {
        switch self {
        case .localOnly: "lock.laptopcomputer"
        case .anonCloud: "theatermasks"
        case .privateCloud: "network"
        }
    }

    public var summary: String {
        switch self {
        case .localOnly:
            "Permission policy: blocks all cloud AI traffic, cloud wallets, and network serving. Only models on this Mac (built-in or 127.0.0.1 local servers), local Connected Apps, and explicit model/data downloads are allowed."
        case .anonCloud:
            "Advanced restriction: allows models on this Mac plus zkAPI only. Requires Tor, Cover Traffic, local prompt rewriting, and an ETH deposit for fresh one-time ZK keys. Blocks account-linked and single-wallet cloud providers and network serving."
        case .privateCloud:
            "Permission policy: allows models on this Mac plus cloud providers (NEAR, Venice, Boundless, zkAPI), Connected Apps on any route, and optional idle serving. Each provider has its own distinct privacy protections and payment method."
        }
    }

    public var allowedItems: [String] {
        switch self {
        case .localOnly:
            [
                "Chat on this Mac (built-in models + 127.0.0.1 local servers)",
                "Connected Apps routed to this Mac ($0) with Privacy Shield",
                "Local Access, Projects, Local Voice, and explicit Model / Offline Data downloads",
            ]
        case .anonCloud:
            [
                "Everything in On this Mac only",
                "zkAPI (fresh one-time ZK keys over Tor + Cover Traffic + local rewriting locked ON)",
                "Connected Apps routed to this Mac ($0) or zkAPI",
            ]
        case .privateCloud:
            [
                "On this Mac and Cloud providers (NEAR, Venice, Boundless, zkAPI) — each keeps its own distinct protections",
                "Connected Apps on every route (local or cloud)",
                "Optional background serving (Serve while idle) and cloud integrations",
            ]
        }
    }

    public var blockedItems: [String] {
        switch self {
        case .localOnly:
            [
                "NEAR, Venice, Boundless, and zkAPI cloud requests",
                "Cloud wallet RPC reads and cloud Connected Apps billing",
                "App-attribution headers, network serving while idle, and cloud integrations",
            ]
        case .anonCloud:
            [
                "Account-linked NEAR and single-wallet Venice / Boundless routes",
                "Direct non-Tor cloud traffic, turning off Cover Traffic, or turning off local rewriting",
                "App-attribution headers (e.g. Boundless User-Agent), account-linked network serving, and non-anonymous integrations",
            ]
        case .privateCloud:
            [
                "No routes blocked — each cloud provider still enforces its own privacy, attestation, and spending rules",
            ]
        }
    }

    // MARK: - Capability Predicates

    /// Whether NEAR AI Gateway (TEE, account API key) is allowed.
    public var allowsNear: Bool { self == .privateCloud }

    /// Whether Token Inference (Venice Base USDC & Boundless Tempo USDC.e) is allowed.
    public var allowsTokenInference: Bool { self == .privateCloud }

    /// Whether zkAPI Anon Inference (Ethereum ETH deposit + one-time ZK keys over Tor) is allowed.
    public var allowsZkAPI: Bool { self == .anonCloud || self == .privateCloud }

    /// Whether any remote cloud chat or cloud wallet network traffic is allowed.
    public var allowsAnyCloud: Bool { self != .localOnly }

    /// Whether account-linked Network Inference Serving (`Network + Local`) is allowed.
    public var allowsNetworkServing: Bool { self == .privateCloud }

    /// Whether Tor routing and Cover Traffic are locked ON for all cloud traffic.
    public var enforcesTorAndCover: Bool { self == .anonCloud }

    /// Whether Local Prompt Rewriting is locked ON for all cloud chat turns.
    public var enforcesPromptRewriting: Bool { self == .anonCloud }

    /// Whether third-party cloud integrations are unlocked.
    public var allowsCloudIntegrations: Bool { self == .privateCloud }

    /// Whether optional Boundless app attribution (`User-Agent: Cloak`) can be opted into.
    /// Hard-blocked in `On this Mac only` and `zkAPI only` to guarantee zero app-level
    /// attribution headers under stricter privacy profiles.
    public var allowsBoundlessAttribution: Bool { self == .privateCloud }

    /// Plain-English refusal reason when an action is blocked by Allowed connections.
    public func refusalMessage(for feature: String) -> String {
        "\(feature) is blocked when Allowed connections is set to \(shortTitle). Change Allowed connections to \(requiredProfile(for: feature).shortTitle) in Settings → General to enable it."
    }

    private func requiredProfile(for feature: String) -> SecurityProfile {
        let lower = feature.lowercased()
        if lower.contains("zkapi") || lower.contains("anon") {
            return .anonCloud
        }
        return .privateCloud
    }
}
