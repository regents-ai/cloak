import Foundation

// MARK: - Monerium Environment, Chains & Account Kinds

public enum MoneriumEnvironment: String, CaseIterable, Identifiable, Codable, Sendable {
    case sandbox
    case production

    public var id: Self { self }

    public var displayName: String {
        switch self {
        case .sandbox: "Sandbox"
        case .production: "Production (Live EUR)"
        }
    }

    public var apiBaseURLString: String {
        switch self {
        case .sandbox: "https://api.monerium.dev"
        case .production: "https://api.monerium.app"
        }
    }

    public var isProduction: Bool { self == .production }
}

public enum MoneriumChain: String, CaseIterable, Identifiable, Codable, Sendable {
    case gnosis
    case base
    case ethereum
    case polygon

    public var id: Self { self }

    public var displayName: String {
        switch self {
        case .gnosis: "Gnosis"
        case .base: "Base"
        case .ethereum: "Ethereum"
        case .polygon: "Polygon"
        }
    }

    public func chainID(for env: MoneriumEnvironment) -> UInt64 {
        switch (self, env) {
        case (.gnosis, .production): 100
        case (.base, .production): 8_453
        case (.ethereum, .production): 1
        case (.polygon, .production): 137
        case (.gnosis, .sandbox): 10_200
        case (.base, .sandbox): 84_532
        case (.ethereum, .sandbox): 11_155_111
        case (.polygon, .sandbox): 80_002
        }
    }

    public func wireName(for env: MoneriumEnvironment) -> String {
        switch (self, env) {
        case (.gnosis, .production): "gnosis"
        case (.base, .production): "base"
        case (.ethereum, .production): "ethereum"
        case (.polygon, .production): "polygon"
        case (.gnosis, .sandbox): "chiado"
        case (.base, .sandbox): "basesepolia"
        case (.ethereum, .sandbox): "sepolia"
        case (.polygon, .sandbox): "amoy"
        }
    }

    public func eureContractAddress(for env: MoneriumEnvironment) -> String? {
        switch (self, env) {
        case (.gnosis, .production): "0x420CA0f9B9b604cE0fd9C18EF134C705e5Fa3430"
        case (.base, .production): "0xbf6e2966A9C3D99C9E4D069E04f7Bdb9C8aa762C"
        case (.ethereum, .production): "0x39b8B6385416f4cA36a20319F70D28621895279D"
        case (.polygon, .production): "0xE0aEa583266584DafBB3f9C3211d5588c73fEa8d"
        case (.gnosis, .sandbox): "0x7a47605930002CC2Cd2c3c408D1F33fc2a18aB71"
        case (.base, .sandbox): "0x29F37F6adCa168B79B8d9567eab9BE3fBF21db85"
        case (.ethereum, .sandbox): "0x67b34b93ac295c985e856E5B8A20D83026b580Eb"
        case (.polygon, .sandbox): "0xeD5D0B6C5BEFfDd607639094397C223536B0Bae7"
        }
    }
}

public enum MoneriumRecipientKind: String, CaseIterable, Identifiable, Codable, Sendable {
    case company
    case individual

    public var id: Self { self }

    public var displayName: String {
        switch self {
        case .company: "Company"
        case .individual: "Individual"
        }
    }
}

public enum MoneriumCounterpartValidator {
    public static func validate(
        kind: MoneriumRecipientKind,
        name: String,
        country: String,
        normalizedIban: String
    ) -> String? {
        let clean = name.trimmingCharacters(in: .whitespacesAndNewlines)
        if clean.isEmpty || clean.count > 140 {
            return "Recipient name must be 1–140 characters."
        }
        let cc = country.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
        if !cc.isEmpty && (cc.count != 2 || !cc.utf8.allSatisfy({ $0 >= 65 && $0 <= 90 })) {
            return "Recipient country must be a 2-letter ISO code (e.g. DE, FR, IS)."
        }
        if cc.isEmpty && normalizedIban.prefix(2).utf8.count < 2 {
            return "Enter a 2-letter ISO recipient country code."
        }
        if kind == .individual && clean.split(whereSeparator: \.isWhitespace).count < 2 {
            return "Individual recipients require first and last name (or choose Company)."
        }
        return nil
    }
}

