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

    public var label: String {
        switch self {
        case .aspScreeningPending: "ASP Pending"
        case .aspApprovedSpendable: "Spendable"
        case .inFlight: "In flight"
        case .spent: "Spent"
        case .ragequitExited: "Ragequit"
        }
    }
}

public enum PrivacyPoolsOperationKind: String, Codable, Equatable, Sendable {
    case deposit = "deposit", privateTransfer = "private_transfer"
    case relayedWithdraw = "relayed_withdraw", ragequitPublicExit = "ragequit_public_exit"

    public var title: String {
        switch self {
        case .deposit: "Deposit"
        case .privateTransfer: "Private transfer"
        case .relayedWithdraw: "Relayed withdraw"
        case .ragequitPublicExit: "Ragequit (public exit)"
        }
    }
}

public enum PrivacyPoolsStatusLabel {
    public static func display(_ raw: String) -> String {
        switch raw {
        case "in_flight", "in_flight_submitted": "Confirming on-chain"
        case "deposit_asp_screening_pending", "asp_screening_pending": "Pending ASP screening"
        case "confirmed_on_chain": "Confirmed on-chain"
        case "ragequit_confirmed": "Ragequit confirmed"
        case "ragequit_in_flight": "Ragequit confirming"
        case "ragequit_reverted", "deposit_reverted", "reverted_on_chain": "Reverted on-chain"
        case "deposit_dropped", "dropped_on_chain": "Dropped (not mined)"
        case "expired_not_spent": "Quote expired (restored)"
        default: raw.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }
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

public enum PrivacyPoolsAssetRoute: Codable, Equatable, Sendable, Identifiable {
    case directPoolAsset(symbol: String, poolAssetAddress: String, decimals: UInt8, vettingFeeBps: UInt32, minAmountRaw: String)
    case yieldShareWrapped(externalSymbol: String, externalTokenAddress: String, externalDecimals: UInt8, shareSymbol: String, shareTokenAddress: String, shareDecimals: UInt8, ppRouterAddress: String, zapAddress: String, nativeMode: Bool, minShareAmountRaw: String)

    public var id: String {
        switch self {
        case .directPoolAsset(let s, let a, _, _, _): "direct:\(s):\(a)"
        case .yieldShareWrapped(let e, _, _, let sh, let a, _, _, _, _, _): "yield:\(e):\(sh):\(a)"
        }
    }
    public var displaySymbol: String {
        switch self {
        case .directPoolAsset(let s, _, _, _, _): s
        case .yieldShareWrapped(let e, _, _, _, _, _, _, _, _, _): e
        }
    }
    public var routeTitle: String {
        switch self {
        case .directPoolAsset(let s, _, _, _, _): "\(s) (Direct)"
        case .yieldShareWrapped(let e, _, _, let sh, _, _, _, _, _, _): "\(e) → \(sh)"
        }
    }
    public var isYieldWrapped: Bool {
        if case .yieldShareWrapped = self { return true }; return false
    }

    private enum CodingKeys: String, CodingKey {
        case kind, symbol, poolAssetAddress, decimals, vettingFeeBps, minAmountRaw
        case externalSymbol, externalTokenAddress, externalDecimals, shareSymbol, shareTokenAddress, shareDecimals, ppRouterAddress, zapAddress, nativeMode, minShareAmountRaw
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .kind) {
        case "directPoolAsset":
            self = .directPoolAsset(
                symbol: try c.decode(String.self, forKey: .symbol),
                poolAssetAddress: try c.decode(String.self, forKey: .poolAssetAddress),
                decimals: try c.decode(UInt8.self, forKey: .decimals),
                vettingFeeBps: try c.decode(UInt32.self, forKey: .vettingFeeBps),
                minAmountRaw: try c.decode(String.self, forKey: .minAmountRaw))
        case "yieldShareWrapped":
            self = .yieldShareWrapped(
                externalSymbol: try c.decode(String.self, forKey: .externalSymbol),
                externalTokenAddress: try c.decode(String.self, forKey: .externalTokenAddress),
                externalDecimals: try c.decode(UInt8.self, forKey: .externalDecimals),
                shareSymbol: try c.decode(String.self, forKey: .shareSymbol),
                shareTokenAddress: try c.decode(String.self, forKey: .shareTokenAddress),
                shareDecimals: try c.decode(UInt8.self, forKey: .shareDecimals),
                ppRouterAddress: try c.decode(String.self, forKey: .ppRouterAddress),
                zapAddress: try c.decode(String.self, forKey: .zapAddress),
                nativeMode: try c.decode(Bool.self, forKey: .nativeMode),
                minShareAmountRaw: try c.decode(String.self, forKey: .minShareAmountRaw))
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .kind, in: c, debugDescription: "Unknown route kind \(other)")
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .directPoolAsset(let s, let a, let d, let f, let m):
            try c.encode("directPoolAsset", forKey: .kind); try c.encode(s, forKey: .symbol); try c.encode(a, forKey: .poolAssetAddress)
            try c.encode(d, forKey: .decimals); try c.encode(f, forKey: .vettingFeeBps); try c.encode(m, forKey: .minAmountRaw)
        case .yieldShareWrapped(let e, let ea, let ed, let sh, let sa, let sd, let r, let z, let nm, let m):
            try c.encode("yieldShareWrapped", forKey: .kind); try c.encode(e, forKey: .externalSymbol); try c.encode(ea, forKey: .externalTokenAddress)
            try c.encode(ed, forKey: .externalDecimals); try c.encode(sh, forKey: .shareSymbol); try c.encode(sa, forKey: .shareTokenAddress)
            try c.encode(sd, forKey: .shareDecimals); try c.encode(r, forKey: .ppRouterAddress); try c.encode(z, forKey: .zapAddress)
            try c.encode(nm, forKey: .nativeMode); try c.encode(m, forKey: .minShareAmountRaw)
        }
    }
}

