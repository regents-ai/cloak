#if CLOAK_SHIELDED_WALLET_DEV || DEBUG
import CryptoKit
import Foundation

// MARK: - Ethereum Keccak-256 & Strict EIP-55 Address Validation

/// Pure-Swift Keccak-256 implementation (Ethereum domain separator `0x01`,
/// NOT NIST SHA3 `0x06`) used strictly for cryptographic EIP-55 mixed-case
/// checksum validation.
public enum EthereumKeccak256 {
    private static let roundConstants: [UInt64] = [
        0x0000_0000_0000_0001, 0x0000_0000_0000_8082, 0x8000_0000_0000_808A, 0x8000_0000_8000_8000,
        0x0000_0000_0000_808B, 0x0000_0000_8000_0001, 0x8000_0000_8000_8081, 0x8000_0000_0000_8009,
        0x0000_0000_0000_008A, 0x0000_0000_0000_0088, 0x0000_0000_8000_8009, 0x0000_0000_8000_000A,
        0x0000_0000_8000_808B, 0x8000_0000_0000_008B, 0x8000_0000_0000_8089, 0x8000_0000_0000_8003,
        0x8000_0000_0000_8002, 0x8000_0000_0000_0080, 0x0000_0000_0000_800A, 0x8000_0000_8000_000A,
        0x8000_0000_8000_8081, 0x8000_0000_0000_8080, 0x0000_0000_8000_0001, 0x8000_0000_8000_8008,
    ]

    private static let rotationOffsets: [Int] = [
        0, 1, 62, 28, 27,
        36, 44, 6, 55, 20,
        3, 10, 43, 25, 39,
        41, 45, 15, 21, 8,
        18, 2, 61, 56, 14,
    ]

    public static func hash(_ input: Data) -> Data {
        let rateBytes = 136 // 1088 bits for Keccak-256
        var state = [UInt64](repeating: 0, count: 25)

        var padded = [UInt8](input)
        let rem = padded.count % rateBytes
        let padLen = rateBytes - rem
        if padLen == 1 {
            padded.append(0x81)
        } else {
            padded.append(0x01)
            if padLen > 2 {
                padded.append(contentsOf: repeatElement(UInt8(0), count: padLen - 2))
            }
            padded.append(0x80)
        }

        var offset = 0
        while offset < padded.count {
            for lane in 0..<(rateBytes / 8) {
                let base = offset + lane * 8
                var word: UInt64 = 0
                for b in 0..<8 {
                    word |= UInt64(padded[base + b]) << (b * 8)
                }
                state[lane] ^= word
            }
            keccakF1600(&state)
            offset += rateBytes
        }

        var output = Data(capacity: 32)
        for lane in 0..<4 {
            var word = state[lane]
            for _ in 0..<8 {
                output.append(UInt8(word & 0xFF))
                word >>= 8
            }
        }
        return output
    }