public enum MoneriumAccountKind: String, CaseIterable, Identifiable, Codable, Sendable {
    case selfCustodyEoa
    case safeV141
    case privateFundsBridge

    public var id: Self { self }

    public var displayName: String {
        switch self {
        case .selfCustodyEoa: "Cloak Self-Custody Wallet"
        case .safeV141: "Safe v1.4.1 Multisig"
        case .privateFundsBridge: "Private Funds Bridge"
        }
    }
}

// MARK: - Monotonic (Generation, Revision) Async Token Guard

public struct MoneriumSessionToken: Equatable, Sendable {
    public private(set) var generation: UInt64
    public private(set) var revision: UInt64

    public init(generation: UInt64 = 1, revision: UInt64 = 0) {
        self.generation = generation
        self.revision = revision
    }

    public mutating func bumpGeneration() -> Self {
        generation &+= 1
        revision = 0
        return self
    }

    public mutating func bumpRevision() -> Self {
        revision &+= 1
        return self
    }

    public func matches(_ captured: Self) -> Bool {
        generation == captured.generation && revision == captured.revision
    }

    public func matchesGeneration(_ captured: Self) -> Bool {
        generation == captured.generation
    }
}

// MARK: - Transport & Security Posture Policy

public enum MoneriumTransportDecision: Equatable, Sendable {
    case allowedTor
    case allowedDirect
    case blockedOffline
    case blockedLocalOnly
    case blockedAnonKycLinked
    case blockedTorUnavailable
    case blockedProductionOptInRequired

    public var isAllowed: Bool {
        self == .allowedTor || self == .allowedDirect
    }

    public var reasonMessage: String? {
        switch self {
        case .allowedTor, .allowedDirect:
            return nil
        case .blockedOffline:
            return "Offline Session is active — Monerium API requests are paused."
        case .blockedLocalOnly:
            return "Connections are set to Local only. Switch to All modes in Settings to use Monerium."
        case .blockedAnonKycLinked:
            return "Monerium links a KYC-verified IBAN to your wallet address, "
                + "so it is paused under Anon only. Switch to All modes in Settings."
        case .blockedTorUnavailable:
            return "Tor routing is active, but no Tor circuit is running yet."
        case .blockedProductionOptInRequired:
            return "Production transfers move real EUR. Confirm Production safety opt-in and Touch ID first."
        }
    }
}

public enum MoneriumPolicyEvaluator {
    public static func decide(
        profile: SecurityProfile,
        offlineSessionEnforced: Bool,
        preferTor: Bool,
        torAvailable: Bool,
        environment: MoneriumEnvironment,
        productionOptedIn: Bool,
        isConsequentialWrite: Bool
    ) -> MoneriumTransportDecision {
        if offlineSessionEnforced { return .blockedOffline }
        switch profile {
        case .localOnly:
            return .blockedLocalOnly
        case .anonCloud:
            return .blockedAnonKycLinked
        case .privateCloud:
            if environment.isProduction && isConsequentialWrite && !productionOptedIn {
                return .blockedProductionOptInRequired
            }
            if preferTor {
                return torAvailable ? .allowedTor : .blockedTorUnavailable
            }
            return .allowedDirect
        }
    }
}

// MARK: - ISO 13616 IBAN MOD-97 Validator & Exact EUR-Cents Parser

public enum MoneriumIbanValidator {
    private static let countryLengths: [String: Int] = [
        "AT": 20, "BE": 16, "CH": 21, "DE": 22, "DK": 18, "EE": 20, "ES": 24,
        "FI": 18, "FR": 27, "GB": 22, "IE": 22, "IS": 26, "IT": 27, "LI": 21,
        "LT": 20, "LU": 20, "LV": 21, "NL": 18, "NO": 15, "PL": 28, "PT": 25, "SE": 24,
    ]

    public static func normalize(_ raw: String) -> String {
        raw.filter { !$0.isWhitespace && $0 != "-" }.uppercased()
    }

