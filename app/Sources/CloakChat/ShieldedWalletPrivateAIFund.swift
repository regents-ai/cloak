#if CLOAK_SHIELDED_WALLET_DEV || DEBUG
import CryptoKit
import Foundation

// MARK: - 1-Click "Fund Private AI From Shielded Pool" Models

/// Cloak Private AI funding destination funded via a fresh one-time ephemeral address.
public enum PrivateAIFundingTarget: String, Codable, Hashable, Sendable, CaseIterable, Identifiable {
    /// Fresh one-time zkAPI ETH deposit address on Ethereum.
    case zkapiEth
    /// Fresh one-time Venice Base USDC funding address (supports USD/DIEM credit top-ups).
    case veniceBaseUsdc
    /// Fresh one-time Boundless Tempo USDC.e funding address.
    case boundlessTempoUsdce

    public var id: Self { self }

    public var title: String {
        switch self {
        case .zkapiEth: "zkAPI (Anon Inference)"
        case .veniceBaseUsdc: "Venice (Base USDC)"
        case .boundlessTempoUsdce: "Boundless (Tempo USDC.e)"
        }
    }

    public var shortTitle: String {
        switch self {
        case .zkapiEth: "zkAPI ETH"
        case .veniceBaseUsdc: "Venice USDC"
        case .boundlessTempoUsdce: "Boundless USDC.e"
        }
    }

    public var subtitle: String {
        switch self {
        case .zkapiEth:
            "Fresh one-time ETH deposit address for anonymous zero-knowledge AI keys over Tor."
        case .veniceBaseUsdc:
            "Fresh one-time Base USDC address for USD/DIEM inference credits without linking your main wallet."
        case .boundlessTempoUsdce:
            "Fresh one-time Tempo USDC.e address for Boundless pay-per-prompt funding without linking your main wallet."
        }
    }

    public var systemImage: String {
        switch self {
        case .zkapiEth: "theatermasks"
        case .veniceBaseUsdc: "sparkles"
        case .boundlessTempoUsdce: "bolt.shield"
        }
    }

    public var destinationChainId: ShieldedChainId {
        switch self {
        case .zkapiEth: .ethereum
        case .veniceBaseUsdc: .base
        case .boundlessTempoUsdce: .tempo
        }
    }

    public var destinationTokenSymbol: String {
        switch self {
        case .zkapiEth: "ETH"
        case .veniceBaseUsdc: "USDC"
        case .boundlessTempoUsdce: "USDC.e"
        }
    }

    public var defaultRail: ShieldedBridgeRail {
        switch self {
        case .zkapiEth: .direct
        case .veniceBaseUsdc: .across
        case .boundlessTempoUsdce: .across
        }
    }

    public var presetSourceAmounts: [String] {
        switch self {
        case .zkapiEth: ["0.01", "0.025", "0.05"]
        case .veniceBaseUsdc, .boundlessTempoUsdce: ["10", "25", "50"]
        }
    }

    public func isAllowed(under profile: SecurityProfile) -> Bool {
        switch self {
        case .zkapiEth: profile.allowsZkAPI
        case .veniceBaseUsdc, .boundlessTempoUsdce: profile.allowsTokenInference
        }
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        let raw = try container.decode(String.self)
        let normalized = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "_", with: "")
            .replacingOccurrences(of: "-", with: "")
            .lowercased()
        switch normalized {
        case "zkapieth", "zkapi": self = .zkapiEth
        case "venicebaseusdc", "veniceusdc", "venice": self = .veniceBaseUsdc
        case "boundlesstempousdce", "boundlessusdce", "tempo", "boundless": self = .boundlessTempoUsdce
        default:
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "Unknown PrivateAIFundingTarget '\(raw)'."
            )
        }
    }
}

/// Request sent to `cloak-wallet` JSON-RPC `private_ai_fund_quote`.
public struct PrivateAIFundingQuoteRequest: Codable, Hashable, Sendable {
    public let target: PrivateAIFundingTarget
    public let sourceChainId: ShieldedChainId
    public let sourceTokenSymbol: String
    public let sourceTokenAddress: String?
    public let sourceAmountDecimal: String
    public let maxSlippageBps: Int
    public let requireIsolatedTorCircuit: Bool
    /// Optional verified EIP-55 AI provider deposit/escrow address for automatic 2-hop
    /// activation (`0zk -> ephemeral HD -> destinationDepositAddress`).
    public let destinationDepositAddress: String?

    public init(
        target: PrivateAIFundingTarget,
        sourceChainId: ShieldedChainId = .ethereum,
        sourceTokenSymbol: String,
        sourceTokenAddress: String? = nil,
        sourceAmountDecimal: String,
        maxSlippageBps: Int = 50,
        requireIsolatedTorCircuit: Bool = true,
        destinationDepositAddress: String? = nil
    ) {
        self.target = target
        self.sourceChainId = sourceChainId
        self.sourceTokenSymbol = sourceTokenSymbol
        self.sourceTokenAddress = sourceTokenAddress
        self.sourceAmountDecimal = sourceAmountDecimal
        self.maxSlippageBps = maxSlippageBps
        self.requireIsolatedTorCircuit = requireIsolatedTorCircuit
        self.destinationDepositAddress = destinationDepositAddress
    }

    public func encodeRPC() throws -> Data {
        try ShieldedWalletPhase2Codec.encoder().encode(self)
    }

    public static func decodeRPC(_ data: Data) throws -> PrivateAIFundingQuoteRequest {
        try ShieldedWalletPhase2Codec.decoder().decode(PrivateAIFundingQuoteRequest.self, from: data)
    }
}

/// Verified quote returned by `cloak-wallet` JSON-RPC `private_ai_fund_quote`.
public struct PrivateAIFundingQuote: Codable, Hashable, Sendable, Identifiable {
    public let quoteId: String
    public let target: PrivateAIFundingTarget
    public let sourceChainId: ShieldedChainId
    public let destinationChainId: ShieldedChainId
    public let sourceTokenSymbol: String
    public let sourceTokenAddress: String?
    public let sourceAmountDecimal: String
    public let destinationTokenSymbol: String
    /// Fresh single-use ephemeral deposit address derived exclusively for this funding event.
    public let freshEphemeralAddress: String
    /// Optional verified EIP-55 AI provider deposit address bound for Hop 2 activation.
    public let destinationDepositAddress: String?
    public let addressIndex: UInt32
    /// Dedicated Tor stream/circuit identifier isolating this funding session.
    public let isolatedTorCircuitId: String
    public let routeSummary: String
    public let estimatedAiCreditsUsd: String
    public let minReceivedDecimal: String
    public let feeDecimal: String
    public let chainlinkReferenceRateDecimal: String
    public let chainlinkOracle: ChainlinkOracleReference
    public let expiresAtUnix: Int64
    public let exactQuoteSha256: String
    public let privacyGuarantees: [String]
    public let residualRisks: [String]

    public var id: String { quoteId }

