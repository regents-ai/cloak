import Foundation

public enum ClearSignRiskSeverity: String, Codable, Equatable, Comparable, Sendable {
    case info
    case warning
    case high
    case critical

    private var rank: Int {
        switch self {
        case .info: 0
        case .warning: 1
        case .high: 2
        case .critical: 3
        }
    }

    public static func < (lhs: Self, rhs: Self) -> Bool {
        lhs.rank < rhs.rank
    }
}

public struct ClearSignRiskFlag: Codable, Equatable, Sendable, Identifiable {
    public let severity: ClearSignRiskSeverity
    public let code: String
    public let title: String
    public let detail: String

    public var id: String { "\(code):\(title)" }
}

public struct ClearSignUnsignedTx: ShieldedRPCModel, Equatable, Sendable {
    public var chainId: UInt64
    public var nonce: UInt64
    public var maxPriorityFeePerGasWei: String
    public var maxFeePerGasWei: String
    public var gasLimit: UInt64
    public var to: String
    public var valueWei: String
    public var dataHex: String
    public var from: String?
    public var ensName: String?

    public init(
        chainId: UInt64,
        nonce: UInt64,
        maxPriorityFeePerGasWei: String = "100000000",
        maxFeePerGasWei: String = "2000000000",
        gasLimit: UInt64 = 65_000,
        to: String,
        valueWei: String = "0",
        dataHex: String = "0x",
        from: String? = nil,
        ensName: String? = nil
    ) {
        self.chainId = chainId
        self.nonce = nonce
        self.maxPriorityFeePerGasWei = maxPriorityFeePerGasWei
        self.maxFeePerGasWei = maxFeePerGasWei
        self.gasLimit = gasLimit
        self.to = to
        self.valueWei = valueWei
        self.dataHex = dataHex
        self.from = from
        self.ensName = ensName
    }
}

public struct ClearSignDecodedIntent: ShieldedRPCModel, Equatable, Sendable {
    public let `protocol`: String
    public let action: String
    public let summary: String
    public let selectorHex: String
    public let target: String
    public let targetLabel: String?
    public let spenderOrRecipient: String?
    public let tokenSymbol: String?
    public let amountRaw: String?
    public let amountFormatted: String?
    public let verifiedDescriptor: Bool
    public let blindCalldataWarning: Bool
    public let subcalls: [ClearSignDecodedIntent]?
}

public struct ClearSignHumanIntent: ShieldedRPCModel, Equatable, Sendable {
    public let actionSummary: String
    public let chainId: UInt64
    public let recipientDisplay: String
    public let assetSymbol: String
    public let amountDecimal: String
    public let maxNetworkFeeWei: String
    public let protocolProfileId: String
    public let cryptoPosture: ShieldedCryptoPosture?
}

public struct ClearSignReviewBinding: ShieldedRPCModel, Equatable, Sendable {
    public let chainId: UInt64
    public let txSigningHashHex: String
    public let txFieldsDigestHex: String
    public let localClearSigningDigestHex: String
    public let humanIntent: ClearSignHumanIntent
    public var requiresExplicitRiskAck: Bool?
}

public struct ClearSignSimulationReport: ShieldedRPCModel, Equatable, Sendable {
    public let status: String
    public let routedViaTor: Bool
    public let recipientIsContract: Bool?
    public let ensResolvedAddress: String?
    public let revertReason: String?
    public let tokenBalanceRaw: String?
    public let currentAllowanceRaw: String?
    public let outflowSummary: String
}

public struct ClearSignPreviewRequest: ShieldedRPCModel, Equatable, Sendable {
    public let tx: ClearSignUnsignedTx
    public var simulate: Bool = false
    public var ownerBalanceRaw: String?
    public var securityProfile: String?

    public init(
        tx: ClearSignUnsignedTx,
        simulate: Bool = false,
        ownerBalanceRaw: String? = nil,
        securityProfile: String? = nil
    ) {
        self.tx = tx
        self.simulate = simulate
        self.ownerBalanceRaw = ownerBalanceRaw
        self.securityProfile = securityProfile
    }
}

public struct ClearSignPreviewResponse: ShieldedRPCModel, Equatable, Sendable {
    public let decoded: ClearSignDecodedIntent
    public let risks: [ClearSignRiskFlag]
    public let binding: ClearSignReviewBinding
    public let simulation: ClearSignSimulationReport?
    public let requiresExplicitRiskAck: Bool
}

