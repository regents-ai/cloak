import CloakFFI
import Foundation

public enum FirewallRewriteMode: String, CaseIterable, Equatable, Codable, Sendable {
    case review, automatic, off
}

public enum FirewallPreset: String, CaseIterable, Identifiable, Codable, Sendable {
    case standard, strict, paranoid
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
        case .standard: "Blocks secrets, masks personal details and caps daily spend. Local and NEAR AI stay fast."
        case .strict: "Sends cloud requests through Tor, requires signed NEAR AI replies and rewrites prompts on this Mac."
        case .paranoid: "Allows only Local and Anon Inference, with Tor, cover traffic and Clipboard Guard on."
        }
    }

    public var bullets: [String] {
        switch self {
        case .standard:
            [
                "Blocks secrets and shows an alert",
                "Masks personal details and private words; daily spend cap on",
                "Local and NEAR AI connect directly; Tor-routed cloud providers use Tor",
            ]
        case .strict:
            [
                "Everything in Standard, plus Tor for NEAR AI and cloud providers",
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

/// Active protection posture (`Standard`, `Strict`, `Paranoid`, or `Custom`) backed by `cloak-core::firewall`.
public enum FirewallLevel: String, CaseIterable, Identifiable, Codable, Sendable {
    case standard, strict, paranoid, custom
    public var id: Self { self }

    public var preset: FirewallPreset? {
        switch self {
        case .standard: .standard
        case .strict: .strict
        case .paranoid: .paranoid
        case .custom: nil
        }
    }

    public var title: String { preset?.title ?? "Custom" }
    public var symbol: String { preset?.symbol ?? "slider.horizontal.3" }
    public var summary: String {
        preset?.summary ?? "Your own mix of rules. Pick a preset above or change single rules in Firewall Rules."
    }
    public var mcpDefaultReadOnly: Bool { self == .paranoid }

    private struct SnapshotReq: Encodable { let snapshot: FirewallSettingsSnapshot }
    private struct ApplyReq: Encodable { let preset: FirewallPreset; let current: FirewallSettingsSnapshot }

    public static func detect(from snapshot: FirewallSettingsSnapshot) -> FirewallLevel {
        (try? CloakFFI.invoke("firewall.detect_level", params: SnapshotReq(snapshot: snapshot))) ?? .custom
    }

    public static func applying(_ preset: FirewallPreset, to current: FirewallSettingsSnapshot) -> FirewallSettingsSnapshot {
        (try? CloakFFI.invoke("firewall.apply_preset", params: ApplyReq(preset: preset, current: current))) ?? current
    }

    public static func customHighlights(from snapshot: FirewallSettingsSnapshot) -> [String] {
        (try? CloakFFI.invoke("firewall.custom_highlights", params: SnapshotReq(snapshot: snapshot))) ?? []
    }
}

public struct FirewallSettingsSnapshot: Equatable, Codable, Sendable {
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

    enum CodingKeys: String, CodingKey {
        case securityProfile, blockSecrets, maskEntities, spendGuardEnabled, rewriteMode
        case tokenTor, nearTor, nearRequireSignature, cover, clipboardSecretGuard, boundlessAttribution
        case tripwireHUD = "tripwireHud"
        case neuralPIIFailurePolicyIsBlock = "neuralPiiFailurePolicyIsBlock"
    }

    public static let freshDefaults = FirewallSettingsSnapshot(
        securityProfile: .privateCloud, blockSecrets: true, tripwireHUD: true, maskEntities: true,
        neuralPIIFailurePolicyIsBlock: true, spendGuardEnabled: true, rewriteMode: .review,
        tokenTor: true, nearTor: false, nearRequireSignature: false, cover: true,
        clipboardSecretGuard: false, boundlessAttribution: false
    )

    public init(
        securityProfile: SecurityProfile, blockSecrets: Bool, tripwireHUD: Bool, maskEntities: Bool,
        neuralPIIFailurePolicyIsBlock: Bool, spendGuardEnabled: Bool, rewriteMode: FirewallRewriteMode,
        tokenTor: Bool, nearTor: Bool, nearRequireSignature: Bool, cover: Bool,
        clipboardSecretGuard: Bool, boundlessAttribution: Bool
    ) {
        self.securityProfile = securityProfile; self.blockSecrets = blockSecrets; self.tripwireHUD = tripwireHUD
        self.maskEntities = maskEntities; self.neuralPIIFailurePolicyIsBlock = neuralPIIFailurePolicyIsBlock
        self.spendGuardEnabled = spendGuardEnabled; self.rewriteMode = rewriteMode; self.tokenTor = tokenTor
        self.nearTor = nearTor; self.nearRequireSignature = nearRequireSignature; self.cover = cover
        self.clipboardSecretGuard = clipboardSecretGuard; self.boundlessAttribution = boundlessAttribution
    }
}
