import CryptoKit
import Foundation

public enum PrivateAIFundingTarget: String, Codable, Hashable, Sendable, CaseIterable, Identifiable {
    case zkapiEth, veniceBaseUsdc, boundlessTempoUsdce
    public var id: Self { self }
    public var title: String { switch self { case .zkapiEth: "zkAPI (Anon Inference)"; case .veniceBaseUsdc: "Venice (Base USDC)"; case .boundlessTempoUsdce: "Boundless (Tempo USDC.e)" } }
    public var shortTitle: String { switch self { case .zkapiEth: "zkAPI ETH"; case .veniceBaseUsdc: "Venice USDC"; case .boundlessTempoUsdce: "Boundless USDC.e" } }
    public var subtitle: String {
        switch self {
        case .zkapiEth: "Fresh one-time ETH deposit address for anonymous zero-knowledge AI keys over Tor."
        case .veniceBaseUsdc: "Fresh one-time Base USDC address for USD/DIEM inference credits without linking your main wallet."
        case .boundlessTempoUsdce: "Fresh one-time Tempo USDC.e address for Boundless pay-per-prompt funding without linking your main wallet."
        }
    }
    public var systemImage: String { switch self { case .zkapiEth: "theatermasks"; case .veniceBaseUsdc: "sparkles"; case .boundlessTempoUsdce: "bolt.shield" } }
    public var destinationChainId: ShieldedChainId { switch self { case .zkapiEth: .ethereum; case .veniceBaseUsdc: .base; case .boundlessTempoUsdce: .tempo } }
    public var destinationTokenSymbol: String { switch self { case .zkapiEth: "ETH"; case .veniceBaseUsdc: "USDC"; case .boundlessTempoUsdce: "USDC.e" } }
    public var defaultRail: ShieldedBridgeRail { self == .zkapiEth ? .direct : .across }
    public var presetSourceAmounts: [String] { self == .zkapiEth ? ["0.01", "0.025", "0.05"] : ["10", "25", "50"] }
    public func isAllowed(under profile: SecurityProfile) -> Bool { self == .zkapiEth ? profile.allowsZkAPI : profile.allowsTokenInference }

    public init(from decoder: any Decoder) throws {
        self = try decodeNormalizedEnum(decoder, typeName: "PrivateAIFundingTarget") {
            switch $0 { case "zkapieth", "zkapi": .zkapiEth; case "venicebaseusdc", "veniceusdc", "venice": .veniceBaseUsdc; case "boundlesstempousdce", "boundlessusdce", "tempo", "boundless": .boundlessTempoUsdce; default: nil }
        }
    }
}

public struct PrivateAIFundingQuoteRequest: ShieldedRPCModel, Hashable, Sendable {
    public let target: PrivateAIFundingTarget; public let sourceChainId: ShieldedChainId
    public let sourceTokenSymbol, sourceAmountDecimal: String; public let sourceTokenAddress, destinationDepositAddress: String?
    public let maxSlippageBps: Int; public let requireIsolatedTorCircuit: Bool

    public init(target: PrivateAIFundingTarget, sourceChainId: ShieldedChainId = .ethereum, sourceTokenSymbol: String, sourceTokenAddress: String? = nil, sourceAmountDecimal: String, maxSlippageBps: Int = 50, requireIsolatedTorCircuit: Bool = true, destinationDepositAddress: String? = nil) {
        self.target = target; self.sourceChainId = sourceChainId; self.sourceTokenSymbol = sourceTokenSymbol; self.sourceTokenAddress = sourceTokenAddress
        self.sourceAmountDecimal = sourceAmountDecimal; self.maxSlippageBps = maxSlippageBps; self.requireIsolatedTorCircuit = requireIsolatedTorCircuit; self.destinationDepositAddress = destinationDepositAddress
    }
}

public struct PrivateAIFundingQuote: ShieldedRPCModel, Hashable, Sendable, Identifiable {
    public let quoteId: String; public let target: PrivateAIFundingTarget; public let sourceChainId, destinationChainId: ShieldedChainId
    public let sourceTokenSymbol, sourceAmountDecimal, destinationTokenSymbol, freshEphemeralAddress: String
    public let sourceTokenAddress, destinationDepositAddress: String?; public let addressIndex: UInt32
    public let isolatedTorCircuitId, routeSummary, estimatedAiCreditsUsd, minReceivedDecimal, feeDecimal, chainlinkReferenceRateDecimal, exactQuoteSha256: String
    public let chainlinkOracle: ChainlinkOracleReference; public let expiresAtUnix: Int64; public let privacyGuarantees, residualRisks: [String]
    public var id: String { quoteId }

    public init(
        quoteId: String, target: PrivateAIFundingTarget, sourceChainId: ShieldedChainId, destinationChainId: ShieldedChainId? = nil,
        sourceTokenSymbol: String, sourceTokenAddress: String? = nil, sourceAmountDecimal: String, destinationTokenSymbol: String? = nil,
        freshEphemeralAddress: String, destinationDepositAddress: String? = nil, addressIndex: UInt32, isolatedTorCircuitId: String,
        routeSummary: String, estimatedAiCreditsUsd: String, minReceivedDecimal: String, feeDecimal: String, chainlinkReferenceRateDecimal: String,
        chainlinkOracle: ChainlinkOracleReference, expiresAtUnix: Int64, exactQuoteSha256: String? = nil, privacyGuarantees: [String], residualRisks: [String]
    ) {
        let destChain = destinationChainId ?? target.destinationChainId, destSymbol = destinationTokenSymbol ?? target.destinationTokenSymbol
        self.quoteId = quoteId; self.target = target; self.sourceChainId = sourceChainId; self.destinationChainId = destChain
        self.sourceTokenSymbol = sourceTokenSymbol; self.sourceTokenAddress = sourceTokenAddress; self.sourceAmountDecimal = sourceAmountDecimal
        self.destinationTokenSymbol = destSymbol; self.freshEphemeralAddress = freshEphemeralAddress; self.destinationDepositAddress = destinationDepositAddress
        self.addressIndex = addressIndex; self.isolatedTorCircuitId = isolatedTorCircuitId; self.routeSummary = routeSummary
        self.estimatedAiCreditsUsd = estimatedAiCreditsUsd; self.minReceivedDecimal = minReceivedDecimal; self.feeDecimal = feeDecimal
        self.chainlinkReferenceRateDecimal = chainlinkReferenceRateDecimal; self.chainlinkOracle = chainlinkOracle; self.expiresAtUnix = expiresAtUnix
        self.privacyGuarantees = privacyGuarantees; self.residualRisks = residualRisks
        self.exactQuoteSha256 = exactQuoteSha256 ?? Self.canonicalDigest(quoteId: quoteId, target: target, sourceChainId: sourceChainId, destinationChainId: destChain, sourceTokenSymbol: sourceTokenSymbol, sourceTokenAddress: sourceTokenAddress, sourceAmountDecimal: sourceAmountDecimal, destinationTokenSymbol: destSymbol, freshEphemeralAddress: freshEphemeralAddress, destinationDepositAddress: destinationDepositAddress, addressIndex: addressIndex, isolatedTorCircuitId: isolatedTorCircuitId, routeSummary: routeSummary, estimatedAiCreditsUsd: estimatedAiCreditsUsd, minReceivedDecimal: minReceivedDecimal, feeDecimal: feeDecimal, chainlinkReferenceRateDecimal: chainlinkReferenceRateDecimal, chainlinkOracle: chainlinkOracle, expiresAtUnix: expiresAtUnix)
    }

