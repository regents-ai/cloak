import CloakFFI
import Foundation

public enum SealWalletKeychain: EVMWalletKeychainNamespace {
    public static let storage = EVMWalletKeychain(
        serviceName: "sh.regents.cloak.seal-sepolia-wallet",
        label: "Regents Cloak SEAL Sepolia signer"
    )
}

public struct SealPositionDTO: Codable, Equatable, Identifiable, Sendable {
    public let id: String
    public let token: String
    public let symbol: String
    public let mode: String
    public let decimals: UInt8

    public var isAaveEarn: Bool { mode == "aave" }

    public var cliSpec: String {
        symbol == "ETH" && mode == "idle" ? "eth" : "\(token):\(mode)"
    }

    public func counterpartSpec(in all: [Self]) -> String? {
        let targetMode = isAaveEarn ? "idle" : "aave"
        return all.first {
            $0.token.caseInsensitiveCompare(token) == .orderedSame && $0.mode == targetMode
        }?.cliSpec
    }
}

public struct SealProverMemoryDTO: Codable, Equatable, Sendable {
    public let requiredHeadroomBytes: UInt64
    public let usableBudgetBytes: UInt64
    public let activeGovernorBytes: UInt64
    public let availableHeadroomBytes: UInt64
    public let sufficient: Bool
    public let recommendUnloadLocalModels: Bool
}

public struct SealRegistryDTO: Codable, Equatable, Sendable {
    public let deploymentId: String
    public let chainName: String
    public let pool: String
    public let aavePool: String
    public let intentAdapter: String
    public let rfqAdapter: String
    public let convertAdapter: String
    public let defaultRpcUrl: String
    public let relayerUrl: String
    public let securityDisclosure: String
    public let backupWarning: String
    public let chainId: UInt64
    public let deploymentBlock: UInt64
    public let proverMinHeadroomBytes: UInt64
    public let mainnetAudited: Bool
    public let pinnedCodeHashCount: Int
    public let positions: [SealPositionDTO]
    public let proverMemory: SealProverMemoryDTO
}

public struct SealAddressSummaryDTO: Codable, Equatable, Sendable {
    public let suite: UInt8
    public let pkHex: String
    public let fingerprint: String
    public let length: Int
}

public struct SealBalanceRowDTO: Codable, Equatable, Identifiable, Sendable {
    public let positionId: String
    public let token: String
    public let symbol: String
    public let mode: String
    public let shares: String
    public let assets: String
    public let decimals: UInt8

    public var id: String { "\(positionId):\(mode)" }
}

public struct SealPendingPaymentDTO: Codable, Equatable, Identifiable, Sendable {
    public let direction: String
    public let status: String
    public let commitment: String
    public let position: String
    public let shares: String
    public let source: String

    public var id: String { "\(direction):\(commitment)" }
    public var isOutgoing: Bool { direction.caseInsensitiveCompare("outgoing") == .orderedSame }
}

public struct SealBalanceSnapshotDTO: Codable, Equatable, Sendable {
    public let block: String
    public let blockHash: String
    public let idleBalances: [SealBalanceRowDTO]
    public let aaveEarnBalances: [SealBalanceRowDTO]
    public let noteCount: Int
    public let reservedNoteCount: Int
    public let payments: [SealPendingPaymentDTO]
}

public struct SealCliInvocationDTO: Codable, Equatable, Sendable {
    public let argv: [String]
    public let torProxyEnv: String
    public let seatbeltProfile: String
    public let requiresTouchId: Bool
    public let executesOnChain: Bool
    public let proverMemory: SealProverMemoryDTO
    public let disclosures: [String]
}

public struct SealBackupReceiptDTO: Codable, Equatable, Sendable {
    public let path: String
    public let sha256Hex: String
    public let modeOctal: String
    public let format: String
    public let stack: String
    public let bytes: Int
}

public struct SealOpaqueEnvelopeDTO: Decodable, Equatable, Sendable {
    public init() {}
    public init(from decoder: any Decoder) throws {
        _ = try decoder.singleValueContainer()
    }
}

public struct SealReviewDetailDTO: Decodable, Equatable, Sendable {
    public let assets: String?
    public let shares: String?
    public let minShares: String?
    public let minAssets: String?
    public let destinationShares: String?
    public let recipient: String?

