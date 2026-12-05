import Foundation

/// Pure prompt-rewriting mode mirrored from `AppSettings.PromptRewriting` so `FirewallLevel`
/// stays 100% pure, testable, and independent of AppKit/SwiftUI.
public enum FirewallRewriteMode: String, CaseIterable, Equatable, Codable, Sendable {
    case review
    case automatic
    case off
}

/// The three plain-English protection presets selectable in **Firewall**.
public enum FirewallPreset: String, CaseIterable, Identifiable, Codable, Sendable {
    case standard
    case strict
    case paranoid

    public var id: Self { self }

    public var title: String {
        switch self {
        case .standard: "Standard"
        case .strict: "Strict"
        case .paranoid: "Paranoid"
        }
    }

    public var symbol: String {
        switch self {
        case .standard: "shield.lefthalf.filled"
        case .strict: "shield.checkered"
        case .paranoid: "lock.shield.fill"
        }
    }

    public var summary: String {
        switch self {
        case .standard:
            "Blocks secrets, masks personal details and caps daily spend. Local and NEAR AI stay fast."
        case .strict:
            "Sends cloud requests through Tor, requires signed NEAR AI replies and rewrites prompts on this Mac."
        case .paranoid:
            "Allows only Local and Anon Inference, with Tor, cover traffic and Clipboard Guard on."
        }
    }

    public var bullets: [String] {
        switch self {
        case .standard:
            [
                "Blocks secrets and shows an alert",
                "Masks personal details and private words; daily spend cap on",
                "Local and NEAR AI connect directly; Boundless and Venice use Tor",
            ]
        case .strict:
            [
                "Everything in Standard, plus Tor for NEAR AI, Boundless and Venice",
                "Blocks NEAR AI replies without a valid signature",
                "Rewrites prompts on this Mac before they leave",
            ]
        case .paranoid:
            [
                "Everything in Strict, plus cover traffic and Clipboard Guard",
                "Moves All modes to Anon only; Local only stays as it is",
                "New tool connections start read-only",
            ]
        }
    }
}

/// Active protection posture shown in Settings (`Standard`, `Strict`, `Paranoid`, or `Custom`).
public enum FirewallLevel: String, CaseIterable, Identifiable, Codable, Sendable {
    case standard
    case strict
    case paranoid
    case custom

    public var id: Self { self }

    public var preset: FirewallPreset? {
        switch self {
        case .standard: .standard
        case .strict: .strict
        case .paranoid: .paranoid
        case .custom: nil
        }
    }

    public var title: String {
        switch self {
        case .standard: "Standard"
        case .strict: "Strict"
        case .paranoid: "Paranoid"
        case .custom: "Custom"
        }
    }

    public var symbol: String {
        switch self {
        case .standard: "shield.lefthalf.filled"
        case .strict: "shield.checkered"
        case .paranoid: "lock.shield.fill"
        case .custom: "slider.horizontal.3"
        }
    }

    public var summary: String {
        switch self {
        case .standard: FirewallPreset.standard.summary
        case .strict: FirewallPreset.strict.summary
        case .paranoid: FirewallPreset.paranoid.summary
        case .custom: "Your own mix of rules. Pick a preset above or change single rules in Firewall Rules."
        }
    }

    /// Whether MCP Privacy Firewall CLI snippets should include `--read-only` by default.
    public var mcpDefaultReadOnly: Bool {
        self == .paranoid
    }

    /// Deterministically detects which preset matches `snapshot`, returning `.custom` whenever
    /// any underlying safety, transport, or spend rule diverges.
    public static func detect(from snapshot: FirewallSettingsSnapshot) -> FirewallLevel {
        guard snapshot.blockSecrets,
              snapshot.tripwireHUD,
              snapshot.maskEntities,
              snapshot.neuralPIIFailurePolicyIsBlock,
              snapshot.spendGuardEnabled,
              snapshot.tokenTor,
              snapshot.cover,
              !snapshot.boundlessAttribution
        else {
            return .custom
        }

        if snapshot.nearTor,
           snapshot.nearRequireSignature,
           snapshot.rewriteMode == .automatic,
           snapshot.clipboardSecretGuard,
           snapshot.securityProfile != .privateCloud
        {
            return .paranoid
        }

        if snapshot.nearTor,
           snapshot.nearRequireSignature,
           snapshot.rewriteMode == .automatic,
           !snapshot.clipboardSecretGuard
        {
            return .strict
        }

        if !snapshot.nearTor,
           !snapshot.nearRequireSignature,
           snapshot.rewriteMode == .review,
           !snapshot.clipboardSecretGuard
        {
            return .standard
        }

        return .custom
    }