    public func computeCanonicalSha256() -> String {
        Self.canonicalDigest(quoteId: quoteId, target: target, sourceChainId: sourceChainId, destinationChainId: destinationChainId, sourceTokenSymbol: sourceTokenSymbol, sourceTokenAddress: sourceTokenAddress, sourceAmountDecimal: sourceAmountDecimal, destinationTokenSymbol: destinationTokenSymbol, freshEphemeralAddress: freshEphemeralAddress, destinationDepositAddress: destinationDepositAddress, addressIndex: addressIndex, isolatedTorCircuitId: isolatedTorCircuitId, routeSummary: routeSummary, estimatedAiCreditsUsd: estimatedAiCreditsUsd, minReceivedDecimal: minReceivedDecimal, feeDecimal: feeDecimal, chainlinkReferenceRateDecimal: chainlinkReferenceRateDecimal, chainlinkOracle: chainlinkOracle, expiresAtUnix: expiresAtUnix)
    }

    private static func canonicalDigest(
        quoteId: String, target: PrivateAIFundingTarget, sourceChainId: ShieldedChainId, destinationChainId: ShieldedChainId,
        sourceTokenSymbol: String, sourceTokenAddress: String?, sourceAmountDecimal: String, destinationTokenSymbol: String,
        freshEphemeralAddress: String, destinationDepositAddress: String? = nil, addressIndex: UInt32, isolatedTorCircuitId: String,
        routeSummary: String, estimatedAiCreditsUsd: String, minReceivedDecimal: String, feeDecimal: String,
        chainlinkReferenceRateDecimal: String, chainlinkOracle: ChainlinkOracleReference, expiresAtUnix: Int64
    ) -> String {
        var fields = [
            "cloak.private_ai_fund_quote.v1", quoteId, target.rawValue, String(sourceChainId.rawValue), String(destinationChainId.rawValue),
            sourceTokenSymbol.uppercased(), (sourceTokenAddress ?? "").lowercased(), sourceAmountDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            destinationTokenSymbol.uppercased(), freshEphemeralAddress.lowercased(), String(addressIndex),
            isolatedTorCircuitId.trimmingCharacters(in: .whitespacesAndNewlines), routeSummary,
            estimatedAiCreditsUsd.trimmingCharacters(in: .whitespacesAndNewlines), minReceivedDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            feeDecimal.trimmingCharacters(in: .whitespacesAndNewlines), chainlinkReferenceRateDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            chainlinkOracle.feedAddress.lowercased(), chainlinkOracle.pairLabel, chainlinkOracle.referenceRateDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            String(chainlinkOracle.updatedAtUnix), String(chainlinkOracle.heartbeatSeconds), chainlinkOracle.roundId ?? "", String(expiresAtUnix),
        ]
        if let dest = destinationDepositAddress?.trimmingCharacters(in: .whitespacesAndNewlines), !dest.isEmpty { fields.append(dest.lowercased()) }
        return canonicalSha256Hex(fields)
    }
}

public struct PrivateAIFundingExecuteRequest: ShieldedRPCModel, Hashable, Sendable {
    public let quoteId, exactQuoteSha256, freshEphemeralAddress, isolatedTorCircuitId: String
    public init(quoteId: String, exactQuoteSha256: String, freshEphemeralAddress: String, isolatedTorCircuitId: String) {
        self.quoteId = quoteId; self.exactQuoteSha256 = exactQuoteSha256; self.freshEphemeralAddress = freshEphemeralAddress; self.isolatedTorCircuitId = isolatedTorCircuitId
    }
}

public struct PrivateAIFundingExecuteResponse: ShieldedRPCModel, Hashable, Sendable {
    public let quoteId, exactQuoteSha256, freshEphemeralAddress, txHash: String
    public let destinationDepositAddress, activationTxHash, activationStatus: String?
    public let status: ShieldedActivityStatus; public let submittedAtUnix: Int64

    public init(quoteId: String, exactQuoteSha256: String, freshEphemeralAddress: String, destinationDepositAddress: String? = nil, txHash: String, activationTxHash: String? = nil, activationStatus: String? = nil, status: ShieldedActivityStatus, submittedAtUnix: Int64) {
        self.quoteId = quoteId; self.exactQuoteSha256 = exactQuoteSha256; self.freshEphemeralAddress = freshEphemeralAddress
        self.destinationDepositAddress = destinationDepositAddress; self.txHash = txHash; self.activationTxHash = activationTxHash
        self.activationStatus = activationStatus; self.status = status; self.submittedAtUnix = submittedAtUnix
    }
    public var isActivated: Bool { activationStatus?.lowercased() == "activated" }
}