    private enum CodingKeys: String, CodingKey {
        case assets, shares, minShares, minAssets, destinationShares, recipient
    }

    private static func decodeScalar(
        _ c: KeyedDecodingContainer<CodingKeys>?,
        forKey key: CodingKeys
    ) -> String? {
        guard let c else { return nil }
        if let s = try? c.decodeIfPresent(String.self, forKey: key) { return s }
        if let u = try? c.decodeIfPresent(UInt64.self, forKey: key) { return String(u) }
        if let i = try? c.decodeIfPresent(Int64.self, forKey: key) { return String(i) }
        return nil
    }

    public init(from decoder: any Decoder) throws {
        let c = try? decoder.container(keyedBy: CodingKeys.self)
        assets = Self.decodeScalar(c, forKey: .assets)
        shares = Self.decodeScalar(c, forKey: .shares)
        minShares = Self.decodeScalar(c, forKey: .minShares)
        minAssets = Self.decodeScalar(c, forKey: .minAssets)
        destinationShares = Self.decodeScalar(c, forKey: .destinationShares)
        recipient = Self.decodeScalar(c, forKey: .recipient)
    }
}

public struct SealDynamicDataDTO: Decodable, Equatable, Sendable {
    public let action: String?
    public let execute: Bool?
    public let txHash: String?
    public let commitment: String?
    public let address: String?
    public let paymentAddress: String?
    public let precommitmentHex: String?
    public let imported: Bool?
    public let review: SealReviewDetailDTO?

    private struct NestedAccount: Decodable {
        let paymentAddress: String?
    }

    private enum CodingKeys: String, CodingKey {
        case action, execute, txHash, commitment, address, paymentAddress, precommitmentHex, imported, review, account
    }

    public init(from decoder: any Decoder) throws {
        let c = try? decoder.container(keyedBy: CodingKeys.self)
        action = try? c?.decodeIfPresent(String.self, forKey: .action)
        execute = try? c?.decodeIfPresent(Bool.self, forKey: .execute)
        txHash = try? c?.decodeIfPresent(String.self, forKey: .txHash)
        commitment = try? c?.decodeIfPresent(String.self, forKey: .commitment)
        address = try? c?.decodeIfPresent(String.self, forKey: .address)
        let nested = try? c?.decodeIfPresent(NestedAccount.self, forKey: .account)
        paymentAddress = (try? c?.decodeIfPresent(String.self, forKey: .paymentAddress)) ?? nested?.paymentAddress
        precommitmentHex = try? c?.decodeIfPresent(String.self, forKey: .precommitmentHex)
        imported = try? c?.decodeIfPresent(Bool.self, forKey: .imported)
        review = try? c?.decodeIfPresent(SealReviewDetailDTO.self, forKey: .review)
    }
}

public struct SealExecuteResultDTO: Decodable, Equatable, Sendable {
    public let data: SealDynamicDataDTO
    public let balances: SealBalanceSnapshotDTO?
    public let backupReceipt: SealBackupReceiptDTO?
    public let recoveryWords: String?
    public let paymentFilePath: String?
    public let proverMemory: SealProverMemoryDTO
    public let disclosures: [String]
    public let broadcastAttempted: Bool?
}

public enum SealWorkerPhase: Equatable, Sendable {
    case idle
    case running(epoch: UInt64)
    case cancelling
}

public struct SealBoundQuote: Equatable, Sendable {
    public static let defaultTtlSeconds: TimeInterval = 120

    public let review: SealReviewDetailDTO
    public let key: String
    public let quotedAt: Date

    public init(review: SealReviewDetailDTO, key: String, quotedAt: Date = .now) {
        self.review = review
        self.key = key
        self.quotedAt = quotedAt
    }

    public func isValid(for expectedKey: String, now: Date = .now, ttl: TimeInterval = defaultTtlSeconds) -> Bool {
        key == expectedKey && now.timeIntervalSince(quotedAt) <= ttl
    }
}

public enum SealPaymentKind: String, CaseIterable, Identifiable, Codable, Sendable {
    case reclaimable7Day = "Reclaimable (7 days)"
    case finalDirect = "Final (no reclaim)"

    public var id: Self { self }
    public var isDirectFinal: Bool { self == .finalDirect }

