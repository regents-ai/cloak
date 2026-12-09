import CryptoKit
import Foundation

public enum EthereumKeccak256 {
    public static func hash(_ input: Data) -> Data { Data(ShieldedEIP55.keccak256(input)) }
    public static func hashHex(_ utf8String: String) -> String { hash(Data(utf8String.utf8)).map { String(format: "%02x", $0) }.joined() }
}

public enum EthereumAddressValidator {
    public static let zeroAddress = "0x0000000000000000000000000000000000000000"

    public static func isValidAddress(_ address: String, allowZero: Bool = false) -> Bool {
        let t = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard t.hasPrefix("0x"), t.count == 42 else { return false }
        let hex = String(t.dropFirst(2)); guard hex.utf8.allSatisfy(ShieldedEIP55.isASCIIHex) else { return false }
        let lowered = hex.lowercased(); if !allowZero, lowered == String(repeating: "0", count: 40) { return false }
        let hasLower = hex.utf8.contains { (97...102).contains($0) }, hasUpper = hex.utf8.contains { (65...70).contains($0) }
        return !(hasLower && hasUpper) || ShieldedEIP55.checksummed(hexBody: lowered) == t
    }

    public static func checksummed(_ address: String, allowZero: Bool = false) -> String? {
        guard isValidAddress(address, allowZero: allowZero) else { return nil }
        return ShieldedEIP55.checksummed(hexBody: String(address.trimmingCharacters(in: .whitespacesAndNewlines).dropFirst(2)).lowercased())
    }

    public static func normalizedHex(_ address: String, allowZero: Bool = false) -> String? {
        isValidAddress(address, allowZero: allowZero) ? address.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() : nil
    }
}

public enum ShieldedChainId: UInt64, Hashable, Sendable, CaseIterable, Identifiable {
    case ethereum = 1, arbitrum = 42161, polygon = 137, base = 8453, tempo = 4217, arc = 5042, sepolia = 11155111, localTestchain = 31337
    public var id: UInt64 { rawValue }
    public var displayName: String { switch self { case .ethereum: "Ethereum"; case .arbitrum: "Arbitrum"; case .polygon: "Polygon"; case .base: "Base"; case .tempo: "Tempo"; case .arc: "Arc"; case .sepolia: "Sepolia"; case .localTestchain: "Local test chain" } }
    public var shortName: String { self == .localTestchain ? "Test chain" : displayName }
    public var nativeSymbol: String { switch self { case .ethereum, .arbitrum, .base, .sepolia, .localTestchain: "ETH"; case .polygon: "POL"; case .tempo: "USDC.e"; case .arc: "USDC" } }
    public var isTestnet: Bool { self == .sepolia || self == .localTestchain }
    public var hasNativeRailgunPool: Bool { switch self { case .ethereum, .arbitrum, .polygon, .sepolia, .localTestchain: true; case .base, .tempo, .arc: false } }
}

extension ShieldedChainId: Codable {
    public init(from decoder: any Decoder) throws {
        let c = try decoder.singleValueContainer()
        if let n = try? c.decode(UInt64.self) {
            guard let p = ShieldedChainId(rawValue: n) else { throw DecodingError.dataCorruptedError(in: c, debugDescription: "Unsupported ShieldedChainId \(n).") }
            self = p; return
        }
        let raw = try c.decode(String.self)
        if let n = UInt64(raw.trimmingCharacters(in: .whitespacesAndNewlines)), let p = ShieldedChainId(rawValue: n) { self = p; return }
        switch normalizeEnumToken(raw) {
        case "ethereum", "mainnet", "eth": self = .ethereum; case "arbitrum", "arbitrumone", "arb": self = .arbitrum; case "polygon", "matic", "pol": self = .polygon
        case "base": self = .base; case "tempo": self = .tempo; case "arc": self = .arc; case "sepolia": self = .sepolia
        case "localtestchain", "testchain", "anvil", "local": self = .localTestchain
        default: throw DecodingError.dataCorruptedError(in: c, debugDescription: "Unknown ShieldedChainId '\(raw)'.")
        }
    }
    public func encode(to encoder: any Encoder) throws { var c = encoder.singleValueContainer(); try c.encode(rawValue) }
}