public enum PrivateAIFundingRejectionReason: Hashable, Sendable, Identifiable {
    case profileBlocked(profile: SecurityProfile, target: PrivateAIFundingTarget), missingIsolatedTorCircuit
    case invalidEIP55Address(field: String, address: String), ephemeralAddressReused(address: String), ephemeralAddressMatchesPublicEOA(address: String)
    case targetMismatch(expected: PrivateAIFundingTarget, actual: PrivateAIFundingTarget), chainMismatch(field: String, expected: ShieldedChainId, actual: ShieldedChainId)
    case tokenMismatch(field: String, expected: String, actual: String), sourceAmountMismatch(expected: String, actual: String), invalidNumericField(field: String)
    case feeExceedsCeiling(feeRatioBps: Int, maxFeeRatioBps: Int), slippageExceedsCeiling(actualBps: Int, ceilingBps: Int)
    case oracleRateMismatch, oracleStale(ageSeconds: Int64, heartbeatSeconds: Int), oracleFutureSkew(skewSeconds: Int64)
    case minReceivedBelowOracleFloor(minReceived: String, floor: String), quoteExpired(expiresAtUnix: Int64, nowUnix: Int64)
    case quoteLifetimeExceedsCeiling(lifetimeSeconds: Int64, maxLifetimeSeconds: Int64), quoteHashMismatch, quoteAlreadyConsumed(exactQuoteSha256: String)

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
        case .feeExceedsCeiling(let a, _): "feeExceedsCeiling:\(a)"; case .slippageExceedsCeiling(let a, _): "slippageExceedsCeiling:\(a)"
        case .oracleRateMismatch: "oracleRateMismatch"; case .oracleStale: "oracleStale"; case .oracleFutureSkew: "oracleFutureSkew"
        case .minReceivedBelowOracleFloor: "minReceivedBelowOracleFloor"; case .quoteExpired: "quoteExpired"
        case .quoteLifetimeExceedsCeiling: "quoteLifetimeExceedsCeiling"; case .quoteHashMismatch: "quoteHashMismatch"
        case .quoteAlreadyConsumed(let h): "quoteAlreadyConsumed:\(h)"
        }
    }

    public var message: String {
        switch self {
        case .profileBlocked(let p, let t): "Funding \(t.shortTitle) is blocked under \(p.title). Update Settings → General → Connections to allow this rail."
        case .missingIsolatedTorCircuit: "An isolated Tor circuit is required to fund Private AI privately, but none is attached to this quote."
        case .invalidEIP55Address(let f, _): "Invalid or mis-checksummed Ethereum address in \(f) (strict EIP-55 check failed)."
        case .ephemeralAddressReused: "Address reuse blocked: this ephemeral funding address was already used previously. Request a fresh derivation index."
        case .ephemeralAddressMatchesPublicEOA: "Wallet linkage blocked: the funding address matches your known public wallet (EOA). Ephemeral funding requires a fresh unlinked address."
        case .targetMismatch(let e, let a): "Funding target mismatch: requested \(e.shortTitle), quote returned \(a.shortTitle)."
        case .chainMismatch(let f, let e, let a): "Chain mismatch in \(f): expected \(e.displayName), got \(a.displayName)."
        case .tokenMismatch(let f, let e, let a): "Token mismatch in \(f): expected \(e), got \(a)."
        case .sourceAmountMismatch(let e, let a): "Source amount mismatch: requested \(e), quote returned \(a)."
        case .invalidNumericField(let f): "Quote contains an invalid or non-positive number in \(f)."
        case .feeExceedsCeiling(let a, let m): "Total fee (\(formatBps(a))) exceeds the safety cap (\(formatBps(m)))."
        case .slippageExceedsCeiling(let a, let c): "Requested slippage (\(formatBps(a))) exceeds the maximum ceiling (\(formatBps(c)))."
        case .oracleRateMismatch: "Quoted Chainlink reference rate does not match the attached Chainlink oracle feed."
        case .oracleStale(let a, let h): "Chainlink oracle price is stale (\(a)s old; heartbeat limit is \(h)s)."
        case .oracleFutureSkew(let s): "Chainlink oracle timestamp is \(s)s in the future and cannot be trusted."
        case .minReceivedBelowOracleFloor(let m, let fl): "Minimum received (\(m)) is below the Chainlink + fee/slippage safety floor (\(fl))."
        case .quoteExpired: "This Private AI funding quote has expired. Request a fresh quote before confirming."
        case .quoteLifetimeExceedsCeiling(let l, let m): "Private AI funding quote lifetime (\(l)s) exceeds the maximum allowed safety ceiling (\(m)s)."
        case .quoteHashMismatch: "Quote integrity digest (exactQuoteSha256) does not match the quoted terms."
        case .quoteAlreadyConsumed: "This funding quote was already submitted. Request a fresh quote."
        }
    }
}

public struct PrivateAIFundingVerificationResult: Hashable, Sendable {
    public let isApproved: Bool; public let reasons: [PrivateAIFundingRejectionReason]; public let verifiedQuoteSha256, normalizedEphemeralAddress: String?
    public init(reasons: [PrivateAIFundingRejectionReason], verifiedQuoteSha256: String?, normalizedEphemeralAddress: String?) {
        self.reasons = reasons; self.isApproved = reasons.isEmpty
        self.verifiedQuoteSha256 = reasons.isEmpty ? verifiedQuoteSha256 : nil; self.normalizedEphemeralAddress = reasons.isEmpty ? normalizedEphemeralAddress : nil
    }
}

public enum PrivateAIFundingVerifier {
    public struct Policy: Hashable, Sendable {
        public let hardMaxSlippageBps, maxFeeRatioBps, maxOracleSpreadBps: Int; public let requireIsolatedTorCircuit: Bool; public let maxQuoteLifetimeSeconds: Int64
        public init(hardMaxSlippageBps: Int = 300, maxFeeRatioBps: Int = 1500, maxOracleSpreadBps: Int = 250, requireIsolatedTorCircuit: Bool = true, maxQuoteLifetimeSeconds: Int64 = 1_800) {
            self.hardMaxSlippageBps = hardMaxSlippageBps; self.maxFeeRatioBps = maxFeeRatioBps; self.maxOracleSpreadBps = maxOracleSpreadBps
            self.requireIsolatedTorCircuit = requireIsolatedTorCircuit; self.maxQuoteLifetimeSeconds = maxQuoteLifetimeSeconds
        }
        public static let standard = Self()
    }