    public var disclosure: String {
        if isDirectFinal {
            return "Final on arrival: recipient receives immediately and you cannot reclaim it."
        }
        return "Default safe mode: recipient claims privately, or you can reclaim after 7 days."
    }
}

public struct SealRfqQuoteSummary: Codable, Equatable, Sendable {
    public static let pinnedSepoliaAdapter = "0x076F79E208EeA1e8BBE79a82Af42bbdE3cC993cB"
    public static let makerVisibilityNote =
        "Contacted quote makers see the trading pair, rounded size, and your accepted proof/nullifiers. Export an encrypted backup after private swaps."

    public var sellPosition: String
    public var buyPosition: String
    public var shares: String
    public var toPrecommitment: String
    public var tradeHash: String
    public var adapter: String
    public var deadline: UInt64

    public var isAdapterPinned: Bool {
        adapter
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .caseInsensitiveCompare(Self.pinnedSepoliaAdapter) == .orderedSame
    }

    public func isExpired(nowUnix: UInt64 = UInt64(Date.now.timeIntervalSince1970)) -> Bool {
        deadline <= nowUnix
    }

    public init(
        sellPosition: String,
        buyPosition: String,
        shares: String,
        toPrecommitment: String,
        tradeHash: String,
        adapter: String = Self.pinnedSepoliaAdapter,
        deadline: UInt64
    ) {
        self.sellPosition = sellPosition
        self.buyPosition = buyPosition
        self.shares = shares
        self.toPrecommitment = toPrecommitment
        self.tradeHash = tradeHash
        self.adapter = adapter
        self.deadline = deadline
    }
}

public enum SealBackupState: Equatable, Sendable {
    case requiredBeforeDeposits
    case verified(path: String, sha256Prefix: String, exportedAt: Date)
    case staleAfterActivity(reason: String)

    public static let mandatoryWarning =
        "Your 24 recovery words alone do NOT recover private swap quotes, peer payment memos, or pending outgoing payments. Save an encrypted backup file after activity."

    public var needsExport: Bool {
        if case .verified = self { return false }
        return true
    }

    public var statusTitle: String {
        switch self {
        case .requiredBeforeDeposits:
            return "Encrypted backup recommended"
        case .verified(_, let prefix, _):
            return "Backup verified (\(prefix)…)"
        case .staleAfterActivity(let reason):
            return "Updated backup needed · \(reason)"
        }
    }
}

public struct SealDepositBridgeIntent: Equatable, Sendable {
    public static let sepoliaChainId: UInt64 = 11_155_111

    public let chainId: UInt64
    public let poolAddress: String
    public let fundingAddress: String
    public let positionSpec: String
    public let symbol: String
    public let amountAtomic: String
    public let requiresErc20Approve: Bool
    public let disclosures: [String]

    public static func build(
        position: SealPositionDTO,
        amountAtomic: String,
        fundingAddress: String,
        poolAddress: String = "0x94dCF8e3daf36Cc4521f87Cc1E2667c343990b93"
    ) -> Self? {
        let amt = amountAtomic.trimmingCharacters(in: .whitespacesAndNewlines)
        let addr = fundingAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !amt.isEmpty,
              amt.allSatisfy(\.isNumber),
              amt.contains(where: { $0 != "0" }),
              addr.hasPrefix("0x"),
              addr.count == 42,
              addr.dropFirst(2).allSatisfy(\.isHexDigit)
        else {
            return nil
        }
        let isNativeEth = position.symbol == "ETH"
            || position.token == "0x0000000000000000000000000000000000000000"
        return Self(
            chainId: sepoliaChainId,
            poolAddress: poolAddress,
            fundingAddress: addr,
            positionSpec: position.cliSpec,
            symbol: position.symbol,
            amountAtomic: amt,
            requiresErc20Approve: !isNativeEth,
            disclosures: [
                "Sepolia testnet only — funded by Cloak's built-in wallet.",
                "Deposits are public on Sepolia (funding address, token, and amount).",
                SealBackupState.mandatoryWarning,
            ]
        )
    }
}

public enum SealNetworkPosture: Equatable, Sendable {
    case ready(torProxy: String)
    case blockedLocalOnly
    case blockedOffline
    case needsTor

