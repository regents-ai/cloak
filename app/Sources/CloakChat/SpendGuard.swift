import CloakControl
import Foundation

/// Deterministic local spending policy enforced in Swift outside the LLM.
/// Agents and prompts cannot alter or bypass these limits.
public struct SpendPolicy: Codable, Equatable, Sendable {
    public var enabled: Bool
    /// Maximum cumulative spend per rolling UTC/local calendar day in micro-USD (`$1.00 = 1_000_000`).
    public var dailyLimitMicroUSD: UInt64
    /// Optional maximum cumulative spend per local calendar month (`yyyy-MM`) in micro-USD.
    public var monthlyLimitMicroUSD: UInt64?
    /// Maximum authorized spend for any single call or purchase in micro-USD.
    public var perCallLimitMicroUSD: UInt64
    /// Permitted payment networks. Empty rejects all when `enabled == true`.
    public var allowedNetworks: Set<PaymentNetwork.ID>
    /// Optional provider allowlist (lowercased IDs like `"boundless"`, `"zkapi"`, `"patchbay"`).
    /// Empty permits any Cloak-configured provider.
    public var allowedProviders: Set<String>
    /// Optional recipient/spender address allowlist (lowercased 0x addresses).
    /// Empty permits any recipient verified by the adapter.
    public var allowedRecipients: Set<String>

    public static let defaultDailyLimitMicroUSD: UInt64 = 5_000_000       // $5.00 / day
    public static let defaultMonthlyLimitMicroUSD: UInt64 = 50_000_000    // $50.00 / month
    public static let defaultPerCallLimitMicroUSD: UInt64 = 500_000       // $0.50 / call

    public static let disabled = SpendPolicy(
        enabled: false,
        dailyLimitMicroUSD: defaultDailyLimitMicroUSD,
        monthlyLimitMicroUSD: nil,
        perCallLimitMicroUSD: defaultPerCallLimitMicroUSD,
        allowedNetworks: Set(PaymentNetwork.ID.allCases),
        allowedProviders: [],
        allowedRecipients: []
    )

    public init(
        enabled: Bool,
        dailyLimitMicroUSD: UInt64 = defaultDailyLimitMicroUSD,
        monthlyLimitMicroUSD: UInt64? = nil,
        perCallLimitMicroUSD: UInt64 = defaultPerCallLimitMicroUSD,
        allowedNetworks: Set<PaymentNetwork.ID> = Set(PaymentNetwork.ID.allCases),
        allowedProviders: Set<String> = [],
        allowedRecipients: Set<String> = []
    ) {
        self.enabled = enabled
        self.dailyLimitMicroUSD = dailyLimitMicroUSD
        self.monthlyLimitMicroUSD = monthlyLimitMicroUSD
        self.perCallLimitMicroUSD = perCallLimitMicroUSD
        self.allowedNetworks = allowedNetworks
        self.allowedProviders = Set(allowedProviders.map { $0.lowercased() })
        self.allowedRecipients = Set(allowedRecipients.map { $0.lowercased() })
    }
}

/// Distinguishes actual on-chain / wallet payment activity from provider
/// account-credit consumption (such as Venice DIEM daily credits or bundled
/// account credits consumed via an API key).
public enum SpendFundingKind: String, Codable, Equatable, Sendable {
    /// Actual wallet / on-chain rail payment (Base USDC x402, Tempo USDC.e MPP, Ethereum zkAPI ETH).
    case walletPayment = "wallet_payment"
    /// Provider account-credit consumption via API key — NOT an on-chain USDC transfer.
    case accountCredit = "account_credit"
}

/// How a receipt's compute usage value and credit breakdown were obtained.
public enum SpendCostSource: String, Codable, Equatable, Sendable {
    /// Provider explicitly reported cost components (`cost.diem` and/or `cost.usd`).
    case reported
    /// Estimated locally from token counts and model pricing because the provider omitted cost.
    case estimated
    /// Interrupted or unpriced response — usage could not be established.
    case unknown
}

/// Pre-authorization quote evaluated deterministically before signing or paying.
/// Never carries prompt text, prompt hashes, or local file paths.
public struct SpendQuote: Equatable, Sendable {
    public let idempotencyKey: String
    /// Optional Connected App ID for per-app daily/per-request caps and spend attribution.
    public let appID: UUID?
    public let service: String
    public let provider: String
    public let recipient: String?
    /// On-chain payment network for `.walletPayment`; `nil` for `.accountCredit`.
    public let network: PaymentNetwork.ID?
    /// Expected EVM chain ID for `.walletPayment`; `nil` for `.accountCredit`.
    public let expectedChainID: UInt64?
    public let asset: String
    public let maxMicroUSD: UInt64
    /// Clear, user-facing summary of what leaves this Mac for this purchase.
    public let leavesThisMac: String
    /// Whether this reservation represents an on-chain wallet payment or provider account credits.
    public let fundingKind: SpendFundingKind

    public init(
        idempotencyKey: String = UUID().uuidString,
        appID: UUID? = nil,
        service: String,
        provider: String,
        recipient: String? = nil,
        network: PaymentNetwork.ID?,
        expectedChainID: UInt64?,
        asset: String,
        maxMicroUSD: UInt64,
        leavesThisMac: String,
        fundingKind: SpendFundingKind = .walletPayment
    ) {
        self.idempotencyKey = idempotencyKey
        self.appID = appID
        self.service = service
        self.provider = provider
        self.recipient = recipient
        self.network = network
        self.expectedChainID = expectedChainID
        self.asset = asset
        self.maxMicroUSD = maxMicroUSD
        self.leavesThisMac = leavesThisMac
        self.fundingKind = fundingKind
    }
}

/// Recorded state when the on-disk spending ledger could not be read or decoded.
/// Unreadable history is NEVER silently reset into a fresh allowance: the original
/// bytes are preserved in a `0o600` quarantine file and spending stays blocked until
/// the user explicitly inspects and resets the ledger.
public struct CorruptLedgerState: Equatable, Sendable {
    public let quarantinedFile: URL?
    public let detectedAt: Date
    public let reason: String

    public init(quarantinedFile: URL?, detectedAt: Date = .now, reason: String) {
        self.quarantinedFile = quarantinedFile
        self.detectedAt = detectedAt
        self.reason = reason
    }
}