    public init(
        quoteId: String,
        target: PrivateAIFundingTarget,
        sourceChainId: ShieldedChainId,
        destinationChainId: ShieldedChainId? = nil,
        sourceTokenSymbol: String,
        sourceTokenAddress: String? = nil,
        sourceAmountDecimal: String,
        destinationTokenSymbol: String? = nil,
        freshEphemeralAddress: String,
        destinationDepositAddress: String? = nil,
        addressIndex: UInt32,
        isolatedTorCircuitId: String,
        routeSummary: String,
        estimatedAiCreditsUsd: String,
        minReceivedDecimal: String,
        feeDecimal: String,
        chainlinkReferenceRateDecimal: String,
        chainlinkOracle: ChainlinkOracleReference,
        expiresAtUnix: Int64,
        exactQuoteSha256: String? = nil,
        privacyGuarantees: [String],
        residualRisks: [String]
    ) {
        let destChain = destinationChainId ?? target.destinationChainId
        let destSymbol = destinationTokenSymbol ?? target.destinationTokenSymbol

        self.quoteId = quoteId
        self.target = target
        self.sourceChainId = sourceChainId
        self.destinationChainId = destChain
        self.sourceTokenSymbol = sourceTokenSymbol
        self.sourceTokenAddress = sourceTokenAddress
        self.sourceAmountDecimal = sourceAmountDecimal
        self.destinationTokenSymbol = destSymbol
        self.freshEphemeralAddress = freshEphemeralAddress
        self.destinationDepositAddress = destinationDepositAddress
        self.addressIndex = addressIndex
        self.isolatedTorCircuitId = isolatedTorCircuitId
        self.routeSummary = routeSummary
        self.estimatedAiCreditsUsd = estimatedAiCreditsUsd
        self.minReceivedDecimal = minReceivedDecimal
        self.feeDecimal = feeDecimal
        self.chainlinkReferenceRateDecimal = chainlinkReferenceRateDecimal
        self.chainlinkOracle = chainlinkOracle
        self.expiresAtUnix = expiresAtUnix
        self.privacyGuarantees = privacyGuarantees
        self.residualRisks = residualRisks
        self.exactQuoteSha256 = exactQuoteSha256 ?? Self.canonicalDigest(
            quoteId: quoteId,
            target: target,
            sourceChainId: sourceChainId,
            destinationChainId: destChain,
            sourceTokenSymbol: sourceTokenSymbol,
            sourceTokenAddress: sourceTokenAddress,
            sourceAmountDecimal: sourceAmountDecimal,
            destinationTokenSymbol: destSymbol,
            freshEphemeralAddress: freshEphemeralAddress,
            destinationDepositAddress: destinationDepositAddress,
            addressIndex: addressIndex,
            isolatedTorCircuitId: isolatedTorCircuitId,
            routeSummary: routeSummary,
            estimatedAiCreditsUsd: estimatedAiCreditsUsd,
            minReceivedDecimal: minReceivedDecimal,
            feeDecimal: feeDecimal,
            chainlinkReferenceRateDecimal: chainlinkReferenceRateDecimal,
            chainlinkOracle: chainlinkOracle,
            expiresAtUnix: expiresAtUnix
        )
    }

    public func computeCanonicalSha256() -> String {
        Self.canonicalDigest(
            quoteId: quoteId,
            target: target,
            sourceChainId: sourceChainId,
            destinationChainId: destinationChainId,
            sourceTokenSymbol: sourceTokenSymbol,
            sourceTokenAddress: sourceTokenAddress,
            sourceAmountDecimal: sourceAmountDecimal,
            destinationTokenSymbol: destinationTokenSymbol,
            freshEphemeralAddress: freshEphemeralAddress,
            destinationDepositAddress: destinationDepositAddress,
            addressIndex: addressIndex,
            isolatedTorCircuitId: isolatedTorCircuitId,
            routeSummary: routeSummary,
            estimatedAiCreditsUsd: estimatedAiCreditsUsd,
            minReceivedDecimal: minReceivedDecimal,
            feeDecimal: feeDecimal,
            chainlinkReferenceRateDecimal: chainlinkReferenceRateDecimal,
            chainlinkOracle: chainlinkOracle,
            expiresAtUnix: expiresAtUnix
        )
    }

    public static func decodeRPC(_ data: Data) throws -> PrivateAIFundingQuote {
        try ShieldedWalletPhase2Codec.decoder().decode(PrivateAIFundingQuote.self, from: data)
    }

    public func encodeRPC() throws -> Data {
        try ShieldedWalletPhase2Codec.encoder().encode(self)
    }

    private static func canonicalDigest(
        quoteId: String,
        target: PrivateAIFundingTarget,
        sourceChainId: ShieldedChainId,
        destinationChainId: ShieldedChainId,
        sourceTokenSymbol: String,
        sourceTokenAddress: String?,
        sourceAmountDecimal: String,
        destinationTokenSymbol: String,
        freshEphemeralAddress: String,
        destinationDepositAddress: String? = nil,
        addressIndex: UInt32,
        isolatedTorCircuitId: String,
        routeSummary: String,
        estimatedAiCreditsUsd: String,
        minReceivedDecimal: String,
        feeDecimal: String,
        chainlinkReferenceRateDecimal: String,
        chainlinkOracle: ChainlinkOracleReference,
        expiresAtUnix: Int64
    ) -> String {
        var fields: [String] = [
            "cloak.private_ai_fund_quote.v1",
            quoteId,
            target.rawValue,
            String(sourceChainId.rawValue),
            String(destinationChainId.rawValue),
            sourceTokenSymbol.uppercased(),
            (sourceTokenAddress ?? "").lowercased(),
            sourceAmountDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            destinationTokenSymbol.uppercased(),
            freshEphemeralAddress.lowercased(),
            String(addressIndex),
            isolatedTorCircuitId.trimmingCharacters(in: .whitespacesAndNewlines),
            routeSummary,
            estimatedAiCreditsUsd.trimmingCharacters(in: .whitespacesAndNewlines),
            minReceivedDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            feeDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            chainlinkReferenceRateDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            chainlinkOracle.feedAddress.lowercased(),
            chainlinkOracle.pairLabel,
            chainlinkOracle.referenceRateDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            String(chainlinkOracle.updatedAtUnix),
            String(chainlinkOracle.heartbeatSeconds),
            chainlinkOracle.roundId ?? "",
            String(expiresAtUnix),
        ]
        if let dest = destinationDepositAddress?.trimmingCharacters(in: .whitespacesAndNewlines), !dest.isEmpty {
            fields.append(dest.lowercased())
        }
        let payload = fields.joined(separator: "\u{1F}")
        return SHA256.hash(data: Data(payload.utf8)).map { String(format: "%02x", $0) }.joined()
    }
}

/// Request sent to `cloak-wallet` JSON-RPC `private_ai_fund_execute`.
public struct PrivateAIFundingExecuteRequest: Codable, Hashable, Sendable {
    public let quoteId: String
    public let exactQuoteSha256: String
    public let freshEphemeralAddress: String
    public let isolatedTorCircuitId: String

    public init(
        quoteId: String,
        exactQuoteSha256: String,
        freshEphemeralAddress: String,
        isolatedTorCircuitId: String
    ) {
        self.quoteId = quoteId
        self.exactQuoteSha256 = exactQuoteSha256
        self.freshEphemeralAddress = freshEphemeralAddress
        self.isolatedTorCircuitId = isolatedTorCircuitId
    }

    public func encodeRPC() throws -> Data {
        try ShieldedWalletPhase2Codec.encoder().encode(self)
    }

    public static func decodeRPC(_ data: Data) throws -> PrivateAIFundingExecuteRequest {
        try ShieldedWalletPhase2Codec.decoder().decode(PrivateAIFundingExecuteRequest.self, from: data)
    }
}

/// Response returned by `cloak-wallet` JSON-RPC `private_ai_fund_execute`.
public struct PrivateAIFundingExecuteResponse: Codable, Hashable, Sendable {
    public let quoteId: String
    public let exactQuoteSha256: String
    public let freshEphemeralAddress: String
    public let destinationDepositAddress: String?
    public let txHash: String
    public let activationTxHash: String?
    public let activationStatus: String?
    public let status: ShieldedActivityStatus
    public let submittedAtUnix: Int64

    public init(
        quoteId: String,
        exactQuoteSha256: String,
        freshEphemeralAddress: String,
        destinationDepositAddress: String? = nil,
        txHash: String,
        activationTxHash: String? = nil,
        activationStatus: String? = nil,
        status: ShieldedActivityStatus,
        submittedAtUnix: Int64
    ) {
        self.quoteId = quoteId
        self.exactQuoteSha256 = exactQuoteSha256
        self.freshEphemeralAddress = freshEphemeralAddress
        self.destinationDepositAddress = destinationDepositAddress
        self.txHash = txHash
        self.activationTxHash = activationTxHash
        self.activationStatus = activationStatus
        self.status = status
        self.submittedAtUnix = submittedAtUnix
    }