    public static func hashHex(_ utf8String: String) -> String {
        hash(Data(utf8String.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    private static func rotl64(_ x: UInt64, _ n: Int) -> UInt64 {
        guard n != 0 else { return x }
        return (x << n) | (x >> (64 - n))
    }

    private static func keccakF1600(_ a: inout [UInt64]) {
        var c = [UInt64](repeating: 0, count: 5)
        var d = [UInt64](repeating: 0, count: 5)
        var b = [UInt64](repeating: 0, count: 25)

        for round in 0..<24 {
            // Theta
            for x in 0..<5 {
                c[x] = a[x] ^ a[x + 5] ^ a[x + 10] ^ a[x + 15] ^ a[x + 20]
            }
            for x in 0..<5 {
                d[x] = c[(x + 4) % 5] ^ rotl64(c[(x + 1) % 5], 1)
            }
            for x in 0..<5 {
                for y in 0..<5 {
                    a[x + 5 * y] ^= d[x]
                }
            }

            // Rho and Pi
            for x in 0..<5 {
                for y in 0..<5 {
                    let index = x + 5 * y
                    let newX = y
                    let newY = (2 * x + 3 * y) % 5
                    b[newX + 5 * newY] = rotl64(a[index], rotationOffsets[index])
                }
            }

            // Chi
            for y in 0..<5 {
                let row = 5 * y
                for x in 0..<5 {
                    a[row + x] = b[row + x] ^ ((~b[row + ((x + 1) % 5)]) & b[row + ((x + 2) % 5)])
                }
            }

            // Iota
            a[0] ^= roundConstants[round]
        }
    }
}

/// Strict Ethereum address validator enforcing EIP-55 mixed-case checksums.
public enum EthereumAddressValidator {
    public static let zeroAddress = "0x0000000000000000000000000000000000000000"

    /// Validates `0x` + 40 hex digits. All-lowercase and all-uppercase addresses are accepted
    /// as unchecksummed; any mixed-case address MUST match its exact EIP-55 Keccak-256 checksum.
    public static func isValidAddress(_ address: String, allowZero: Bool = false) -> Bool {
        let trimmed = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("0x"), trimmed.count == 42 else { return false }
        let hexPart = String(trimmed.dropFirst(2))
        guard hexPart.utf8.allSatisfy(isASCIIHexByte) else { return false }

        let lowered = hexPart.lowercased()
        if !allowZero, lowered == String(repeating: "0", count: 40) {
            return false
        }

        let hasLowerLetter = hexPart.utf8.contains { $0 >= 97 && $0 <= 102 }
        let hasUpperLetter = hexPart.utf8.contains { $0 >= 65 && $0 <= 70 }
        if !(hasLowerLetter && hasUpperLetter) {
            return true
        }

        // Mixed-case address: enforce exact EIP-55 checksum.
        return computeEIP55(loweredHex40: lowered) == trimmed
    }

    /// Returns the canonical EIP-55 checksummed string if `address` is syntactically valid
    /// (and checksum-valid when mixed-case).
    public static func checksummed(_ address: String, allowZero: Bool = false) -> String? {
        guard isValidAddress(address, allowZero: allowZero) else { return nil }
        let lowered = String(address.trimmingCharacters(in: .whitespacesAndNewlines).dropFirst(2)).lowercased()
        return computeEIP55(loweredHex40: lowered)
    }

    /// Validates `address` (enforcing EIP-55 on mixed case) and returns lowercase `"0x..."`.
    public static func normalizedHex(_ address: String, allowZero: Bool = false) -> String? {
        guard isValidAddress(address, allowZero: allowZero) else { return nil }
        return address.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    }

    private static func computeEIP55(loweredHex40: String) -> String {
        let hashHex = EthereumKeccak256.hashHex(loweredHex40)
        let hashBytes = Array(hashHex.utf8)
        let addrBytes = Array(loweredHex40.utf8)
        var out = "0x"
        out.reserveCapacity(42)

        for i in 0..<40 {
            let ch = addrBytes[i]
            if ch >= 97 && ch <= 102 {
                // a..f: uppercase when corresponding Keccak nibble >= 8 ('8'..'9', 'a'..'f').
                let nibbleChar = hashBytes[i]
                let nibbleValue: UInt8 = nibbleChar >= 97 ? (nibbleChar - 87) : (nibbleChar - 48)
                if nibbleValue >= 8 {
                    out.append(Character(UnicodeScalar(ch - 32)))
                } else {
                    out.append(Character(UnicodeScalar(ch)))
                }
            } else {
                out.append(Character(UnicodeScalar(ch)))
            }
        }
        return out
    }

    private static func isASCIIHexByte(_ byte: UInt8) -> Bool {
        (byte >= 48 && byte <= 57) || (byte >= 65 && byte <= 70) || (byte >= 97 && byte <= 102)
    }
}

// MARK: - Multi-Chain Catalog (`cloak-wallet` JSON-RPC: `supported_chains`)

/// Canonical chains supported by Cloak's multi-chain shielded wallet & cross-rail routes.
public enum ShieldedChainId: UInt64, Hashable, Sendable, CaseIterable, Identifiable {
    case ethereum = 1
    case arbitrum = 42161
    case polygon = 137
    case base = 8453
    case tempo = 4217
    case arc = 5042
    case sepolia = 11155111
    case localTestchain = 31337

    public var id: UInt64 { rawValue }

    public var displayName: String {
        switch self {
        case .ethereum: "Ethereum"
        case .arbitrum: "Arbitrum"
        case .polygon: "Polygon"
        case .base: "Base"
        case .tempo: "Tempo"
        case .arc: "Arc"
        case .sepolia: "Sepolia"
        case .localTestchain: "Local test chain"
        }
    }

    public var shortName: String {
        switch self {
        case .ethereum: "Ethereum"
        case .arbitrum: "Arbitrum"
        case .polygon: "Polygon"
        case .base: "Base"
        case .tempo: "Tempo"
        case .arc: "Arc"
        case .sepolia: "Sepolia"
        case .localTestchain: "Test chain"
        }
    }

    public var nativeSymbol: String {
        switch self {
        case .ethereum, .arbitrum, .base, .sepolia, .localTestchain: "ETH"
        case .polygon: "POL"
        case .tempo: "USDC.e"
        case .arc: "USDC"
        }
    }

    public var isTestnet: Bool {
        switch self {
        case .sepolia, .localTestchain: true
        case .ethereum, .arbitrum, .polygon, .base, .tempo, .arc: false
        }
    }

    /// True for chains that host a native RAILGUN shielded pool directly.
    public var hasNativeRailgunPool: Bool {
        switch self {
        case .ethereum, .arbitrum, .polygon, .sepolia, .localTestchain: true
        case .base, .tempo, .arc: false
        }
    }
}

extension ShieldedChainId: Codable {
    public init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        if let rawNumber = try? container.decode(UInt64.self) {
            guard let parsed = ShieldedChainId(rawValue: rawNumber) else {
                throw DecodingError.dataCorruptedError(
                    in: container,
                    debugDescription: "Unsupported ShieldedChainId \(rawNumber)."
                )
            }
            self = parsed
            return
        }
        let rawString = try container.decode(String.self)
        if let rawNumber = UInt64(rawString.trimmingCharacters(in: .whitespacesAndNewlines)),
           let parsed = ShieldedChainId(rawValue: rawNumber)
        {
            self = parsed
            return
        }
        let normalized = rawString
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "_", with: "")
            .replacingOccurrences(of: "-", with: "")
            .lowercased()
        switch normalized {
        case "ethereum", "mainnet", "eth": self = .ethereum
        case "arbitrum", "arbitrumone", "arb": self = .arbitrum
        case "polygon", "matic", "pol": self = .polygon
        case "base": self = .base
        case "tempo": self = .tempo
        case "arc": self = .arc
        case "sepolia": self = .sepolia
        case "localtestchain", "testchain", "anvil", "local": self = .localTestchain
        default:
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "Unknown ShieldedChainId '\(rawString)'."
            )
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(rawValue)
    }
}

/// Swap / bridge settlement rail connecting shielded pools and destination chains.
public enum ShieldedBridgeRail: String, Codable, Hashable, Sendable, CaseIterable, Identifiable {
    case cow
    case across
    case cctp
    case direct

    public var id: Self { self }

    public var title: String {
        switch self {
        case .cow: "CoW Protocol"
        case .across: "Across Protocol"
        case .cctp: "Circle CCTP"
        case .direct: "Direct pool"
        }
    }

    public var shortBadge: String {
        switch self {
        case .cow: "CoW"
        case .across: "Across"
        case .cctp: "CCTP"
        case .direct: "Direct"
        }
    }

    public var systemImage: String {
        switch self {
        case .cow: "arrow.triangle.2.circlepath"
        case .across: "arrow.left.arrow.right"
        case .cctp: "circle.dashed"
        case .direct: "lock.shield"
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
        case "cow", "cowswap", "cowprotocol": self = .cow
        case "across", "acrossprotocol": self = .across
        case "cctp", "circlecctp": self = .cctp
        case "direct", "railgun", "native": self = .direct
        default:
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "Unknown ShieldedBridgeRail '\(raw)'."
            )
        }
    }
}

/// Per-chain capability entry returned by `cloak-wallet` JSON-RPC `supported_chains`.
public struct SupportedChainInfo: Codable, Hashable, Sendable, Identifiable {
    public let chainId: ShieldedChainId
    public let name: String
    public let nativeSymbol: String
    public let isTestnet: Bool
    public let hasNativeRailgunPool: Bool
    public let availableRails: [ShieldedBridgeRail]
    public let supportedTokens: [String]
    public let enabled: Bool