public struct WalletAllowanceTargetSpec: ShieldedRPCModel, Equatable, Sendable {
    public let token: String
    public let spender: String
    public let spenderLabel: String?

    public init(token: String, spender: String, spenderLabel: String? = nil) {
        self.token = token
        self.spender = spender
        self.spenderLabel = spenderLabel
    }
}

public struct WalletAllowanceScanRequest: ShieldedRPCModel, Equatable, Sendable {
    public let owner: String?
    public let targets: [WalletAllowanceTargetSpec]
    public let securityProfile: String?

    public init(
        owner: String? = nil,
        targets: [WalletAllowanceTargetSpec] = [],
        securityProfile: String? = nil
    ) {
        self.owner = owner
        self.targets = targets
        self.securityProfile = securityProfile
    }
}

public struct WalletAllowanceEntry: ShieldedRPCModel, Equatable, Sendable, Identifiable {
    public let chainId: UInt64
    public let token: String
    public let tokenSymbol: String
    public let tokenDecimals: UInt8
    public let spender: String
    public let spenderLabel: String
    public let allowanceRaw: String
    public let allowanceFormatted: String
    public let isUnlimited: Bool
    public let ownerBalanceRaw: String?

    public var id: String {
        "\(chainId):\(token.lowercased()):\(spender.lowercased())"
    }
}

public struct WalletAllowanceScanResponse: ShieldedRPCModel, Equatable, Sendable {
    public let chainId: UInt64
    public let owner: String
    public let routedViaTor: Bool
    public let allowances: [WalletAllowanceEntry]
}

public struct WalletAllowanceRevokeBuildRequest: ShieldedRPCModel, Equatable, Sendable {
    public let chainId: UInt64
    public let token: String
    public let spender: String
    public let nonce: UInt64?
    public let gasLimit: UInt64?
    public let maxFeePerGasWei: String?
    public let maxPriorityFeePerGasWei: String?
    public let from: String?
    public let simulate: Bool
    public let populateLiveParams: Bool
    public let securityProfile: String?

    public init(
        chainId: UInt64,
        token: String,
        spender: String,
        nonce: UInt64? = nil,
        gasLimit: UInt64? = nil,
        maxFeePerGasWei: String? = nil,
        maxPriorityFeePerGasWei: String? = nil,
        from: String? = nil,
        simulate: Bool = false,
        populateLiveParams: Bool = false,
        securityProfile: String? = nil
    ) {
        self.chainId = chainId
        self.token = token
        self.spender = spender
        self.nonce = nonce
        self.gasLimit = gasLimit
        self.maxFeePerGasWei = maxFeePerGasWei
        self.maxPriorityFeePerGasWei = maxPriorityFeePerGasWei
        self.from = from
        self.simulate = simulate
        self.populateLiveParams = populateLiveParams
        self.securityProfile = securityProfile
    }
}

public struct Eip1559SignAndBroadcastRequest: ShieldedRPCModel, Equatable, Sendable {
    public let tx: ClearSignUnsignedTx
    public let binding: ClearSignReviewBinding
    public let allowMainnet: Bool
    public let riskAcknowledged: Bool
    public let hardwareSignatureHex: String?
    public let hardwareSignerAddress: String?
    public let securityProfile: String?

    public init(
        tx: ClearSignUnsignedTx,
        binding: ClearSignReviewBinding,
        allowMainnet: Bool = false,
        riskAcknowledged: Bool = false,
        hardwareSignatureHex: String? = nil,
        hardwareSignerAddress: String? = nil,
        securityProfile: String? = nil
    ) {
        self.tx = tx
        self.binding = binding
        self.allowMainnet = allowMainnet
        self.riskAcknowledged = riskAcknowledged
        self.hardwareSignatureHex = hardwareSignatureHex
        self.hardwareSignerAddress = hardwareSignerAddress
        self.securityProfile = securityProfile
    }
}

public struct Eip1559SignAndBroadcastResponse: ShieldedRPCModel, Equatable, Sendable {
    public let status: String
    public let chainId: UInt64
    public let txHash: String
    public let signerAddress: String
    public let signerMode: String
    public let routedViaTor: Bool
    public let reviewBindingDigestHex: String
    public let actionSummary: String
}