    public static func verify(
        quote: PrivateAIFundingQuote, against request: PrivateAIFundingQuoteRequest, securityProfile: SecurityProfile,
        previouslyUsedEphemeralAddresses: Set<String> = [], knownPublicEOAs: Set<String> = [], consumedQuoteHashes: Set<String> = [],
        nowUnix: Int64 = Int64(Date().timeIntervalSince1970), policy: Policy = .standard
    ) -> PrivateAIFundingVerificationResult {
        var reasons: [PrivateAIFundingRejectionReason] = []
        let eoaSet = normalizeAddressSet(knownPublicEOAs)
        if !request.target.isAllowed(under: securityProfile) { reasons.append(.profileBlocked(profile: securityProfile, target: request.target)) }
        let circuit = quote.isolatedTorCircuitId.trimmingCharacters(in: .whitespacesAndNewlines)
        if (securityProfile.enforcesTorAndCover || request.requireIsolatedTorCircuit || policy.requireIsolatedTorCircuit) && (circuit.count < 8 || circuit.contains(where: \.isWhitespace)) { reasons.append(.missingIsolatedTorCircuit) }
        let normEph = EthereumAddressValidator.normalizedHex(quote.freshEphemeralAddress, allowZero: false)
        if let normEph {
            if normalizeAddressSet(previouslyUsedEphemeralAddresses).contains(normEph) { reasons.append(.ephemeralAddressReused(address: quote.freshEphemeralAddress)) }
            if eoaSet.contains(normEph) { reasons.append(.ephemeralAddressMatchesPublicEOA(address: quote.freshEphemeralAddress)) }
        } else { reasons.append(.invalidEIP55Address(field: "freshEphemeralAddress", address: quote.freshEphemeralAddress)) }
        if let dest = quote.destinationDepositAddress?.trimmingCharacters(in: .whitespacesAndNewlines), !dest.isEmpty {
            if let nd = EthereumAddressValidator.normalizedHex(dest, allowZero: false) { if eoaSet.contains(nd) { reasons.append(.ephemeralAddressMatchesPublicEOA(address: dest)) } }
            else { reasons.append(.invalidEIP55Address(field: "destinationDepositAddress", address: dest)) }
        }
        if quote.target != request.target { reasons.append(.targetMismatch(expected: request.target, actual: quote.target)) }
        if quote.sourceChainId != request.sourceChainId { reasons.append(.chainMismatch(field: "sourceChainId", expected: request.sourceChainId, actual: quote.sourceChainId)) }
        if quote.destinationChainId != request.target.destinationChainId { reasons.append(.chainMismatch(field: "destinationChainId", expected: request.target.destinationChainId, actual: quote.destinationChainId)) }
        if quote.sourceTokenSymbol.trimmingCharacters(in: .whitespacesAndNewlines).uppercased() != request.sourceTokenSymbol.trimmingCharacters(in: .whitespacesAndNewlines).uppercased() {
            reasons.append(.tokenMismatch(field: "sourceTokenSymbol", expected: request.sourceTokenSymbol, actual: quote.sourceTokenSymbol))
        }
        if quote.destinationTokenSymbol.trimmingCharacters(in: .whitespacesAndNewlines).uppercased() != request.target.destinationTokenSymbol.uppercased() {
            reasons.append(.tokenMismatch(field: "destinationTokenSymbol", expected: request.target.destinationTokenSymbol, actual: quote.destinationTokenSymbol))
        }
        if let reqAddr = request.sourceTokenAddress, !reqAddr.isEmpty {
            guard let normReq = EthereumAddressValidator.normalizedHex(reqAddr, allowZero: false) else {
                reasons.append(.invalidEIP55Address(field: "request.sourceTokenAddress", address: reqAddr))
                return .init(reasons: reasons, verifiedQuoteSha256: quote.computeCanonicalSha256(), normalizedEphemeralAddress: normEph)
            }
            if let qAddr = quote.sourceTokenAddress, !qAddr.isEmpty {
                if let nq = EthereumAddressValidator.normalizedHex(qAddr, allowZero: false) { if nq != normReq { reasons.append(.tokenMismatch(field: "sourceTokenAddress", expected: reqAddr, actual: qAddr)) } }
                else { reasons.append(.invalidEIP55Address(field: "sourceTokenAddress", address: qAddr)) }
            } else { reasons.append(.tokenMismatch(field: "sourceTokenAddress", expected: reqAddr, actual: "native")) }
        } else if let qAddr = quote.sourceTokenAddress, !qAddr.isEmpty {
            if !EthereumAddressValidator.isValidAddress(qAddr, allowZero: false) { reasons.append(.invalidEIP55Address(field: "sourceTokenAddress", address: qAddr)) }
            reasons.append(.tokenMismatch(field: "sourceTokenAddress", expected: "native", actual: qAddr))
        }

        let reqAmt = ShieldedDecimalParser.parsePOSIX(request.sourceAmountDecimal), qAmt = ShieldedDecimalParser.parsePOSIX(quote.sourceAmountDecimal)
        let minRec = ShieldedDecimalParser.parsePOSIX(quote.minReceivedDecimal), fee = ShieldedDecimalParser.parsePOSIX(quote.feeDecimal), estCred = ShieldedDecimalParser.parsePOSIX(quote.estimatedAiCreditsUsd)
        let topRate = ShieldedDecimalParser.parsePOSIX(quote.chainlinkReferenceRateDecimal), oRate = ShieldedDecimalParser.parsePOSIX(quote.chainlinkOracle.referenceRateDecimal)
        if reqAmt == nil || (reqAmt ?? 0) <= 0 { reasons.append(.invalidNumericField(field: "request.sourceAmountDecimal")) }
        if qAmt == nil || (qAmt ?? 0) <= 0 { reasons.append(.invalidNumericField(field: "sourceAmountDecimal")) }
        else if let ra = reqAmt, let qa = qAmt, ra != qa { reasons.append(.sourceAmountMismatch(expected: request.sourceAmountDecimal, actual: quote.sourceAmountDecimal)) }
        if minRec == nil || (minRec ?? 0) <= 0 { reasons.append(.invalidNumericField(field: "minReceivedDecimal")) }
        if fee == nil || (fee ?? -1) < 0 { reasons.append(.invalidNumericField(field: "feeDecimal")) }
        if estCred == nil || (estCred ?? 0) <= 0 { reasons.append(.invalidNumericField(field: "estimatedAiCreditsUsd")) }
        if topRate == nil || (topRate ?? 0) <= 0 { reasons.append(.invalidNumericField(field: "chainlinkReferenceRateDecimal")) }
        if oRate == nil || (oRate ?? 0) <= 0 { reasons.append(.invalidNumericField(field: "chainlinkOracle.referenceRateDecimal")) }
        if let tr = topRate, let or = oRate, tr != or { reasons.append(.oracleRateMismatch) }
        if request.maxSlippageBps < 0 || request.maxSlippageBps > policy.hardMaxSlippageBps { reasons.append(.slippageExceedsCeiling(actualBps: request.maxSlippageBps, ceilingBps: policy.hardMaxSlippageBps)) }
        if let qa = qAmt, qa > 0, let f = fee, f >= 0 {
            let feeBps = Int(NSDecimalNumber(decimal: (f / qa) * Decimal(10_000)).doubleValue.rounded(.up))
            if feeBps > policy.maxFeeRatioBps { reasons.append(.feeExceedsCeiling(feeRatioBps: feeBps, maxFeeRatioBps: policy.maxFeeRatioBps)) }
        }
        let oracle = quote.chainlinkOracle
        if !EthereumAddressValidator.isValidAddress(oracle.feedAddress, allowZero: false) { reasons.append(.invalidEIP55Address(field: "chainlinkOracle.feedAddress", address: oracle.feedAddress)) }
        if oracle.isFutureSkewed(nowUnix: nowUnix) { reasons.append(.oracleFutureSkew(skewSeconds: oracle.futureSkewSeconds(nowUnix: nowUnix))) }
        else if oracle.isStale(nowUnix: nowUnix) { reasons.append(.oracleStale(ageSeconds: oracle.ageSeconds(nowUnix: nowUnix), heartbeatSeconds: oracle.heartbeatSeconds)) }
        if let qa = qAmt, qa > 0, let f = fee, f >= 0, let or = oRate, or > 0, let mr = minRec, mr > 0 {
            let tol = min(max(0, request.maxSlippageBps), policy.hardMaxSlippageBps) + policy.maxOracleSpreadBps
            let floor = max(Decimal(0), qa - f) * or * max(Decimal(0), (Decimal(10_000) - Decimal(tol)) / Decimal(10_000))
            if mr < floor { reasons.append(.minReceivedBelowOracleFloor(minReceived: ShieldedDecimalParser.formattedDisplay(quote.minReceivedDecimal), floor: ShieldedDecimalParser.formattedDisplay(NSDecimalNumber(decimal: floor).stringValue))) }
        }
        if nowUnix >= quote.expiresAtUnix { reasons.append(.quoteExpired(expiresAtUnix: quote.expiresAtUnix, nowUnix: nowUnix)) }
        else if quote.expiresAtUnix - nowUnix > policy.maxQuoteLifetimeSeconds { reasons.append(.quoteLifetimeExceedsCeiling(lifetimeSeconds: quote.expiresAtUnix - nowUnix, maxLifetimeSeconds: policy.maxQuoteLifetimeSeconds)) }
        let expectedHash = quote.computeCanonicalSha256()
        if quote.exactQuoteSha256.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() != expectedHash { reasons.append(.quoteHashMismatch) }
        else if Set(consumedQuoteHashes.map { $0.lowercased() }).contains(expectedHash) { reasons.append(.quoteAlreadyConsumed(exactQuoteSha256: expectedHash)) }
        return .init(reasons: reasons, verifiedQuoteSha256: expectedHash, normalizedEphemeralAddress: normEph)
    }
}

