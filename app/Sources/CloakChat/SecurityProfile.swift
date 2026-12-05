import Foundation

/// Master app-wide Security & Privacy Profile governing which network modes,
/// Connected Apps rails, Darkbloom Earn modes, and integrations are permitted.
/// Enforced both in UI (disabling disallowed controls) and fail-closed at routing boundaries.
public enum SecurityProfile: String, CaseIterable, Identifiable, Codable, Sendable {
    /// Zero cloud AI traffic: Local (built-in models + server apps on this Mac),
    /// Local Access, Local Voice, Local CloakDoor ($0), and explicit model/offline-data downloads only.
    case localOnly
    /// Strictly anonymous cloud posture: Local + Anon Inference ONLY.
    /// Forces Tor, Cover Traffic, and Local Prompt Rewriting ON; blocks account-linked or
    /// single-wallet cloud rails (NEAR, Venice, Boundless) and account-linked Network Serving.
    case anonCloud
    /// Every mode: unlocks all local + cloud rails (Local, NEAR AI,
    /// Venice Base, Boundless Tempo, Anon Inference), Connected Apps on all 5 rails, and Darkbloom Earn.
    case privateCloud

    public var id: Self { self }

    public var title: String {
        switch self {
        case .localOnly: "Local only"
        case .anonCloud: "Anon only"
        case .privateCloud: "All modes"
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
            "Only models on this Mac answer. No AI request leaves it."
        case .anonCloud:
            "Local, plus Anon Inference over Tor, with cover traffic and rewriting always on."
        case .privateCloud:
            "Every mode. Each cloud provider keeps its own protections and payment."
        }
    }

    public var allowedItems: [String] {
        switch self {
        case .localOnly:
            [
                "Chat on this Mac, with built-in models or your own local servers",
                "Connected Apps answered on this Mac, free, with the Firewall",
                "Local Access, Projects, voice, and model or offline data downloads you start",
            ]
        case .anonCloud:
            [
                "Everything in Local only",
                "Anon Inference, with fresh one-time keys over Tor; cover traffic and rewriting stay on",
                "Connected Apps answered on this Mac or by Anon Inference",
            ]
        case .privateCloud:
            [
                "Local, NEAR AI, Private Cloud and Anon Inference, each with its own protections",
                "Connected Apps on every route",
                "Optional Darkbloom Earn and cloud integrations",
            ]
        }
    }

    public var blockedItems: [String] {
        switch self {
        case .localOnly:
            [
                "NEAR, Venice, Boundless and Anon Inference requests",
                "Cloud wallet balance reads and cloud billing for Connected Apps",
                "App name headers, serving while idle, and cloud integrations",
            ]
        case .anonCloud:
            [
                "NEAR, Venice and Boundless, which tie requests to an account or one wallet",
                "Cloud traffic outside Tor, and turning off cover traffic or rewriting",
                "App name headers, account-linked serving, and integrations that are not anonymous",
            ]
        case .privateCloud:
            [
                "Nothing: each cloud provider still applies its own privacy, checks and spending rules",
            ]
        }
    }

    // MARK: - Capability Predicates

    /// Whether NEAR AI (hardware-attested, account API key) is allowed.
    public var allowsNear: Bool { self == .privateCloud }

    /// Whether Private Cloud (Venice Base USDC & Boundless Tempo USDC.e) is allowed.
    public var allowsTokenInference: Bool { self == .privateCloud }

    /// Whether Anon Inference (zkAPI: Ethereum ETH deposit + one-time ZK keys over Tor) is allowed.
    public var allowsZkAPI: Bool { self == .anonCloud || self == .privateCloud }

    /// Whether any remote cloud chat or cloud wallet network traffic is allowed.
    public var allowsAnyCloud: Bool { self != .localOnly }

    /// Whether account-linked Darkbloom Earn network serving (`Earn`) is allowed.
    public var allowsNetworkServing: Bool { self == .privateCloud }

    /// Whether Tor routing and Cover Traffic are locked ON for all cloud traffic.
    public var enforcesTorAndCover: Bool { self == .anonCloud }

    /// Whether Local Prompt Rewriting is locked ON for all cloud chat turns.
    public var enforcesPromptRewriting: Bool { self == .anonCloud }

    /// Whether third-party cloud integrations are unlocked.
    public var allowsCloudIntegrations: Bool { self == .privateCloud }

    /// Whether optional Boundless app attribution (`User-Agent: Cloak`) can be opted into.
    /// Hard-blocked in `Local only` and `Anon only` to guarantee zero app-level
    /// attribution headers under stricter privacy profiles.
    public var allowsBoundlessAttribution: Bool { self == .privateCloud }

    /// Plain-English refusal reason when an action is blocked by Connections.
    public func refusalMessage(for feature: String) -> String {
        "\(feature) is off under \(title). Choose \(requiredProfile(for: feature).title) in Settings → General → Connections."
    }

    private func requiredProfile(for feature: String) -> SecurityProfile {
        feature.lowercased().contains("anon") ? .anonCloud : .privateCloud
    }
}