    public static func validate(_ raw: String) -> String? {
        let compact = normalize(raw)
        guard compact.count >= 15 && compact.count <= 34 else { return nil }
        let bytes = Array(compact.utf8)
        guard bytes[0] >= 65 && bytes[0] <= 90,
              bytes[1] >= 65 && bytes[1] <= 90,
              bytes[2] >= 48 && bytes[2] <= 57,
              bytes[3] >= 48 && bytes[3] <= 57
        else { return nil }
        guard bytes.dropFirst(4).allSatisfy({ b in
            (b >= 48 && b <= 57) || (b >= 65 && b <= 90)
        }) else { return nil }
        let cc = String(compact.prefix(2))
        if let expected = countryLengths[cc], compact.count != expected {
            return nil
        }
        let rearranged = bytes.dropFirst(4) + bytes.prefix(4)
        var rem: UInt32 = 0
        for b in rearranged {
            if b >= 48 && b <= 57 {
                rem = (rem * 10 + UInt32(b - 48)) % 97
            } else {
                let val = UInt32(b - 65) + 10
                rem = (rem * 10 + (val / 10)) % 97
                rem = (rem * 10 + (val % 10)) % 97
            }
        }
        return rem == 1 ? compact : nil
    }

    public static func formatGrouped(_ raw: String) -> String {
        let compact = normalize(raw)
        var groups: [String] = []
        var idx = compact.startIndex
        while idx < compact.endIndex {
            let end = compact.index(idx, offsetBy: 4, limitedBy: compact.endIndex) ?? compact.endIndex
            groups.append(String(compact[idx..<end]))
            idx = end
        }
        return groups.joined(separator: " ")
    }
}