    public var id: ShieldedChainId { chainId }

    public init(
        chainId: ShieldedChainId,
        name: String? = nil,
        nativeSymbol: String? = nil,
        isTestnet: Bool? = nil,
        hasNativeRailgunPool: Bool? = nil,
        availableRails: [ShieldedBridgeRail],
        supportedTokens: [String],
        enabled: Bool = true
    ) {
        self.chainId = chainId
        self.name = name ?? chainId.displayName
        self.nativeSymbol = nativeSymbol ?? chainId.nativeSymbol
        self.isTestnet = isTestnet ?? chainId.isTestnet
        self.hasNativeRailgunPool = hasNativeRailgunPool ?? chainId.hasNativeRailgunPool
        self.availableRails = availableRails
        self.supportedTokens = supportedTokens
        self.enabled = enabled
    }
}

/// Envelope returned by `cloak-wallet` JSON-RPC `supported_chains`.
public struct SupportedChainsResponse: Codable, Hashable, Sendable {
    public let chains: [SupportedChainInfo]

    public init(chains: [SupportedChainInfo]) {
        self.chains = chains
    }

    public static func decodeRPC(_ data: Data) throws -> SupportedChainsResponse {
        try ShieldedWalletPhase2Codec.decoder().decode(SupportedChainsResponse.self, from: data)
    }

    public func encodeRPC() throws -> Data {
        try ShieldedWalletPhase2Codec.encoder().encode(self)
    }
}

// MARK: - Chainlink On-Chain Oracle Reference

/// On-chain Chainlink price feed attestation bundled with a swap or Private AI funding quote.
public struct ChainlinkOracleReference: Codable, Hashable, Sendable {
    /// Max tolerated future timestamp skew (seconds) before failing closed.
    public static let maxFutureSkewSeconds: Int64 = 120

    public let feedAddress: String
    public let pairLabel: String
    /// Buy-token units per 1 sell-token unit (POSIX decimal string, strictly > 0).
    public let referenceRateDecimal: String
    public let updatedAtUnix: Int64
    public let heartbeatSeconds: Int
    public let roundId: String?

    public init(
        feedAddress: String,
        pairLabel: String,
        referenceRateDecimal: String,
        updatedAtUnix: Int64,
        heartbeatSeconds: Int,
        roundId: String? = nil
    ) {
        self.feedAddress = feedAddress
        self.pairLabel = pairLabel
        self.referenceRateDecimal = referenceRateDecimal
        self.updatedAtUnix = updatedAtUnix
        self.heartbeatSeconds = heartbeatSeconds
        self.roundId = roundId
    }

    public func ageSeconds(nowUnix: Int64) -> Int64 {
        max(0, nowUnix - updatedAtUnix)
    }

    public func futureSkewSeconds(nowUnix: Int64) -> Int64 {
        max(0, updatedAtUnix - nowUnix)
    }

    public func isFutureSkewed(nowUnix: Int64) -> Bool {
        futureSkewSeconds(nowUnix: nowUnix) > Self.maxFutureSkewSeconds
    }

    public func isStale(nowUnix: Int64) -> Bool {
        guard updatedAtUnix > 0, heartbeatSeconds > 0 else { return true }
        return nowUnix - updatedAtUnix > Int64(heartbeatSeconds)
    }
}

// MARK: - Verified Private Swap Models (`private_swap_quote`, `private_swap_execute`)

/// Request sent to `cloak-wallet` JSON-RPC `private_swap_quote`.
public struct PrivateSwapQuoteRequest: Codable, Hashable, Sendable {
    public let sourceChainId: ShieldedChainId
    public let destinationChainId: ShieldedChainId
    public let sellTokenSymbol: String
    /// ERC-20 contract address, or `nil` for native gas asset (e.g. ETH).
    public let sellTokenAddress: String?
    public let buyTokenSymbol: String
    /// ERC-20 contract address, or `nil` for native gas asset.
    public let buyTokenAddress: String?
    public let sellAmountDecimal: String
    public let maxSlippageBps: Int
    public let preferredRail: ShieldedBridgeRail?
    public let recipientAddress: String?

    public init(
        sourceChainId: ShieldedChainId,
        destinationChainId: ShieldedChainId,
        sellTokenSymbol: String,
        sellTokenAddress: String? = nil,
        buyTokenSymbol: String,
        buyTokenAddress: String? = nil,
        sellAmountDecimal: String,
        maxSlippageBps: Int = 50,
        preferredRail: ShieldedBridgeRail? = nil,
        recipientAddress: String? = nil
    ) {
        self.sourceChainId = sourceChainId
        self.destinationChainId = destinationChainId
        self.sellTokenSymbol = sellTokenSymbol
        self.sellTokenAddress = sellTokenAddress
        self.buyTokenSymbol = buyTokenSymbol
        self.buyTokenAddress = buyTokenAddress
        self.sellAmountDecimal = sellAmountDecimal
        self.maxSlippageBps = maxSlippageBps
        self.preferredRail = preferredRail
        self.recipientAddress = recipientAddress
    }

    public func encodeRPC() throws -> Data {
        try ShieldedWalletPhase2Codec.encoder().encode(self)
    }

    public static func decodeRPC(_ data: Data) throws -> PrivateSwapQuoteRequest {
        try ShieldedWalletPhase2Codec.decoder().decode(PrivateSwapQuoteRequest.self, from: data)
    }
}

/// Quote returned by `cloak-wallet` JSON-RPC `private_swap_quote`.
public struct PrivateSwapQuote: Codable, Hashable, Sendable, Identifiable {
    public let quoteId: String
    public let rail: ShieldedBridgeRail
    public let sourceChainId: ShieldedChainId
    public let destinationChainId: ShieldedChainId
    public let sellTokenSymbol: String
    public let sellTokenAddress: String?
    public let buyTokenSymbol: String
    public let buyTokenAddress: String?
    public let sellAmountDecimal: String
    public let expectedBuyAmountDecimal: String
    public let minBuyAmountDecimal: String
    public let feeDecimal: String
    public let slippageBps: Int
    public let priceImpactBps: Int
    public let chainlinkOracle: ChainlinkOracleReference
    public let isolatedTorCircuitId: String?
    public let routerAddress: String?
    public let recipientAddress: String?
    public let expiresAtUnix: Int64
    public let exactQuoteSha256: String