    public var isAllowed: Bool {
        if case .ready = self { return true }
        return false
    }

    public var label: String {
        switch self {
        case .ready: return "Protected over Tor"
        case .blockedLocalOnly: return "Paused by Local Only mode"
        case .blockedOffline: return "Paused by Offline Session"
        case .needsTor: return "Turn on Tor to connect"
        }
    }

    public static func evaluate(
        isLocalOnly: Bool,
        offlineEnforced: Bool,
        torEnabled: Bool,
        torProxy: String?
    ) -> Self {
        if offlineEnforced { return .blockedOffline }
        if isLocalOnly { return .blockedLocalOnly }
        guard torEnabled,
              let proxy = torProxy?.trimmingCharacters(in: .whitespacesAndNewlines),
              !proxy.isEmpty
        else {
            return .needsTor
        }
        return .ready(torProxy: proxy)
    }
}

public struct SealPinnedBinary: Codable, Equatable, Sendable {
    public let executablePath: String
    public let sha256Hex: String
    public let sizeBytes: UInt64

    public static func verify(at url: URL, expectedSha256Hex: String) throws -> Self {
        struct Params: Encodable, Sendable {
            let binaryPath: String
            let expectedSha256: String
        }
        return try CloakFFI.invoke(
            "seal.verify_binary",
            params: Params(binaryPath: url.path, expectedSha256: expectedSha256Hex)
        )
    }

    public static func verifyDetached(at url: URL, expectedSha256Hex: String) async throws -> Self {
        struct Params: Encodable, Sendable {
            let binaryPath: String
            let expectedSha256: String
        }
        return try await CloakFFI.invokeDetached(
            "seal.verify_binary",
            params: Params(binaryPath: url.path, expectedSha256: expectedSha256Hex)
        )
    }
}

public enum SealAddressFormatter {
    public static func abbreviated(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.count > 28 {
            return "\(trimmed.prefix(14))…\(trimmed.suffix(10)) (\(trimmed.count) chars)"
        }
        return trimmed
    }
}

public enum SealAmountFormatter {
    public static func humanPreview(atomic: String, decimals: UInt8, symbol: String) -> String? {
        let digits = atomic.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !digits.isEmpty, digits.allSatisfy(\.isNumber) else { return nil }
        let stripped = digits.drop(while: { $0 == "0" })
        guard !stripped.isEmpty else { return "0 \(symbol)" }
        let scale = Int(decimals)
        if scale == 0 { return "\(stripped) \(symbol)" }
        let padded = stripped.count <= scale
            ? String(repeating: "0", count: scale - stripped.count + 1) + stripped
            : String(stripped)
        let splitIdx = padded.index(padded.endIndex, offsetBy: -scale)
        let whole = padded[..<splitIdx]
        let frac = padded[splitIdx...].reversed().drop(while: { $0 == "0" }).reversed()
        return frac.isEmpty ? "\(whole) \(symbol)" : "\(whole).\(String(frac)) \(symbol)"
    }

    /// Exact arbitrary-precision string decimal-to-atomic parser (zero floating-point rounding).
    public static func parseDecimalToAtomic(_ input: String, decimals: UInt8) -> String? {
        let trimmed = input.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 64 else { return nil }
        let parts = trimmed.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count <= 2 else { return nil }
        let wholePart = String(parts[0])
        let fracPart = parts.count == 2 ? String(parts[1]) : ""
        guard !(wholePart.isEmpty && fracPart.isEmpty),
              wholePart.allSatisfy({ $0.isASCII && $0.isNumber }),
              fracPart.allSatisfy({ $0.isASCII && $0.isNumber })
        else {
            return nil
        }
        let scale = Int(decimals)
        guard fracPart.count <= scale else { return nil }
        let paddedFrac = fracPart + String(repeating: "0", count: scale - fracPart.count)
        let combined = (wholePart.isEmpty ? "0" : wholePart) + paddedFrac
        let normalized = combined.drop(while: { $0 == "0" })
        guard !normalized.isEmpty else { return nil }
        return String(normalized)
    }

    public static func formatBalance(atomic: String, decimals: UInt8, symbol: String) -> String {
        humanPreview(atomic: atomic, decimals: decimals, symbol: symbol) ?? "\(atomic) \(symbol)"
    }
}