    public var isActivated: Bool {
        activationStatus?.lowercased() == "activated"
    }

    public static func decodeRPC(_ data: Data) throws -> PrivateAIFundingExecuteResponse {
        try ShieldedWalletPhase2Codec.decoder().decode(PrivateAIFundingExecuteResponse.self, from: data)
    }
}

// MARK: - Fail-Closed Private AI Funding Verifier

/// Typed rejection reasons emitted by `PrivateAIFundingVerifier`.
public enum PrivateAIFundingRejectionReason: Hashable, Sendable, Identifiable {
    case profileBlocked(profile: SecurityProfile, target: PrivateAIFundingTarget)
    case missingIsolatedTorCircuit
    case invalidEIP55Address(field: String, address: String)
    case ephemeralAddressReused(address: String)
    case ephemeralAddressMatchesPublicEOA(address: String)
    case targetMismatch(expected: PrivateAIFundingTarget, actual: PrivateAIFundingTarget)
    case chainMismatch(field: String, expected: ShieldedChainId, actual: ShieldedChainId)
    case tokenMismatch(field: String, expected: String, actual: String)
    case sourceAmountMismatch(expected: String, actual: String)
    case invalidNumericField(field: String)
    case feeExceedsCeiling(feeRatioBps: Int, maxFeeRatioBps: Int)
    case slippageExceedsCeiling(actualBps: Int, ceilingBps: Int)
    case oracleRateMismatch
    case oracleStale(ageSeconds: Int64, heartbeatSeconds: Int)
    case oracleFutureSkew(skewSeconds: Int64)
    case minReceivedBelowOracleFloor(minReceived: String, floor: String)
    case quoteExpired(expiresAtUnix: Int64, nowUnix: Int64)
    case quoteLifetimeExceedsCeiling(lifetimeSeconds: Int64, maxLifetimeSeconds: Int64)
    case quoteHashMismatch
    case quoteAlreadyConsumed(exactQuoteSha256: String)

    public var id: String {
        switch self {
        case .profileBlocked(let p, let t): "profileBlocked:\(p.rawValue):\(t.rawValue)"
        case .missingIsolatedTorCircuit: "missingIsolatedTorCircuit"
        case .invalidEIP55Address(let f, _): "invalidEIP55Address:\(f)"
        case .ephemeralAddressReused(let a): "ephemeralAddressReused:\(a.lowercased())"
        case .ephemeralAddressMatchesPublicEOA(let a): "ephemeralAddressMatchesPublicEOA:\(a.lowercased())"
        case .targetMismatch(let e, let a): "targetMismatch:\(e.rawValue):\(a.rawValue)"
        case .chainMismatch(let f, let e, let a): "chainMismatch:\(f):\(e.rawValue):\(a.rawValue)"
        case .tokenMismatch(let f, let e, let a): "tokenMismatch:\(f):\(e):\(a)"
        case .sourceAmountMismatch(let e, let a): "sourceAmountMismatch:\(e):\(a)"
        case .invalidNumericField(let f): "invalidNumericField:\(f)"
        case .feeExceedsCeiling(let a, _): "feeExceedsCeiling:\(a)"
        case .slippageExceedsCeiling(let a, _): "slippageExceedsCeiling:\(a)"
        case .oracleRateMismatch: "oracleRateMismatch"
        case .oracleStale: "oracleStale"
        case .oracleFutureSkew: "oracleFutureSkew"
        case .minReceivedBelowOracleFloor: "minReceivedBelowOracleFloor"
        case .quoteExpired: "quoteExpired"
        case .quoteLifetimeExceedsCeiling: "quoteLifetimeExceedsCeiling"
        case .quoteHashMismatch: "quoteHashMismatch"
        case .quoteAlreadyConsumed(let h): "quoteAlreadyConsumed:\(h)"
        }
    }

    public var message: String {
        switch self {
        case .profileBlocked(let profile, let target):
            "Funding \(target.shortTitle) is blocked under \(profile.title). Update Settings → General → Connections to allow this rail."
        case .missingIsolatedTorCircuit:
            "An isolated Tor circuit is required to fund Private AI privately, but none is attached to this quote."
        case .invalidEIP55Address(let field, _):
            "Invalid or mis-checksummed Ethereum address in \(field) (strict EIP-55 check failed)."
        case .ephemeralAddressReused:
            "Address reuse blocked: this ephemeral funding address was already used previously. Request a fresh derivation index."
        case .ephemeralAddressMatchesPublicEOA:
            "Wallet linkage blocked: the funding address matches your known public wallet (EOA). Ephemeral funding requires a fresh unlinked address."
        case .targetMismatch(let expected, let actual):
            "Funding target mismatch: requested \(expected.shortTitle), quote returned \(actual.shortTitle)."
        case .chainMismatch(let field, let expected, let actual):
            "Chain mismatch in \(field): expected \(expected.displayName), got \(actual.displayName)."
        case .tokenMismatch(let field, let expected, let actual):
            "Token mismatch in \(field): expected \(expected), got \(actual)."
        case .sourceAmountMismatch(let expected, let actual):
            "Source amount mismatch: requested \(expected), quote returned \(actual)."
        case .invalidNumericField(let field):
            "Quote contains an invalid or non-positive number in \(field)."
        case .feeExceedsCeiling(let feeRatioBps, let maxFeeRatioBps):
            "Total fee (\(Self.formatBps(feeRatioBps))) exceeds the safety cap (\(Self.formatBps(maxFeeRatioBps)))."
        case .slippageExceedsCeiling(let actualBps, let ceilingBps):
            "Requested slippage (\(Self.formatBps(actualBps))) exceeds the maximum ceiling (\(Self.formatBps(ceilingBps)))."
        case .oracleRateMismatch:
            "Quoted Chainlink reference rate does not match the attached Chainlink oracle feed."
        case .oracleStale(let ageSeconds, let heartbeatSeconds):
            "Chainlink oracle price is stale (\(ageSeconds)s old; heartbeat limit is \(heartbeatSeconds)s)."
        case .oracleFutureSkew(let skewSeconds):
            "Chainlink oracle timestamp is \(skewSeconds)s in the future and cannot be trusted."
        case .minReceivedBelowOracleFloor(let minReceived, let floor):
            "Minimum received (\(minReceived)) is below the Chainlink + fee/slippage safety floor (\(floor))."
        case .quoteExpired:
            "This Private AI funding quote has expired. Request a fresh quote before confirming."
        case .quoteLifetimeExceedsCeiling(let lifetimeSeconds, let maxLifetimeSeconds):
            "Private AI funding quote lifetime (\(lifetimeSeconds)s) exceeds the maximum allowed safety ceiling (\(maxLifetimeSeconds)s)."
        case .quoteHashMismatch:
            "Quote integrity digest (exactQuoteSha256) does not match the quoted terms."
        case .quoteAlreadyConsumed:
            "This funding quote was already submitted. Request a fresh quote."
        }
    }

    private static func formatBps(_ bps: Int) -> String {
        String(format: "%.2f%%", Double(bps) / 100.0)
    }
}

/// Fail-closed verification result for `PrivateAIFundingVerifier`.
public struct PrivateAIFundingVerificationResult: Hashable, Sendable {
    public let isApproved: Bool
    public let reasons: [PrivateAIFundingRejectionReason]
    public let verifiedQuoteSha256: String?
    public let normalizedEphemeralAddress: String?

    public init(
        reasons: [PrivateAIFundingRejectionReason],
        verifiedQuoteSha256: String?,
        normalizedEphemeralAddress: String?
    ) {
        self.reasons = reasons
        self.isApproved = reasons.isEmpty
        self.verifiedQuoteSha256 = reasons.isEmpty ? verifiedQuoteSha256 : nil
        self.normalizedEphemeralAddress = reasons.isEmpty ? normalizedEphemeralAddress : nil
    }
}