public enum MoneriumAmountParser {
    public static func parseEurToCents(_ raw: String) -> UInt64? {
        var s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if s.hasPrefix("€") {
            s = String(s.dropFirst()).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        guard !s.isEmpty, !s.hasPrefix("+"), !s.hasPrefix("-") else { return nil }
        let parts = s.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count <= 2 else { return nil }
        let wholeStr = String(parts[0])
        let fracStr = parts.count == 2 ? String(parts[1]) : ""
        guard !(wholeStr.isEmpty && fracStr.isEmpty), fracStr.count <= 2 else { return nil }
        guard wholeStr.utf8.allSatisfy({ $0 >= 48 && $0 <= 57 }),
              fracStr.utf8.allSatisfy({ $0 >= 48 && $0 <= 57 })
        else { return nil }
        let whole: UInt64 = wholeStr.isEmpty ? 0 : (UInt64(wholeStr) ?? 0)
        if !wholeStr.isEmpty && UInt64(wholeStr) == nil { return nil }
        let frac: UInt64
        switch fracStr.count {
        case 0: frac = 0
        case 1: frac = (UInt64(fracStr) ?? 0) * 10
        case 2: frac = UInt64(fracStr) ?? 0
        default: return nil
        }
        let (scaled, overflow1) = whole.multipliedReportingOverflow(by: 100)
        if overflow1 { return nil }
        let (total, overflow2) = scaled.addingReportingOverflow(frac)
        if overflow2 || total == 0 { return nil }
        return total
    }

    public static func formatCents(_ cents: UInt64) -> String {
        let whole = cents / 100
        let rem = cents % 100
        let digits = String(whole)
        var out = ""
        for (i, ch) in digits.reversed().enumerated() {
            if i > 0 && i % 3 == 0 { out.append(",") }
            out.append(ch)
        }
        let grouped = String(out.reversed())
        let frac = rem < 10 ? "0\(rem)" : "\(rem)"
        return "€\(grouped).\(frac)"
    }
}

// MARK: - Rust FFI DTOs (1:1 camelCase JSON parity)

public struct MoneriumEgressDTO: Codable, Equatable, Sendable {
    public let allowed: Bool
    public let useTor: Bool
    public let environment: String
    public let productionOptInRequired: Bool
    public let code: String
    public let reason: String?
    public let privacyNotice: String
}

public struct MoneriumSessionDTO: Codable, Equatable, Sendable {
    public let environment: String
    public let connected: Bool
    public let hasPendingOauth: Bool
    public let clientId: String
    public let expiresAtUnix: Int64?
    public let userId: String?
    public let email: String?
    public let name: String?
    public let defaultProfile: String?
    public let profileState: String?
}

public struct MoneriumIbanDTO: Codable, Equatable, Identifiable, Sendable {
    public let iban: String
    public let bic: String
    public let address: String
    public let chain: String
    public let profile: String
    public let state: String
    public let name: String
    public let emailNotifications: Bool
    public var id: String { iban }
}

public struct MoneriumBalanceDTO: Codable, Equatable, Identifiable, Sendable {
    public let chain: String
    public let address: String
    public let currency: String
    public let amount: String
    public let amountCents: UInt64
    public var id: String { "\(chain):\(address.lowercased())" }
}

public struct MoneriumCounterpartIdentifierDTO: Codable, Equatable, Sendable {
    public let standard: String
    public let iban: String
}

public struct MoneriumCounterpartDetailsDTO: Codable, Equatable, Sendable {
    public let name: String
}

public struct MoneriumCounterpartDTO: Codable, Equatable, Sendable {
    public let identifier: MoneriumCounterpartIdentifierDTO
    public let details: MoneriumCounterpartDetailsDTO
}

public struct MoneriumOrderDTO: Codable, Equatable, Identifiable, Sendable {
    public let id: String
    public let profile: String
    public let kind: String
    public let state: String
    public let amount: String
    public let currency: String
    public let chain: String
    public let address: String
    public let counterpart: MoneriumCounterpartDTO?
    public let memo: String?
    public let txHash: String?
    public let placedAt: String
    public let updatedAt: String
}

public struct MoneriumRiskFlagDTO: Codable, Equatable, Identifiable, Sendable {
    public let code: String
    public let severity: String
    public let title: String
    public let detail: String
    public var id: String { code }
}

public struct MoneriumClearSignFieldDTO: Codable, Equatable, Identifiable, Sendable {
    public let label: String
    public let value: String
    public let monospaced: Bool
    public var id: String { "\(label):\(value)" }
}

public struct MoneriumClearSignPreviewDTO: Codable, Equatable, Sendable {
    public let schema: String
    public let protocolName: String
    public let action: String
    public let summary: String
    public let environment: String
    public let chain: String
    public let chainId: UInt64
    public let accountKind: String
    public let sourceAddress: String
    public let eureContract: String?
    public let recipientName: String
    public let recipientIbanNormalized: String
    public let recipientIbanDisplay: String
    public let amountEurFormatted: String
    public let amountEurDecimal: String
    public let amountCents: UInt64
    public let amountAtomic18: String
    public let memo: String?
    public let placeOrderMessage: String
    public let placeOrderMessageSha256: String
    public let eip191DigestHex: String
    public let clearSignDigestSha256: String
    public let requiresProductionOptIn: Bool
    public let requiresRiskAck: Bool
    public let fields: [MoneriumClearSignFieldDTO]
    public let risks: [MoneriumRiskFlagDTO]