    public var id: String { quoteId }

    public init(
        quoteId: String,
        rail: ShieldedBridgeRail,
        sourceChainId: ShieldedChainId,
        destinationChainId: ShieldedChainId,
        sellTokenSymbol: String,
        sellTokenAddress: String? = nil,
        buyTokenSymbol: String,
        buyTokenAddress: String? = nil,
        sellAmountDecimal: String,
        expectedBuyAmountDecimal: String,
        minBuyAmountDecimal: String,
        feeDecimal: String,
        slippageBps: Int,
        priceImpactBps: Int,
        chainlinkOracle: ChainlinkOracleReference,
        isolatedTorCircuitId: String? = nil,
        routerAddress: String? = nil,
        recipientAddress: String? = nil,
        expiresAtUnix: Int64,
        exactQuoteSha256: String? = nil
    ) {
        self.quoteId = quoteId
        self.rail = rail
        self.sourceChainId = sourceChainId
        self.destinationChainId = destinationChainId
        self.sellTokenSymbol = sellTokenSymbol
        self.sellTokenAddress = sellTokenAddress
        self.buyTokenSymbol = buyTokenSymbol
        self.buyTokenAddress = buyTokenAddress
        self.sellAmountDecimal = sellAmountDecimal
        self.expectedBuyAmountDecimal = expectedBuyAmountDecimal
        self.minBuyAmountDecimal = minBuyAmountDecimal
        self.feeDecimal = feeDecimal
        self.slippageBps = slippageBps
        self.priceImpactBps = priceImpactBps
        self.chainlinkOracle = chainlinkOracle
        self.isolatedTorCircuitId = isolatedTorCircuitId
        self.routerAddress = routerAddress
        self.recipientAddress = recipientAddress
        self.expiresAtUnix = expiresAtUnix
        self.exactQuoteSha256 = exactQuoteSha256 ?? Self.canonicalDigest(
            quoteId: quoteId,
            rail: rail,
            sourceChainId: sourceChainId,
            destinationChainId: destinationChainId,
            sellTokenSymbol: sellTokenSymbol,
            sellTokenAddress: sellTokenAddress,
            buyTokenSymbol: buyTokenSymbol,
            buyTokenAddress: buyTokenAddress,
            sellAmountDecimal: sellAmountDecimal,
            expectedBuyAmountDecimal: expectedBuyAmountDecimal,
            minBuyAmountDecimal: minBuyAmountDecimal,
            feeDecimal: feeDecimal,
            slippageBps: slippageBps,
            priceImpactBps: priceImpactBps,
            chainlinkOracle: chainlinkOracle,
            isolatedTorCircuitId: isolatedTorCircuitId,
            routerAddress: routerAddress,
            recipientAddress: recipientAddress,
            expiresAtUnix: expiresAtUnix
        )
    }

    /// Recomputes the canonical SHA-256 hex digest over all binding quote terms.
    public func computeCanonicalSha256() -> String {
        Self.canonicalDigest(
            quoteId: quoteId,
            rail: rail,
            sourceChainId: sourceChainId,
            destinationChainId: destinationChainId,
            sellTokenSymbol: sellTokenSymbol,
            sellTokenAddress: sellTokenAddress,
            buyTokenSymbol: buyTokenSymbol,
            buyTokenAddress: buyTokenAddress,
            sellAmountDecimal: sellAmountDecimal,
            expectedBuyAmountDecimal: expectedBuyAmountDecimal,
            minBuyAmountDecimal: minBuyAmountDecimal,
            feeDecimal: feeDecimal,
            slippageBps: slippageBps,
            priceImpactBps: priceImpactBps,
            chainlinkOracle: chainlinkOracle,
            isolatedTorCircuitId: isolatedTorCircuitId,
            routerAddress: routerAddress,
            recipientAddress: recipientAddress,
            expiresAtUnix: expiresAtUnix
        )
    }

    public static func decodeRPC(_ data: Data) throws -> PrivateSwapQuote {
        try ShieldedWalletPhase2Codec.decoder().decode(PrivateSwapQuote.self, from: data)
    }

    public func encodeRPC() throws -> Data {
        try ShieldedWalletPhase2Codec.encoder().encode(self)
    }

    private static func canonicalDigest(
        quoteId: String,
        rail: ShieldedBridgeRail,
        sourceChainId: ShieldedChainId,
        destinationChainId: ShieldedChainId,
        sellTokenSymbol: String,
        sellTokenAddress: String?,
        buyTokenSymbol: String,
        buyTokenAddress: String?,
        sellAmountDecimal: String,
        expectedBuyAmountDecimal: String,
        minBuyAmountDecimal: String,
        feeDecimal: String,
        slippageBps: Int,
        priceImpactBps: Int,
        chainlinkOracle: ChainlinkOracleReference,
        isolatedTorCircuitId: String?,
        routerAddress: String?,
        recipientAddress: String?,
        expiresAtUnix: Int64
    ) -> String {
        let fields: [String] = [
            "cloak.private_swap_quote.v1",
            quoteId,
            rail.rawValue,
            String(sourceChainId.rawValue),
            String(destinationChainId.rawValue),
            sellTokenSymbol.uppercased(),
            (sellTokenAddress ?? "").lowercased(),
            buyTokenSymbol.uppercased(),
            (buyTokenAddress ?? "").lowercased(),
            sellAmountDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            expectedBuyAmountDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            minBuyAmountDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            feeDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            String(slippageBps),
            String(priceImpactBps),
            chainlinkOracle.feedAddress.lowercased(),
            chainlinkOracle.pairLabel,
            chainlinkOracle.referenceRateDecimal.trimmingCharacters(in: .whitespacesAndNewlines),
            String(chainlinkOracle.updatedAtUnix),
            String(chainlinkOracle.heartbeatSeconds),
            chainlinkOracle.roundId ?? "",
            isolatedTorCircuitId ?? "",
            (routerAddress ?? "").lowercased(),
            (recipientAddress ?? "").lowercased(),
            String(expiresAtUnix),
        ]
        let payload = fields.joined(separator: "\u{1F}")
        return SHA256.hash(data: Data(payload.utf8)).map { String(format: "%02x", $0) }.joined()
    }
}