public enum ShieldedBridgeRail: String, Codable, Hashable, Sendable, CaseIterable, Identifiable {
    case cow, across, cctp, direct
    public var id: Self { self }
    public var title: String { switch self { case .cow: "CoW Protocol"; case .across: "Across Protocol"; case .cctp: "Circle CCTP"; case .direct: "Direct pool" } }
    public var shortBadge: String { switch self { case .cow: "CoW"; case .across: "Across"; case .cctp: "CCTP"; case .direct: "Direct" } }
    public var systemImage: String { switch self { case .cow: "arrow.triangle.2.circlepath"; case .across: "arrow.left.arrow.right"; case .cctp: "circle.dashed"; case .direct: "lock.shield" } }

    public init(from decoder: any Decoder) throws {
        self = try decodeNormalizedEnum(decoder, typeName: "ShieldedBridgeRail") {
            switch $0 { case "cow", "cowswap", "cowprotocol": .cow; case "across", "acrossprotocol": .across; case "cctp", "circlecctp": .cctp; case "direct", "railgun", "native": .direct; default: nil }
        }
    }
}

public struct SupportedChainInfo: Codable, Hashable, Sendable, Identifiable {
    public let chainId: ShieldedChainId; public let name, nativeSymbol: String; public let isTestnet, hasNativeRailgunPool: Bool
    public let availableRails: [ShieldedBridgeRail]; public let supportedTokens: [String]; public let enabled: Bool
    public var id: ShieldedChainId { chainId }

    public init(chainId: ShieldedChainId, name: String? = nil, nativeSymbol: String? = nil, isTestnet: Bool? = nil, hasNativeRailgunPool: Bool? = nil, availableRails: [ShieldedBridgeRail], supportedTokens: [String], enabled: Bool = true) {
        self.chainId = chainId; self.name = name ?? chainId.displayName; self.nativeSymbol = nativeSymbol ?? chainId.nativeSymbol
        self.isTestnet = isTestnet ?? chainId.isTestnet; self.hasNativeRailgunPool = hasNativeRailgunPool ?? chainId.hasNativeRailgunPool
        self.availableRails = availableRails; self.supportedTokens = supportedTokens; self.enabled = enabled
    }
}

public struct SupportedChainsResponse: ShieldedRPCModel, Hashable, Sendable { public let chains: [SupportedChainInfo]; public init(chains: [SupportedChainInfo]) { self.chains = chains } }

public struct ChainlinkOracleReference: Codable, Hashable, Sendable {
    public static let maxFutureSkewSeconds: Int64 = 120
    public let feedAddress, pairLabel, referenceRateDecimal: String; public let updatedAtUnix: Int64; public let heartbeatSeconds: Int; public let roundId: String?

    public init(feedAddress: String, pairLabel: String, referenceRateDecimal: String, updatedAtUnix: Int64, heartbeatSeconds: Int, roundId: String? = nil) {
        self.feedAddress = feedAddress; self.pairLabel = pairLabel; self.referenceRateDecimal = referenceRateDecimal
        self.updatedAtUnix = updatedAtUnix; self.heartbeatSeconds = heartbeatSeconds; self.roundId = roundId
    }
    public func ageSeconds(nowUnix: Int64) -> Int64 { max(0, nowUnix - updatedAtUnix) }
    public func futureSkewSeconds(nowUnix: Int64) -> Int64 { max(0, updatedAtUnix - nowUnix) }
    public func isFutureSkewed(nowUnix: Int64) -> Bool { futureSkewSeconds(nowUnix: nowUnix) > Self.maxFutureSkewSeconds }
    public func isStale(nowUnix: Int64) -> Bool { updatedAtUnix <= 0 || heartbeatSeconds <= 0 || (nowUnix - updatedAtUnix > Int64(heartbeatSeconds)) }
}

public struct PrivateSwapQuoteRequest: ShieldedRPCModel, Hashable, Sendable {
    public let sourceChainId, destinationChainId: ShieldedChainId; public let sellTokenSymbol, buyTokenSymbol, sellAmountDecimal: String
    public let sellTokenAddress, buyTokenAddress, recipientAddress: String?; public let maxSlippageBps: Int; public let preferredRail: ShieldedBridgeRail?