/// Why a spend authorization was deterministically rejected before signing.
public enum SpendRejection: Error, Equatable, Sendable {
    case wrongChain(expected: UInt64, actual: UInt64, network: PaymentNetwork.ID)
    case networkNotAllowed(PaymentNetwork.ID)
    case providerNotAllowed(String)
    case recipientNotAllowed(String)
    case exceedsPerCallLimit(requested: UInt64, limit: UInt64)
    case exceedsDailyLimit(requested: UInt64, remaining: UInt64, limit: UInt64)
    case exceedsMonthlyLimit(requested: UInt64, remaining: UInt64, limit: UInt64)
    case duplicateInFlight(idempotencyKey: String)
    case ledgerCorrupted(quarantinedPath: String?, reason: String)
    case clockRollback(observed: Date, highWaterMark: Date)

    public var message: String {
        switch self {
        case .wrongChain(let expected, let actual, let network):
            let name = PaymentNetwork.network(for: network).name
            return "Blocked before signing: \(name) expects chain ID \(expected), not \(actual)."
        case .networkNotAllowed(let network):
            let name = PaymentNetwork.network(for: network).name
            return "Blocked by Cloak Spend Guardrails: \(name) is not enabled in your allowed networks."
        case .providerNotAllowed(let provider):
            return "Blocked by Cloak Spend Guardrails: provider '\(provider)' is not in your allowlist."
        case .recipientNotAllowed(let recipient):
            return "Blocked by Cloak Spend Guardrails: recipient \(recipient) is not in your allowlist."
        case .exceedsPerCallLimit(let requested, let limit):
            return "Blocked by Cloak Spend Guardrails: max cost \(ArcUSDC(microUnits: requested).formattedUSD) exceeds your per-call cap of \(ArcUSDC(microUnits: limit).formattedUSD)."
        case .exceedsDailyLimit(let requested, let remaining, let limit):
            return "Blocked by Cloak Spend Guardrails: max cost \(ArcUSDC(microUnits: requested).formattedUSD) exceeds your remaining daily budget (\(ArcUSDC(microUnits: remaining).formattedUSD) left of \(ArcUSDC(microUnits: limit).formattedUSD))."
        case .exceedsMonthlyLimit(let requested, let remaining, let limit):
            return "Blocked by Cloak Spend Guardrails: max cost \(ArcUSDC(microUnits: requested).formattedUSD) exceeds your remaining monthly budget (\(ArcUSDC(microUnits: remaining).formattedUSD) left of \(ArcUSDC(microUnits: limit).formattedUSD))."
        case .duplicateInFlight:
            return "Blocked duplicate payment retry while an identical authorization is already in flight."
        case .ledgerCorrupted(let quarantinedPath, let reason):
            let backupNote = quarantinedPath.map { " Unreadable ledger preserved at \($0)." } ?? ""
            return "Blocked by Cloak Spend Guardrails: spending ledger could not be verified (\(reason)).\(backupNote) Recover and reset Spend Guardrails in Connected Apps before resuming paid sends."
        case .clockRollback:
            return "Blocked by Cloak Spend Guardrails: system clock moved backward before the ledger's last recorded timestamp. Restore accurate system time before resuming paid sends."
        }
    }
}

/// Explicit, privacy-safe payment or account-credit usage receipt. Stores only
/// settlement identifiers and normalized amounts — never prompts, prompt hashes,
/// or repository paths.
public struct SpendReceipt: Codable, Equatable, Identifiable, Sendable {
    public enum Status: String, Codable, Equatable, Sendable {
        case reserved
        case settled
        case ambiguous
        case released
        case failed
    }

    public let id: UUID
    public let idempotencyKey: String
    public let appID: UUID?
    public let timestamp: Date
    public let service: String
    public let provider: String
    public let recipient: String?
    /// Payment network for wallet/on-chain transfers; `nil` for account-credit consumption.
    public let network: PaymentNetwork.ID?
    /// EVM chain ID for wallet/on-chain transfers; `nil` for account-credit consumption.
    public let chainID: UInt64?
    public let asset: String
    public let authorizedMaxMicroUSD: UInt64
    /// Normalized compute usage value or settled charge in micro-USD (`nil` while reserved or unknown).
    public var actualChargeMicroUSD: UInt64?
    public var networkFeeMicroUSD: UInt64?
    public var txHash: String?
    public var status: Status
    public let leavesThisMac: String
    /// Distinguishes on-chain wallet transfers from API-key account credits.
    /// Optional for lossless migration of legacy persisted `spend-receipts.json` ledgers.
    public var fundingKind: SpendFundingKind?
    /// How `actualChargeMicroUSD` / credit components were established (`.reported`, `.estimated`, `.unknown`).
    public var costSource: SpendCostSource?
    /// Reported DIEM credits consumed in micro-units (`1 DIEM = 1_000_000`), when provider reported DIEM.
    public var diemCreditsMicroUSD: UInt64?
    /// Reported USD-denominated credits consumed in micro-units (may include bundled credits), when reported.
    public var usdCreditsMicroUSD: UInt64?

    public var effectiveFundingKind: SpendFundingKind {
        fundingKind ?? (network == nil ? .accountCredit : .walletPayment)
    }

    public var isAccountCredit: Bool {
        effectiveFundingKind == .accountCredit
    }

    /// Plain-English subtitle naming the rail or account-credit route without fabricating USDC transfers.
    public var railLabel: String {
        if isAccountCredit {
            return "\(provider.capitalized) account · \(asset)"
        }
        if let network {
            return "\(PaymentNetwork.network(for: network).name) · \(asset)"
        }
        return asset
    }

    /// Plain-English credit/usage summary distinguishing DIEM, USD/bundled credits, estimates, and unresolved usage.
    public var usageDetailSummary: String? {
        if let source = costSource {
            switch source {
            case .reported:
                let diem = diemCreditsMicroUSD ?? 0
                let usd = usdCreditsMicroUSD ?? 0
                if diem > 0 && usd > 0 {
                    return "\(Self.formatDIEM(microUnits: diem)) DIEM + \(ArcUSDC(microUnits: usd).formattedUSD) USD/bundled"
                }
                if diem > 0 {
                    return "\(Self.formatDIEM(microUnits: diem)) DIEM credits"
                }
                if usd > 0 {
                    return "\(ArcUSDC(microUnits: usd).formattedUSD) USD/bundled credits"
                }
                return nil
            case .estimated:
                if let actual = actualChargeMicroUSD {
                    return "Est. \(ArcUSDC(microUnits: actual).formattedUSD) (cost omitted)"
                }
                return "Estimated usage (cost omitted)"
            case .unknown:
                return "Usage unknown (unresolved)"
            }
        }
        return nil
    }

    public static func formatDIEM(microUnits: UInt64) -> String {
        let decimal = Decimal(microUnits) / Decimal(1_000_000)
        return decimal.formatted(.number.precision(.fractionLength(2...4)))
    }
}

