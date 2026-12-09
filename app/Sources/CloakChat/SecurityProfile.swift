import Foundation

public enum SecurityProfile: String, CaseIterable, Identifiable, Codable, Sendable {
    case localOnly, anonCloud, privateCloud
    public var id: Self { self }

    public var title: String {
        switch self { case .localOnly: "Local only"; case .anonCloud: "Anon only"; case .privateCloud: "All modes" }
    }

    public var updatesPausedTitle: String {
        switch self {
        case .localOnly: "Updates paused in Local-only Mode"
        case .anonCloud: "Updates paused in Anon-only mode"
        case .privateCloud: "Updates paused"
        }
    }

    public var symbol: String {
        switch self { case .localOnly: "lock.laptopcomputer"; case .anonCloud: "theatermasks"; case .privateCloud: "network" }
    }

    public var summary: String {
        switch self {
        case .localOnly: "Only models on this Mac answer. No AI request leaves it."
        case .anonCloud: "Local, plus Anon Inference over Tor, with cover traffic and rewriting always on."
        case .privateCloud: "Every mode. Each cloud provider keeps its own protections and payment."
        }
    }

    public var allowedItems: [String] {
        switch self {
        case .localOnly: [
            "Chat on this Mac, with built-in models or your own local servers",
            "Connected Apps answered on this Mac, free, with the Firewall",
            "Local Access, Projects, voice, and model or offline data downloads you start",
        ]
        case .anonCloud: [
            "Everything in Local only",
            "Anon Inference, with fresh one-time keys over Tor; cover traffic and rewriting stay on",
            "Connected Apps answered on this Mac or by Anon Inference",
        ]
        case .privateCloud: [
            "Local, NEAR AI, Private Cloud and Anon Inference, each with its own protections",
            "Connected Apps on every route",
            "Optional Darkbloom Earn and cloud integrations",
        ]
        }
    }

    public var blockedItems: [String] {
        switch self {
        case .localOnly: [
            "NEAR, Venice, Boundless, Prime Inference, OpenRouter, Engy, DeepInfra, AkashML, Chutes, and Anon Inference requests",
            "Cloud wallet balance reads and cloud billing for Connected Apps",
            "App name headers, serving while idle, and cloud integrations",
        ]
        case .anonCloud: [
            "NEAR, Venice, Boundless, Prime Inference, OpenRouter, Engy, DeepInfra, AkashML, and Chutes (account- or wallet-linked)",
            "Cloud traffic outside Tor, and turning off cover traffic or rewriting",
            "App name headers, account-linked serving, and integrations that are not anonymous",
        ]
        case .privateCloud: [
            "Nothing: each cloud provider still applies its own privacy, checks and spending rules",
        ]
        }
    }

    public var allowsNear: Bool { self == .privateCloud }
    public var allowsTokenInference: Bool { self == .privateCloud }
    public var allowsZkAPI: Bool { self == .anonCloud || self == .privateCloud }
    public var allowsAnyCloud: Bool { self != .localOnly }
    public var allowsNetworkServing: Bool { self == .privateCloud }
    public var enforcesTorAndCover: Bool { self == .anonCloud }
    public var enforcesPromptRewriting: Bool { self == .anonCloud }
    public var allowsCloudIntegrations: Bool { self == .privateCloud }
    public var allowsBoundlessAttribution: Bool { self == .privateCloud }

    public func refusalMessage(for feature: String) -> String {
        let req: SecurityProfile = feature.lowercased().contains("anon") ? .anonCloud : .privateCloud
        return "\(feature) is off under \(title). Choose \(req.title) in Settings → General → Connections."
    }
}