/// Fail-closed verifier for 1-click "Fund Private AI From Shielded Pool".
public enum PrivateAIFundingVerifier {
    public struct Policy: Hashable, Sendable {
        /// Hard max slippage ceiling in bps (default 300 bps = 3.00%).
        public let hardMaxSlippageBps: Int
        /// Hard max fee ratio as a share of source amount (default 1500 bps = 15.00%, matching CrossRailBridgePolicy).
        public let maxFeeRatioBps: Int
        /// Extra oracle tolerance for cross-chain bridge spreads (default 250 bps = 2.50%).
        public let maxOracleSpreadBps: Int
        /// Require an isolated Tor circuit even under `.privateCloud`.
        public let requireIsolatedTorCircuit: Bool
        /// Hard upper ceiling on quote lifetime (`expiresAtUnix - nowUnix`, default 1800s = 30 min).
        public let maxQuoteLifetimeSeconds: Int64

        public init(
            hardMaxSlippageBps: Int = 300,
            maxFeeRatioBps: Int = 1500,
            maxOracleSpreadBps: Int = 250,
            requireIsolatedTorCircuit: Bool = true,
            maxQuoteLifetimeSeconds: Int64 = 1_800
        ) {
            self.hardMaxSlippageBps = hardMaxSlippageBps
            self.maxFeeRatioBps = maxFeeRatioBps
            self.maxOracleSpreadBps = maxOracleSpreadBps
            self.requireIsolatedTorCircuit = requireIsolatedTorCircuit
            self.maxQuoteLifetimeSeconds = maxQuoteLifetimeSeconds
        }

        public static let standard = Self()
    }

    public static func verify(
        quote: PrivateAIFundingQuote,
        against request: PrivateAIFundingQuoteRequest,
        securityProfile: SecurityProfile,
        previouslyUsedEphemeralAddresses: Set<String> = [],
        knownPublicEOAs: Set<String> = [],
        consumedQuoteHashes: Set<String> = [],
        nowUnix: Int64 = Int64(Date().timeIntervalSince1970),
        policy: Policy = .standard
    ) -> PrivateAIFundingVerificationResult {
        var reasons: [PrivateAIFundingRejectionReason] = []

        // 1. SecurityProfile enforcement (hard block under LocalOnly; enforce AnonCloud rail rules).
        if !request.target.isAllowed(under: securityProfile) {
            reasons.append(.profileBlocked(profile: securityProfile, target: request.target))
        }

        // 2. Isolated Tor circuit enforcement (mandatory under AnonCloud, request flag, or policy).
        let mustIsolateTor = securityProfile.enforcesTorAndCover
            || request.requireIsolatedTorCircuit
            || policy.requireIsolatedTorCircuit
        let circuit = quote.isolatedTorCircuitId.trimmingCharacters(in: .whitespacesAndNewlines)
        if mustIsolateTor && (circuit.count < 8 || circuit.contains(where: \.isWhitespace)) {
            reasons.append(.missingIsolatedTorCircuit)
        }

        // 3. Fresh ephemeral address validation: strict EIP-55 + ZERO reuse + ZERO main-EOA collision.
        let normalizedEphemeral = EthereumAddressValidator.normalizedHex(quote.freshEphemeralAddress, allowZero: false)
        if let normalizedEphemeral {
            let usedSet = Set(previouslyUsedEphemeralAddresses.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() })
            if usedSet.contains(normalizedEphemeral) {
                reasons.append(.ephemeralAddressReused(address: quote.freshEphemeralAddress))
            }
            let eoaSet = Set(knownPublicEOAs.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() })
            if eoaSet.contains(normalizedEphemeral) {
                reasons.append(.ephemeralAddressMatchesPublicEOA(address: quote.freshEphemeralAddress))
            }
        } else {
            reasons.append(.invalidEIP55Address(field: "freshEphemeralAddress", address: quote.freshEphemeralAddress))
        }

        // 3b. Optional Hop-2 provider destination address: strict EIP-55 + disjoint from main EOA & ephemeral.
        if let destRaw = quote.destinationDepositAddress?.trimmingCharacters(in: .whitespacesAndNewlines),
           !destRaw.isEmpty
        {
            if let normDest = EthereumAddressValidator.normalizedHex(destRaw, allowZero: false) {
                let eoaSet = Set(knownPublicEOAs.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() })
                if eoaSet.contains(normDest) {
                    reasons.append(.ephemeralAddressMatchesPublicEOA(address: destRaw))
                }
            } else {
                reasons.append(.invalidEIP55Address(field: "destinationDepositAddress", address: destRaw))
            }
        }

        // 4. Target, chain, and token binding.
        if quote.target != request.target {
            reasons.append(.targetMismatch(expected: request.target, actual: quote.target))
        }
        if quote.sourceChainId != request.sourceChainId {
            reasons.append(.chainMismatch(field: "sourceChainId", expected: request.sourceChainId, actual: quote.sourceChainId))
        }
        if quote.destinationChainId != request.target.destinationChainId {
            reasons.append(.chainMismatch(field: "destinationChainId", expected: request.target.destinationChainId, actual: quote.destinationChainId))
        }
        if quote.sourceTokenSymbol.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
            != request.sourceTokenSymbol.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
        {
            reasons.append(.tokenMismatch(field: "sourceTokenSymbol", expected: request.sourceTokenSymbol, actual: quote.sourceTokenSymbol))
        }
        if quote.destinationTokenSymbol.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
            != request.target.destinationTokenSymbol.uppercased()
        {
            reasons.append(.tokenMismatch(field: "destinationTokenSymbol", expected: request.target.destinationTokenSymbol, actual: quote.destinationTokenSymbol))
        }
        if let reqAddr = request.sourceTokenAddress, !reqAddr.isEmpty {
            guard let normReq = EthereumAddressValidator.normalizedHex(reqAddr, allowZero: false) else {
                reasons.append(.invalidEIP55Address(field: "request.sourceTokenAddress", address: reqAddr))
                return buildResult(reasons: reasons, quote: quote, normalizedEphemeral: normalizedEphemeral)
            }
            if let quoteAddr = quote.sourceTokenAddress, !quoteAddr.isEmpty {
                if let normQuote = EthereumAddressValidator.normalizedHex(quoteAddr, allowZero: false) {
                    if normQuote != normReq {
                        reasons.append(.tokenMismatch(field: "sourceTokenAddress", expected: reqAddr, actual: quoteAddr))
                    }
                } else {
                    reasons.append(.invalidEIP55Address(field: "sourceTokenAddress", address: quoteAddr))
                }
            } else {
                reasons.append(.tokenMismatch(field: "sourceTokenAddress", expected: reqAddr, actual: "native"))
            }
        } else if let quoteAddr = quote.sourceTokenAddress, !quoteAddr.isEmpty {
            if !EthereumAddressValidator.isValidAddress(quoteAddr, allowZero: false) {
                reasons.append(.invalidEIP55Address(field: "sourceTokenAddress", address: quoteAddr))
            }
            reasons.append(.tokenMismatch(field: "sourceTokenAddress", expected: "native", actual: quoteAddr))
        }

        // 5. Numeric validation, fee cap, slippage cap, and Chainlink oracle verification.
        let reqAmount = ShieldedDecimalParser.parsePOSIX(request.sourceAmountDecimal)
        let quoteAmount = ShieldedDecimalParser.parsePOSIX(quote.sourceAmountDecimal)
        let minReceived = ShieldedDecimalParser.parsePOSIX(quote.minReceivedDecimal)
        let fee = ShieldedDecimalParser.parsePOSIX(quote.feeDecimal)
        let estCredits = ShieldedDecimalParser.parsePOSIX(quote.estimatedAiCreditsUsd)
        let topRate = ShieldedDecimalParser.parsePOSIX(quote.chainlinkReferenceRateDecimal)
        let oracleRate = ShieldedDecimalParser.parsePOSIX(quote.chainlinkOracle.referenceRateDecimal)

        if reqAmount == nil || (reqAmount ?? 0) <= 0 {
            reasons.append(.invalidNumericField(field: "request.sourceAmountDecimal"))
        }
        if quoteAmount == nil || (quoteAmount ?? 0) <= 0 {
            reasons.append(.invalidNumericField(field: "sourceAmountDecimal"))
        } else if let reqAmount, let quoteAmount, reqAmount != quoteAmount {
            reasons.append(.sourceAmountMismatch(expected: request.sourceAmountDecimal, actual: quote.sourceAmountDecimal))
        }
        if minReceived == nil || (minReceived ?? 0) <= 0 {
            reasons.append(.invalidNumericField(field: "minReceivedDecimal"))
        }
        if fee == nil || (fee ?? -1) < 0 {
            reasons.append(.invalidNumericField(field: "feeDecimal"))
        }
        if estCredits == nil || (estCredits ?? 0) <= 0 {
            reasons.append(.invalidNumericField(field: "estimatedAiCreditsUsd"))
        }
        if topRate == nil || (topRate ?? 0) <= 0 {
            reasons.append(.invalidNumericField(field: "chainlinkReferenceRateDecimal"))
        }
        if oracleRate == nil || (oracleRate ?? 0) <= 0 {
            reasons.append(.invalidNumericField(field: "chainlinkOracle.referenceRateDecimal"))
        }
        if let topRate, let oracleRate, topRate != oracleRate {
            reasons.append(.oracleRateMismatch)
        }

        if request.maxSlippageBps < 0 || request.maxSlippageBps > policy.hardMaxSlippageBps {
            reasons.append(.slippageExceedsCeiling(actualBps: request.maxSlippageBps, ceilingBps: policy.hardMaxSlippageBps))
        }

        // Fee ratio check (fee denominated in source token units).
        if let quoteAmount, quoteAmount > 0, let fee, fee >= 0 {
            let feeRatioBps = Int(NSDecimalNumber(decimal: (fee / quoteAmount) * Decimal(10_000)).doubleValue.rounded(.up))
            if feeRatioBps > policy.maxFeeRatioBps {
                reasons.append(.feeExceedsCeiling(feeRatioBps: feeRatioBps, maxFeeRatioBps: policy.maxFeeRatioBps))
            }
        }

        // Chainlink oracle EIP-55 feed address, freshness, and min-received floor check.
        let oracle = quote.chainlinkOracle
        if !EthereumAddressValidator.isValidAddress(oracle.feedAddress, allowZero: false) {
            reasons.append(.invalidEIP55Address(field: "chainlinkOracle.feedAddress", address: oracle.feedAddress))
        }
        if oracle.isFutureSkewed(nowUnix: nowUnix) {
            reasons.append(.oracleFutureSkew(skewSeconds: oracle.futureSkewSeconds(nowUnix: nowUnix)))
        } else if oracle.isStale(nowUnix: nowUnix) {
            reasons.append(.oracleStale(ageSeconds: oracle.ageSeconds(nowUnix: nowUnix), heartbeatSeconds: oracle.heartbeatSeconds))
        }

        if let quoteAmount, quoteAmount > 0, let fee, fee >= 0, let oracleRate, oracleRate > 0, let minReceived, minReceived > 0 {
            let netSource = max(Decimal(0), quoteAmount - fee)
            let effectiveSlippageBps = min(max(0, request.maxSlippageBps), policy.hardMaxSlippageBps)
            let totalToleranceBps = effectiveSlippageBps + policy.maxOracleSpreadBps
            let tenThousand = Decimal(10_000)
            let factor = max(Decimal(0), (tenThousand - Decimal(totalToleranceBps)) / tenThousand)
            let floor = netSource * oracleRate * factor
            if minReceived < floor {
                reasons.append(
                    .minReceivedBelowOracleFloor(
                        minReceived: ShieldedDecimalParser.formattedDisplay(quote.minReceivedDecimal),
                        floor: ShieldedDecimalParser.formattedDisplay(NSDecimalNumber(decimal: floor).stringValue)
                    )
                )
            }
        }

        // 6. Quote expiry & upper TTL ceiling.
        if nowUnix >= quote.expiresAtUnix {
            reasons.append(.quoteExpired(expiresAtUnix: quote.expiresAtUnix, nowUnix: nowUnix))
        } else if quote.expiresAtUnix - nowUnix > policy.maxQuoteLifetimeSeconds {
            reasons.append(
                .quoteLifetimeExceedsCeiling(
                    lifetimeSeconds: quote.expiresAtUnix - nowUnix,
                    maxLifetimeSeconds: policy.maxQuoteLifetimeSeconds
                )
            )
        }

        // 7. Canonical exactQuoteSha256 & single-use replay protection.
        let expectedHash = quote.computeCanonicalSha256()
        let providedHash = quote.exactQuoteSha256.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if providedHash != expectedHash {
            reasons.append(.quoteHashMismatch)
        } else {
            let normalizedConsumed = Set(consumedQuoteHashes.map { $0.lowercased() })
            if normalizedConsumed.contains(expectedHash) {
                reasons.append(.quoteAlreadyConsumed(exactQuoteSha256: expectedHash))
            }
        }

        return buildResult(reasons: reasons, quote: quote, normalizedEphemeral: normalizedEphemeral)
    }

    private static func buildResult(
        reasons: [PrivateAIFundingRejectionReason],
        quote: PrivateAIFundingQuote,
        normalizedEphemeral: String?
    ) -> PrivateAIFundingVerificationResult {
        PrivateAIFundingVerificationResult(
            reasons: reasons,
            verifiedQuoteSha256: quote.computeCanonicalSha256(),
            normalizedEphemeralAddress: normalizedEphemeral
        )
    }
}

