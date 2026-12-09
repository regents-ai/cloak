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

public enum ChatGuaranteePosture {
    public struct Local: Equatable, Sendable { public let summaryText: String, rowTitle: String, rowState: String, rowDetail: String, isExternal: Bool }
    public struct TokenAccount: Equatable, Sendable { public let state: String, detail: String, usesProviderAccount: Bool }
    public static func local(externalServerName: String?, externalHost: String? = nil) -> Local {
        guard let name = externalServerName?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty else {
            return Local(summaryText: "Fully local", rowTitle: "Network", rowState: "None", rowDetail: "Runs on this Mac with zero network calls, zero account, and zero cost.", isExternal: false)
        }
        return Local(summaryText: "External local server", rowTitle: "Server", rowState: "External local", rowDetail: "Prompts go to \(name) on this Mac (\(externalHost ?? "127.0.0.1")). Cloak cannot verify whether \(name) or its tools forward requests off this Mac.", isExternal: true)
    }
    public static func tokenAccount(isVenice: Bool, venicePays: VeniceChat.Pays, isSurplus: Bool, surplusPays: SurplusChat.Pays) -> TokenAccount {
        if isVenice, venicePays == .key { return TokenAccount(state: "Venice key", detail: "Prompts are billed to your Venice API key account (DIEM / credits) and can be linked to that account.", usesProviderAccount: true) }
        if isSurplus, surplusPays == .key { return TokenAccount(state: "Surplus key", detail: "Prompts are billed to your Surplus API key account and can be linked to that account.", usesProviderAccount: true) }
        return TokenAccount(state: "None", detail: "Paid per prompt from a dedicated wallet on this Mac, with no provider account or credit card.", usesProviderAccount: false)
    }
}