public struct WalletAllowanceRevokeBuildResponse: ShieldedRPCModel, Equatable, Sendable {
    public let tx: ClearSignUnsignedTx
    public let preview: ClearSignPreviewResponse
}

public struct SafeTxInputModel: ShieldedRPCModel, Equatable, Sendable {
    public let chainId: UInt64
    public let safeAddress: String
    public let to: String
    public var valueWei: String = "0"
    public var dataHex: String = "0x"
    public var operation: UInt8 = 0
    public var safeTxGas: String = "0"
    public var baseGas: String = "0"
    public var gasPrice: String = "0"
    public var gasToken: String = "0x0000000000000000000000000000000000000000"
    public var refundReceiver: String = "0x0000000000000000000000000000000000000000"
    public var nonce: UInt64 = 0

    public init(
        chainId: UInt64,
        safeAddress: String,
        to: String,
        valueWei: String = "0",
        dataHex: String = "0x",
        operation: UInt8 = 0,
        safeTxGas: String = "0",
        baseGas: String = "0",
        gasPrice: String = "0",
        gasToken: String = "0x0000000000000000000000000000000000000000",
        refundReceiver: String = "0x0000000000000000000000000000000000000000",
        nonce: UInt64 = 0
    ) {
        self.chainId = chainId
        self.safeAddress = safeAddress
        self.to = to
        self.valueWei = valueWei
        self.dataHex = dataHex
        self.operation = operation
        self.safeTxGas = safeTxGas
        self.baseGas = baseGas
        self.gasPrice = gasPrice
        self.gasToken = gasToken
        self.refundReceiver = refundReceiver
        self.nonce = nonce
    }
}

public struct SafeAllowedTargetSelector: ShieldedRPCModel, Equatable, Sendable {
    public let target: String
    public let selectorHex: String
}

public struct ZodiacDailyCapPolicyModel: ShieldedRPCModel, Equatable, Sendable {
    public let token: String
    public let dailyLimitRaw: String
    public let spentTodayRaw: String
    public let allowedTargets: [SafeAllowedTargetSelector]
    public let forbidDelegatecall: Bool
    public let forbidUnlimitedApproval: Bool
}

public struct SafeSocialRecoveryModel: ShieldedRPCModel, Equatable, Sendable {
    public let guardians: [String]
    public let threshold: UInt32
    public let delaySeconds: UInt64
}

public struct SafePolicyDecisionModel: ShieldedRPCModel, Equatable, Sendable {
    public let allowedWithinDailyCap: Bool
    public let requiresOwnerQuorum: Bool
    public let blocked: Bool
    public let signerTier: String
    public let reason: String?
}

public struct SafeTxPreviewRequest: ShieldedRPCModel, Equatable, Sendable {
    public let safeTx: SafeTxInputModel
    public var policy: ZodiacDailyCapPolicyModel?
    public var recovery: SafeSocialRecoveryModel?

    public init(
        safeTx: SafeTxInputModel,
        policy: ZodiacDailyCapPolicyModel? = nil,
        recovery: SafeSocialRecoveryModel? = nil
    ) {
        self.safeTx = safeTx
        self.policy = policy
        self.recovery = recovery
    }
}

public struct SafeTxPreviewResponse: ShieldedRPCModel, Equatable, Sendable {
    public let domainSeparatorHex: String
    public let structHashHex: String
    public let safeTxHashHex: String
    public let decoded: ClearSignDecodedIntent
    public let risks: [ClearSignRiskFlag]
    public let binding: ClearSignReviewBinding
    public let policyDecision: SafePolicyDecisionModel?
    public let requiresExplicitRiskAck: Bool