/// Request sent to `cloak-wallet` JSON-RPC `private_swap_execute`.
public struct PrivateSwapExecuteRequest: Codable, Hashable, Sendable {
    public let quoteId: String
    public let exactQuoteSha256: String
    public let isolatedTorCircuitId: String?

    public init(quoteId: String, exactQuoteSha256: String, isolatedTorCircuitId: String? = nil) {
        self.quoteId = quoteId
        self.exactQuoteSha256 = exactQuoteSha256
        self.isolatedTorCircuitId = isolatedTorCircuitId
    }

    public func encodeRPC() throws -> Data {
        try ShieldedWalletPhase2Codec.encoder().encode(self)
    }

    public static func decodeRPC(_ data: Data) throws -> PrivateSwapExecuteRequest {
        try ShieldedWalletPhase2Codec.decoder().decode(PrivateSwapExecuteRequest.self, from: data)
    }
}

/// Response returned by `cloak-wallet` JSON-RPC `private_swap_execute`.
public struct PrivateSwapExecuteResponse: Codable, Hashable, Sendable {
    public let quoteId: String
    public let exactQuoteSha256: String
    public let txHash: String
    public let status: ShieldedActivityStatus
    public let submittedAtUnix: Int64

    public init(
        quoteId: String,
        exactQuoteSha256: String,
        txHash: String,
        status: ShieldedActivityStatus,
        submittedAtUnix: Int64
    ) {
        self.quoteId = quoteId
        self.exactQuoteSha256 = exactQuoteSha256
        self.txHash = txHash
        self.status = status
        self.submittedAtUnix = submittedAtUnix
    }

    public static func decodeRPC(_ data: Data) throws -> PrivateSwapExecuteResponse {
        try ShieldedWalletPhase2Codec.decoder().decode(PrivateSwapExecuteResponse.self, from: data)
    }
}

// MARK: - Fail-Closed Swap Quote Verifier & Single-Use Replay Ledger

/// Typed rejection reasons emitted by `PrivateSwapQuoteVerifier`.
public enum PrivateSwapRejectionReason: Hashable, Sendable, Identifiable {
    case profileBlocked(SecurityProfile)
    case sourceChainMismatch(expected: ShieldedChainId, actual: ShieldedChainId)
    case destinationChainMismatch(expected: ShieldedChainId, actual: ShieldedChainId)
    case sellTokenMismatch(expected: String, actual: String)
    case buyTokenMismatch(expected: String, actual: String)
    case sellAmountMismatch(expected: String, actual: String)
    case invalidEIP55Address(field: String, address: String)
    case invalidNumericField(field: String)
    case slippageExceedsCeiling(actualBps: Int, ceilingBps: Int)
    case minBuyBelowSlippageFloor(minBuy: String, floor: String)
    case oracleStale(ageSeconds: Int64, heartbeatSeconds: Int)
    case oracleFutureSkew(skewSeconds: Int64)
    case oracleRateDivergence(deviationBps: Int, maxAllowedBps: Int)
    case priceImpactExceedsCeiling(actualBps: Int, ceilingBps: Int)
    case quoteExpired(expiresAtUnix: Int64, nowUnix: Int64)
    case quoteLifetimeExceedsCeiling(lifetimeSeconds: Int64, maxLifetimeSeconds: Int64)
    case quoteHashMismatch
    case quoteAlreadyConsumed(exactQuoteSha256: String)
    case missingIsolatedTorCircuit

    public var id: String {
        switch self {
        case .profileBlocked(let p): "profileBlocked:\(p.rawValue)"
        case .sourceChainMismatch(let e, let a): "sourceChainMismatch:\(e.rawValue):\(a.rawValue)"
        case .destinationChainMismatch(let e, let a): "destinationChainMismatch:\(e.rawValue):\(a.rawValue)"
        case .sellTokenMismatch(let e, let a): "sellTokenMismatch:\(e):\(a)"
        case .buyTokenMismatch(let e, let a): "buyTokenMismatch:\(e):\(a)"
        case .sellAmountMismatch(let e, let a): "sellAmountMismatch:\(e):\(a)"
        case .invalidEIP55Address(let f, _): "invalidEIP55Address:\(f)"
        case .invalidNumericField(let f): "invalidNumericField:\(f)"
        case .slippageExceedsCeiling(let a, let c): "slippageExceedsCeiling:\(a):\(c)"
        case .minBuyBelowSlippageFloor: "minBuyBelowSlippageFloor"
        case .oracleStale: "oracleStale"
        case .oracleFutureSkew: "oracleFutureSkew"
        case .oracleRateDivergence(let d, _): "oracleRateDivergence:\(d)"
        case .priceImpactExceedsCeiling(let a, _): "priceImpactExceedsCeiling:\(a)"
        case .quoteExpired: "quoteExpired"
        case .quoteLifetimeExceedsCeiling: "quoteLifetimeExceedsCeiling"
        case .quoteHashMismatch: "quoteHashMismatch"
        case .quoteAlreadyConsumed(let h): "quoteAlreadyConsumed:\(h)"
        case .missingIsolatedTorCircuit: "missingIsolatedTorCircuit"
        }
    }