    /// Computes the exact settings snapshot produced by selecting `preset`.
    ///
    /// Security monotonicity invariant:
    /// - Never silently widens `SecurityProfile` (e.g., `.localOnly` stays `.localOnly` under every preset,
    ///   and `.anonCloud` stays `.anonCloud` under `.standard` and `.strict`).
    /// - `.paranoid` tightens `.privateCloud` -> `.anonCloud` (`Anon only`).
    public static func applying(
        _ preset: FirewallPreset,
        to current: FirewallSettingsSnapshot
    ) -> FirewallSettingsSnapshot {
        switch preset {
        case .standard:
            return FirewallSettingsSnapshot(
                securityProfile: current.securityProfile,
                blockSecrets: true,
                tripwireHUD: true,
                maskEntities: true,
                neuralPIIFailurePolicyIsBlock: true,
                spendGuardEnabled: true,
                rewriteMode: .review,
                tokenTor: true,
                nearTor: false,
                nearRequireSignature: false,
                cover: true,
                clipboardSecretGuard: false,
                boundlessAttribution: false
            )
        case .strict:
            return FirewallSettingsSnapshot(
                securityProfile: current.securityProfile,
                blockSecrets: true,
                tripwireHUD: true,
                maskEntities: true,
                neuralPIIFailurePolicyIsBlock: true,
                spendGuardEnabled: true,
                rewriteMode: .automatic,
                tokenTor: true,
                nearTor: true,
                nearRequireSignature: true,
                cover: true,
                clipboardSecretGuard: false,
                boundlessAttribution: false
            )
        case .paranoid:
            let nextProfile: SecurityProfile = current.securityProfile == .privateCloud ? .anonCloud : current.securityProfile
            return FirewallSettingsSnapshot(
                securityProfile: nextProfile,
                blockSecrets: true,
                tripwireHUD: true,
                maskEntities: true,
                neuralPIIFailurePolicyIsBlock: true,
                spendGuardEnabled: true,
                rewriteMode: .automatic,
                tokenTor: true,
                nearTor: true,
                nearRequireSignature: true,
                cover: true,
                clipboardSecretGuard: true,
                boundlessAttribution: false
            )
        }
    }

    /// Plain-English chips explaining why a customized configuration diverges from the standard presets.
    public static func customHighlights(from snapshot: FirewallSettingsSnapshot) -> [String] {
        var notes: [String] = []
        if !snapshot.blockSecrets { notes.append("Secret blocking off") }
        else if !snapshot.tripwireHUD { notes.append("Secret alert off") }
        if !snapshot.maskEntities { notes.append("Personal detail masking off") }
        if !snapshot.neuralPIIFailurePolicyIsBlock { notes.append("Basic checks on failure") }
        if !snapshot.spendGuardEnabled { notes.append("Spend cap off") }
        if !snapshot.tokenTor { notes.append("Direct HTTPS (no Tor) on Boundless/Venice") }
        if !snapshot.cover { notes.append("Cover traffic off") }
        if snapshot.boundlessAttribution { notes.append("Boundless app header on") }
        if snapshot.rewriteMode == .off { notes.append("Prompt rewriting off") }
        if snapshot.clipboardSecretGuard && snapshot.securityProfile == .privateCloud {
            notes.append("Clipboard Guard on")
        }
        if snapshot.nearTor != snapshot.nearRequireSignature {
            notes.append(snapshot.nearTor ? "NEAR Tor on" : "NEAR signatures required")
        }
        return notes
    }
}

/// Pure snapshot of every underlying toggle governed by `FirewallLevel`.
public struct FirewallSettingsSnapshot: Equatable, Sendable {
    public var securityProfile: SecurityProfile
    public var blockSecrets: Bool
    public var tripwireHUD: Bool
    public var maskEntities: Bool
    public var neuralPIIFailurePolicyIsBlock: Bool
    public var spendGuardEnabled: Bool
    public var rewriteMode: FirewallRewriteMode
    public var tokenTor: Bool
    public var nearTor: Bool
    public var nearRequireSignature: Bool
    public var cover: Bool
    public var clipboardSecretGuard: Bool
    public var boundlessAttribution: Bool

    /// Matches a brand-new Cloak installation's `AppSettings` defaults verbatim (detects as `.standard`).
    public static let freshDefaults = FirewallSettingsSnapshot(
        securityProfile: .privateCloud,
        blockSecrets: true,
        tripwireHUD: true,
        maskEntities: true,
        neuralPIIFailurePolicyIsBlock: true,
        spendGuardEnabled: true,
        rewriteMode: .review,
        tokenTor: true,
        nearTor: false,
        nearRequireSignature: false,
        cover: true,
        clipboardSecretGuard: false,
        boundlessAttribution: false
    )

    public init(
        securityProfile: SecurityProfile,
        blockSecrets: Bool,
        tripwireHUD: Bool,
        maskEntities: Bool,
        neuralPIIFailurePolicyIsBlock: Bool,
        spendGuardEnabled: Bool,
        rewriteMode: FirewallRewriteMode,
        tokenTor: Bool,
        nearTor: Bool,
        nearRequireSignature: Bool,
        cover: Bool,
        clipboardSecretGuard: Bool,
        boundlessAttribution: Bool
    ) {
        self.securityProfile = securityProfile
        self.blockSecrets = blockSecrets
        self.tripwireHUD = tripwireHUD
        self.maskEntities = maskEntities
        self.neuralPIIFailurePolicyIsBlock = neuralPIIFailurePolicyIsBlock
        self.spendGuardEnabled = spendGuardEnabled
        self.rewriteMode = rewriteMode
        self.tokenTor = tokenTor
        self.nearTor = nearTor
        self.nearRequireSignature = nearRequireSignature
        self.cover = cover
        self.clipboardSecretGuard = clipboardSecretGuard
        self.boundlessAttribution = boundlessAttribution
    }
}