extension ConsumedSwapQuoteLedger {
    public func verifyAndConsumePrivateAIFunding(
        quote: PrivateAIFundingQuote, against request: PrivateAIFundingQuoteRequest, securityProfile: SecurityProfile,
        knownPublicEOAs: Set<String> = [], nowUnix: Int64 = Int64(Date().timeIntervalSince1970), policy: PrivateAIFundingVerifier.Policy = .standard
    ) -> PrivateAIFundingVerificationResult {
        let res = PrivateAIFundingVerifier.verify(quote: quote, against: request, securityProfile: securityProfile, previouslyUsedEphemeralAddresses: snapshotUsedEphemeralAddresses(), knownPublicEOAs: knownPublicEOAs, consumedQuoteHashes: snapshotConsumedHashes(), nowUnix: advanceAndClampClock(nowUnix), policy: policy)
        if res.isApproved, let d = res.verifiedQuoteSha256, let e = res.normalizedEphemeralAddress { _ = consumeQuoteHash(d); _ = recordUsedEphemeralAddress(e) }
        return res
    }
}

public protocol ShieldedWalletPhase3DataSource: Sendable {
    func loadSupportedChains() async throws -> SupportedChainsResponse
    func requestPrivateSwapQuote(_ request: PrivateSwapQuoteRequest) async throws -> PrivateSwapQuote
    func executePrivateSwap(_ request: PrivateSwapExecuteRequest) async throws -> PrivateSwapExecuteResponse
    func requestPrivateAIFundingQuote(_ request: PrivateAIFundingQuoteRequest) async throws -> PrivateAIFundingQuote
    func executePrivateAIFunding(_ request: PrivateAIFundingExecuteRequest) async throws -> PrivateAIFundingExecuteResponse
}

public struct ShieldedWalletPhase3PreviewSource: ShieldedWalletPhase3DataSource {
    public static let mainnetUsdcAddress = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", baseUsdcAddress = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"
    public static let chainlinkEthUsdFeed = "0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419", chainlinkUsdcUsdFeed = "0x8fFfFfd4AfB6115b954Bd326cbe7B4BA576818f6"
    public static let cowVaultRelayer = "0xC92E8bdf79f0507f65a392b0ab4667716BFE0110"
    public static let sampleEphemeralZkApi = "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed", sampleEphemeralVenice = "0xfB6916095ca1df60bB79Ce92cE3Ea74c37c5d359", sampleEphemeralBoundless = "0xdbF03B407c01E7cD3CBea99509d93f8DDDC8C6FB"
    public let referenceNowUnix: Int64
    public init(referenceNowUnix: Int64 = Int64(Date().timeIntervalSince1970)) { self.referenceNowUnix = referenceNowUnix }

    public func loadSupportedChains() async throws -> SupportedChainsResponse {
        SupportedChainsResponse(chains: [
            .init(chainId: .ethereum, availableRails: [.direct, .cow, .across, .cctp], supportedTokens: ["USDC", "ETH", "WETH"]),
            .init(chainId: .arbitrum, availableRails: [.direct, .cow, .across, .cctp], supportedTokens: ["USDC", "ETH"]),
            .init(chainId: .polygon, availableRails: [.direct, .across, .cctp], supportedTokens: ["USDC", "POL"]),
            .init(chainId: .base, availableRails: [.across, .cctp, .cow], supportedTokens: ["USDC", "ETH"]),
            .init(chainId: .arc, availableRails: [.cctp, .across], supportedTokens: ["USDC"]),
            .init(chainId: .tempo, availableRails: [.across], supportedTokens: ["USDC.e"]),
            .init(chainId: .sepolia, availableRails: [.direct, .across], supportedTokens: ["USDC", "ETH"]),
            .init(chainId: .localTestchain, availableRails: [.direct], supportedTokens: ["USDC", "ETH"]),
        ])
    }