    public init(sourceChainId: ShieldedChainId, destinationChainId: ShieldedChainId, sellTokenSymbol: String, sellTokenAddress: String? = nil, buyTokenSymbol: String, buyTokenAddress: String? = nil, sellAmountDecimal: String, maxSlippageBps: Int = 50, preferredRail: ShieldedBridgeRail? = nil, recipientAddress: String? = nil) {
        self.sourceChainId = sourceChainId; self.destinationChainId = destinationChainId; self.sellTokenSymbol = sellTokenSymbol; self.sellTokenAddress = sellTokenAddress
        self.buyTokenSymbol = buyTokenSymbol; self.buyTokenAddress = buyTokenAddress; self.sellAmountDecimal = sellAmountDecimal
        self.maxSlippageBps = maxSlippageBps; self.preferredRail = preferredRail; self.recipientAddress = recipientAddress
    }
}

public struct PrivateSwapQuote: ShieldedRPCModel, Hashable, Sendable, Identifiable {
    public let quoteId: String; public let rail: ShieldedBridgeRail; public let sourceChainId, destinationChainId: ShieldedChainId
    public let sellTokenSymbol, buyTokenSymbol, sellAmountDecimal, expectedBuyAmountDecimal, minBuyAmountDecimal, feeDecimal, exactQuoteSha256: String
    public let sellTokenAddress, buyTokenAddress, isolatedTorCircuitId, routerAddress, recipientAddress: String?
    public let slippageBps, priceImpactBps: Int; public let chainlinkOracle: ChainlinkOracleReference; public let expiresAtUnix: Int64
    public var id: String { quoteId }

    public init(
        quoteId: String, rail: ShieldedBridgeRail, sourceChainId: ShieldedChainId, destinationChainId: ShieldedChainId,
        sellTokenSymbol: String, sellTokenAddress: String? = nil, buyTokenSymbol: String, buyTokenAddress: String? = nil,
        sellAmountDecimal: String, expectedBuyAmountDecimal: String, minBuyAmountDecimal: String, feeDecimal: String,
        slippageBps: Int, priceImpactBps: Int, chainlinkOracle: ChainlinkOracleReference,
        isolatedTorCircuitId: String? = nil, routerAddress: String? = nil, recipientAddress: String? = nil, expiresAtUnix: Int64, exactQuoteSha256: String? = nil
    ) {
        self.quoteId = quoteId; self.rail = rail; self.sourceChainId = sourceChainId; self.destinationChainId = destinationChainId
        self.sellTokenSymbol = sellTokenSymbol; self.sellTokenAddress = sellTokenAddress; self.buyTokenSymbol = buyTokenSymbol; self.buyTokenAddress = buyTokenAddress
        self.sellAmountDecimal = sellAmountDecimal; self.expectedBuyAmountDecimal = expectedBuyAmountDecimal; self.minBuyAmountDecimal = minBuyAmountDecimal; self.feeDecimal = feeDecimal
        self.slippageBps = slippageBps; self.priceImpactBps = priceImpactBps; self.chainlinkOracle = chainlinkOracle
        self.isolatedTorCircuitId = isolatedTorCircuitId; self.routerAddress = routerAddress; self.recipientAddress = recipientAddress; self.expiresAtUnix = expiresAtUnix
        self.exactQuoteSha256 = exactQuoteSha256 ?? Self.canonicalDigest(quoteId: quoteId, rail: rail, sourceChainId: sourceChainId, destinationChainId: destinationChainId, sellTokenSymbol: sellTokenSymbol, sellTokenAddress: sellTokenAddress, buyTokenSymbol: buyTokenSymbol, buyTokenAddress: buyTokenAddress, sellAmountDecimal: sellAmountDecimal, expectedBuyAmountDecimal: expectedBuyAmountDecimal, minBuyAmountDecimal: minBuyAmountDecimal, feeDecimal: feeDecimal, slippageBps: slippageBps, priceImpactBps: priceImpactBps, chainlinkOracle: chainlinkOracle, isolatedTorCircuitId: isolatedTorCircuitId, routerAddress: routerAddress, recipientAddress: recipientAddress, expiresAtUnix: expiresAtUnix)
    }

    public func computeCanonicalSha256() -> String {
        Self.canonicalDigest(quoteId: quoteId, rail: rail, sourceChainId: sourceChainId, destinationChainId: destinationChainId, sellTokenSymbol: sellTokenSymbol, sellTokenAddress: sellTokenAddress, buyTokenSymbol: buyTokenSymbol, buyTokenAddress: buyTokenAddress, sellAmountDecimal: sellAmountDecimal, expectedBuyAmountDecimal: expectedBuyAmountDecimal, minBuyAmountDecimal: minBuyAmountDecimal, feeDecimal: feeDecimal, slippageBps: slippageBps, priceImpactBps: priceImpactBps, chainlinkOracle: chainlinkOracle, isolatedTorCircuitId: isolatedTorCircuitId, routerAddress: routerAddress, recipientAddress: recipientAddress, expiresAtUnix: expiresAtUnix)
    }

