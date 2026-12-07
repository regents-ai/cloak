#if CLOAK_SHIELDED_WALLET_DEV || DEBUG
import Foundation

// MARK: - Dev-Only Privacy Pools v2 Surface (0 Production Symbols/Artifacts)

/// Supported Privacy Pools v2 EVM chain IDs verified against live on-chain deployments.
public enum PrivacyPoolsChainID: UInt64, Codable, CaseIterable, Sendable {
    case sepolia = 11_155_111
    case base = 8_453
    case ethereum = 1

    public var isMainnet: Bool {
        self != .sepolia
    }

    /// Trusted-setup ceremony tier verified live via `eth_call verifyProof`:
    /// - Sepolia uses `@0xbow/privacy-pools-v2-sdk@1.0.0` staging ceremony (`0x6b780f56...`).
    /// - Base & Ethereum use `@0xbow/privacy-pools-v2-sdk@1.1.0` production ceremony (`0x4553d31b...`).
    public var ceremonyTier: PrivacyPoolsCeremonyTier {
        switch self {
        case .sepolia:
            return .sepoliaStaging
        case .base, .ethereum:
            return .production
        }
    }
}

public enum PrivacyPoolsCeremonyTier: String, Codable, Equatable, Sendable {
    case sepoliaStaging = "sepolia_staging"
    case production = "production"
}

public enum PrivacyPoolsNoteStatus: String, Codable, Equatable, Sendable {
    /// Deposited on-chain; awaiting bulk ASP inclusion. NEVER spendable privately.
    case aspScreeningPending = "asp_screening_pending"
    /// Verified in bulk ASP leaves matching `ASPRegistry.latestASPRoot()`.
    case aspApprovedSpendable = "asp_approved_spendable"
    case inFlight = "in_flight"
    case spent = "spent"
    case ragequitExited = "ragequit_exited"
}

public enum PrivacyPoolsOperationKind: String, Codable, Equatable, Sendable {
    case deposit = "deposit"
    case privateTransfer = "private_transfer"
    case relayedWithdraw = "relayed_withdraw"
    case ragequitPublicExit = "ragequit_public_exit"
}

/// Honest disclosures required across all dev-gated Privacy Pools v2 UX surfaces.
public enum PrivacyPoolsDisclosure {
    public static let custodyModel = "host_enforced_per_op_with_volatile_worker_keys"

    public static let custodySummary =
        "Host-enforced per-operation authorization with volatile worker RAM keys: Cloak requires Touch ID / device authentication before each operation while a zero-network, read-only sandboxed worker holds EIP-712-derived protocol keys strictly in volatile memory until lock or teardown."

    public static let aspPendingNotice =
        "Deposits enter ASP Screening Pending and are not spendable privately until bulk ASP association-set sync verifies inclusion against ASPRegistry.latestASPRoot()."

    public static let ragequitPrivacyWarning =
        "PUBLIC EXIT WARNING: Ragequit publicly links this exit directly to your original deposit address on-chain. Cloak never triggers Ragequit automatically; proceed only if you explicitly choose public recovery."

    public static let basePpUsdcWithdrawSelector = "0x23b370bb"
    public static let basePpUsdcDepositSelector = "0xc63148e8"
    public static let basePpUsdcRouterAddress = "0xaaE55aFcF94c1604C5713CD19510c5140e8Afa0e"
    public static let basePpUsdcShareAddress = "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094"
}

/// Wire contract matching `cloak-wallet` `privacyPoolsRoutes` JSON-RPC reply.
public struct PrivacyPoolsRoutesReply: Codable, Equatable, Sendable {
    public let chainId: UInt64
    public let chainName: String
    public let ceremonyTier: PrivacyPoolsCeremonyTier
    public let poolVault: String
    public let entrypoint: String
    public let privacyPoolRelay: String
    public let swapsSupported: Bool
    public let ppRouterWithdrawSelector: String
    public let ppRouterDepositSelector: String
}

/// Pre-flight client-side policy evaluator mirroring Rust `SandboxedPrivacyPoolsBackend`
/// and `formal/models/PrivacyPoolsV2Lifecycle.tla`.
public struct PrivacyPoolsPreflightDecision: Equatable, Sendable {
    public let isAllowed: Bool
    public let blockCode: String?
    public let requiredDisclosure: String?
}

public enum PrivacyPoolsClientPolicy {
    public static func evaluate(
        chain: PrivacyPoolsChainID,
        kind: PrivacyPoolsOperationKind,
        noteStatus: PrivacyPoolsNoteStatus?,
        artifactsPrewarmed: Bool,
        stateSynced: Bool,
        explicitUserRagequitInitiated: Bool,
        allowMainnetExecution: Bool = false
    ) -> PrivacyPoolsPreflightDecision {
        if chain.isMainnet && !allowMainnetExecution {
            return PrivacyPoolsPreflightDecision(
                isAllowed: false,
                blockCode: "pp_mainnet_locked",
                requiredDisclosure: nil
            )
        }
        if !artifactsPrewarmed || !stateSynced {
            return PrivacyPoolsPreflightDecision(
                isAllowed: false,
                blockCode: "pp_prepare_prewarm_required",
                requiredDisclosure: nil
            )
        }
        switch kind {
        case .deposit:
            return PrivacyPoolsPreflightDecision(
                isAllowed: true,
                blockCode: nil,
                requiredDisclosure: PrivacyPoolsDisclosure.aspPendingNotice
            )
        case .privateTransfer, .relayedWithdraw:
            guard noteStatus == .aspApprovedSpendable else {
                return PrivacyPoolsPreflightDecision(
                    isAllowed: false,
                    blockCode: "pp_note_asp_pending",
                    requiredDisclosure: PrivacyPoolsDisclosure.aspPendingNotice
                )
            }
            return PrivacyPoolsPreflightDecision(
                isAllowed: true,
                blockCode: nil,
                requiredDisclosure: PrivacyPoolsDisclosure.custodySummary
            )
        case .ragequitPublicExit:
            guard explicitUserRagequitInitiated else {
                return PrivacyPoolsPreflightDecision(
                    isAllowed: false,
                    blockCode: "pp_ragequit_explicit_required",
                    requiredDisclosure: PrivacyPoolsDisclosure.ragequitPrivacyWarning
                )
            }
            return PrivacyPoolsPreflightDecision(
                isAllowed: true,
                blockCode: nil,
                requiredDisclosure: PrivacyPoolsDisclosure.ragequitPrivacyWarning
            )
        }
    }
}
#endif