extension ConsumedSwapQuoteLedger {
    /// Atomically verifies a Private AI funding quote and consumes BOTH its canonical
    /// `exactQuoteSha256` and `freshEphemeralAddress` before broadcast.
    public func verifyAndConsumePrivateAIFunding(
        quote: PrivateAIFundingQuote,
        against request: PrivateAIFundingQuoteRequest,
        securityProfile: SecurityProfile,
        knownPublicEOAs: Set<String> = [],
        nowUnix: Int64 = Int64(Date().timeIntervalSince1970),
        policy: PrivateAIFundingVerifier.Policy = .standard
    ) -> PrivateAIFundingVerificationResult {
        let effectiveNowUnix = advanceAndClampClock(nowUnix)
        let result = PrivateAIFundingVerifier.verify(
            quote: quote,
            against: request,
            securityProfile: securityProfile,
            previouslyUsedEphemeralAddresses: snapshotUsedEphemeralAddresses(),
            knownPublicEOAs: knownPublicEOAs,
            consumedQuoteHashes: snapshotConsumedHashes(),
            nowUnix: effectiveNowUnix,
            policy: policy
        )
        if result.isApproved,
           let digest = result.verifiedQuoteSha256,
           let ephemeral = result.normalizedEphemeralAddress
        {
            _ = consumeQuoteHash(digest)
            _ = recordUsedEphemeralAddress(ephemeral)
        }
        return result
    }
}

// MARK: - Phase 3 Data Source Seam & Deterministic Preview Fixture Adapter