    public func asClearSignPreview(displayTx: ClearSignUnsignedTx) -> ClearSignPreviewResponse {
        var mergedRisks = risks
        if let dec = policyDecision,
           (dec.blocked || dec.requiresOwnerQuorum),
           let reason = dec.reason,
           !reason.isEmpty,
           !mergedRisks.contains(where: { $0.code == "safe_policy_escalation" })
        {
            mergedRisks.append(
                ClearSignRiskFlag(
                    severity: dec.blocked ? .critical : .high,
                    code: "safe_policy_escalation",
                    title: dec.blocked ? "Blocked by Safe policy" : "Safe owner quorum required",
                    detail: reason
                )
            )
        }
        let needsAck = requiresExplicitRiskAck || binding.requiresExplicitRiskAck == true
        return ClearSignPreviewResponse(
            decoded: decoded,
            risks: mergedRisks,
            binding: ClearSignReviewBinding(
                chainId: displayTx.chainId,
                txSigningHashHex: safeTxHashHex,
                txFieldsDigestHex: WalletClearSignGuard.txFieldsDigestHex(for: displayTx) ?? structHashHex,
                localClearSigningDigestHex: binding.localClearSigningDigestHex,
                humanIntent: binding.humanIntent,
                requiresExplicitRiskAck: needsAck
            ),
            simulation: nil,
            requiresExplicitRiskAck: needsAck
        )
    }
}

public struct SafeStateRequest: ShieldedRPCModel, Equatable, Sendable {
    public let safeAddress: String
    public let securityProfile: String?

    public init(safeAddress: String, securityProfile: String? = nil) {
        self.safeAddress = safeAddress
        self.securityProfile = securityProfile
    }
}

public struct SafeStateResponse: ShieldedRPCModel, Equatable, Sendable {
    public let chainId: UInt64
    public let safeAddress: String
    public let nonce: UInt64
    public let threshold: UInt64
    public let owners: [String]
    public let routedViaTor: Bool
}

public struct SafeSignatureInputModel: ShieldedRPCModel, Equatable, Sendable {
    public let kind: String
    public let signer: String?
    public let signatureHex: String?
    public let signatureDataHex: String?

    public static var localWallet: Self {
        Self(kind: "local_wallet", signer: nil, signatureHex: nil, signatureDataHex: nil)
    }

    public static func eoa(signer: String, signatureHex: String) -> Self {
        Self(kind: "eoa", signer: signer, signatureHex: signatureHex, signatureDataHex: nil)
    }

    public static func contractEip1271(signer: String, signatureDataHex: String) -> Self {
        Self(kind: "contract_eip1271", signer: signer, signatureHex: nil, signatureDataHex: signatureDataHex)
    }
}

public struct SafeTxExecuteRequest: ShieldedRPCModel, Equatable, Sendable {
    public let safeTx: SafeTxInputModel
    public let binding: ClearSignReviewBinding
    public let signatures: [SafeSignatureInputModel]
    public let policy: ZodiacDailyCapPolicyModel?
    public let allowMainnet: Bool
    public let riskAcknowledged: Bool
    public let securityProfile: String?

    public init(
        safeTx: SafeTxInputModel,
        binding: ClearSignReviewBinding,
        signatures: [SafeSignatureInputModel] = [.localWallet],
        policy: ZodiacDailyCapPolicyModel? = nil,
        allowMainnet: Bool = false,
        riskAcknowledged: Bool = false,
        securityProfile: String? = nil
    ) {
        self.safeTx = safeTx
        self.binding = binding
        self.signatures = signatures
        self.policy = policy
        self.allowMainnet = allowMainnet
        self.riskAcknowledged = riskAcknowledged
        self.securityProfile = securityProfile
    }
}

public struct SafeTxExecuteResponse: ShieldedRPCModel, Equatable, Sendable {
    public let status: String
    public let chainId: UInt64
    public let safeAddress: String
    public let safeTxHashHex: String
    public let txHash: String
    public let nonce: UInt64
    public let signers: [String]
    public let routedViaTor: Bool
    public let actionSummary: String
}

public struct DefiReadStateRequest: ShieldedRPCModel, Equatable, Sendable {
    public let module: String
    public let owner: String?
    public let vaultAddress: String?
    public let morphoMarketIdHex: String?
    public let ensName: String?
    public let securityProfile: String?

    public init(
        module: String,
        owner: String? = nil,
        vaultAddress: String? = nil,
        morphoMarketIdHex: String? = nil,
        ensName: String? = nil,
        securityProfile: String? = nil
    ) {
        self.module = module
        self.owner = owner
        self.vaultAddress = vaultAddress
        self.morphoMarketIdHex = morphoMarketIdHex
        self.ensName = ensName
        self.securityProfile = securityProfile
    }
}

public struct DefiStateFieldModel: ShieldedRPCModel, Equatable, Sendable, Identifiable {
    public let label: String
    public let value: String
    public var id: String { label }
}