public struct PrivacyPoolsNoteView: Codable, Equatable, Sendable, Identifiable {
    public let commitmentPrefix, commitment, label, assetSymbol, amountDecimal: String
    public let status: PrivacyPoolsNoteStatus
    public let spendable, ragequitEligible: Bool
    public let depositTxHash: String?
    public let createdAtUnix: Int64
    public var id: String { commitment }
}

public struct PrivacyPoolsRecoveryRowView: Codable, Equatable, Sendable, Identifiable {
    public let opId: String
    public let kind: PrivacyPoolsOperationKind
    public let status: String
    public let txHash: String?
    public let createdAtUnix: Int64
    public var id: String { opId }
}

public struct PrivacyPoolsLiveState: ShieldedRPCModel, Equatable, Sendable {
    public let supportedOnChain: Bool
    public let chainId: UInt64
    public let chainName: String
    public let workerAvailable: Bool
    public let workerHint: String
    public let artifactsReady: Bool
    public let cachedCircuits, missingCircuits: [String]
    public let syncedBlock: UInt64
    public let lastVerifiedAspRoot: String
    public let verifierCodehashVerified, relayerProcessorVerified, perTxTorIsolated: Bool
    public let routes: [PrivacyPoolsAssetRoute]
    public let notes: [PrivacyPoolsNoteView]
    public let inFlightOps: [PrivacyPoolsRecoveryRowView]
    public let spendableByAsset, pendingByAsset: [String: String]
    public let aspLeafCount: UInt64?
    public let keystoreRegistered: Bool?
    public let viewingPublicKey: String?
    public let poolStats: PoolAnonymitySnapshot?

    public init(
        supportedOnChain: Bool, chainId: UInt64, chainName: String, workerAvailable: Bool, workerHint: String,
        artifactsReady: Bool, cachedCircuits: [String], missingCircuits: [String], syncedBlock: UInt64,
        lastVerifiedAspRoot: String, verifierCodehashVerified: Bool, relayerProcessorVerified: Bool, perTxTorIsolated: Bool,
        routes: [PrivacyPoolsAssetRoute], notes: [PrivacyPoolsNoteView], inFlightOps: [PrivacyPoolsRecoveryRowView],
        spendableByAsset: [String: String], pendingByAsset: [String: String],
        aspLeafCount: UInt64? = nil, keystoreRegistered: Bool? = nil, viewingPublicKey: String? = nil, poolStats: PoolAnonymitySnapshot? = nil
    ) {
        self.supportedOnChain = supportedOnChain; self.chainId = chainId; self.chainName = chainName
        self.workerAvailable = workerAvailable; self.workerHint = workerHint; self.artifactsReady = artifactsReady
        self.cachedCircuits = cachedCircuits; self.missingCircuits = missingCircuits; self.syncedBlock = syncedBlock
        self.lastVerifiedAspRoot = lastVerifiedAspRoot; self.verifierCodehashVerified = verifierCodehashVerified
        self.relayerProcessorVerified = relayerProcessorVerified; self.perTxTorIsolated = perTxTorIsolated
        self.routes = routes; self.notes = notes; self.inFlightOps = inFlightOps
        self.spendableByAsset = spendableByAsset; self.pendingByAsset = pendingByAsset
        self.aspLeafCount = aspLeafCount; self.keystoreRegistered = keystoreRegistered
        self.viewingPublicKey = viewingPublicKey; self.poolStats = poolStats
    }
}

public struct PrivacyPoolsPrepareRequest: ShieldedRPCModel, Equatable, Sendable {
    public let kind: PrivacyPoolsOperationKind
    public let assetSymbol, amountDecimal: String
    public let recipient, noteCommitment: String?
    public let preferYieldRoute: Bool

    public init(kind: PrivacyPoolsOperationKind, assetSymbol: String, amountDecimal: String, recipient: String? = nil, noteCommitment: String? = nil, preferYieldRoute: Bool = false) {
        self.kind = kind; self.assetSymbol = assetSymbol; self.amountDecimal = amountDecimal
        self.recipient = recipient; self.noteCommitment = noteCommitment; self.preferYieldRoute = preferYieldRoute
    }
}

public struct PrivacyPoolsPreparedPlan: ShieldedRPCModel, Equatable, Sendable {
    public let opId: String
    public let chainId: UInt64
    public let kind: PrivacyPoolsOperationKind
    public let assetSymbol, routeLabel, amountDecimal: String
    public let recipient: String?
    public let processorAddress, feeDecimal, feeSymbol: String
    public let expiresAtUnix: Int64
    public let planSha256, privacyImpactSummary, torCircuitScope: String
    public let requiresRagequitAck: Bool
}

public struct PrivacyPoolsExecuteRequest: ShieldedRPCModel, Equatable, Sendable {
    public let opId, planSha256: String
    public let ownerAuthenticated, explicitRagequitAck: Bool

    public init(opId: String, planSha256: String, ownerAuthenticated: Bool, explicitRagequitAck: Bool = false) {
        self.opId = opId; self.planSha256 = planSha256
        self.ownerAuthenticated = ownerAuthenticated; self.explicitRagequitAck = explicitRagequitAck
    }
}

public struct PrivacyPoolsExecutedReply: ShieldedRPCModel, Equatable, Sendable {
    public let opId, txHash, status, torCircuitScope: String
    public let state: PrivacyPoolsLiveState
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