    public var message: String {
        switch self {
        case .profileBlocked(let profile):
            "Private swaps are disabled under \(profile.title). Switch Connections in Settings to continue."
        case .sourceChainMismatch(let expected, let actual):
            "Source chain mismatch: requested \(expected.displayName), quote returned \(actual.displayName)."
        case .destinationChainMismatch(let expected, let actual):
            "Destination chain mismatch: requested \(expected.displayName), quote returned \(actual.displayName)."
        case .sellTokenMismatch(let expected, let actual):
            "Sell token mismatch: requested \(expected), quote returned \(actual)."
        case .buyTokenMismatch(let expected, let actual):
            "Buy token mismatch: requested \(expected), quote returned \(actual)."
        case .sellAmountMismatch(let expected, let actual):
            "Sell amount mismatch: requested \(expected), quote returned \(actual)."
        case .invalidEIP55Address(let field, _):
            "Invalid or mis-checksummed Ethereum address in \(field) (strict EIP-55 check failed)."
        case .invalidNumericField(let field):
            "Quote contains an invalid or non-positive numeric value in \(field)."
        case .slippageExceedsCeiling(let actualBps, let ceilingBps):
            "Quoted slippage (\(Self.formatBps(actualBps))) exceeds the maximum ceiling (\(Self.formatBps(ceilingBps)))."
        case .minBuyBelowSlippageFloor(let minBuy, let floor):
            "Minimum received (\(minBuy)) is below the slippage floor (\(floor))."
        case .oracleStale(let ageSeconds, let heartbeatSeconds):
            "Chainlink oracle price is stale (\(ageSeconds)s old; heartbeat limit is \(heartbeatSeconds)s)."
        case .oracleFutureSkew(let skewSeconds):
            "Chainlink oracle timestamp is \(skewSeconds)s in the future and cannot be trusted."
        case .oracleRateDivergence(let deviationBps, let maxAllowedBps):
            "Quoted rate diverges \(Self.formatBps(deviationBps)) from Chainlink (max \(Self.formatBps(maxAllowedBps)))."
        case .priceImpactExceedsCeiling(let actualBps, let ceilingBps):
            "Price impact (\(Self.formatBps(actualBps))) exceeds the allowed limit (\(Self.formatBps(ceilingBps)))."
        case .quoteExpired:
            "This quote has expired. Request a fresh quote before confirming."
        case .quoteLifetimeExceedsCeiling(let lifetimeSeconds, let maxLifetimeSeconds):
            "Quote lifetime (\(lifetimeSeconds)s) exceeds the maximum allowed safety ceiling (\(maxLifetimeSeconds)s)."
        case .quoteHashMismatch:
            "Quote integrity digest (exactQuoteSha256) does not match the quoted terms."
        case .quoteAlreadyConsumed:
            "This quote was already submitted. Request a fresh quote to avoid replay."
        case .missingIsolatedTorCircuit:
            "An isolated Tor circuit is required for this session, but none was provided by the quote."
        }
    }

    private static func formatBps(_ bps: Int) -> String {
        let pct = Double(bps) / 100.0
        return String(format: "%.2f%%", pct)
    }
}

/// Result of `PrivateSwapQuoteVerifier.verify(...)`. Strictly fail-closed (`isApproved == reasons.isEmpty`).
public struct PrivateSwapVerificationResult: Hashable, Sendable {
    public let isApproved: Bool
    public let reasons: [PrivateSwapRejectionReason]
    /// Observed downward deviation from Chainlink reference rate in basis points, when calculable.
    public let oracleDeviationBps: Int?
    /// Verified canonical SHA-256 digest when `isApproved == true`; `nil` otherwise.
    public let verifiedQuoteSha256: String?

    public init(
        reasons: [PrivateSwapRejectionReason],
        oracleDeviationBps: Int?,
        verifiedQuoteSha256: String?
    ) {
        self.reasons = reasons
        self.isApproved = reasons.isEmpty
        self.oracleDeviationBps = oracleDeviationBps
        self.verifiedQuoteSha256 = reasons.isEmpty ? verifiedQuoteSha256 : nil
    }
}

/// Fail-closed verifier enforcing token/chain identity, strict EIP-55 checksums,
/// slippage floor, Chainlink oracle freshness & rate tolerance, price impact cap,
/// quote expiry, canonical SHA-256 binding, and single-use replay protection.
public enum PrivateSwapQuoteVerifier {
    public struct Policy: Hashable, Sendable {
        /// Absolute upper cap on user or quote slippage (default 300 bps = 3.00%).
        public let hardMaxSlippageBps: Int
        /// Max negative deviation of `expectedBuyAmount` below Chainlink fair value (default 250 bps = 2.50%).
        public let maxOracleDeviationBps: Int
        /// Hard upper cap on reported price impact (default 300 bps = 3.00%).
        public let maxPriceImpactBps: Int
        /// Whether an isolated Tor circuit ID is required even under `.privateCloud`.
        public let requireIsolatedTorCircuit: Bool
        /// Hard upper ceiling on quote lifetime (`expiresAtUnix - nowUnix`, default 1800s = 30 min).
        public let maxQuoteLifetimeSeconds: Int64

        public init(
            hardMaxSlippageBps: Int = 300,
            maxOracleDeviationBps: Int = 250,
            maxPriceImpactBps: Int = 300,
            requireIsolatedTorCircuit: Bool = true,
            maxQuoteLifetimeSeconds: Int64 = 1_800
        ) {
            self.hardMaxSlippageBps = hardMaxSlippageBps
            self.maxOracleDeviationBps = maxOracleDeviationBps
            self.maxPriceImpactBps = maxPriceImpactBps
            self.requireIsolatedTorCircuit = requireIsolatedTorCircuit
            self.maxQuoteLifetimeSeconds = maxQuoteLifetimeSeconds
        }

        public static let standard = Self()
    }