public struct DefiReadStateResponse: ShieldedRPCModel, Equatable, Sendable {
    public let module: String
    public let chainId: UInt64
    public let owner: String
    public let routedViaTor: Bool
    public let summary: String
    public let fields: [DefiStateFieldModel]
}

public struct DefiBuildPlanRequest: ShieldedRPCModel, Equatable, Sendable {
    public let module: String
    public let action: String
    public let chainId: UInt64
    public let from: String?
    public let receiver: String?
    public let safeAddress: String?
    public let safeNonce: UInt64
    public let resetApprovalAfter: Bool
    public let vaultAddress: String?
    public let assetToken: String?
    public let amountRaw: String?
    public let sellToken: String?
    public let buyToken: String?
    public let partSellAmountRaw: String?
    public let minPartLimitRaw: String?
    public let numParts: UInt64?
    public let frequencySeconds: UInt64?
    public let orderHashHex: String?
    public let ensName: String?
    public let ensResolver: String?
    public let ensTargetAddress: String?
    public let ensTextKey: String?
    public let ensTextValue: String?
    public let simulate: Bool
    public let populateLiveParams: Bool
    public let securityProfile: String?

    public init(
        module: String,
        action: String,
        chainId: UInt64,
        from: String? = nil,
        receiver: String? = nil,
        safeAddress: String? = nil,
        safeNonce: UInt64 = 0,
        resetApprovalAfter: Bool = false,
        vaultAddress: String? = nil,
        assetToken: String? = nil,
        amountRaw: String? = nil,
        sellToken: String? = nil,
        buyToken: String? = nil,
        partSellAmountRaw: String? = nil,
        minPartLimitRaw: String? = nil,
        numParts: UInt64? = nil,
        frequencySeconds: UInt64? = nil,
        orderHashHex: String? = nil,
        ensName: String? = nil,
        ensResolver: String? = nil,
        ensTargetAddress: String? = nil,
        ensTextKey: String? = nil,
        ensTextValue: String? = nil,
        simulate: Bool = false,
        populateLiveParams: Bool = false,
        securityProfile: String? = nil
    ) {
        self.module = module
        self.action = action
        self.chainId = chainId
        self.from = from
        self.receiver = receiver
        self.safeAddress = safeAddress
        self.safeNonce = safeNonce
        self.resetApprovalAfter = resetApprovalAfter
        self.vaultAddress = vaultAddress
        self.assetToken = assetToken
        self.amountRaw = amountRaw
        self.sellToken = sellToken
        self.buyToken = buyToken
        self.partSellAmountRaw = partSellAmountRaw
        self.minPartLimitRaw = minPartLimitRaw
        self.numParts = numParts
        self.frequencySeconds = frequencySeconds
        self.orderHashHex = orderHashHex
        self.ensName = ensName
        self.ensResolver = ensResolver
        self.ensTargetAddress = ensTargetAddress
        self.ensTextKey = ensTextKey
        self.ensTextValue = ensTextValue
        self.simulate = simulate
        self.populateLiveParams = populateLiveParams
        self.securityProfile = securityProfile
    }
}

public struct DefiBuildPlanResponse: ShieldedRPCModel, Equatable, Sendable {
    public let module: String
    public let action: String
    public let executionMode: String
    public let atomicBatch: Bool
    public let tx: ClearSignUnsignedTx?
    public let clearSignPreview: ClearSignPreviewResponse?
    public let safeTx: SafeTxInputModel?
    public let safePreview: SafeTxPreviewResponse?
    public let orderHashHex: String?
    public let notes: [String]
}

public struct HardwareSignTxRequest: ShieldedRPCModel, Equatable, Sendable {
    public let vendor: String
    public let model: String
    public let transport: String
    public let firmwareVersion: String
    public let appVersion: String?
    public let accountIndex: UInt32
    public let deviceAddress: String
    public let binding: ClearSignReviewBinding
    public let tx: ClearSignUnsignedTx?
    public let safeTx: SafeTxInputModel?
    public let signatureHex: String?
    public let deviceId: String?
    public let executeOverUsb: Bool