    private static func canonicalDigest(
        quoteId: String, rail: ShieldedBridgeRail, sourceChainId: ShieldedChainId, destinationChainId: ShieldedChainId,
        sellTokenSymbol: String, sellTokenAddress: String?, buyTokenSymbol: String, buyTokenAddress: String?,
        sellAmountDecimal: String, expectedBuyAmountDecimal: String, minBuyAmountDecimal: String, feeDecimal: String,
        slippageBps: Int, priceImpactBps: Int, chainlinkOracle: ChainlinkOracleReference,
        isolatedTorCircuitId: String?, routerAddress: String?, recipientAddress: String?, expiresAtUnix: Int64
    ) -> String {
        canonicalSha256Hex([
            "cloak.private_swap_quote.v1", quoteId, rail.rawValue, String(sourceChainId.rawValue), String(destinationChainId.rawValue),
            sellTokenSymbol.uppercased(), (sellTokenAddress ?? "").lowercased(), buyTokenSymbol.uppercased(), (buyTokenAddress ?? "").lowercased(),
            sellAmountDecimal.trimmingCharacters(in: .whitespacesAndNewlines), expectedBuyAmountDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            minBuyAmountDecimal.trimmingCharacters(in: .whitespacesAndNewlines), feeDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            String(slippageBps), String(priceImpactBps), chainlinkOracle.feedAddress.lowercased(), chainlinkOracle.pairLabel,
            chainlinkOracle.referenceRateDecimal.trimmingCharacters(in: .whitespacesAndNewlines), String(chainlinkOracle.updatedAtUnix),
            String(chainlinkOracle.heartbeatSeconds), chainlinkOracle.roundId ?? "", isolatedTorCircuitId ?? "",
            (routerAddress ?? "").lowercased(), (recipientAddress ?? "").lowercased(), String(expiresAtUnix),
        ])
    }
}

public struct PrivateSwapExecuteRequest: ShieldedRPCModel, Hashable, Sendable {
    public let quoteId, exactQuoteSha256: String; public let isolatedTorCircuitId: String?
    public init(quoteId: String, exactQuoteSha256: String, isolatedTorCircuitId: String? = nil) { self.quoteId = quoteId; self.exactQuoteSha256 = exactQuoteSha256; self.isolatedTorCircuitId = isolatedTorCircuitId }
}

public struct PrivateSwapExecuteResponse: ShieldedRPCModel, Hashable, Sendable {
    public let quoteId, exactQuoteSha256, txHash: String; public let status: ShieldedActivityStatus; public let submittedAtUnix: Int64
    public init(quoteId: String, exactQuoteSha256: String, txHash: String, status: ShieldedActivityStatus, submittedAtUnix: Int64) {
        self.quoteId = quoteId; self.exactQuoteSha256 = exactQuoteSha256; self.txHash = txHash; self.status = status; self.submittedAtUnix = submittedAtUnix
    }
}

public enum PrivateSwapRejectionReason: Hashable, Sendable, Identifiable {
    case profileBlocked(SecurityProfile), sourceChainMismatch(expected: ShieldedChainId, actual: ShieldedChainId), destinationChainMismatch(expected: ShieldedChainId, actual: ShieldedChainId)
    case sellTokenMismatch(expected: String, actual: String), buyTokenMismatch(expected: String, actual: String), sellAmountMismatch(expected: String, actual: String)
    case invalidEIP55Address(field: String, address: String), invalidNumericField(field: String), slippageExceedsCeiling(actualBps: Int, ceilingBps: Int)
    case minBuyBelowSlippageFloor(minBuy: String, floor: String), oracleStale(ageSeconds: Int64, heartbeatSeconds: Int), oracleFutureSkew(skewSeconds: Int64)
    case oracleRateDivergence(deviationBps: Int, maxAllowedBps: Int), priceImpactExceedsCeiling(actualBps: Int, ceilingBps: Int)
    case quoteExpired(expiresAtUnix: Int64, nowUnix: Int64), quoteLifetimeExceedsCeiling(lifetimeSeconds: Int64, maxLifetimeSeconds: Int64)
    case quoteHashMismatch, quoteAlreadyConsumed(exactQuoteSha256: String), missingIsolatedTorCircuit