    public static func verify(
        quote: PrivateSwapQuote,
        against request: PrivateSwapQuoteRequest,
        securityProfile: SecurityProfile = .privateCloud,
        consumedQuoteHashes: Set<String> = [],
        nowUnix: Int64 = Int64(Date().timeIntervalSince1970),
        policy: Policy = .standard
    ) -> PrivateSwapVerificationResult {
        var reasons: [PrivateSwapRejectionReason] = []
        var computedDeviationBps: Int? = nil

        // 1. Security profile gate (never allow remote swaps under Local only).
        if !securityProfile.allowsAnyCloud {
            reasons.append(.profileBlocked(securityProfile))
        }

        // 2. Chain binding.
        if quote.sourceChainId != request.sourceChainId {
            reasons.append(.sourceChainMismatch(expected: request.sourceChainId, actual: quote.sourceChainId))
        }
        if quote.destinationChainId != request.destinationChainId {
            reasons.append(.destinationChainMismatch(expected: request.destinationChainId, actual: quote.destinationChainId))
        }

        // 3. Token symbol & EIP-55 contract address binding.
        verifyTokenBinding(
            fieldPrefix: "sellToken",
            expectedSymbol: request.sellTokenSymbol,
            actualSymbol: quote.sellTokenSymbol,
            expectedAddress: request.sellTokenAddress,
            actualAddress: quote.sellTokenAddress,
            mismatchCase: PrivateSwapRejectionReason.sellTokenMismatch,
            reasons: &reasons
        )
        verifyTokenBinding(
            fieldPrefix: "buyToken",
            expectedSymbol: request.buyTokenSymbol,
            actualSymbol: quote.buyTokenSymbol,
            expectedAddress: request.buyTokenAddress,
            actualAddress: quote.buyTokenAddress,
            mismatchCase: PrivateSwapRejectionReason.buyTokenMismatch,
            reasons: &reasons
        )

        // Optional router & recipient EIP-55 validation.
        if let router = quote.routerAddress, !router.isEmpty,
           !EthereumAddressValidator.isValidAddress(router, allowZero: false)
        {
            reasons.append(.invalidEIP55Address(field: "routerAddress", address: router))
        }
        if let recipient = quote.recipientAddress, !recipient.isEmpty,
           !recipient.lowercased().hasPrefix("0zk"),
           !EthereumAddressValidator.isValidAddress(recipient, allowZero: false)
        {
            reasons.append(.invalidEIP55Address(field: "recipientAddress", address: recipient))
        }
        if let reqRecipient = request.recipientAddress, !reqRecipient.isEmpty,
           !reqRecipient.lowercased().hasPrefix("0zk"),
           !EthereumAddressValidator.isValidAddress(reqRecipient, allowZero: false)
        {
            reasons.append(.invalidEIP55Address(field: "request.recipientAddress", address: reqRecipient))
        }

        // 4. Exact numeric parsing & sell amount binding.
        let reqSell = ShieldedDecimalParser.parsePOSIX(request.sellAmountDecimal)
        let quoteSell = ShieldedDecimalParser.parsePOSIX(quote.sellAmountDecimal)
        let expectedBuy = ShieldedDecimalParser.parsePOSIX(quote.expectedBuyAmountDecimal)
        let minBuy = ShieldedDecimalParser.parsePOSIX(quote.minBuyAmountDecimal)
        let fee = ShieldedDecimalParser.parsePOSIX(quote.feeDecimal)

        if reqSell == nil || (reqSell ?? 0) <= 0 {
            reasons.append(.invalidNumericField(field: "request.sellAmountDecimal"))
        }
        if quoteSell == nil || (quoteSell ?? 0) <= 0 {
            reasons.append(.invalidNumericField(field: "sellAmountDecimal"))
        } else if let reqSell, let quoteSell, reqSell != quoteSell {
            reasons.append(.sellAmountMismatch(expected: request.sellAmountDecimal, actual: quote.sellAmountDecimal))
        }
        if expectedBuy == nil || (expectedBuy ?? 0) <= 0 {
            reasons.append(.invalidNumericField(field: "expectedBuyAmountDecimal"))
        }
        if minBuy == nil || (minBuy ?? 0) <= 0 {
            reasons.append(.invalidNumericField(field: "minBuyAmountDecimal"))
        }
        if fee == nil || (fee ?? -1) < 0 {
            reasons.append(.invalidNumericField(field: "feeDecimal"))
        }

        // 5. Slippage ceiling & minBuyAmount floor check.
        let effectiveCeilingBps = min(max(0, request.maxSlippageBps), policy.hardMaxSlippageBps)
        if request.maxSlippageBps < 0 || request.maxSlippageBps > policy.hardMaxSlippageBps {
            reasons.append(.slippageExceedsCeiling(actualBps: request.maxSlippageBps, ceilingBps: policy.hardMaxSlippageBps))
        }
        if quote.slippageBps < 0 || quote.slippageBps > effectiveCeilingBps {
            reasons.append(.slippageExceedsCeiling(actualBps: quote.slippageBps, ceilingBps: effectiveCeilingBps))
        }
        if quote.priceImpactBps < 0 || quote.priceImpactBps > policy.maxPriceImpactBps {
            reasons.append(.priceImpactExceedsCeiling(actualBps: quote.priceImpactBps, ceilingBps: policy.maxPriceImpactBps))
        }

        if let expectedBuy, expectedBuy > 0, let minBuy, minBuy > 0 {
            let tenThousand = Decimal(10_000)
            let bpsFactor = (tenThousand - Decimal(effectiveCeilingBps)) / tenThousand
            let floor = expectedBuy * bpsFactor
            if minBuy < floor {
                reasons.append(
                    .minBuyBelowSlippageFloor(
                        minBuy: ShieldedDecimalParser.formattedDisplay(quote.minBuyAmountDecimal),
                        floor: ShieldedDecimalParser.formattedDisplay(NSDecimalNumber(decimal: floor).stringValue)
                    )
                )
            }
        }

        // 6. Chainlink oracle validation: EIP-55 feed address, freshness, clock skew, rate divergence.
        let oracle = quote.chainlinkOracle
        if !EthereumAddressValidator.isValidAddress(oracle.feedAddress, allowZero: false) {
            reasons.append(.invalidEIP55Address(field: "chainlinkOracle.feedAddress", address: oracle.feedAddress))
        }
        if oracle.isFutureSkewed(nowUnix: nowUnix) {
            reasons.append(.oracleFutureSkew(skewSeconds: oracle.futureSkewSeconds(nowUnix: nowUnix)))
        } else if oracle.isStale(nowUnix: nowUnix) {
            reasons.append(.oracleStale(ageSeconds: oracle.ageSeconds(nowUnix: nowUnix), heartbeatSeconds: oracle.heartbeatSeconds))
        }

        if let oracleRate = ShieldedDecimalParser.parsePOSIX(oracle.referenceRateDecimal), oracleRate > 0 {
            if let quoteSell, quoteSell > 0, let expectedBuy, expectedBuy > 0 {
                let fairBuy = quoteSell * oracleRate
                if fairBuy > 0 {
                    // Measure unfavorable downward deviation (receiving less than oracle fair value).
                    let shortfall = fairBuy - expectedBuy
                    let rawRatio = shortfall / fairBuy
                    let bpsDouble = NSDecimalNumber(decimal: rawRatio * Decimal(10_000)).doubleValue
                    let deviationBps = max(0, Int(bpsDouble.rounded(.up)))
                    computedDeviationBps = deviationBps
                    if deviationBps > policy.maxOracleDeviationBps {
                        reasons.append(.oracleRateDivergence(deviationBps: deviationBps, maxAllowedBps: policy.maxOracleDeviationBps))
                    }
                }
            }
        } else {
            reasons.append(.invalidNumericField(field: "chainlinkOracle.referenceRateDecimal"))
        }

        // 7. Isolated Tor circuit enforcement.
        let mustRequireTor = securityProfile.enforcesTorAndCover || policy.requireIsolatedTorCircuit
        if mustRequireTor {
            let circuit = (quote.isolatedTorCircuitId ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if circuit.count < 8 || circuit.contains(where: \.isWhitespace) {
                reasons.append(.missingIsolatedTorCircuit)
            }
        }

        // 8. Quote expiration & upper TTL ceiling.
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

        // 9. Canonical exactQuoteSha256 binding & single-use replay guard.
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

        return PrivateSwapVerificationResult(
            reasons: reasons,
            oracleDeviationBps: computedDeviationBps,
            verifiedQuoteSha256: expectedHash
        )
    }

    private static func verifyTokenBinding(
        fieldPrefix: String,
        expectedSymbol: String,
        actualSymbol: String,
        expectedAddress: String?,
        actualAddress: String?,
        mismatchCase: (String, String) -> PrivateSwapRejectionReason,
        reasons: inout [PrivateSwapRejectionReason]
    ) {
        if expectedSymbol.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
            != actualSymbol.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
        {
            reasons.append(mismatchCase(expectedSymbol, actualSymbol))
        }

        let normExpected: String?
        if let expectedAddress, !expectedAddress.isEmpty {
            if let valid = EthereumAddressValidator.normalizedHex(expectedAddress, allowZero: false) {
                normExpected = valid
            } else {
                reasons.append(.invalidEIP55Address(field: "request.\(fieldPrefix)Address", address: expectedAddress))
                normExpected = nil
            }
        } else {
            normExpected = nil
        }

        let normActual: String?
        if let actualAddress, !actualAddress.isEmpty {
            if let valid = EthereumAddressValidator.normalizedHex(actualAddress, allowZero: false) {
                normActual = valid
            } else {
                reasons.append(.invalidEIP55Address(field: "\(fieldPrefix)Address", address: actualAddress))
                normActual = nil
            }
        } else {
            normActual = nil
        }

        if expectedAddress != nil || actualAddress != nil {
            if let normExpected, let normActual, normExpected != normActual {
                reasons.append(mismatchCase(expectedAddress ?? expectedSymbol, actualAddress ?? actualSymbol))
            } else if (expectedAddress == nil) != (actualAddress == nil) {
                reasons.append(mismatchCase(expectedAddress ?? expectedSymbol, actualAddress ?? actualSymbol))
            }
        }
    }
}

/// Atomic single-use replay ledger for verified swap and Private AI funding quotes.
///
/// Follows Checks-Effects-Interactions: verifies and atomically consumes a quote's
/// canonical `exactQuoteSha256` before any external broadcast is initiated.
public actor ConsumedSwapQuoteLedger {
    private var consumedHashes: Set<String> = []
    private var usedEphemeralAddresses: Set<String> = []
    /// Monotonic high-water clock guard so rolling `nowUnix` backward can never resurrect expired quotes.
    private var highWaterUnix: Int64 = 0

    internal func advanceAndClampClock(_ nowUnix: Int64) -> Int64 {
        if nowUnix > highWaterUnix {
            highWaterUnix = nowUnix
        }
        return max(nowUnix, highWaterUnix)
    }

    public init(
        initialConsumedHashes: Set<String> = [],
        initialUsedEphemeralAddresses: Set<String> = []
    ) {
        self.consumedHashes = Set(initialConsumedHashes.map { $0.lowercased() })
        self.usedEphemeralAddresses = Set(initialUsedEphemeralAddresses.map { $0.lowercased() })
    }

    public func isQuoteConsumed(_ exactQuoteSha256: String) -> Bool {
        consumedHashes.contains(exactQuoteSha256.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
    }

    /// Atomically marks a quote digest consumed. Returns `false` if already consumed (replay blocked).
    @discardableResult
    public func consumeQuoteHash(_ exactQuoteSha256: String) -> Bool {
        let key = exactQuoteSha256.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !key.isEmpty, !consumedHashes.contains(key) else { return false }
        consumedHashes.insert(key)
        return true
    }

    /// Atomically records an ephemeral funding address as used. Returns `false` if already seen.
    @discardableResult
    public func recordUsedEphemeralAddress(_ address: String) -> Bool {
        guard let normalized = EthereumAddressValidator.normalizedHex(address, allowZero: false) else {
            return false
        }
        guard !usedEphemeralAddresses.contains(normalized) else { return false }
        usedEphemeralAddresses.insert(normalized)
        return true
    }

    public func snapshotConsumedHashes() -> Set<String> {
        consumedHashes
    }

    public func snapshotUsedEphemeralAddresses() -> Set<String> {
        usedEphemeralAddresses
    }

    /// Atomically verifies a private swap quote and consumes its hash if and only if all checks pass.
    public func verifyAndConsumeSwap(
        quote: PrivateSwapQuote,
        against request: PrivateSwapQuoteRequest,
        securityProfile: SecurityProfile = .privateCloud,
        nowUnix: Int64 = Int64(Date().timeIntervalSince1970),
        policy: PrivateSwapQuoteVerifier.Policy = .standard
    ) -> PrivateSwapVerificationResult {
        let effectiveNowUnix = advanceAndClampClock(nowUnix)
        let result = PrivateSwapQuoteVerifier.verify(
            quote: quote,
            against: request,
            securityProfile: securityProfile,
            consumedQuoteHashes: consumedHashes,
            nowUnix: effectiveNowUnix,
            policy: policy
        )
        if result.isApproved, let digest = result.verifiedQuoteSha256 {
            consumedHashes.insert(digest.lowercased())
        }
        return result
    }
}
#endif