/// Outcome of `SpendLedger.authorize(_:policy:now:)`.
public enum SpendDecision: Equatable, Sendable {
    case approved(reservationID: UUID)
    case idempotentReplay(receipt: SpendReceipt)
    case rejected(SpendRejection)
}

/// Today's and this month's completed and pending spend totals for one Connected App.
public struct AppSpendSummary: Equatable, Sendable {
    public let spentTodayMicroUSD: UInt64
    public let reservedMicroUSD: UInt64
    public let spentThisMonthMicroUSD: UInt64
    public let reservedThisMonthMicroUSD: UInt64

    public static let empty = AppSpendSummary(
        spentTodayMicroUSD: 0, reservedMicroUSD: 0, spentThisMonthMicroUSD: 0, reservedThisMonthMicroUSD: 0)

    public init(
        spentTodayMicroUSD: UInt64,
        reservedMicroUSD: UInt64,
        spentThisMonthMicroUSD: UInt64 = 0,
        reservedThisMonthMicroUSD: UInt64 = 0
    ) {
        self.spentTodayMicroUSD = spentTodayMicroUSD
        self.reservedMicroUSD = reservedMicroUSD
        self.spentThisMonthMicroUSD = spentThisMonthMicroUSD
        self.reservedThisMonthMicroUSD = reservedThisMonthMicroUSD
    }

    public func remainingTodayMicroUSD(limit: UInt64) -> UInt64 {
        let committed = spentTodayMicroUSD.saturatingAdd(reservedMicroUSD)
        return limit > committed ? (limit - committed) : 0
    }

    public func remainingThisMonthMicroUSD(limit: UInt64) -> UInt64 {
        let committed = spentThisMonthMicroUSD.saturatingAdd(reservedThisMonthMicroUSD)
        return limit > committed ? (limit - committed) : 0
    }
}

/// Point-in-time summary for Cloak's Spend Guardrails UI.
public struct SpendSnapshot: Equatable, Sendable {
    public let spentTodayMicroUSD: UInt64
    public let reservedMicroUSD: UInt64
    public let spentThisMonthMicroUSD: UInt64
    public let reservedThisMonthMicroUSD: UInt64
    public let recentReceipts: [SpendReceipt]
    /// Per-app spend and pending reservation totals for today & this month.
    public let appTotals: [UUID: AppSpendSummary]
    /// Non-nil when the persisted ledger failed to read or decode; spending is blocked
    /// until the user explicitly recovers via `SpendLedger.acknowledgeAndResetCorruptLedger`.
    public let corruption: CorruptLedgerState?

    public static let empty = SpendSnapshot(
        spentTodayMicroUSD: 0, reservedMicroUSD: 0, spentThisMonthMicroUSD: 0, reservedThisMonthMicroUSD: 0,
        recentReceipts: [], appTotals: [:], corruption: nil)

    public init(
        spentTodayMicroUSD: UInt64,
        reservedMicroUSD: UInt64,
        spentThisMonthMicroUSD: UInt64 = 0,
        reservedThisMonthMicroUSD: UInt64 = 0,
        recentReceipts: [SpendReceipt],
        appTotals: [UUID: AppSpendSummary] = [:],
        corruption: CorruptLedgerState? = nil
    ) {
        self.spentTodayMicroUSD = spentTodayMicroUSD
        self.reservedMicroUSD = reservedMicroUSD
        self.spentThisMonthMicroUSD = spentThisMonthMicroUSD
        self.reservedThisMonthMicroUSD = reservedThisMonthMicroUSD
        self.recentReceipts = recentReceipts
        self.appTotals = appTotals
        self.corruption = corruption
    }

    public func spendSummary(for appID: UUID) -> AppSpendSummary {
        appTotals[appID] ?? .empty
    }

    public func remainingTodayMicroUSD(limit: UInt64) -> UInt64 {
        guard corruption == nil else { return 0 }
        let committed = spentTodayMicroUSD.saturatingAdd(reservedMicroUSD)
        return limit > committed ? (limit - committed) : 0
    }

    public func remainingThisMonthMicroUSD(limit: UInt64) -> UInt64 {
        guard corruption == nil else { return 0 }
        let committed = spentThisMonthMicroUSD.saturatingAdd(reservedThisMonthMicroUSD)
        return limit > committed ? (limit - committed) : 0
    }

    /// Formats today's spending with pending reservations cleanly:
    /// e.g. `"Today: $0.32 of $2.00 · $0.05 pending"` or `"Today: $0.32 of $2.00"`.
    public static func formatTodayLine(
        spentMicroUSD: UInt64,
        limitMicroUSD: UInt64?,
        pendingMicroUSD: UInt64
    ) -> String {
        let spent = ArcUSDC(microUnits: spentMicroUSD).formattedUSD
        let base: String = if let limitMicroUSD {
            "Today: \(spent) of \(ArcUSDC(microUnits: limitMicroUSD).formattedUSD)"
        } else {
            "Today: \(spent)"
        }
        if pendingMicroUSD > 0 {
            return "\(base) · \(ArcUSDC(microUnits: pendingMicroUSD).formattedUSD) pending"
        }
        return base
    }

    /// Formats this month's spending with pending reservations cleanly:
    /// e.g. `"This month: $4.20 of $50.00"`.
    public static func formatMonthLine(
        spentMicroUSD: UInt64,
        limitMicroUSD: UInt64?,
        pendingMicroUSD: UInt64
    ) -> String {
        let spent = ArcUSDC(microUnits: spentMicroUSD).formattedUSD
        let base: String = if let limitMicroUSD {
            "This month: \(spent) of \(ArcUSDC(microUnits: limitMicroUSD).formattedUSD)"
        } else {
            "This month: \(spent)"
        }
        if pendingMicroUSD > 0 {
            return "\(base) · \(ArcUSDC(microUnits: pendingMicroUSD).formattedUSD) pending"
        }
        return base
    }
}