    private enum CodingKeys: String, CodingKey {
        case schema
        case protocolName = "protocol"
        case action, summary, environment, chain, chainId, accountKind, sourceAddress
        case eureContract, recipientName, recipientIbanNormalized, recipientIbanDisplay
        case amountEurFormatted, amountEurDecimal, amountCents, amountAtomic18, memo
        case placeOrderMessage, placeOrderMessageSha256, eip191DigestHex, clearSignDigestSha256
        case requiresProductionOptIn, requiresRiskAck, fields, risks
    }
}

public struct MoneriumApprovalBindingDTO: Codable, Equatable, Sendable {
    public let schemaVersion: UInt32
    public let approvalId: String
    public let operationKind: String
    public let stage: String
    public let destination: String
    public let artifactOrArgsSha256: String
    public let maxCostMicroUsd: UInt64
    public let currency: String
    public let expiresAtRfc3339: String
    public let policyEpoch: UInt64
    public let postureHash: String
    public let challengeNonce: String
    public let approvingPrincipalId: String
    public let approvingDeviceId: String
}

public struct MoneriumOrderIntentDTO: Codable, Equatable, Identifiable, Sendable {
    public let intentId: String
    public let idempotencyKey: String
    public let environment: String
    public let chain: String
    public let accountKind: String
    public let sourceAddress: String
    public let recipientName: String
    public let recipientKind: String?
    public let recipientCountry: String?
    public let recipientIban: String
    public let amountCents: UInt64
    public let memo: String?
    public let phase: String
    public let preview: MoneriumClearSignPreviewDTO
    public let approvalBinding: MoneriumApprovalBindingDTO
    public let sourceDraftId: String?
    public let moneriumOrderId: String?
    public let errorMessage: String?
    public let createdAt: String
    public let updatedAt: String
    public var id: String { intentId }
}

public struct MoneriumOrderDraftDTO: Codable, Equatable, Identifiable, Sendable {
    public let draftId: String
    public let environment: String
    public let chain: String
    public let accountKind: String
    public let sourceAddress: String
    public let recipientName: String
    public let recipientKind: String?
    public let recipientCountry: String?
    public let recipientIban: String
    public let amountCents: UInt64
    public let memo: String?
    public let rationale: String
    public let proposedBy: String
    public let status: String
    public let policyEpoch: UInt64
    public let preview: MoneriumClearSignPreviewDTO
    public let createdAt: String
    public let expiresAt: String
    public var id: String { draftId }
}

public struct MoneriumJournalDTO: Codable, Equatable, Sendable {
    public let schemaVersion: UInt32
    public let ibans: [MoneriumIbanDTO]
    public let balances: [MoneriumBalanceDTO]
    public let orders: [MoneriumOrderDTO]
    public let intents: [MoneriumOrderIntentDTO]
    public let drafts: [MoneriumOrderDraftDTO]
    public let knownIbans: [String]
    public let lastSyncedAt: String?
}

public struct MoneriumDailySpendDTO: Codable, Equatable, Sendable {
    public let environment: String
    public let utcDay: String
    public let usedCents: UInt64
    public let limitCents: UInt64
    public let remainingCents: UInt64
    public let usedFormatted: String
    public let limitFormatted: String
    public let remainingFormatted: String
}

public struct MoneriumChainInfoDTO: Codable, Equatable, Identifiable, Sendable {
    public let chain: String
    public let wireChain: String
    public let displayName: String
    public let chainId: UInt64
    public let eureContract: String?
    public var id: String { chain }
}

public struct MoneriumStatusDTO: Codable, Equatable, Sendable {
    public let environment: String
    public let apiBase: String
    public let apiVersionHeader: String
    public let configuredClientId: String?
    public let clientIdSource: String?
    public let useTor: Bool?
    public let loopbackListening: Bool?
    public let lastOauthError: String?
    public let egress: MoneriumEgressDTO
    public let session: MoneriumSessionDTO
    public let journal: MoneriumJournalDTO
    public let dailySpend: MoneriumDailySpendDTO
    public let supportedChains: [MoneriumChainInfoDTO]
}

public struct MoneriumOAuthStartDTO: Codable, Equatable, Sendable {
    public let environment: String
    public let authUrl: String
    public let state: String
    public let redirectUri: String
    public let expiresAtUnix: Int64
}

public struct MoneriumSiweChallengeDTO: Codable, Equatable, Sendable {
    public let environment: String
    public let chain: String
    public let chainId: UInt64
    public let address: String
    public let domain: String
    public let uri: String
    public let nonce: String
    public let issuedAt: String
    public let expiresAt: String
    public let siweMessage: String
    public let siweEip191DigestHex: String
    public let ownershipMessage: String
    public let ownershipEip191DigestHex: String
}

public struct MoneriumPreparedOrderDTO: Codable, Equatable, Sendable {
    public let intent: MoneriumOrderIntentDTO
    public let dailySpend: MoneriumDailySpendDTO
}