    public init(
        vendor: String,
        model: String,
        transport: String = "usb_hid",
        firmwareVersion: String,
        appVersion: String? = nil,
        accountIndex: UInt32 = 0,
        deviceAddress: String,
        binding: ClearSignReviewBinding,
        tx: ClearSignUnsignedTx? = nil,
        safeTx: SafeTxInputModel? = nil,
        signatureHex: String? = nil,
        deviceId: String? = nil,
        executeOverUsb: Bool = false
    ) {
        self.vendor = vendor
        self.model = model
        self.transport = transport
        self.firmwareVersion = firmwareVersion
        self.appVersion = appVersion
        self.accountIndex = accountIndex
        self.deviceAddress = deviceAddress
        self.binding = binding
        self.tx = tx
        self.safeTx = safeTx
        self.signatureHex = signatureHex
        self.deviceId = deviceId
        self.executeOverUsb = executeOverUsb
    }
}

public struct HardwareSignTxResponse: ShieldedRPCModel, Equatable, Sendable {
    public let vendor: String
    public let model: String
    public let transport: String
    public let derivationPath: String
    public let signingKind: String
    public let signingHashHex: String
    public let reviewBindingDigestHex: String
    public let hidPacketsHex: [String]
    public let signatureVerified: Bool
    public let verifiedSigner: String?
    public let signatureHex: String?
    public let disclosureSummary: String
}

public enum WalletSignerMethod: String, CaseIterable, Identifiable, Sendable {
    case eoaTouchID
    case safeSecureEnclave
    case usbHardware

    public var id: Self { self }

    public var title: String {
        switch self {
        case .eoaTouchID: "Touch ID (This Mac)"
        case .safeSecureEnclave: "Safe Vault (Secure Enclave)"
        case .usbHardware: "USB Hardware (Ledger / Trezor)"
        }
    }
}

public struct WalletDeFiModuleDescriptor: Identifiable, Equatable, Sendable {
    public let id: String
    public let title: String
    public let summary: String
    public let statusLabel: String
    public let isActive: Bool

    public static let catalog: [Self] = [
        .init(
            id: "allowance-revoker",
            title: "Token Allowances",
            summary: "Inspect active ERC-20 approvals over Tor and broadcast clear-signed revokes.",
            statusLabel: "Live scan · live revoke",
            isActive: true
        ),
        .init(
            id: "morpho",
            title: "Morpho Earn & Borrow",
            summary: "ERC-4626 vaults and Morpho Blue with atomic exact-amount Safe MultiSendCallOnly batches.",
            statusLabel: "Live · Clear-Sign + Safe",
            isActive: true
        ),
        .init(
            id: "stake-eth",
            title: "Stake ETH",
            summary: "Lido stETH/wstETH and Rocket Pool rETH with live rates and Clear-Signing.",
            statusLabel: "Live · Lido & Rocket Pool",
            isActive: true
        ),
        .init(
            id: "cow-orders",
            title: "CoW Standing Orders",
            summary: "ComposableCoW TWAP and daily DCA orders with exact-budget Safe batching.",
            statusLabel: "Live · ComposableCoW",
            isActive: true
        ),
        .init(
            id: "ens-manager",
            title: "ENS Manager",
            summary: "Tor-routed forward/reverse lookup and primary name, address, or text updates.",
            statusLabel: "Live · Tor ENS",
            isActive: true
        ),
    ]
}

public enum WalletClearSignGuard {
    public static func txFieldsDigestHex(for tx: ClearSignUnsignedTx) -> String? {
        guard tx.chainId > 0,
              tx.gasLimit >= 21_000,
              case .valid = ShieldedEIP55.validate(tx.to),
              let toBytes = decodeHex(tx.to),
              toBytes.count == 20,
              let dataBytes = decodeHex(tx.dataHex),
              let tipBytes = decodeDecimalBigEndian(tx.maxPriorityFeePerGasWei, byteCount: 16),
              let maxFeeBytes = decodeDecimalBigEndian(tx.maxFeePerGasWei, byteCount: 16),
              let valueBytes = decodeDecimalBigEndian(tx.valueWei, byteCount: 32)
        else {
            return nil
        }

        var preimage = Data("cloak/eip1559-fields/v1:".utf8)
        for field in [tx.chainId, tx.nonce] {
            var bigEndian = field.bigEndian
            withUnsafeBytes(of: &bigEndian) { preimage.append(contentsOf: $0) }
        }
        preimage.append(contentsOf: tipBytes)
        preimage.append(contentsOf: maxFeeBytes)

        var gasLimitBE = tx.gasLimit.bigEndian
        withUnsafeBytes(of: &gasLimitBE) { preimage.append(contentsOf: $0) }

        preimage.append(contentsOf: toBytes)
        preimage.append(contentsOf: valueBytes)
        preimage.append(contentsOf: ShieldedEIP55.keccak256(Data(dataBytes)))

        let digest = ShieldedEIP55.keccak256(preimage)
        return "0x" + digest.map { String(format: "%02x", $0) }.joined()
    }