/// Clean seam enabling `ShieldedWalletView` to plug live `cloak-wallet` Phase 3 JSON-RPC
/// calls (`supported_chains`, `private_swap_quote`, `private_swap_execute`,
/// `private_ai_fund_quote`, `private_ai_fund_execute`) into Phase 3A SwiftUI views.
public protocol ShieldedWalletPhase3DataSource: Sendable {
    func loadSupportedChains() async throws -> SupportedChainsResponse
    func requestPrivateSwapQuote(_ request: PrivateSwapQuoteRequest) async throws -> PrivateSwapQuote
    func executePrivateSwap(_ request: PrivateSwapExecuteRequest) async throws -> PrivateSwapExecuteResponse
    func requestPrivateAIFundingQuote(_ request: PrivateAIFundingQuoteRequest) async throws -> PrivateAIFundingQuote
    func executePrivateAIFunding(_ request: PrivateAIFundingExecuteRequest) async throws -> PrivateAIFundingExecuteResponse
}

/// Deterministic offline fixture adapter (zero network calls) using verified EIP-55
/// checksummed addresses and valid canonical SHA-256 digests.
public struct ShieldedWalletPhase3PreviewSource: ShieldedWalletPhase3DataSource {
    // Official Ethereum mainnet USDC & Chainlink ETH/USD & USDC/USD feed addresses (EIP-55 checksummed).
    public static let mainnetUsdcAddress = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48"
    public static let baseUsdcAddress = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"
    public static let chainlinkEthUsdFeed = "0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419"
    public static let chainlinkUsdcUsdFeed = "0x8fFfFfd4AfB6115b954Bd326cbe7B4BA576818f6"
    public static let cowVaultRelayer = "0xC92E8bdf79f0507f65a392b0ab4667716BFE0110"

    // Deterministic EIP-55 checksummed preview ephemeral addresses (never real keys).
    public static let sampleEphemeralZkApi = "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"
    public static let sampleEphemeralVenice = "0xfB6916095ca1df60bB79Ce92cE3Ea74c37c5d359"
    public static let sampleEphemeralBoundless = "0xdbF03B407c01E7cD3CBea99509d93f8DDDC8C6FB"

    public let referenceNowUnix: Int64

    public init(referenceNowUnix: Int64 = Int64(Date().timeIntervalSince1970)) {
        self.referenceNowUnix = referenceNowUnix
    }

    public func loadSupportedChains() async throws -> SupportedChainsResponse {
        SupportedChainsResponse(chains: [
            SupportedChainInfo(
                chainId: .ethereum,
                availableRails: [.direct, .cow, .across, .cctp],
                supportedTokens: ["USDC", "ETH", "WETH"]
            ),
            SupportedChainInfo(
                chainId: .arbitrum,
                availableRails: [.direct, .cow, .across, .cctp],
                supportedTokens: ["USDC", "ETH"]
            ),
            SupportedChainInfo(
                chainId: .polygon,
                availableRails: [.direct, .across, .cctp],
                supportedTokens: ["USDC", "POL"]
            ),
            SupportedChainInfo(
                chainId: .base,
                availableRails: [.across, .cctp, .cow],
                supportedTokens: ["USDC", "ETH"]
            ),
            SupportedChainInfo(
                chainId: .arc,
                availableRails: [.cctp, .across],
                supportedTokens: ["USDC"]
            ),
            SupportedChainInfo(
                chainId: .tempo,
                availableRails: [.across],
                supportedTokens: ["USDC.e"]
            ),
            SupportedChainInfo(
                chainId: .sepolia,
                availableRails: [.direct, .across],
                supportedTokens: ["USDC", "ETH"]
            ),
            SupportedChainInfo(
                chainId: .localTestchain,
                availableRails: [.direct],
                supportedTokens: ["USDC", "ETH"]
            ),
        ])
    }

    public func requestPrivateSwapQuote(_ request: PrivateSwapQuoteRequest) async throws -> PrivateSwapQuote {
        let sellAmount = ShieldedDecimalParser.parsePOSIX(request.sellAmountDecimal) ?? Decimal(100)
        let isSameChain = request.sourceChainId == request.destinationChainId
        let rail = request.preferredRail ?? (isSameChain ? .cow : .across)

        let rate: Decimal
        let feedAddress: String
        let pairLabel: String
        if request.sellTokenSymbol.uppercased() == "USDC" && request.buyTokenSymbol.uppercased() == "ETH" {
            rate = Decimal(string: "0.0004")!
            feedAddress = Self.chainlinkEthUsdFeed
            pairLabel = "USDC / ETH"
        } else if request.sellTokenSymbol.uppercased() == "ETH" && request.buyTokenSymbol.uppercased() == "USDC" {
            rate = Decimal(2500)
            feedAddress = Self.chainlinkEthUsdFeed
            pairLabel = "ETH / USDC"
        } else {
            rate = Decimal(1)
            feedAddress = Self.chainlinkUsdcUsdFeed
            pairLabel = "\(request.sellTokenSymbol.uppercased()) / \(request.buyTokenSymbol.uppercased())"
        }

        let fee = sellAmount * Decimal(string: "0.0025")!
        let expectedBuy = (sellAmount - fee) * rate
        let slippageBps = min(max(10, request.maxSlippageBps), 50)
        let minBuy = expectedBuy * (Decimal(10_000) - Decimal(slippageBps)) / Decimal(10_000)

        return PrivateSwapQuote(
            quoteId: "preview-swap-\(request.sourceChainId.rawValue)-\(request.destinationChainId.rawValue)-\(referenceNowUnix)",
            rail: rail,
            sourceChainId: request.sourceChainId,
            destinationChainId: request.destinationChainId,
            sellTokenSymbol: request.sellTokenSymbol,
            sellTokenAddress: request.sellTokenAddress,
            buyTokenSymbol: request.buyTokenSymbol,
            buyTokenAddress: request.buyTokenAddress,
            sellAmountDecimal: request.sellAmountDecimal,
            expectedBuyAmountDecimal: NSDecimalNumber(decimal: expectedBuy).stringValue,
            minBuyAmountDecimal: NSDecimalNumber(decimal: minBuy).stringValue,
            feeDecimal: NSDecimalNumber(decimal: fee).stringValue,
            slippageBps: slippageBps,
            priceImpactBps: 18,
            chainlinkOracle: ChainlinkOracleReference(
                feedAddress: feedAddress,
                pairLabel: pairLabel,
                referenceRateDecimal: NSDecimalNumber(decimal: rate).stringValue,
                updatedAtUnix: referenceNowUnix - 45,
                heartbeatSeconds: 3600,
                roundId: "18446744073709561234"
            ),
            isolatedTorCircuitId: "tor-circuit-swap-\(referenceNowUnix)",
            routerAddress: Self.cowVaultRelayer,
            recipientAddress: request.recipientAddress,
            expiresAtUnix: referenceNowUnix + 180
        )
    }

    public func executePrivateSwap(_ request: PrivateSwapExecuteRequest) async throws -> PrivateSwapExecuteResponse {
        PrivateSwapExecuteResponse(
            quoteId: request.quoteId,
            exactQuoteSha256: request.exactQuoteSha256,
            txHash: "0x111122223333444455556666777788889999aaaabbbbccccddddeeeeffff1111",
            status: .pending,
            submittedAtUnix: referenceNowUnix
        )
    }