/// Thread-safe actor enforcing deterministic budgets, atomic concurrent
/// reservations, chain-ID verification, idempotency, and receipt reconciliation.
public actor SpendLedger {
    private struct PersistedLedger: Codable {
        var receipts: [SpendReceipt]
        var dailyCommittedMicroUSD: [String: UInt64]
        var dailyCommittedByAppMicroUSD: [String: UInt64]?
        var monthlyCommittedMicroUSD: [String: UInt64]?
        var monthlyCommittedByAppMicroUSD: [String: UInt64]?
        var highWaterTimestamp: Date?
    }

    private var receipts: [SpendReceipt] = []
    /// Cumulative settled and ambiguous spend per local calendar day (`yyyy-MM-dd`),
    /// persisted independently of `receipts` so truncating display history past
    /// `maxStoredReceipts` or clearing history never resets today's spending cap.
    private var dailyCommittedMicroUSD: [String: UInt64] = [:]
    /// Cumulative settled and ambiguous spend per `(day, appID)` keyed by
    /// `"\(yyyy-MM-dd)|\(appUUID)"` so per-app daily caps also survive history clearing.
    private var dailyCommittedByAppMicroUSD: [String: UInt64] = [:]
    /// Cumulative settled and ambiguous spend per local calendar month (`yyyy-MM`).
    private var monthlyCommittedMicroUSD: [String: UInt64] = [:]
    /// Cumulative settled and ambiguous spend per `(month, appID)` keyed by `"\(yyyy-MM)|\(appUUID)"`.
    private var monthlyCommittedByAppMicroUSD: [String: UInt64] = [:]
    /// Non-nil when an existing ledger file failed to read or decode. Blocks new spends
    /// and prevents `persist()` from overwriting the unreadable file until explicit recovery.
    private var corruptState: CorruptLedgerState?
    /// Persisted monotonic high-water timestamp so system clock rollbacks can never
    /// reset daily/monthly spend caps or evict tracked day buckets.
    private var highWaterTimestamp: Date?
    private let file: URL?
    private let maxStoredReceipts: Int
    private static let maxTrackedDays = 14
    private static let maxTrackedMonths = 12
    /// Maximum benign backward NTP skew permitted within the same calendar day.
    private static let allowedClockSkewSeconds: TimeInterval = 300

    public init(file: URL? = nil, maxStoredReceipts: Int = 200) {
        self.file = file
        self.maxStoredReceipts = maxStoredReceipts
        if let file, FileManager.default.fileExists(atPath: file.path) {
            let data: Data
            do {
                data = try Data(contentsOf: file)
            } catch {
                self.corruptState = CorruptLedgerState(
                    quarantinedFile: nil,
                    detectedAt: .now,
                    reason: "unreadable file: \(error.localizedDescription)")
                return
            }
            let loadedReceipts: [SpendReceipt]
            let loadedDaily: [String: UInt64]?
            let loadedDailyByApp: [String: UInt64]?
            let loadedMonthly: [String: UInt64]?
            let loadedMonthlyByApp: [String: UInt64]?
            let loadedHighWater: Date?
            if let ledger = try? JSONDecoder().decode(PersistedLedger.self, from: data) {
                loadedReceipts = ledger.receipts
                loadedDaily = ledger.dailyCommittedMicroUSD
                loadedDailyByApp = ledger.dailyCommittedByAppMicroUSD
                loadedMonthly = ledger.monthlyCommittedMicroUSD
                loadedMonthlyByApp = ledger.monthlyCommittedByAppMicroUSD
                loadedHighWater = ledger.highWaterTimestamp
            } else if let legacy = try? JSONDecoder().decode([SpendReceipt].self, from: data) {
                loadedReceipts = legacy
                loadedDaily = nil
                loadedDailyByApp = nil
                loadedMonthly = nil
                loadedMonthlyByApp = nil
                loadedHighWater = nil
            } else {
                // Fail closed: preserve the unreadable bytes in an owner-only quarantine
                // copy and refuse spending until the user explicitly recovers.
                let quarantineURL = Self.quarantineCorruptBytes(data, beside: file)
                self.corruptState = CorruptLedgerState(
                    quarantinedFile: quarantineURL,
                    detectedAt: .now,
                    reason: "corrupt JSON ledger (\(data.count) bytes)")
                return
            }
            // Fail-closed crash recovery: any persisted `.reserved` entry from a
            // crashed process may have already settled upstream, so promote it to
            // `.ambiguous` and count its authorized ceiling against daily spend
            // (preventing crash-loop daily budget bypasses).
            var promotedAmbiguous: [SpendReceipt] = []
            self.receipts = loadedReceipts.map { item in
                var copy = item
                if copy.status == .reserved {
                    copy.status = .ambiguous
                    promotedAmbiguous.append(copy)
                }
                return copy
            }
            if var loadedDaily {
                for receipt in promotedAmbiguous {
                    let key = Self.dayKey(for: receipt.timestamp)
                    loadedDaily[key] = (loadedDaily[key] ?? 0).saturatingAdd(receipt.authorizedMaxMicroUSD)
                }
                self.dailyCommittedMicroUSD = loadedDaily
            } else {
                var rebuilt: [String: UInt64] = [:]
                for receipt in self.receipts {
                    let key = Self.dayKey(for: receipt.timestamp)
                    switch receipt.status {
                    case .settled:
                        let charge = receipt.actualChargeMicroUSD ?? receipt.authorizedMaxMicroUSD
                        let fee = receipt.networkFeeMicroUSD ?? 0
                        rebuilt[key] = (rebuilt[key] ?? 0).saturatingAdd(charge.saturatingAdd(fee))
                    case .ambiguous:
                        rebuilt[key] = (rebuilt[key] ?? 0).saturatingAdd(receipt.authorizedMaxMicroUSD)
                    case .reserved, .released, .failed:
                        break
                    }
                }
                self.dailyCommittedMicroUSD = rebuilt
            }
            if var loadedDailyByApp {
                for receipt in promotedAmbiguous {
                    if let appID = receipt.appID {
                        let key = Self.appDayKey(for: receipt.timestamp, appID: appID)
                        loadedDailyByApp[key] = (loadedDailyByApp[key] ?? 0).saturatingAdd(receipt.authorizedMaxMicroUSD)
                    }
                }
                self.dailyCommittedByAppMicroUSD = loadedDailyByApp
            } else {
                var rebuiltByApp: [String: UInt64] = [:]
                for receipt in self.receipts {
                    guard let appID = receipt.appID else { continue }
                    let key = Self.appDayKey(for: receipt.timestamp, appID: appID)
                    switch receipt.status {
                    case .settled:
                        let charge = receipt.actualChargeMicroUSD ?? receipt.authorizedMaxMicroUSD
                        let fee = receipt.networkFeeMicroUSD ?? 0
                        rebuiltByApp[key] = (rebuiltByApp[key] ?? 0).saturatingAdd(charge.saturatingAdd(fee))
                    case .ambiguous:
                        rebuiltByApp[key] = (rebuiltByApp[key] ?? 0).saturatingAdd(receipt.authorizedMaxMicroUSD)
                    case .reserved, .released, .failed:
                        break
                    }
                }
                self.dailyCommittedByAppMicroUSD = rebuiltByApp
            }
            if var loadedMonthly {
                for receipt in promotedAmbiguous {
                    let key = Self.monthKey(for: receipt.timestamp)
                    loadedMonthly[key] = (loadedMonthly[key] ?? 0).saturatingAdd(receipt.authorizedMaxMicroUSD)
                }
                self.monthlyCommittedMicroUSD = loadedMonthly
            } else {
                // Upgrade path from daily-only ledgers: aggregate persisted daily totals per month.
                var rebuiltMonthly: [String: UInt64] = [:]
                for (dayKey, amount) in self.dailyCommittedMicroUSD {
                    let month = String(dayKey.prefix(7))
                    if month.count == 7 {
                        rebuiltMonthly[month] = (rebuiltMonthly[month] ?? 0).saturatingAdd(amount)
                    }
                }
                self.monthlyCommittedMicroUSD = rebuiltMonthly
            }
            if var loadedMonthlyByApp {
                for receipt in promotedAmbiguous {
                    if let appID = receipt.appID {
                        let key = Self.appMonthKey(for: receipt.timestamp, appID: appID)
                        loadedMonthlyByApp[key] = (loadedMonthlyByApp[key] ?? 0).saturatingAdd(receipt.authorizedMaxMicroUSD)
                    }
                }
                self.monthlyCommittedByAppMicroUSD = loadedMonthlyByApp
            } else {
                var rebuiltMonthlyByApp: [String: UInt64] = [:]
                for (appDayKey, amount) in self.dailyCommittedByAppMicroUSD {
                    let parts = appDayKey.split(separator: "|", maxSplits: 1)
                    if parts.count == 2, parts[0].count >= 7 {
                        let key = "\(parts[0].prefix(7))|\(parts[1])"
                        rebuiltMonthlyByApp[key] = (rebuiltMonthlyByApp[key] ?? 0).saturatingAdd(amount)
                    }
                }
                self.monthlyCommittedByAppMicroUSD = rebuiltMonthlyByApp
            }
            // Reconstruct monotonic high-water timestamp from persisted high-water mark,
            // existing receipts, and latest tracked day key so older ledgers upgrade safely.
            var inferredHighWater = loadedHighWater
            for receipt in self.receipts {
                if let current = inferredHighWater {
                    if receipt.timestamp > current { inferredHighWater = receipt.timestamp }
                } else {
                    inferredHighWater = receipt.timestamp
                }
            }
            if let latestDay = self.dailyCommittedMicroUSD.keys.max(),
                let dayStart = Self.dateFromDayKey(latestDay)
            {
                if let current = inferredHighWater {
                    if dayStart > current { inferredHighWater = dayStart }
                } else {
                    inferredHighWater = dayStart
                }
            }
            self.highWaterTimestamp = inferredHighWater
        }
    }

    /// Evaluates `quote` deterministically and atomically reserves up to
    /// `quote.maxMicroUSD` against today's & this month's global and optional
    /// per-app budgets before any payment is signed.
    public func authorize(
        _ quote: SpendQuote,
        policy: SpendPolicy,
        appDailyLimitMicroUSD: UInt64? = nil,
        appMonthlyLimitMicroUSD: UInt64? = nil,
        appPerCallLimitMicroUSD: UInt64? = nil,
        now: Date = .now
    ) -> SpendDecision {
        // 1. Always verify chain ID matches the manifest before signing any on-chain wallet payment.
        if quote.fundingKind == .walletPayment {
            guard let network = quote.network else {
                return .rejected(.networkNotAllowed(.base))
            }
            let spec = PaymentNetwork.network(for: network)
            guard let actualChainID = quote.expectedChainID, actualChainID == spec.chainID else {
                return .rejected(.wrongChain(expected: spec.chainID, actual: quote.expectedChainID ?? 0, network: network))
            }
        }

        // 2. Idempotency check: retries never double-charge or double-reserve.
        if let existing = receipts.first(where: { $0.idempotencyKey == quote.idempotencyKey }) {
            switch existing.status {
            case .settled:
                return .idempotentReplay(receipt: existing)
            case .reserved, .ambiguous:
                return .rejected(.duplicateInFlight(idempotencyKey: quote.idempotencyKey))
            case .released, .failed:
                break
            }
        }

        let hasPerAppCap = quote.appID != nil
            && (appDailyLimitMicroUSD != nil || appMonthlyLimitMicroUSD != nil || appPerCallLimitMicroUSD != nil)
        if policy.enabled || hasPerAppCap {
            if let corrupt = corruptState {
                return .rejected(.ledgerCorrupted(
                    quarantinedPath: corrupt.quarantinedFile?.lastPathComponent,
                    reason: corrupt.reason))
            }
            if let hwm = highWaterTimestamp {
                let rollbackSeconds = hwm.timeIntervalSince(now)
                let dayRegressed = Self.dayKey(for: now) < Self.dayKey(for: hwm)
                let monthRegressed = Self.monthKey(for: now) < Self.monthKey(for: hwm)
                if rollbackSeconds > Self.allowedClockSkewSeconds || dayRegressed || monthRegressed {
                    return .rejected(.clockRollback(observed: now, highWaterMark: hwm))
                }
            }
        }
        // Within benign same-day NTP skew (<= allowedClockSkewSeconds), evaluate spend
        // against the monotonic effective timestamp so caps never undercount.
        let effectiveNow = if let hwm = highWaterTimestamp, now < hwm { hwm } else { now }

        // 3. Enforce global deterministic spending policy when enabled.
        if policy.enabled {
            if quote.fundingKind == .walletPayment {
                guard let network = quote.network, policy.allowedNetworks.contains(network) else {
                    return .rejected(.networkNotAllowed(quote.network ?? .base))
                }
            }
            if !policy.allowedProviders.isEmpty, !policy.allowedProviders.contains(quote.provider.lowercased()) {
                return .rejected(.providerNotAllowed(quote.provider))
            }
            if !policy.allowedRecipients.isEmpty {
                let target = quote.recipient?.lowercased() ?? ""
                guard !target.isEmpty, policy.allowedRecipients.contains(target) else {
                    return .rejected(.recipientNotAllowed(quote.recipient ?? "(missing)"))
                }
            }
            guard quote.maxMicroUSD <= policy.perCallLimitMicroUSD else {
                return .rejected(.exceedsPerCallLimit(requested: quote.maxMicroUSD, limit: policy.perCallLimitMicroUSD))
            }
            let (spent, reserved) = totalsToday(at: effectiveNow)
            let committed = spent.saturatingAdd(reserved)
            let remaining = policy.dailyLimitMicroUSD > committed ? (policy.dailyLimitMicroUSD - committed) : 0
            guard quote.maxMicroUSD <= remaining else {
                return .rejected(.exceedsDailyLimit(
                    requested: quote.maxMicroUSD,
                    remaining: remaining,
                    limit: policy.dailyLimitMicroUSD))
            }
            if let monthlyLimit = policy.monthlyLimitMicroUSD {
                let (mSpent, mReserved) = totalsThisMonth(at: effectiveNow)
                let mCommitted = mSpent.saturatingAdd(mReserved)
                let mRemaining = monthlyLimit > mCommitted ? (monthlyLimit - mCommitted) : 0
                guard quote.maxMicroUSD <= mRemaining else {
                    return .rejected(.exceedsMonthlyLimit(
                        requested: quote.maxMicroUSD,
                        remaining: mRemaining,
                        limit: monthlyLimit))
                }
            }
        }

        // 4. Enforce per-app daily, monthly, and per-request limits when configured on the app.
        if let appID = quote.appID {
            if let appPerCall = appPerCallLimitMicroUSD, quote.maxMicroUSD > appPerCall {
                return .rejected(.exceedsPerCallLimit(requested: quote.maxMicroUSD, limit: appPerCall))
            }
            let summary = totals(for: appID, at: effectiveNow)
            if let appDaily = appDailyLimitMicroUSD {
                let remaining = summary.remainingTodayMicroUSD(limit: appDaily)
                guard quote.maxMicroUSD <= remaining else {
                    return .rejected(.exceedsDailyLimit(
                        requested: quote.maxMicroUSD,
                        remaining: remaining,
                        limit: appDaily))
                }
            }
            if let appMonthly = appMonthlyLimitMicroUSD {
                let remaining = summary.remainingThisMonthMicroUSD(limit: appMonthly)
                guard quote.maxMicroUSD <= remaining else {
                    return .rejected(.exceedsMonthlyLimit(
                        requested: quote.maxMicroUSD,
                        remaining: remaining,
                        limit: appMonthly))
                }
            }
        }

        // 5. Atomically reserve budget and emit receipt record.
        let receipt = SpendReceipt(
            id: UUID(),
            idempotencyKey: quote.idempotencyKey,
            appID: quote.appID,
            timestamp: effectiveNow,
            service: quote.service,
            provider: quote.provider,
            recipient: quote.recipient,
            network: quote.fundingKind == .accountCredit ? nil : quote.network,
            chainID: quote.fundingKind == .accountCredit ? nil : quote.expectedChainID,
            asset: quote.asset,
            authorizedMaxMicroUSD: quote.maxMicroUSD,
            actualChargeMicroUSD: nil,
            networkFeeMicroUSD: nil,
            txHash: nil,
            status: .reserved,
            leavesThisMac: quote.leavesThisMac,
            fundingKind: quote.fundingKind,
            costSource: nil,
            diemCreditsMicroUSD: nil,
            usdCreditsMicroUSD: nil
        )
        if let currentHWM = highWaterTimestamp {
            if effectiveNow > currentHWM { highWaterTimestamp = effectiveNow }
        } else {
            highWaterTimestamp = effectiveNow
        }
        receipts.insert(receipt, at: 0)
        trimStoredReceipts()
        persist()
        return .approved(reservationID: receipt.id)
    }

    /// Reconciles a reservation once settlement completes, releasing any unused
    /// difference between `authorizedMaxMicroUSD` and `actualMicroUSD`.
    /// Enforces a strict state machine: only `.reserved` receipts can transition.
    public func settle(
        reservationID: UUID,
        actualMicroUSD: UInt64,
        networkFeeMicroUSD: UInt64? = nil,
        txHash: String? = nil,
        costSource: SpendCostSource? = nil,
        diemCreditsMicroUSD: UInt64? = nil,
        usdCreditsMicroUSD: UInt64? = nil
    ) {
        guard let index = receipts.firstIndex(where: { $0.id == reservationID }),
            receipts[index].status == .reserved
        else { return }
        receipts[index].actualChargeMicroUSD = actualMicroUSD
        receipts[index].networkFeeMicroUSD = networkFeeMicroUSD
        receipts[index].txHash = txHash
        receipts[index].costSource = costSource
        receipts[index].diemCreditsMicroUSD = diemCreditsMicroUSD
        receipts[index].usdCreditsMicroUSD = usdCreditsMicroUSD
        receipts[index].status = .settled
        let committed = actualMicroUSD.saturatingAdd(networkFeeMicroUSD ?? 0)
        recordDailySpend(committed, on: receipts[index].timestamp, appID: receipts[index].appID)
        trimStoredReceipts()
        persist()
    }

    /// Marks an in-flight reservation whose upstream outcome is uncertain
    /// (for example a network timeout after the payment may already have been
    /// submitted) as `.ambiguous`, conservatively counting its reserved maximum
    /// against today's budget so timeouts can never bypass daily limits.
    public func markAmbiguous(reservationID: UUID) {
        guard let index = receipts.firstIndex(where: { $0.id == reservationID }),
            receipts[index].status == .reserved
        else { return }
        receipts[index].status = .ambiguous
        receipts[index].costSource = .unknown
        recordDailySpend(receipts[index].authorizedMaxMicroUSD, on: receipts[index].timestamp, appID: receipts[index].appID)
        trimStoredReceipts()
        persist()
    }

    /// Records a completed or interrupted direct usage receipt (for example from
    /// Native Chat or Quick Bar) without fabricating an on-chain USDC payment.
    /// Does not modify corrupted ledgers.
    public func recordDirectUsage(
        idempotencyKey: String = UUID().uuidString,
        service: String,
        provider: String,
        fundingKind: SpendFundingKind,
        network: PaymentNetwork.ID? = nil,
        asset: String,
        computeMicroUSD: UInt64?,
        costSource: SpendCostSource,
        diemCreditsMicroUSD: UInt64? = nil,
        usdCreditsMicroUSD: UInt64? = nil,
        unresolved: Bool = false,
        leavesThisMac: String,
        now: Date = .now
    ) {
        guard corruptState == nil else { return }
        guard !receipts.contains(where: { $0.idempotencyKey == idempotencyKey }) else { return }
        let effectiveNow = if let hwm = highWaterTimestamp, now < hwm { hwm } else { now }
        let chainID = fundingKind == .walletPayment ? network.map { PaymentNetwork.network(for: $0).chainID } : nil
        let status: SpendReceipt.Status = unresolved || costSource == .unknown ? .ambiguous : .settled
        let receipt = SpendReceipt(
            id: UUID(),
            idempotencyKey: idempotencyKey,
            appID: nil,
            timestamp: effectiveNow,
            service: service,
            provider: provider,
            recipient: nil,
            network: fundingKind == .accountCredit ? nil : network,
            chainID: chainID,
            asset: asset,
            authorizedMaxMicroUSD: computeMicroUSD ?? 0,
            actualChargeMicroUSD: computeMicroUSD,
            networkFeeMicroUSD: nil,
            txHash: nil,
            status: status,
            leavesThisMac: leavesThisMac,
            fundingKind: fundingKind,
            costSource: costSource,
            diemCreditsMicroUSD: diemCreditsMicroUSD,
            usdCreditsMicroUSD: usdCreditsMicroUSD
        )
        if let currentHWM = highWaterTimestamp {
            if effectiveNow > currentHWM { highWaterTimestamp = effectiveNow }
        } else {
            highWaterTimestamp = effectiveNow
        }
        receipts.insert(receipt, at: 0)
        if let computeMicroUSD, computeMicroUSD > 0 {
            recordDailySpend(computeMicroUSD, on: effectiveNow, appID: nil)
        }
        trimStoredReceipts()
        persist()
    }

    /// Releases a reservation after a failed or cancelled call so the budget
    /// returns immediately. Enforces a strict state machine: only `.reserved`
    /// receipts can transition.
    public func release(reservationID: UUID, failed: Bool = false) {
        guard let index = receipts.firstIndex(where: { $0.id == reservationID }),
            receipts[index].status == .reserved
        else { return }
        receipts[index].status = failed ? .failed : .released
        trimStoredReceipts()
        persist()
    }

    /// Current spend totals for today & this month (global + per-app) and recent receipts (newest first).
    public func snapshot(now: Date = .now) -> SpendSnapshot {
        let (spent, reserved) = totalsToday(at: now)
        let (monthSpent, monthReserved) = totalsThisMonth(at: now)
        return SpendSnapshot(
            spentTodayMicroUSD: spent,
            reservedMicroUSD: reserved,
            spentThisMonthMicroUSD: monthSpent,
            reservedThisMonthMicroUSD: monthReserved,
            recentReceipts: Array(receipts.prefix(30)),
            appTotals: appTotals(at: now),
            corruption: corruptState
        )
    }

    /// Returns all persisted privacy-safe spending receipts (newest first) for
    /// unified Activity views and accounting exports.
    public func allReceipts() -> [SpendReceipt] {
        receipts
    }

    /// Explicit recovery path after a corrupt ledger has been quarantined.
    /// Clears the corruption block, optionally carries forward a user-chosen
    /// conservative spend floor for today, writes a fresh valid `0o600` ledger,
    /// and returns the preserved quarantine backup URL for inspection.
    @discardableResult
    public func acknowledgeAndResetCorruptLedger(
        carryForwardSpentTodayMicroUSD: UInt64 = 0,
        now: Date = .now
    ) -> URL? {
        let backup = corruptState?.quarantinedFile
        corruptState = nil
        receipts = []
        dailyCommittedMicroUSD = [:]
        dailyCommittedByAppMicroUSD = [:]
        monthlyCommittedMicroUSD = [:]
        monthlyCommittedByAppMicroUSD = [:]
        highWaterTimestamp = now
        if carryForwardSpentTodayMicroUSD > 0 {
            recordDailySpend(carryForwardSpentTodayMicroUSD, on: now, appID: nil)
        }
        persist()
        return backup
    }

    /// Clears non-active receipts from display history while preserving
    /// today's and this month's committed spend totals so clearing history never resets limits.
    public func clearHistory() {
        guard corruptState == nil else { return }
        receipts.removeAll { $0.status != .reserved }
        persist()
    }

    private func totalsToday(at now: Date) -> (spent: UInt64, reserved: UInt64) {
        let spent = dailyCommittedMicroUSD[Self.dayKey(for: now)] ?? 0
        let startOfDay = Calendar.current.startOfDay(for: now)
        var reserved: UInt64 = 0
        for receipt in receipts where receipt.status == .reserved && receipt.timestamp >= startOfDay {
            reserved = reserved.saturatingAdd(receipt.authorizedMaxMicroUSD)
        }
        return (spent, reserved)
    }

    private func totalsThisMonth(at now: Date) -> (spent: UInt64, reserved: UInt64) {
        let key = Self.monthKey(for: now)
        let spent = monthlyCommittedMicroUSD[key] ?? 0
        var reserved: UInt64 = 0
        for receipt in receipts where receipt.status == .reserved && Self.monthKey(for: receipt.timestamp) == key {
            reserved = reserved.saturatingAdd(receipt.authorizedMaxMicroUSD)
        }
        return (spent, reserved)
    }

    private func totals(for appID: UUID, at now: Date) -> AppSpendSummary {
        let daySpent = dailyCommittedByAppMicroUSD[Self.appDayKey(for: now, appID: appID)] ?? 0
        let monthKey = Self.monthKey(for: now)
        let monthSpent = monthlyCommittedByAppMicroUSD[Self.appMonthKey(for: now, appID: appID)] ?? 0
        let startOfDay = Calendar.current.startOfDay(for: now)
        var dayReserved: UInt64 = 0
        var monthReserved: UInt64 = 0
        for receipt in receipts where receipt.appID == appID && receipt.status == .reserved {
            if receipt.timestamp >= startOfDay {
                dayReserved = dayReserved.saturatingAdd(receipt.authorizedMaxMicroUSD)
            }
            if Self.monthKey(for: receipt.timestamp) == monthKey {
                monthReserved = monthReserved.saturatingAdd(receipt.authorizedMaxMicroUSD)
            }
        }
        return AppSpendSummary(
            spentTodayMicroUSD: daySpent,
            reservedMicroUSD: dayReserved,
            spentThisMonthMicroUSD: monthSpent,
            reservedThisMonthMicroUSD: monthReserved)
    }

    private func appTotals(at now: Date) -> [UUID: AppSpendSummary] {
        let dayPrefix = Self.dayKey(for: now) + "|"
        var daySpentByApp: [UUID: UInt64] = [:]
        for (key, amount) in dailyCommittedByAppMicroUSD where key.hasPrefix(dayPrefix) {
            if let uuid = UUID(uuidString: String(key.dropFirst(dayPrefix.count))) {
                daySpentByApp[uuid] = amount
            }
        }
        let monthKey = Self.monthKey(for: now)
        let monthPrefix = monthKey + "|"
        var monthSpentByApp: [UUID: UInt64] = [:]
        for (key, amount) in monthlyCommittedByAppMicroUSD where key.hasPrefix(monthPrefix) {
            if let uuid = UUID(uuidString: String(key.dropFirst(monthPrefix.count))) {
                monthSpentByApp[uuid] = amount
            }
        }
        let startOfDay = Calendar.current.startOfDay(for: now)
        var dayReservedByApp: [UUID: UInt64] = [:]
        var monthReservedByApp: [UUID: UInt64] = [:]
        for receipt in receipts where receipt.status == .reserved {
            guard let appID = receipt.appID else { continue }
            if receipt.timestamp >= startOfDay {
                dayReservedByApp[appID] = (dayReservedByApp[appID] ?? 0).saturatingAdd(receipt.authorizedMaxMicroUSD)
            }
            if Self.monthKey(for: receipt.timestamp) == monthKey {
                monthReservedByApp[appID] = (monthReservedByApp[appID] ?? 0).saturatingAdd(receipt.authorizedMaxMicroUSD)
            }
        }
        let allIDs = Set(daySpentByApp.keys)
            .union(dayReservedByApp.keys)
            .union(monthSpentByApp.keys)
            .union(monthReservedByApp.keys)
        var result: [UUID: AppSpendSummary] = [:]
        for id in allIDs {
            result[id] = AppSpendSummary(
                spentTodayMicroUSD: daySpentByApp[id] ?? 0,
                reservedMicroUSD: dayReservedByApp[id] ?? 0,
                spentThisMonthMicroUSD: monthSpentByApp[id] ?? 0,
                reservedThisMonthMicroUSD: monthReservedByApp[id] ?? 0)
        }
        return result
    }

    private func recordDailySpend(_ microUSD: UInt64, on date: Date, appID: UUID?) {
        let key = Self.dayKey(for: date)
        dailyCommittedMicroUSD[key] = (dailyCommittedMicroUSD[key] ?? 0).saturatingAdd(microUSD)
        let mKey = Self.monthKey(for: date)
        monthlyCommittedMicroUSD[mKey] = (monthlyCommittedMicroUSD[mKey] ?? 0).saturatingAdd(microUSD)
        if let appID {
            let appKey = Self.appDayKey(for: date, appID: appID)
            dailyCommittedByAppMicroUSD[appKey] = (dailyCommittedByAppMicroUSD[appKey] ?? 0).saturatingAdd(microUSD)
            let appMKey = Self.appMonthKey(for: date, appID: appID)
            monthlyCommittedByAppMicroUSD[appMKey] = (monthlyCommittedByAppMicroUSD[appMKey] ?? 0).saturatingAdd(microUSD)
        }
        if dailyCommittedMicroUSD.count > Self.maxTrackedDays {
            let keep = Set(dailyCommittedMicroUSD.keys.sorted().suffix(Self.maxTrackedDays))
            dailyCommittedMicroUSD = dailyCommittedMicroUSD.filter { keep.contains($0.key) }
            dailyCommittedByAppMicroUSD = dailyCommittedByAppMicroUSD.filter { entry in
                guard let day = entry.key.split(separator: "|").first.map(String.init) else { return false }
                return keep.contains(day)
            }
        }
        if monthlyCommittedMicroUSD.count > Self.maxTrackedMonths {
            let keep = Set(monthlyCommittedMicroUSD.keys.sorted().suffix(Self.maxTrackedMonths))
            monthlyCommittedMicroUSD = monthlyCommittedMicroUSD.filter { keep.contains($0.key) }
            monthlyCommittedByAppMicroUSD = monthlyCommittedByAppMicroUSD.filter { entry in
                guard let month = entry.key.split(separator: "|").first.map(String.init) else { return false }
                return keep.contains(month)
            }
        }
    }

    /// Evicts oldest finalized receipts past `maxStoredReceipts`, never evicting
    /// active `.reserved` authorizations.
    private func trimStoredReceipts() {
        while receipts.count > maxStoredReceipts,
            let index = receipts.lastIndex(where: { $0.status != .reserved })
        {
            receipts.remove(at: index)
        }
    }

    private static func dayKey(for date: Date) -> String {
        let comps = Calendar.current.dateComponents([.year, .month, .day], from: date)
        return String(format: "%04d-%02d-%02d", comps.year ?? 0, comps.month ?? 0, comps.day ?? 0)
    }

    private static func dateFromDayKey(_ key: String) -> Date? {
        let parts = key.split(separator: "-")
        guard parts.count == 3,
            let year = Int(parts[0]),
            let month = Int(parts[1]),
            let day = Int(parts[2])
        else { return nil }
        return Calendar.current.date(from: DateComponents(year: year, month: month, day: day))
    }

    private static func monthKey(for date: Date) -> String {
        let comps = Calendar.current.dateComponents([.year, .month], from: date)
        return String(format: "%04d-%02d", comps.year ?? 0, comps.month ?? 0)
    }

    private static func appDayKey(for date: Date, appID: UUID) -> String {
        "\(dayKey(for: date))|\(appID.uuidString)"
    }

    private static func appMonthKey(for date: Date, appID: UUID) -> String {
        "\(monthKey(for: date))|\(appID.uuidString)"
    }

    private func persist() {
        // Never overwrite an unreadable ledger file on disk until the user explicitly recovers.
        guard corruptState == nil, let file else { return }
        try? Places.makeOwnerOnly(file.deletingLastPathComponent())
        let payload = PersistedLedger(
            receipts: receipts,
            dailyCommittedMicroUSD: dailyCommittedMicroUSD,
            dailyCommittedByAppMicroUSD: dailyCommittedByAppMicroUSD,
            monthlyCommittedMicroUSD: monthlyCommittedMicroUSD,
            monthlyCommittedByAppMicroUSD: monthlyCommittedByAppMicroUSD,
            highWaterTimestamp: highWaterTimestamp)
        guard let data = try? JSONEncoder().encode(payload) else { return }
        try? Places.writeOwnerOnlyAtomically(data, to: file)
    }

    private static func quarantineCorruptBytes(_ data: Data, beside file: URL) -> URL? {
        let dir = file.deletingLastPathComponent()
        try? Places.makeOwnerOnly(dir)
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withFullDate, .withTime, .withDashSeparatorInDate]
        let stamp = formatter.string(from: .now).replacingOccurrences(of: ":", with: "-")
        let stem = file.deletingPathExtension().lastPathComponent
        let ext = file.pathExtension.isEmpty ? "json" : file.pathExtension
        let suffix = UUID().uuidString.prefix(8).lowercased()
        let backupURL = dir.appending(path: "\(stem).corrupt-\(stamp)-\(suffix).\(ext)")
        do {
            try Places.writeOwnerOnlyAtomically(data, to: backupURL)
            return backupURL
        } catch {
            return nil
        }
    }
}

extension UInt64 {
    func saturatingAdd(_ other: UInt64) -> UInt64 {
        let (sum, overflow) = addingReportingOverflow(other)
        return overflow ? .max : sum
    }
}