    public static func isMutated(
        tx: ClearSignUnsignedTx,
        against binding: ClearSignReviewBinding
    ) -> Bool {
        if tx.chainId != binding.chainId {
            return true
        }
        guard let digest = txFieldsDigestHex(for: tx) else {
            return true
        }
        return digest.caseInsensitiveCompare(binding.txFieldsDigestHex) != .orderedSame
    }

    public static func highestRisk(in preview: ClearSignPreviewResponse) -> ClearSignRiskSeverity? {
        preview.risks.map(\.severity).max()
    }

    public static func isMainnetChain(_ chainId: UInt64) -> Bool {
        chainId == 1 || chainId == 42_161 || chainId == 137 || chainId == 8_453
    }

    public static func approveDisabledReason(
        preview: ClearSignPreviewResponse,
        tx: ClearSignUnsignedTx,
        isOffline: Bool,
        riskAcknowledged: Bool,
        allowMainnet: Bool = true,
        isPreviewOnly: Bool = false
    ) -> String? {
        if isOffline {
            return "Offline mode is active — network signing is paused."
        }
        if isMutated(tx: tx, against: preview.binding) {
            return "Transaction changed after review. Close and re-verify before confirming."
        }
        if !isPreviewOnly && isMainnetChain(tx.chainId) && !allowMainnet {
            return "Mainnet broadcast is off by default. Enable mainnet opt-in above to continue."
        }
        if (preview.requiresExplicitRiskAck || preview.binding.requiresExplicitRiskAck == true) && !riskAcknowledged {
            return "Confirm that you understand the safety warning above first."
        }
        return nil
    }

    public static func canApprove(
        preview: ClearSignPreviewResponse,
        tx: ClearSignUnsignedTx,
        isOffline: Bool,
        riskAcknowledged: Bool,
        allowMainnet: Bool = true,
        isPreviewOnly: Bool = false
    ) -> Bool {
        approveDisabledReason(
            preview: preview,
            tx: tx,
            isOffline: isOffline,
            riskAcknowledged: riskAcknowledged,
            allowMainnet: allowMainnet,
            isPreviewOnly: isPreviewOnly
        ) == nil
    }

    public static func decodeHex(_ raw: String) -> [UInt8]? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty || trimmed.caseInsensitiveCompare("0x") == .orderedSame {
            return []
        }
        guard trimmed.hasPrefix("0x") || trimmed.hasPrefix("0X") else {
            return nil
        }

        let hexBytes = Array(trimmed.dropFirst(2).utf8)
        guard hexBytes.count.isMultiple(of: 2) else {
            return nil
        }

        var out: [UInt8] = []
        out.reserveCapacity(hexBytes.count / 2)
        for index in stride(from: 0, to: hexBytes.count, by: 2) {
            guard let hi = hexNibble(hexBytes[index]),
                  let lo = hexNibble(hexBytes[index + 1])
            else {
                return nil
            }
            out.append((hi << 4) | lo)
        }
        return out
    }

    private static func hexNibble(_ byte: UInt8) -> UInt8? {
        switch byte {
        case 48...57: byte - 48
        case 65...70: byte - 55
        case 97...102: byte - 87
        default: nil
        }
    }

    private static func decodeDecimalBigEndian(_ raw: String, byteCount: Int) -> [UInt8]? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.utf8.allSatisfy((48...57).contains) else {
            return nil
        }

        var bytes = [UInt8](repeating: 0, count: byteCount)
        for ch in trimmed.utf8 {
            var carry = UInt16(ch - 48)
            for idx in stride(from: byteCount - 1, through: 0, by: -1) {
                let value = UInt16(bytes[idx]) * 10 + carry
                bytes[idx] = UInt8(value & 0xFF)
                carry = value >> 8
            }
            if carry != 0 {
                return nil
            }
        }
        return bytes
    }
}