    public func requestPrivateAIFundingQuote(_ request: PrivateAIFundingQuoteRequest) async throws -> PrivateAIFundingQuote {
        let sourceAmount = ShieldedDecimalParser.parsePOSIX(request.sourceAmountDecimal) ?? Decimal(25)
        let fee = sourceAmount * Decimal(string: "0.005")!
        let netSource = max(Decimal(0), sourceAmount - fee)

        let ephemeral: String
        let routeSummary: String
        let rate: Decimal
        let feedAddress: String
        let pairLabel: String
        let creditsUsd: Decimal

        switch request.target {
        case .zkapiEth:
            ephemeral = Self.sampleEphemeralZkApi
            routeSummary = "\(request.sourceChainId.shortName) RAILGUN → Fresh one-time zkAPI ETH deposit address"
            rate = request.sourceTokenSymbol.uppercased() == "ETH" ? Decimal(1) : Decimal(string: "0.0004")!
            feedAddress = Self.chainlinkEthUsdFeed
            pairLabel = request.sourceTokenSymbol.uppercased() == "ETH" ? "ETH / ETH" : "USDC / ETH"
            creditsUsd = request.sourceTokenSymbol.uppercased() == "ETH" ? netSource * Decimal(2500) : netSource
        case .veniceBaseUsdc:
            ephemeral = Self.sampleEphemeralVenice
            routeSummary = "\(request.sourceChainId.shortName) RAILGUN → Across → Fresh one-time Base USDC address (Venice USD/DIEM)"
            rate = Decimal(1)
            feedAddress = Self.chainlinkUsdcUsdFeed
            pairLabel = "USDC / USD"
            creditsUsd = netSource
        case .boundlessTempoUsdce:
            ephemeral = Self.sampleEphemeralBoundless
            routeSummary = "\(request.sourceChainId.shortName) RAILGUN → Across → Fresh one-time Tempo USDC.e address (Boundless)"
            rate = Decimal(1)
            feedAddress = Self.chainlinkUsdcUsdFeed
            pairLabel = "USDC / USDC.e"
            creditsUsd = netSource
        }

        let minReceived = netSource * rate * Decimal(string: "0.995")!
        let rateText = NSDecimalNumber(decimal: rate).stringValue

        return PrivateAIFundingQuote(
            quoteId: "preview-aifund-\(request.target.rawValue)-\(referenceNowUnix)",
            target: request.target,
            sourceChainId: request.sourceChainId,
            destinationChainId: request.target.destinationChainId,
            sourceTokenSymbol: request.sourceTokenSymbol,
            sourceTokenAddress: request.sourceTokenAddress,
            sourceAmountDecimal: request.sourceAmountDecimal,
            destinationTokenSymbol: request.target.destinationTokenSymbol,
            freshEphemeralAddress: ephemeral,
            destinationDepositAddress: request.destinationDepositAddress,
            addressIndex: 1,
            isolatedTorCircuitId: "tor-circuit-aifund-\(request.target.rawValue)-\(referenceNowUnix)",
            routeSummary: routeSummary,
            estimatedAiCreditsUsd: NSDecimalNumber(decimal: creditsUsd).stringValue,
            minReceivedDecimal: NSDecimalNumber(decimal: minReceived).stringValue,
            feeDecimal: NSDecimalNumber(decimal: fee).stringValue,
            chainlinkReferenceRateDecimal: rateText,
            chainlinkOracle: ChainlinkOracleReference(
                feedAddress: feedAddress,
                pairLabel: pairLabel,
                referenceRateDecimal: rateText,
                updatedAtUnix: referenceNowUnix - 30,
                heartbeatSeconds: 3600,
                roundId: "18446744073709561299"
            ),
            expiresAtUnix: referenceNowUnix + 180,
            privacyGuarantees: [
                "Derives a fresh single-use ephemeral address that is never reused and never linked to your main public wallet.",
                "Broadcasts and checks status over a dedicated isolated Tor circuit.",
                "Verifies Chainlink reference pricing, slippage floor, and exact quote SHA-256 before signing.",
            ],
            residualRisks: [
                "The destination deposit amount and timestamp are visible on \(request.target.destinationChainId.displayName).",
                "Funding immediately after shielding a matching amount can weaken timing unlinkability.",
            ]
        )
    }

    public func executePrivateAIFunding(_ request: PrivateAIFundingExecuteRequest) async throws -> PrivateAIFundingExecuteResponse {
        PrivateAIFundingExecuteResponse(
            quoteId: request.quoteId,
            exactQuoteSha256: request.exactQuoteSha256,
            freshEphemeralAddress: request.freshEphemeralAddress,
            txHash: "0x22223333444455556666777788889999aaaabbbbccccddddeeeeffff22222222",
            status: .pending,
            submittedAtUnix: referenceNowUnix
        )
    }
}

// MARK: - Stranded-Funds-Proof Ephemeral AI Vault Recovery & Live Privacy Audit Models

/// Live on-chain & persisted status of a single-use Private AI funding ephemeral HD vault.
public struct EphemeralVaultStatus: Codable, Hashable, Sendable, Identifiable {
    public let addressIndex: UInt32
    public let ephemeralAddress: String
    public let target: String
    public let destinationChainId: UInt64
    public let tokenSymbol: String
    public let fundedAmountDecimal: String
    public let liveUsdcDecimal: String
    public let liveEthDecimal: String
    public let fundingTxHash: String
    public let destinationDepositAddress: String?
    public let activationTxHash: String?
    public let activationStatus: String?
    public let createdAtUnix: Int64
    public let status: String
    public let sweepTxHash: String?

    public var id: UInt32 { addressIndex }

    public var isActivated: Bool {
        status.lowercased() == "activated" || activationStatus?.lowercased() == "activated"
    }

    public var hasRecoverableBalance: Bool {
        let usdc = ShieldedDecimalParser.parsePOSIX(liveUsdcDecimal) ?? 0
        let eth = ShieldedDecimalParser.parsePOSIX(liveEthDecimal) ?? 0
        return usdc > 0 || eth > Decimal(string: "0.003")!
    }

    public var isSwept: Bool {
        status.lowercased() == "swept"
    }
}

public struct EphemeralVaultsResponse: Codable, Hashable, Sendable {
    public let vaults: [EphemeralVaultStatus]

    public init(vaults: [EphemeralVaultStatus]) {
        self.vaults = vaults
    }

    public static func decodeRPC(_ data: Data) throws -> EphemeralVaultsResponse {
        try ShieldedWalletPhase2Codec.decoder().decode(EphemeralVaultsResponse.self, from: data)
    }
}

public struct SweepEphemeralRequest: Codable, Hashable, Sendable {
    public let addressIndex: UInt32

    public init(addressIndex: UInt32) {
        self.addressIndex = addressIndex
    }

    public func encodeRPC() throws -> Data {
        try ShieldedWalletPhase2Codec.encoder().encode(self)
    }
}

public struct SweepEphemeralResponse: Codable, Hashable, Sendable {
    public let addressIndex: UInt32
    public let ephemeralAddress: String
    public let sweptTokenSymbol: String
    public let sweptAmountDecimal: String
    public let destinationPrivateAddress: String
    public let txHash: String
    public let status: String

    public static func decodeRPC(_ data: Data) throws -> SweepEphemeralResponse {
        try ShieldedWalletPhase2Codec.decoder().decode(SweepEphemeralResponse.self, from: data)
    }
}

/// Five-layer cryptographic posture decomposition (Phase 5 honest security boundary).
public struct ShieldedCryptoPosture: Codable, Hashable, Sendable {
    public let accountAuthorization: String
    public let applicationProofAndWrapper: String
    public let privacyRailSpendAuth: String
    public let noteEncryption: String
    public let recoveryAndUpgradeAuthority: String
}

/// Complete 11-class Tor network-privacy request inventory reported by `privacy_audit`.
public struct NetworkPrivacyInventory: Codable, Hashable, Sendable {
    public let tlsResumptionDisabled: Bool
    public let zeroWitnessEgressGuard: Bool
    public let isolatedTorRequestClasses: [String]
}

/// Phase 5 experimental `leanPCS` / Daisugi status DTO (`leanPcsStatus`).
public struct LeanPcsStatusResponse: Codable, Hashable, Sendable {
    public let experimentalEnabled: Bool
    public let profileId: String
    public let dialect: String
    public let hidingMode: String
    public let isZeroKnowledge: Bool
    public let interoperatingExecutionClients: UInt8
    public let derivationProfileId: String
    public let derivationKeyType: String
    public let pqPublicKeyHex: String?
    public let cryptoPosture: ShieldedCryptoPosture
    public let unsatisfiedProductionGates: [String]