    public var id: String {
        switch self {
        case .profileBlocked(let p): "profileBlocked:\(p.rawValue)"
        case .sourceChainMismatch(let e, let a): "sourceChainMismatch:\(e.rawValue):\(a.rawValue)"
        case .destinationChainMismatch(let e, let a): "destinationChainMismatch:\(e.rawValue):\(a.rawValue)"
        case .sellTokenMismatch(let e, let a): "sellTokenMismatch:\(e):\(a)"; case .buyTokenMismatch(let e, let a): "buyTokenMismatch:\(e):\(a)"
        case .sellAmountMismatch(let e, let a): "sellAmountMismatch:\(e):\(a)"; case .invalidEIP55Address(let f, _): "invalidEIP55Address:\(f)"
        case .invalidNumericField(let f): "invalidNumericField:\(f)"; case .slippageExceedsCeiling(let a, let c): "slippageExceedsCeiling:\(a):\(c)"
        case .minBuyBelowSlippageFloor: "minBuyBelowSlippageFloor"; case .oracleStale: "oracleStale"; case .oracleFutureSkew: "oracleFutureSkew"
        case .oracleRateDivergence(let d, _): "oracleRateDivergence:\(d)"; case .priceImpactExceedsCeiling(let a, _): "priceImpactExceedsCeiling:\(a)"
        case .quoteExpired: "quoteExpired"; case .quoteLifetimeExceedsCeiling: "quoteLifetimeExceedsCeiling"
        case .quoteHashMismatch: "quoteHashMismatch"; case .quoteAlreadyConsumed(let h): "quoteAlreadyConsumed:\(h)"
        case .missingIsolatedTorCircuit: "missingIsolatedTorCircuit"
        }
    }

    public var message: String {
        switch self {
        case .profileBlocked(let p): "Private swaps are disabled under \(p.title). Switch Connections in Settings to continue."
        case .sourceChainMismatch(let e, let a): "Source chain mismatch: requested \(e.displayName), quote returned \(a.displayName)."
        case .destinationChainMismatch(let e, let a): "Destination chain mismatch: requested \(e.displayName), quote returned \(a.displayName)."
        case .sellTokenMismatch(let e, let a): "Sell token mismatch: requested \(e), quote returned \(a)."
        case .buyTokenMismatch(let e, let a): "Buy token mismatch: requested \(e), quote returned \(a)."
        case .sellAmountMismatch(let e, let a): "Sell amount mismatch: requested \(e), quote returned \(a)."
        case .invalidEIP55Address(let f, _): "Invalid or mis-checksummed Ethereum address in \(f) (strict EIP-55 check failed)."
        case .invalidNumericField(let f): "Quote contains an invalid or non-positive numeric value in \(f)."
        case .slippageExceedsCeiling(let a, let c): "Quoted slippage (\(formatBps(a))) exceeds the maximum ceiling (\(formatBps(c)))."
        case .minBuyBelowSlippageFloor(let m, let fl): "Minimum received (\(m)) is below the slippage floor (\(fl))."
        case .oracleStale(let a, let h): "Chainlink oracle price is stale (\(a)s old; heartbeat limit is \(h)s)."
        case .oracleFutureSkew(let s): "Chainlink oracle timestamp is \(s)s in the future and cannot be trusted."
        case .oracleRateDivergence(let d, let m): "Quoted rate diverges \(formatBps(d)) from Chainlink (max \(formatBps(m)))."
        case .priceImpactExceedsCeiling(let a, let c): "Price impact (\(formatBps(a))) exceeds the allowed limit (\(formatBps(c)))."
        case .quoteExpired: "This quote has expired. Request a fresh quote before confirming."
        case .quoteLifetimeExceedsCeiling(let l, let m): "Quote lifetime (\(l)s) exceeds the maximum allowed safety ceiling (\(m)s)."
        case .quoteHashMismatch: "Quote integrity digest (exactQuoteSha256) does not match the quoted terms."
        case .quoteAlreadyConsumed: "This quote was already submitted. Request a fresh quote to avoid replay."
        case .missingIsolatedTorCircuit: "An isolated Tor circuit is required for this session, but none was provided by the quote."
        }
    }
}