    public func requestPrivateSwapQuote(_ r: PrivateSwapQuoteRequest) async throws -> PrivateSwapQuote {
        let sell = ShieldedDecimalParser.parsePOSIX(r.sellAmountDecimal) ?? Decimal(100), s = r.sellTokenSymbol.uppercased(), b = r.buyTokenSymbol.uppercased()
        let (rate, feed, pair): (Decimal, String, String) = s == "USDC" && b == "ETH" ? (Decimal(string: "0.0004")!, Self.chainlinkEthUsdFeed, "USDC / ETH")
            : s == "ETH" && b == "USDC" ? (Decimal(2500), Self.chainlinkEthUsdFeed, "ETH / USDC") : (Decimal(1), Self.chainlinkUsdcUsdFeed, "\(s) / \(b)")
        let fee = sell * Decimal(string: "0.0025")!, exp = (sell - fee) * rate, slip = min(max(10, r.maxSlippageBps), 50)
        return PrivateSwapQuote(
            quoteId: "preview-swap-\(r.sourceChainId.rawValue)-\(r.destinationChainId.rawValue)-\(referenceNowUnix)", rail: r.preferredRail ?? (r.sourceChainId == r.destinationChainId ? .cow : .across),
            sourceChainId: r.sourceChainId, destinationChainId: r.destinationChainId, sellTokenSymbol: r.sellTokenSymbol, sellTokenAddress: r.sellTokenAddress,
            buyTokenSymbol: r.buyTokenSymbol, buyTokenAddress: r.buyTokenAddress, sellAmountDecimal: r.sellAmountDecimal,
            expectedBuyAmountDecimal: NSDecimalNumber(decimal: exp).stringValue, minBuyAmountDecimal: NSDecimalNumber(decimal: exp * (Decimal(10_000) - Decimal(slip)) / Decimal(10_000)).stringValue,
            feeDecimal: NSDecimalNumber(decimal: fee).stringValue, slippageBps: slip, priceImpactBps: 18,
            chainlinkOracle: .init(feedAddress: feed, pairLabel: pair, referenceRateDecimal: NSDecimalNumber(decimal: rate).stringValue, updatedAtUnix: referenceNowUnix - 45, heartbeatSeconds: 3600, roundId: "18446744073709561234"),
            isolatedTorCircuitId: "tor-circuit-swap-\(referenceNowUnix)", routerAddress: Self.cowVaultRelayer, recipientAddress: r.recipientAddress, expiresAtUnix: referenceNowUnix + 180)
    }

    public func executePrivateSwap(_ r: PrivateSwapExecuteRequest) async throws -> PrivateSwapExecuteResponse {
        .init(quoteId: r.quoteId, exactQuoteSha256: r.exactQuoteSha256, txHash: "0x111122223333444455556666777788889999aaaabbbbccccddddeeeeffff1111", status: .pending, submittedAtUnix: referenceNowUnix)
    }

    public func requestPrivateAIFundingQuote(_ r: PrivateAIFundingQuoteRequest) async throws -> PrivateAIFundingQuote {
        let src = ShieldedDecimalParser.parsePOSIX(r.sourceAmountDecimal) ?? Decimal(25), fee = src * Decimal(string: "0.005")!, net = max(Decimal(0), src - fee), isEth = r.sourceTokenSymbol.uppercased() == "ETH"
        let (eph, summary, rate, feed, pair, credits): (String, String, Decimal, String, String, Decimal) = switch r.target {
        case .zkapiEth: (Self.sampleEphemeralZkApi, "\(r.sourceChainId.shortName) RAILGUN → Fresh one-time zkAPI ETH deposit address", isEth ? Decimal(1) : Decimal(string: "0.0004")!, Self.chainlinkEthUsdFeed, isEth ? "ETH / ETH" : "USDC / ETH", isEth ? net * Decimal(2500) : net)
        case .veniceBaseUsdc: (Self.sampleEphemeralVenice, "\(r.sourceChainId.shortName) RAILGUN → Across → Fresh one-time Base USDC address (Venice USD/DIEM)", Decimal(1), Self.chainlinkUsdcUsdFeed, "USDC / USD", net)
        case .boundlessTempoUsdce: (Self.sampleEphemeralBoundless, "\(r.sourceChainId.shortName) RAILGUN → Across → Fresh one-time Tempo USDC.e address (Boundless)", Decimal(1), Self.chainlinkUsdcUsdFeed, "USDC / USDC.e", net)
        }
        let rateText = NSDecimalNumber(decimal: rate).stringValue
        return PrivateAIFundingQuote(
            quoteId: "preview-aifund-\(r.target.rawValue)-\(referenceNowUnix)", target: r.target, sourceChainId: r.sourceChainId, destinationChainId: r.target.destinationChainId,
            sourceTokenSymbol: r.sourceTokenSymbol, sourceTokenAddress: r.sourceTokenAddress, sourceAmountDecimal: r.sourceAmountDecimal,
            destinationTokenSymbol: r.target.destinationTokenSymbol, freshEphemeralAddress: eph, destinationDepositAddress: r.destinationDepositAddress,
            addressIndex: 1, isolatedTorCircuitId: "tor-circuit-aifund-\(r.target.rawValue)-\(referenceNowUnix)", routeSummary: summary,
            estimatedAiCreditsUsd: NSDecimalNumber(decimal: credits).stringValue, minReceivedDecimal: NSDecimalNumber(decimal: net * rate * Decimal(string: "0.995")!).stringValue,
            feeDecimal: NSDecimalNumber(decimal: fee).stringValue, chainlinkReferenceRateDecimal: rateText,
            chainlinkOracle: .init(feedAddress: feed, pairLabel: pair, referenceRateDecimal: rateText, updatedAtUnix: referenceNowUnix - 30, heartbeatSeconds: 3600, roundId: "18446744073709561299"),
            expiresAtUnix: referenceNowUnix + 180,
            privacyGuarantees: ["Derives a fresh single-use ephemeral address that is never reused and never linked to your main public wallet.", "Broadcasts and checks status over a dedicated isolated Tor circuit.", "Verifies Chainlink reference pricing, slippage floor, and exact quote SHA-256 before signing."],
            residualRisks: ["The destination deposit amount and timestamp are visible on \(r.target.destinationChainId.displayName).", "Funding immediately after shielding a matching amount can weaken timing unlinkability."])
    }

    public func executePrivateAIFunding(_ r: PrivateAIFundingExecuteRequest) async throws -> PrivateAIFundingExecuteResponse {
        .init(quoteId: r.quoteId, exactQuoteSha256: r.exactQuoteSha256, freshEphemeralAddress: r.freshEphemeralAddress, txHash: "0x22223333444455556666777788889999aaaabbbbccccddddeeeeffff22222222", status: .pending, submittedAtUnix: referenceNowUnix)
    }
}

public struct EphemeralVaultStatus: Codable, Hashable, Sendable, Identifiable {
    public let addressIndex: UInt32; public let ephemeralAddress, target: String; public let destinationChainId: UInt64
    public let tokenSymbol, fundedAmountDecimal, liveUsdcDecimal, liveEthDecimal, fundingTxHash: String
    public let destinationDepositAddress, activationTxHash, activationStatus: String?
    public let createdAtUnix: Int64; public let status: String; public let sweepTxHash: String?
    public var id: UInt32 { addressIndex }
    public var isActivated: Bool { status.lowercased() == "activated" || activationStatus?.lowercased() == "activated" }
    public var hasRecoverableBalance: Bool {
        let minEth = destinationChainId == 8453 ? Decimal(string: "0.0002")! : Decimal(string: "0.003")!
        return (ShieldedDecimalParser.parsePOSIX(liveUsdcDecimal) ?? 0) > 0 || (ShieldedDecimalParser.parsePOSIX(liveEthDecimal) ?? 0) > minEth
    }
    public var isSwept: Bool { status.lowercased() == "swept" }
}

