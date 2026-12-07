#if CLOAK_SHIELDED_WALLET_DEV || DEBUG
import Foundation

public enum PrivacyPoolsChainID: UInt64, Codable, CaseIterable, Sendable {
    case sepolia = 11_155_111, base = 8_453, ethereum = 1
    public var isMainnet: Bool { self != .sepolia }
    public var ceremonyTier: PrivacyPoolsCeremonyTier { self == .sepolia ? .sepoliaStaging : .production }
}

public enum PrivacyPoolsCeremonyTier: String, Codable, Equatable, Sendable {
    case sepoliaStaging = "sepolia_staging", production = "production"
}

public enum PrivacyPoolsNoteStatus: String, Codable, Equatable, Sendable {
    case aspScreeningPending = "asp_screening_pending", aspApprovedSpendable = "asp_approved_spendable"
    case inFlight = "in_flight", spent = "spent", ragequitExited = "ragequit_exited"
}

public enum PrivacyPoolsOperationKind: String, Codable, Equatable, Sendable {
    case deposit = "deposit", privateTransfer = "private_transfer"
    case relayedWithdraw = "relayed_withdraw", ragequitPublicExit = "ragequit_public_exit"
}

public enum PrivacyPoolsDisclosure {
    public static let custodyModel = "host_enforced_per_op_with_volatile_worker_keys"
    public static let custodySummary = "Host-enforced per-operation authorization with volatile worker RAM keys: Cloak requires Touch ID / device authentication before each operation while a zero-network, read-only sandboxed worker holds EIP-712-derived protocol keys strictly in volatile memory until lock or teardown."
    public static let aspPendingNotice = "Deposits enter ASP Screening Pending and are not spendable privately until bulk ASP association-set sync verifies inclusion against ASPRegistry.latestASPRoot()."
    public static let ragequitPrivacyWarning = "PUBLIC EXIT WARNING: Ragequit publicly links this exit directly to your original deposit address on-chain. Cloak never triggers Ragequit automatically; proceed only if you explicitly choose public recovery."
    public static let basePpUsdcWithdrawSelector = "0x23b370bb"
    public static let basePpUsdcDepositSelector = "0xc63148e8"
    public static let basePpUsdcRouterAddress = "0xaaE55aFcF94c1604C5713CD19510c5140e8Afa0e"
    public static let basePpUsdcShareAddress = "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094"
}

public struct PrivacyPoolsRoutesReply: Codable, Equatable, Sendable {
    public let chainId: UInt64
    public let chainName: String
    public let ceremonyTier: PrivacyPoolsCeremonyTier
    public let poolVault, entrypoint, privacyPoolRelay: String
    public let swapsSupported: Bool
    public let ppRouterWithdrawSelector, ppRouterDepositSelector: String
}

public struct PrivacyPoolsPreflightDecision: Equatable, Sendable {
    public let isAllowed: Bool
    public let blockCode, requiredDisclosure: String?
}

public enum PrivacyPoolsClientPolicy {
    public static func evaluate(
        chain: PrivacyPoolsChainID, kind: PrivacyPoolsOperationKind, noteStatus: PrivacyPoolsNoteStatus?,
        artifactsPrewarmed: Bool, stateSynced: Bool, explicitUserRagequitInitiated: Bool, allowMainnetExecution: Bool = false
    ) -> PrivacyPoolsPreflightDecision {
        if chain.isMainnet && !allowMainnetExecution { return .init(isAllowed: false, blockCode: "pp_mainnet_locked", requiredDisclosure: nil) }
        if !artifactsPrewarmed || !stateSynced { return .init(isAllowed: false, blockCode: "pp_prepare_prewarm_required", requiredDisclosure: nil) }
        switch kind {
        case .deposit:
            return .init(isAllowed: true, blockCode: nil, requiredDisclosure: PrivacyPoolsDisclosure.aspPendingNotice)
        case .privateTransfer, .relayedWithdraw:
            guard noteStatus == .aspApprovedSpendable else {
                return .init(isAllowed: false, blockCode: "pp_note_asp_pending", requiredDisclosure: PrivacyPoolsDisclosure.aspPendingNotice)
            }
            return .init(isAllowed: true, blockCode: nil, requiredDisclosure: PrivacyPoolsDisclosure.custodySummary)
        case .ragequitPublicExit:
            guard explicitUserRagequitInitiated else {
                return .init(isAllowed: false, blockCode: "pp_ragequit_explicit_required", requiredDisclosure: PrivacyPoolsDisclosure.ragequitPrivacyWarning)
            }
            return .init(isAllowed: true, blockCode: nil, requiredDisclosure: PrivacyPoolsDisclosure.ragequitPrivacyWarning)
        }
    }
}

public enum PrivacyPoolsX402Scheme: String, Codable, Equatable, Sendable {
    case exactEip3009 = "exact_eip3009", uptoPermit2 = "upto_permit2"
}

public enum PrivacyPoolsPhase2Target: String, Codable, Equatable, Sendable {
    case veniceBaseUsdc = "venice_base_usdc", surplusBaseUsdc = "surplus_base_usdc"
}

public struct PrivacyPoolsPhase2HandoffModel: Codable, Equatable, Sendable {
    public let opId: String
    public let chainId: UInt64
    public let ceremonyTier: PrivacyPoolsCeremonyTier
    public let target: PrivacyPoolsPhase2Target
    public let scheme: PrivacyPoolsX402Scheme
    public let ppRouterAddress, ppRouterWithdrawSelector, freshEphemeralAddress: String
    public let ephemeralIndex: UInt32
    public let payToAddress: String
    public let expectedUnderlyingMicroUsdc, minUnderlyingOutMicroUsdc, x402AmountMicroUsdc, maxTurnCapMicroUsdc, timeoutSeconds: UInt64
    public let requiresEphemeralEth: Bool
    public let planSha256, honestScopeNote: String
}

public enum PrivacyPoolsPhase2Policy {
    public static func evaluateHandoff(
        plan: PrivacyPoolsPhase2HandoffModel, mainEoaAddress: String, usedEphemeralAddresses: Set<String>,
        hasUnsettledX402Guard: Bool, baseProductionCeremonyVerified: Bool
    ) -> PrivacyPoolsPreflightDecision {
        func block(_ code: String) -> PrivacyPoolsPreflightDecision { .init(isAllowed: false, blockCode: code, requiredDisclosure: nil) }
        guard baseProductionCeremonyVerified, plan.chainId == 8_453, plan.ceremonyTier == .production else { return block("pp_p2_ceremony_unverified") }
        guard !hasUnsettledX402Guard else { return block("pp_p2_double_sign_blocked") }
        let eph = plan.freshEphemeralAddress.lowercased(), used = Set(usedEphemeralAddresses.map { $0.lowercased() })
        guard eph != mainEoaAddress.lowercased(), !used.contains(eph) else { return block("pp_p2_ephemeral_reuse_or_eoa_collision") }
        guard plan.x402AmountMicroUsdc > 0, plan.x402AmountMicroUsdc <= plan.maxTurnCapMicroUsdc,
              plan.minUnderlyingOutMicroUsdc >= plan.x402AmountMicroUsdc, (30...600).contains(plan.timeoutSeconds) else {
            return block("pp_p2_terms_out_of_bounds")
        }
        return .init(isAllowed: true, blockCode: nil, requiredDisclosure: plan.honestScopeNote)
    }
}
#endif