    public static func decodeRPC(_ data: Data) throws -> LeanPcsStatusResponse {
        try ShieldedWalletPhase2Codec.decoder().decode(LeanPcsStatusResponse.self, from: data)
    }
}

/// Phase 5 Milestone A synthetic non-ZK membership proof telemetry (`leanPcsProvePrototypeMembership`).
public struct LeanPcsProveResponse: Codable, Hashable, Sendable {
    public let profileId: String
    public let hidingMode: String
    public let isZeroKnowledge: Bool
    public let statementHex: String
    public let verifierKeyHex: String
    public let calldataBytes: Int
    public let proveTimeUs: UInt64
    public let verifyTimeUs: UInt64
    public let peakRssBytes: UInt64
    public let verifiedLocally: Bool
    public let warning: String

    public static func decodeRPC(_ data: Data) throws -> LeanPcsProveResponse {
        try ShieldedWalletPhase2Codec.decoder().decode(LeanPcsProveResponse.self, from: data)
    }
}

/// Phase 5 real upstream `leanEthereum/leanPCS` WHIR `pcs_claim` (`n = 15..28`) telemetry
/// (`leanPcsProveWhirClaim`). Explicitly non-ZK (`NonZkPrototypeGf192`, synthetic data only).
public struct LeanPcsWhirResponse: Codable, Hashable, Sendable {
    public let profileId: String
    public let hidingMode: String
    public let isZeroKnowledge: Bool
    public let numVariables: UInt8
    public let committedWords: Int
    public let claimWireBytes: Int
    public let claimHashHex: String
    public let commitTimeUs: UInt64
    public let openTimeUs: UInt64
    public let verifyTimeUs: UInt64
    public let streamElements: Int
    public let merkleBatchCount: Int
    public let verifiedByUpstreamWhir: Bool
    public let peakRssBytes: UInt64
    public let warning: String

    public static func decodeRPC(_ data: Data) throws -> LeanPcsWhirResponse {
        try ShieldedWalletPhase2Codec.decoder().decode(LeanPcsWhirResponse.self, from: data)
    }
}

/// Real live cryptographic, storage, artifact, oracle, and ephemeral-hygiene self-audit
/// returned by `cloak-wallet` JSON-RPC `privacy_audit`.
public struct PrivacyAuditReport: Codable, Hashable, Sendable {
    public let chainId: UInt64
    public let auditedAtUnix: Int64
    public let stateFileEncryptedV2: Bool
    public let statePermissionsOctal: String
    public let opaqueStateFilename: Bool
    public let artifactsVerifiedCount: Int
    public let artifactsTotalPinned: Int
    public let tamperedArtifactPaths: [String]
    public let rpcQuorumCount: Int
    public let rpcQuorumAgreed: Bool
    public let chainlinkLive: Bool
    public let ethUsdPrice: String?
    public let usdcUsdPrice: String?
    public let oracleAgeSeconds: Int64?
    public let poiPosture: String
    public let tlsResumptionDisabled: Bool
    public let ephemeralVaultCount: Int
    public let ephemeralReuseCount: Int
    public let mainEoaCollisionCount: Int
    public let consumedQuoteCount: Int
    public let cryptoPosture: ShieldedCryptoPosture?
    public let networkPrivacyInventory: NetworkPrivacyInventory?

    public init(
        chainId: UInt64,
        auditedAtUnix: Int64,
        stateFileEncryptedV2: Bool,
        statePermissionsOctal: String,
        opaqueStateFilename: Bool,
        artifactsVerifiedCount: Int,
        artifactsTotalPinned: Int,
        tamperedArtifactPaths: [String],
        rpcQuorumCount: Int,
        rpcQuorumAgreed: Bool,
        chainlinkLive: Bool,
        ethUsdPrice: String?,
        usdcUsdPrice: String?,
        oracleAgeSeconds: Int64?,
        poiPosture: String,
        tlsResumptionDisabled: Bool,
        ephemeralVaultCount: Int,
        ephemeralReuseCount: Int,
        mainEoaCollisionCount: Int,
        consumedQuoteCount: Int,
        cryptoPosture: ShieldedCryptoPosture? = nil,
        networkPrivacyInventory: NetworkPrivacyInventory? = nil
    ) {
        self.chainId = chainId
        self.auditedAtUnix = auditedAtUnix
        self.stateFileEncryptedV2 = stateFileEncryptedV2
        self.statePermissionsOctal = statePermissionsOctal
        self.opaqueStateFilename = opaqueStateFilename
        self.artifactsVerifiedCount = artifactsVerifiedCount
        self.artifactsTotalPinned = artifactsTotalPinned
        self.tamperedArtifactPaths = tamperedArtifactPaths
        self.rpcQuorumCount = rpcQuorumCount
        self.rpcQuorumAgreed = rpcQuorumAgreed
        self.chainlinkLive = chainlinkLive
        self.ethUsdPrice = ethUsdPrice
        self.usdcUsdPrice = usdcUsdPrice
        self.oracleAgeSeconds = oracleAgeSeconds
        self.poiPosture = poiPosture
        self.tlsResumptionDisabled = tlsResumptionDisabled
        self.ephemeralVaultCount = ephemeralVaultCount
        self.ephemeralReuseCount = ephemeralReuseCount
        self.mainEoaCollisionCount = mainEoaCollisionCount
        self.consumedQuoteCount = consumedQuoteCount
        self.cryptoPosture = cryptoPosture
        self.networkPrivacyInventory = networkPrivacyInventory
    }

    public var allCriticalChecksPassing: Bool {
        stateFileEncryptedV2
            && statePermissionsOctal == "0600"
            && opaqueStateFilename
            && tamperedArtifactPaths.isEmpty
            && tlsResumptionDisabled
            && ephemeralReuseCount == 0
            && mainEoaCollisionCount == 0
    }

    public static func decodeRPC(_ data: Data) throws -> PrivacyAuditReport {
        try ShieldedWalletPhase2Codec.decoder().decode(PrivacyAuditReport.self, from: data)
    }

    /// Formats a redacted, zero-secret verification receipt suitable for copying or support audits.
    public func redactedProofSummary(torStatus: String, securityProfileTitle: String) -> String {
        let iso = Date(timeIntervalSince1970: TimeInterval(auditedAtUnix)).formatted(
            Date.ISO8601FormatStyle(timeZone: .gmt)
        )
        let oracleSummary: String = if chainlinkLive, let eth = ethUsdPrice, let usdc = usdcUsdPrice {
            "LIVE (ETH/USD=\(eth), USDC/USD=\(usdc), age=\(oracleAgeSeconds ?? 0)s)"
        } else {
            "UNAVAILABLE"
        }
        return [
            "Regents Cloak Shielded Wallet — Live Privacy Self-Audit (Redacted)",
            "Audited UTC: \(iso)",
            "Chain ID: \(chainId) | Profile: \(securityProfileTitle)",
            "Transport: \(torStatus) | TLS Session Resumption: \(tlsResumptionDisabled ? "DISABLED" : "ENABLED")",
            "State Storage: CSW2 AEAD=\(stateFileEncryptedV2) | Perms=\(statePermissionsOctal) | OpaqueFilename=\(opaqueStateFilename)",
            "Circuit Artifacts (SHA-256): \(artifactsVerifiedCount)/\(artifactsTotalPinned) verified | Tampered=\(tamperedArtifactPaths.count)",
            "RPC Quorum: \(rpcQuorumCount) endpoint(s) | LiveAgreement=\(rpcQuorumAgreed)",
            "Chainlink Oracles: \(oracleSummary)",
            "POI Posture: \(poiPosture)",
            "Ephemeral AI Vaults: \(ephemeralVaultCount) derived | Reuse=\(ephemeralReuseCount) | MainEOACollisions=\(mainEoaCollisionCount) | BurnedQuotes=\(consumedQuoteCount)",
        ].joined(separator: "\n")
    }
}
#endif
