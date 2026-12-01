import Foundation

/// Pure prompt-rewriting mode mirrored from `AppSettings.PromptRewriting` so `FirewallLevel`
/// stays 100% pure, testable, and independent of AppKit/SwiftUI.
public enum FirewallRewriteMode: String, CaseIterable, Equatable, Codable, Sendable {
    case review
    case automatic
    case off
}

/// The three plain-English protection presets selectable in **Cloak Firewall**.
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
            "Blocks secrets, replaces personal details, and caps daily spend — stays fast on Local and NEAR."
        case .strict:
            "Also routes every cloud rail (including NEAR) through Tor, requires NEAR response signatures, and auto-rewrites wording."
        case .paranoid:
            "Maximum anonymity: locks cloud access to zkAPI only (or Local Mac only), turns on Tor, cover traffic, clipboard guard, and read-only MCP defaults."
        }
    }

    public var bullets: [String] {
        switch self {
        case .standard:
            [
                "Secret blocking + interactive alert banner ON",
                "Personal details & private words masked; daily spend cap ON",
                "Local & NEAR stay fast (direct); Boundless & Venice use Tor",
            ]
        case .strict:
            [
                "Everything in Standard + Tor forced on NEAR, Boundless & Venice",
                "NEAR Ed25519 response signatures required (fail-closed)",
                "Automatic local prompt rewriting ON (plus Neural PII if downloaded)",
            ]
        case .paranoid:
            [
                "Everything in Strict + Cover Traffic & Clipboard Secret Guard ON",
                "Locks cloud access to zkAPI only (keeps Local Mac only untouched)",
                "Defaults MCP Privacy Firewall snippets to --read-only",
            ]
        }
    }
}

/// Active protection posture shown in Cloak Settings (`Standard`, `Strict`, `Paranoid`, or `Custom`).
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
        case .custom: "Custom mix of firewall rules — pick a preset above or review individual toggles below."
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
    /// - `.paranoid` tightens `.privateCloud` -> `.anonCloud` (`zkAPI only`).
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
        else if !snapshot.tripwireHUD { notes.append("Tripwire banner off") }
        if !snapshot.maskEntities { notes.append("Personal detail masking off") }
        if !snapshot.neuralPIIFailurePolicyIsBlock { notes.append("Degraded regex-only fallback") }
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