public struct PrivateSwapVerificationResult: Hashable, Sendable {
    public let isApproved: Bool; public let reasons: [PrivateSwapRejectionReason]; public let oracleDeviationBps: Int?; public let verifiedQuoteSha256: String?
    public init(reasons: [PrivateSwapRejectionReason], oracleDeviationBps: Int?, verifiedQuoteSha256: String?) {
        self.reasons = reasons; self.isApproved = reasons.isEmpty; self.oracleDeviationBps = oracleDeviationBps; self.verifiedQuoteSha256 = reasons.isEmpty ? verifiedQuoteSha256 : nil
    }
}

public enum PrivateSwapQuoteVerifier {
    public struct Policy: Hashable, Sendable {
        public let hardMaxSlippageBps, maxOracleDeviationBps, maxPriceImpactBps: Int; public let requireIsolatedTorCircuit: Bool; public let maxQuoteLifetimeSeconds: Int64
        public init(hardMaxSlippageBps: Int = 300, maxOracleDeviationBps: Int = 250, maxPriceImpactBps: Int = 300, requireIsolatedTorCircuit: Bool = true, maxQuoteLifetimeSeconds: Int64 = 1_800) {
            self.hardMaxSlippageBps = hardMaxSlippageBps; self.maxOracleDeviationBps = maxOracleDeviationBps; self.maxPriceImpactBps = maxPriceImpactBps
            self.requireIsolatedTorCircuit = requireIsolatedTorCircuit; self.maxQuoteLifetimeSeconds = maxQuoteLifetimeSeconds
        }
        public static let standard = Self()
    }