public struct EphemeralVaultsResponse: ShieldedRPCModel, Hashable, Sendable { public let vaults: [EphemeralVaultStatus]; public init(vaults: [EphemeralVaultStatus]) { self.vaults = vaults } }
public struct SweepEphemeralRequest: ShieldedRPCModel, Hashable, Sendable { public let addressIndex: UInt32; public init(addressIndex: UInt32) { self.addressIndex = addressIndex } }
public struct SweepEphemeralResponse: ShieldedRPCModel, Hashable, Sendable {
    public let addressIndex: UInt32; public let ephemeralAddress, sweptTokenSymbol, sweptAmountDecimal, destinationPrivateAddress: String; public let destinationProtocol: String?; public let txHash, status: String
    public var isPrivacyPoolsV2: Bool { destinationProtocol == "privacy_pools_v2" }
    public init(addressIndex: UInt32, ephemeralAddress: String, sweptTokenSymbol: String, sweptAmountDecimal: String, destinationPrivateAddress: String, destinationProtocol: String? = nil, txHash: String, status: String) {
        self.addressIndex = addressIndex; self.ephemeralAddress = ephemeralAddress; self.sweptTokenSymbol = sweptTokenSymbol; self.sweptAmountDecimal = sweptAmountDecimal; self.destinationPrivateAddress = destinationPrivateAddress; self.destinationProtocol = destinationProtocol; self.txHash = txHash; self.status = status
    }
}
public struct ShieldedCryptoPosture: Codable, Hashable, Sendable { public let accountAuthorization, applicationProofAndWrapper, privacyRailSpendAuth, noteEncryption, recoveryAndUpgradeAuthority: String }
public struct NetworkPrivacyInventory: Codable, Hashable, Sendable { public let tlsResumptionDisabled, zeroWitnessEgressGuard: Bool; public let isolatedTorRequestClasses: [String] }

public struct LeanPcsStatusResponse: ShieldedRPCModel, Hashable, Sendable {
    public let experimentalEnabled: Bool; public let profileId, dialect, hidingMode: String; public let isZeroKnowledge: Bool
    public let interoperatingExecutionClients: UInt8; public let derivationProfileId, derivationKeyType: String
    public let pqPublicKeyHex: String?; public let cryptoPosture: ShieldedCryptoPosture; public let unsatisfiedProductionGates: [String]
}

public struct LeanPcsProveResponse: ShieldedRPCModel, Hashable, Sendable {
    public let profileId, hidingMode: String; public let isZeroKnowledge: Bool
    public let evidenceLevel, backendId, backendRevision: String?
    public let statementHex, verifierKeyHex: String
    public let calldataBytes: Int; public let proveTimeUs, verifyTimeUs, peakRssBytes: UInt64; public let verifiedLocally: Bool; public let warning: String
}

public struct LeanPcsWhirResponse: ShieldedRPCModel, Hashable, Sendable {
    public let profileId, hidingMode: String; public let isZeroKnowledge: Bool
    public let evidenceLevel, backendId, backendRevision: String?
    public let numVariables: UInt8
    public let committedWords, claimWireBytes: Int; public let claimHashHex: String; public let commitTimeUs, openTimeUs, verifyTimeUs: UInt64
    public let streamElements, merkleBatchCount: Int; public let verifiedByUpstreamWhir: Bool; public let peakRssBytes: UInt64; public let warning: String
}

public struct ShieldedBn254Advisory: ShieldedRPCModel, Hashable, Sendable {
    public let schemaVersion, advisoryDate, title, summary, guidance, migrationStatus, referenceUrl: String
    public let affectedProtocols: [String]

    public init(
        schemaVersion: String = "cloak-wallet/v1",
        advisoryDate: String,
        affectedProtocols: [String],
        title: String,
        summary: String,
        guidance: String,
        migrationStatus: String,
        referenceUrl: String
    ) {
        self.schemaVersion = schemaVersion; self.advisoryDate = advisoryDate; self.affectedProtocols = affectedProtocols
        self.title = title; self.summary = summary; self.guidance = guidance
        self.migrationStatus = migrationStatus; self.referenceUrl = referenceUrl
    }

    public static let standard = Self(
        advisoryDate: "2026-12-06",
        affectedProtocols: ["RAILGUN v2 (Groth16 BN254)", "Privacy Pools v2 (Groth16 BN254)"],
        title: "BN254 cryptography advisory",
        summary: "On Dec 6, 2026, Ethereum Foundation researchers warned that the BN254 curve used by RAILGUN and Privacy Pools has lower-than-intended classical security. RAILGUN maintainers consider the protocol usable and Privacy Pools notes modest deposits remain low-risk with no known exploit.",
        guidance: "Keep shielded balances modest while non-BN254 and post-quantum proving matures. Standard ETH/ERC-20, Base x402, and Tempo MPP rails are unaffected.",
        migrationStatus: "LeanSPHINCS + EIP-8141 Frames and leanPCS/WHIR prototypes active on main; non-BN254 pool migration prioritized.",
        referenceUrl: "https://blog.ethereum.org/2026/12/06/bn254-security-warning"
    )
}

public struct ShieldedSyncCacheStatus: ShieldedRPCModel, Hashable, Sendable {
    public let schemaVersion: String
    public let installed, dualSignatureRequired, quorumAnchorRequired: Bool
    public let chainId: UInt64
    public let release, finalizedBlockHash: String?
    public let finalizedBlockNumber: UInt64?
    public let verifiedFileCount, totalFileCount: Int
}

public struct ShieldedStealthAddressInfo: ShieldedRPCModel, Hashable, Sendable {
    public let schemaVersion, stealthMetaAddressUri, spendingPubkeyHex, viewingPubkeyHex: String
    public let announcerAddress, registryAddress, registerKeysCalldataHex: String
    public let chainId, schemeId, stealthStartBlock: UInt64
    public let atomicAnnounceEnforced: Bool
}

public struct ShieldedResolvedEnsRecord: ShieldedRPCModel, Hashable, Sendable {
    public let schemaVersion, name, namehash, resolver: String
    public let address, stealthMetaAddress: String?
    public let routedViaIsolatedTor, ccipUsed: Bool
}

public struct ShieldedDecodedCallPreview: Codable, Hashable, Sendable, Identifiable {
    public let index: Int
    public let to, valueWei, selectorHex, summary: String
    public let calldataBytes: Int
    public var id: Int { index }
}