    public static func verify(
        quote: PrivateSwapQuote, against request: PrivateSwapQuoteRequest, securityProfile: SecurityProfile = .privateCloud,
        consumedQuoteHashes: Set<String> = [], nowUnix: Int64 = Int64(Date().timeIntervalSince1970), policy: Policy = .standard
    ) -> PrivateSwapVerificationResult {
        var reasons: [PrivateSwapRejectionReason] = [], computedDev: Int?
        if !securityProfile.allowsAnyCloud { reasons.append(.profileBlocked(securityProfile)) }
        if quote.sourceChainId != request.sourceChainId { reasons.append(.sourceChainMismatch(expected: request.sourceChainId, actual: quote.sourceChainId)) }
        if quote.destinationChainId != request.destinationChainId { reasons.append(.destinationChainMismatch(expected: request.destinationChainId, actual: quote.destinationChainId)) }
        verifyTokenBinding(fieldPrefix: "sellToken", expectedSymbol: request.sellTokenSymbol, actualSymbol: quote.sellTokenSymbol, expectedAddress: request.sellTokenAddress, actualAddress: quote.sellTokenAddress, mismatchCase: PrivateSwapRejectionReason.sellTokenMismatch, reasons: &reasons)
        verifyTokenBinding(fieldPrefix: "buyToken", expectedSymbol: request.buyTokenSymbol, actualSymbol: quote.buyTokenSymbol, expectedAddress: request.buyTokenAddress, actualAddress: quote.buyTokenAddress, mismatchCase: PrivateSwapRejectionReason.buyTokenMismatch, reasons: &reasons)
        if let r = quote.routerAddress, !r.isEmpty, !EthereumAddressValidator.isValidAddress(r, allowZero: false) { reasons.append(.invalidEIP55Address(field: "routerAddress", address: r)) }
        for (field, addr) in [("recipientAddress", quote.recipientAddress), ("request.recipientAddress", request.recipientAddress)] {
            if let a = addr, !a.isEmpty, !a.lowercased().hasPrefix("0zk"), !EthereumAddressValidator.isValidAddress(a, allowZero: false) { reasons.append(.invalidEIP55Address(field: field, address: a)) }
        }
        let reqSell = ShieldedDecimalParser.parsePOSIX(request.sellAmountDecimal), quoteSell = ShieldedDecimalParser.parsePOSIX(quote.sellAmountDecimal)
        let expectedBuy = ShieldedDecimalParser.parsePOSIX(quote.expectedBuyAmountDecimal), minBuy = ShieldedDecimalParser.parsePOSIX(quote.minBuyAmountDecimal), fee = ShieldedDecimalParser.parsePOSIX(quote.feeDecimal)
        if reqSell == nil || (reqSell ?? 0) <= 0 { reasons.append(.invalidNumericField(field: "request.sellAmountDecimal")) }
        if quoteSell == nil || (quoteSell ?? 0) <= 0 { reasons.append(.invalidNumericField(field: "sellAmountDecimal")) }
        else if let rs = reqSell, let qs = quoteSell, rs != qs { reasons.append(.sellAmountMismatch(expected: request.sellAmountDecimal, actual: quote.sellAmountDecimal)) }
        if expectedBuy == nil || (expectedBuy ?? 0) <= 0 { reasons.append(.invalidNumericField(field: "expectedBuyAmountDecimal")) }
        if minBuy == nil || (minBuy ?? 0) <= 0 { reasons.append(.invalidNumericField(field: "minBuyAmountDecimal")) }
        if fee == nil || (fee ?? -1) < 0 { reasons.append(.invalidNumericField(field: "feeDecimal")) }

        let effCeil = min(max(0, request.maxSlippageBps), policy.hardMaxSlippageBps)
        if request.maxSlippageBps < 0 || request.maxSlippageBps > policy.hardMaxSlippageBps { reasons.append(.slippageExceedsCeiling(actualBps: request.maxSlippageBps, ceilingBps: policy.hardMaxSlippageBps)) }
        if quote.slippageBps < 0 || quote.slippageBps > effCeil { reasons.append(.slippageExceedsCeiling(actualBps: quote.slippageBps, ceilingBps: effCeil)) }
        if quote.priceImpactBps < 0 || quote.priceImpactBps > policy.maxPriceImpactBps { reasons.append(.priceImpactExceedsCeiling(actualBps: quote.priceImpactBps, ceilingBps: policy.maxPriceImpactBps)) }
        if let eb = expectedBuy, eb > 0, let mb = minBuy, mb > 0 {
            let floor = eb * (Decimal(10_000) - Decimal(effCeil)) / Decimal(10_000)
            if mb < floor { reasons.append(.minBuyBelowSlippageFloor(minBuy: ShieldedDecimalParser.formattedDisplay(quote.minBuyAmountDecimal), floor: ShieldedDecimalParser.formattedDisplay(NSDecimalNumber(decimal: floor).stringValue))) }
        }
        let oracle = quote.chainlinkOracle
        if !EthereumAddressValidator.isValidAddress(oracle.feedAddress, allowZero: false) { reasons.append(.invalidEIP55Address(field: "chainlinkOracle.feedAddress", address: oracle.feedAddress)) }
        if oracle.isFutureSkewed(nowUnix: nowUnix) { reasons.append(.oracleFutureSkew(skewSeconds: oracle.futureSkewSeconds(nowUnix: nowUnix))) }
        else if oracle.isStale(nowUnix: nowUnix) { reasons.append(.oracleStale(ageSeconds: oracle.ageSeconds(nowUnix: nowUnix), heartbeatSeconds: oracle.heartbeatSeconds)) }
        if let rate = ShieldedDecimalParser.parsePOSIX(oracle.referenceRateDecimal), rate > 0 {
            if let qs = quoteSell, qs > 0, let eb = expectedBuy, eb > 0, qs * rate > 0 {
                let dev = max(0, Int(NSDecimalNumber(decimal: ((qs * rate - eb) / (qs * rate)) * Decimal(10_000)).doubleValue.rounded(.up)))
                computedDev = dev; if dev > policy.maxOracleDeviationBps { reasons.append(.oracleRateDivergence(deviationBps: dev, maxAllowedBps: policy.maxOracleDeviationBps)) }
            }
        } else { reasons.append(.invalidNumericField(field: "chainlinkOracle.referenceRateDecimal")) }

        if securityProfile.enforcesTorAndCover || policy.requireIsolatedTorCircuit {
            let c = (quote.isolatedTorCircuitId ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if c.count < 8 || c.contains(where: \.isWhitespace) { reasons.append(.missingIsolatedTorCircuit) }
        }
        if nowUnix >= quote.expiresAtUnix { reasons.append(.quoteExpired(expiresAtUnix: quote.expiresAtUnix, nowUnix: nowUnix)) }
        else if quote.expiresAtUnix - nowUnix > policy.maxQuoteLifetimeSeconds { reasons.append(.quoteLifetimeExceedsCeiling(lifetimeSeconds: quote.expiresAtUnix - nowUnix, maxLifetimeSeconds: policy.maxQuoteLifetimeSeconds)) }
        let expectedHash = quote.computeCanonicalSha256()
        if quote.exactQuoteSha256.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() != expectedHash { reasons.append(.quoteHashMismatch) }
        else if Set(consumedQuoteHashes.map { $0.lowercased() }).contains(expectedHash) { reasons.append(.quoteAlreadyConsumed(exactQuoteSha256: expectedHash)) }
        return .init(reasons: reasons, oracleDeviationBps: computedDev, verifiedQuoteSha256: expectedHash)
    }

    private static func verifyTokenBinding(
        fieldPrefix: String, expectedSymbol: String, actualSymbol: String, expectedAddress: String?, actualAddress: String?,
        mismatchCase: (String, String) -> PrivateSwapRejectionReason, reasons: inout [PrivateSwapRejectionReason]
    ) {
        if expectedSymbol.trimmingCharacters(in: .whitespacesAndNewlines).uppercased() != actualSymbol.trimmingCharacters(in: .whitespacesAndNewlines).uppercased() { reasons.append(mismatchCase(expectedSymbol, actualSymbol)) }
        func checkAddr(_ addr: String?, field: String) -> String? {
            guard let addr, !addr.isEmpty else { return nil }
            if let v = EthereumAddressValidator.normalizedHex(addr, allowZero: false) { return v }
            reasons.append(.invalidEIP55Address(field: field, address: addr)); return nil
        }
        let normExp = checkAddr(expectedAddress, field: "request.\(fieldPrefix)Address"), normAct = checkAddr(actualAddress, field: "\(fieldPrefix)Address")
        if expectedAddress != nil || actualAddress != nil {
            if let ne = normExp, let na = normAct, ne != na { reasons.append(mismatchCase(expectedAddress ?? expectedSymbol, actualAddress ?? actualSymbol)) }
            else if (expectedAddress == nil) != (actualAddress == nil) { reasons.append(mismatchCase(expectedAddress ?? expectedSymbol, actualAddress ?? actualSymbol)) }
        }
    }
}

public actor ConsumedSwapQuoteLedger {
    private var consumedHashes: Set<String> = [], usedEphemeralAddresses: Set<String> = []
    private var highWaterUnix: Int64 = 0

    internal func advanceAndClampClock(_ nowUnix: Int64) -> Int64 { if nowUnix > highWaterUnix { highWaterUnix = nowUnix }; return max(nowUnix, highWaterUnix) }

    public init(initialConsumedHashes: Set<String> = [], initialUsedEphemeralAddresses: Set<String> = []) {
        self.consumedHashes = Set(initialConsumedHashes.map { $0.lowercased() }); self.usedEphemeralAddresses = Set(initialUsedEphemeralAddresses.map { $0.lowercased() })
    }

    public func isQuoteConsumed(_ exactQuoteSha256: String) -> Bool { consumedHashes.contains(exactQuoteSha256.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()) }
    @discardableResult public func consumeQuoteHash(_ exactQuoteSha256: String) -> Bool {
        let k = exactQuoteSha256.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !k.isEmpty, !consumedHashes.contains(k) else { return false }; consumedHashes.insert(k); return true
    }
    @discardableResult public func recordUsedEphemeralAddress(_ address: String) -> Bool {
        guard let n = EthereumAddressValidator.normalizedHex(address, allowZero: false), !usedEphemeralAddresses.contains(n) else { return false }
        usedEphemeralAddresses.insert(n); return true
    }
    public func releaseQuoteHash(_ exactQuoteSha256: String) {
        consumedHashes.remove(exactQuoteSha256.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
    }
    public func releaseEphemeralAddress(_ address: String) {
        if let n = EthereumAddressValidator.normalizedHex(address, allowZero: false) { usedEphemeralAddresses.remove(n) }
    }
    public func snapshotConsumedHashes() -> Set<String> { consumedHashes }
    public func snapshotUsedEphemeralAddresses() -> Set<String> { usedEphemeralAddresses }
    public func reset() { consumedHashes.removeAll(); usedEphemeralAddresses.removeAll(); highWaterUnix = 0 }

    public func verifyAndConsumeSwap(
        quote: PrivateSwapQuote, against request: PrivateSwapQuoteRequest, securityProfile: SecurityProfile = .privateCloud,
        nowUnix: Int64 = Int64(Date().timeIntervalSince1970), policy: PrivateSwapQuoteVerifier.Policy = .standard
    ) -> PrivateSwapVerificationResult {
        let res = PrivateSwapQuoteVerifier.verify(quote: quote, against: request, securityProfile: securityProfile, consumedQuoteHashes: consumedHashes, nowUnix: advanceAndClampClock(nowUnix), policy: policy)
        if res.isApproved, let d = res.verifiedQuoteSha256 { consumedHashes.insert(d.lowercased()) }
        return res
    }
}