public struct ShieldedTypedIntentDryRun: ShieldedRPCModel, Hashable, Sendable {
    public let schemaVersion, intentSha256: String
    public let chainId: UInt64
    public let dryRun, broadcast, atomicBatch, rawTailCallsBlocked, revokeDelegationAfterUse: Bool
    public let stealthAddress: String?
    public let stealthViewTag: UInt8?
    public let calls: [ShieldedDecodedCallPreview]
}

public struct PrivacyAuditReport: ShieldedRPCModel, Hashable, Sendable {
    public let chainId: UInt64; public let auditedAtUnix: Int64
    public let stateFileEncryptedV2, opaqueStateFilename, rpcQuorumAgreed, chainlinkLive, tlsResumptionDisabled: Bool
    public let statePermissionsOctal, poiPosture: String
    public let artifactsVerifiedCount, artifactsTotalPinned, rpcQuorumCount, ephemeralVaultCount, ephemeralReuseCount, mainEoaCollisionCount, consumedQuoteCount: Int
    public let tamperedArtifactPaths: [String]; public let ethUsdPrice, usdcUsdPrice: String?; public let oracleAgeSeconds: Int64?
    public let cryptoPosture: ShieldedCryptoPosture?; public let networkPrivacyInventory: NetworkPrivacyInventory?
    public let syncCacheInstalled, eip7702CollisionGuardEnabled, rawTailCallsBlocked: Bool?
    public let syncCacheFinalizedBlock: UInt64?
    public let bn254Advisory: ShieldedBn254Advisory?

    public init(
        chainId: UInt64, auditedAtUnix: Int64, stateFileEncryptedV2: Bool, statePermissionsOctal: String, opaqueStateFilename: Bool,
        artifactsVerifiedCount: Int, artifactsTotalPinned: Int, tamperedArtifactPaths: [String], rpcQuorumCount: Int, rpcQuorumAgreed: Bool,
        chainlinkLive: Bool, ethUsdPrice: String?, usdcUsdPrice: String?, oracleAgeSeconds: Int64?, poiPosture: String, tlsResumptionDisabled: Bool,
        ephemeralVaultCount: Int, ephemeralReuseCount: Int, mainEoaCollisionCount: Int, consumedQuoteCount: Int,
        cryptoPosture: ShieldedCryptoPosture? = nil, networkPrivacyInventory: NetworkPrivacyInventory? = nil,
        syncCacheInstalled: Bool? = nil, syncCacheFinalizedBlock: UInt64? = nil,
        eip7702CollisionGuardEnabled: Bool? = nil, rawTailCallsBlocked: Bool? = nil,
        bn254Advisory: ShieldedBn254Advisory? = nil
    ) {
        self.chainId = chainId; self.auditedAtUnix = auditedAtUnix; self.stateFileEncryptedV2 = stateFileEncryptedV2
        self.statePermissionsOctal = statePermissionsOctal; self.opaqueStateFilename = opaqueStateFilename
        self.artifactsVerifiedCount = artifactsVerifiedCount; self.artifactsTotalPinned = artifactsTotalPinned
        self.tamperedArtifactPaths = tamperedArtifactPaths; self.rpcQuorumCount = rpcQuorumCount; self.rpcQuorumAgreed = rpcQuorumAgreed
        self.chainlinkLive = chainlinkLive; self.ethUsdPrice = ethUsdPrice; self.usdcUsdPrice = usdcUsdPrice
        self.oracleAgeSeconds = oracleAgeSeconds; self.poiPosture = poiPosture; self.tlsResumptionDisabled = tlsResumptionDisabled
        self.ephemeralVaultCount = ephemeralVaultCount; self.ephemeralReuseCount = ephemeralReuseCount
        self.mainEoaCollisionCount = mainEoaCollisionCount; self.consumedQuoteCount = consumedQuoteCount
        self.cryptoPosture = cryptoPosture; self.networkPrivacyInventory = networkPrivacyInventory
        self.syncCacheInstalled = syncCacheInstalled; self.syncCacheFinalizedBlock = syncCacheFinalizedBlock
        self.eip7702CollisionGuardEnabled = eip7702CollisionGuardEnabled; self.rawTailCallsBlocked = rawTailCallsBlocked
        self.bn254Advisory = bn254Advisory
    }

    public var allCriticalChecksPassing: Bool {
        stateFileEncryptedV2 && statePermissionsOctal == "0600" && opaqueStateFilename && tamperedArtifactPaths.isEmpty && tlsResumptionDisabled && ephemeralReuseCount == 0 && mainEoaCollisionCount == 0
    }

    public func redactedProofSummary(torStatus: String, securityProfileTitle: String) -> String {
        let iso = Date(timeIntervalSince1970: TimeInterval(auditedAtUnix)).formatted(Date.ISO8601FormatStyle(timeZone: .gmt))
        let oracle = (chainlinkLive ? ethUsdPrice.flatMap { e in usdcUsdPrice.map { "LIVE (ETH/USD=\(e), USDC/USD=\($0), age=\(oracleAgeSeconds ?? 0)s)" } } : nil) ?? "UNAVAILABLE"
        let syncLabel = (syncCacheInstalled ?? false) ? "installed (block \(syncCacheFinalizedBlock ?? 0))" : "not installed"
        return [
            "Regents Cloak Shielded Wallet — Live Privacy Self-Audit (Redacted)", "Audited UTC: \(iso)",
            "Chain ID: \(chainId) | Profile: \(securityProfileTitle)",
            "Transport: \(torStatus) | TLS Session Resumption: \(tlsResumptionDisabled ? "DISABLED" : "ENABLED")",
            "State Storage: CSW2 AEAD=\(stateFileEncryptedV2) | Perms=\(statePermissionsOctal) | OpaqueFilename=\(opaqueStateFilename)",
            "Circuit Artifacts (SHA-256): \(artifactsVerifiedCount)/\(artifactsTotalPinned) verified | Tampered=\(tamperedArtifactPaths.count)",
            "RPC Quorum: \(rpcQuorumCount) endpoint(s) | LiveAgreement=\(rpcQuorumAgreed)", "Chainlink Oracles: \(oracle)", "POI Posture: \(poiPosture)",
            "Ephemeral AI Vaults: \(ephemeralVaultCount) derived | Reuse=\(ephemeralReuseCount) | MainEOACollisions=\(mainEoaCollisionCount) | BurnedQuotes=\(consumedQuoteCount)",
            "Hardening: SyncCacheV2=\(syncLabel) | EIP7702Guard=\(eip7702CollisionGuardEnabled ?? true) | RawTailCallsBlocked=\(rawTailCallsBlocked ?? true)",
        ].joined(separator: "\n")
    }
}
