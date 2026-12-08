import CloakControl
import Foundation

/// Deterministic local spending policy enforced in Swift outside the LLM.
public struct SpendPolicy: Codable, Equatable, Sendable {
    public var enabled: Bool, dailyLimitMicroUSD: UInt64, monthlyLimitMicroUSD: UInt64?, perCallLimitMicroUSD: UInt64
    public var allowedNetworks: Set<PaymentNetwork.ID>, allowedProviders: Set<String>, allowedRecipients: Set<String>

    public static let defaultDailyLimitMicroUSD: UInt64 = 5_000_000, defaultMonthlyLimitMicroUSD: UInt64 = 50_000_000
    public static let defaultPerCallLimitMicroUSD: UInt64 = 500_000, disabled = SpendPolicy(enabled: false)

    public init(
        enabled: Bool, dailyLimitMicroUSD: UInt64 = defaultDailyLimitMicroUSD, monthlyLimitMicroUSD: UInt64? = nil,
        perCallLimitMicroUSD: UInt64 = defaultPerCallLimitMicroUSD, allowedNetworks: Set<PaymentNetwork.ID> = Set(PaymentNetwork.ID.allCases),
        allowedProviders: Set<String> = [], allowedRecipients: Set<String> = []
    ) {
        self.enabled = enabled; self.dailyLimitMicroUSD = dailyLimitMicroUSD; self.monthlyLimitMicroUSD = monthlyLimitMicroUSD
        self.perCallLimitMicroUSD = perCallLimitMicroUSD; self.allowedNetworks = allowedNetworks
        self.allowedProviders = Set(allowedProviders.map { $0.lowercased() }); self.allowedRecipients = Set(allowedRecipients.map { $0.lowercased() })
    }
}

public enum SpendFundingKind: String, Codable, Equatable, Sendable { case walletPayment = "wallet_payment", accountCredit = "account_credit" }
public enum SpendCostSource: String, Codable, Equatable, Sendable { case reported, estimated, unknown }

public struct SpendQuote: Equatable, Sendable {
    public let idempotencyKey: String, appID: UUID?, service: String, provider: String, recipient: String?
    public let network: PaymentNetwork.ID?, expectedChainID: UInt64?, asset: String, maxMicroUSD: UInt64
    public let leavesThisMac: String, fundingKind: SpendFundingKind

    public init(
        idempotencyKey: String = UUID().uuidString, appID: UUID? = nil, service: String, provider: String,
        recipient: String? = nil, network: PaymentNetwork.ID?, expectedChainID: UInt64?, asset: String,
        maxMicroUSD: UInt64, leavesThisMac: String, fundingKind: SpendFundingKind = .walletPayment
    ) {
        self.idempotencyKey = idempotencyKey; self.appID = appID; self.service = service; self.provider = provider
        self.recipient = recipient; self.network = network; self.expectedChainID = expectedChainID; self.asset = asset
        self.maxMicroUSD = maxMicroUSD; self.leavesThisMac = leavesThisMac; self.fundingKind = fundingKind
    }
}

public struct CorruptLedgerState: Equatable, Sendable {
    public let quarantinedFile: URL?, detectedAt: Date, reason: String
    public init(quarantinedFile: URL?, detectedAt: Date = .now, reason: String) { self.quarantinedFile = quarantinedFile; self.detectedAt = detectedAt; self.reason = reason }
}

public enum SpendRejection: Error, Equatable, Sendable {
    case wrongChain(expected: UInt64, actual: UInt64, network: PaymentNetwork.ID)
    case networkNotAllowed(PaymentNetwork.ID), providerNotAllowed(String), recipientNotAllowed(String)
    case exceedsPerCallLimit(requested: UInt64, limit: UInt64)
    case exceedsDailyLimit(requested: UInt64, remaining: UInt64, limit: UInt64)
    case exceedsMonthlyLimit(requested: UInt64, remaining: UInt64, limit: UInt64)
    case duplicateInFlight(idempotencyKey: String), ledgerCorrupted(quarantinedPath: String?, reason: String)
    case clockRollback(observed: Date, highWaterMark: Date)
    case persistenceFailed(reason: String)

    public var message: String {
        func usd(_ v: UInt64) -> String { ArcUSDC(microUnits: v).formattedUSD }
        return switch self {
        case .wrongChain(let e, let a, let n): "Blocked before signing: \(PaymentNetwork.network(for: n).name) expects chain ID \(e), not \(a)."
        case .networkNotAllowed(let n): "Blocked by Cloak Spend Guardrails: \(PaymentNetwork.network(for: n).name) is not enabled in your allowed networks."
        case .providerNotAllowed(let p): "Blocked by Cloak Spend Guardrails: provider '\(p)' is not in your allowlist."
        case .recipientNotAllowed(let r): "Blocked by Cloak Spend Guardrails: recipient \(r) is not in your allowlist."
        case .exceedsPerCallLimit(let req, let lim): "Blocked by Cloak Spend Guardrails: max cost \(usd(req)) exceeds your per-call cap of \(usd(lim))."
        case .exceedsDailyLimit(let req, let rem, let lim): "Blocked by Cloak Spend Guardrails: max cost \(usd(req)) exceeds your remaining daily budget (\(usd(rem)) left of \(usd(lim)))."
        case .exceedsMonthlyLimit(let req, let rem, let lim): "Blocked by Cloak Spend Guardrails: max cost \(usd(req)) exceeds your remaining monthly budget (\(usd(rem)) left of \(usd(lim)))."
        case .duplicateInFlight: "Blocked duplicate payment retry while an identical authorization is already in flight."
        case .ledgerCorrupted(let q, let r): "Blocked by Cloak Spend Guardrails: spending ledger could not be verified (\(r)).\(q.map { " Unreadable ledger preserved at \($0)." } ?? "") Recover and reset Spend Guardrails in Connected Apps before resuming paid sends."
        case .clockRollback: "Blocked by Cloak Spend Guardrails: system clock moved backward before the ledger's last recorded timestamp. Restore accurate system time before resuming paid sends."
        case .persistenceFailed(let r): "Blocked by Cloak Spend Guardrails: spending ledger could not be persisted (\(r)). Signing and dispatch halted fail-closed."
        }
    }
}

public struct SpendReceipt: Codable, Equatable, Identifiable, Sendable {
    public enum Status: String, Codable, Equatable, Sendable { case reserved, settled, ambiguous, released, failed }

    public let id: UUID, idempotencyKey: String, appID: UUID?, timestamp: Date
    public let service: String, provider: String, recipient: String?
    public let network: PaymentNetwork.ID?, chainID: UInt64?, asset: String, authorizedMaxMicroUSD: UInt64
    public var actualChargeMicroUSD: UInt64?, networkFeeMicroUSD: UInt64?, txHash: String?, status: Status
    public let leavesThisMac: String
    public var fundingKind: SpendFundingKind?, costSource: SpendCostSource?
    public var diemCreditsMicroUSD: UInt64?, usdCreditsMicroUSD: UInt64?

    public var effectiveFundingKind: SpendFundingKind { fundingKind ?? (network == nil ? .accountCredit : .walletPayment) }
    public var isAccountCredit: Bool { effectiveFundingKind == .accountCredit }
    public var railLabel: String {
        isAccountCredit ? "\(provider.capitalized) account · \(asset)" : (network.map { "\(PaymentNetwork.network(for: $0).name) · \(asset)" } ?? asset)
    }

    public var usageDetailSummary: String? {
        guard let source = costSource else { return nil }
        switch source {
        case .reported:
            let diem = diemCreditsMicroUSD ?? 0, usd = usdCreditsMicroUSD ?? 0
            if diem > 0 && usd > 0 { return "\(Self.formatDIEM(microUnits: diem)) DIEM + \(ArcUSDC(microUnits: usd).formattedUSD) USD/bundled" }
            if diem > 0 { return "\(Self.formatDIEM(microUnits: diem)) DIEM credits" }
            return usd > 0 ? "\(ArcUSDC(microUnits: usd).formattedUSD) USD/bundled credits" : nil
        case .estimated: return actualChargeMicroUSD.map { "Est. \(ArcUSDC(microUnits: $0).formattedUSD) (cost omitted)" } ?? "Estimated usage (cost omitted)"
        case .unknown: return "Usage unknown (unresolved)"
        }
    }

    public static func formatDIEM(microUnits: UInt64) -> String { (Decimal(microUnits) / Decimal(1_000_000)).formatted(.number.precision(.fractionLength(2...4))) }
}

public enum SpendDecision: Equatable, Sendable {
    case approved(reservationID: UUID), idempotentReplay(receipt: SpendReceipt), rejected(SpendRejection)
}

public struct AppSpendSummary: Equatable, Sendable {
    public let spentTodayMicroUSD: UInt64, reservedMicroUSD: UInt64, spentThisMonthMicroUSD: UInt64, reservedThisMonthMicroUSD: UInt64
    public static let empty = AppSpendSummary(spentTodayMicroUSD: 0, reservedMicroUSD: 0)

    public init(spentTodayMicroUSD: UInt64, reservedMicroUSD: UInt64, spentThisMonthMicroUSD: UInt64 = 0, reservedThisMonthMicroUSD: UInt64 = 0) {
        self.spentTodayMicroUSD = spentTodayMicroUSD; self.reservedMicroUSD = reservedMicroUSD
        self.spentThisMonthMicroUSD = spentThisMonthMicroUSD; self.reservedThisMonthMicroUSD = reservedThisMonthMicroUSD
    }

    public func remainingTodayMicroUSD(limit: UInt64) -> UInt64 { limit.saturatingSub(spentTodayMicroUSD.saturatingAdd(reservedMicroUSD)) }
    public func remainingThisMonthMicroUSD(limit: UInt64) -> UInt64 { limit.saturatingSub(spentThisMonthMicroUSD.saturatingAdd(reservedThisMonthMicroUSD)) }
}

public struct SpendSnapshot: Equatable, Sendable {
    public let spentTodayMicroUSD: UInt64, reservedMicroUSD: UInt64, spentThisMonthMicroUSD: UInt64, reservedThisMonthMicroUSD: UInt64
    public let recentReceipts: [SpendReceipt], appTotals: [UUID: AppSpendSummary], corruption: CorruptLedgerState?
    public static let empty = SpendSnapshot(spentTodayMicroUSD: 0, reservedMicroUSD: 0, recentReceipts: [])

    public init(
        spentTodayMicroUSD: UInt64, reservedMicroUSD: UInt64, spentThisMonthMicroUSD: UInt64 = 0, reservedThisMonthMicroUSD: UInt64 = 0,
        recentReceipts: [SpendReceipt], appTotals: [UUID: AppSpendSummary] = [:], corruption: CorruptLedgerState? = nil
    ) {
        self.spentTodayMicroUSD = spentTodayMicroUSD; self.reservedMicroUSD = reservedMicroUSD
        self.spentThisMonthMicroUSD = spentThisMonthMicroUSD; self.reservedThisMonthMicroUSD = reservedThisMonthMicroUSD
        self.recentReceipts = recentReceipts; self.appTotals = appTotals; self.corruption = corruption
    }

    public func spendSummary(for appID: UUID) -> AppSpendSummary { appTotals[appID] ?? .empty }
    public func remainingTodayMicroUSD(limit: UInt64) -> UInt64 { corruption == nil ? limit.saturatingSub(spentTodayMicroUSD.saturatingAdd(reservedMicroUSD)) : 0 }
    public func remainingThisMonthMicroUSD(limit: UInt64) -> UInt64 { corruption == nil ? limit.saturatingSub(spentThisMonthMicroUSD.saturatingAdd(reservedThisMonthMicroUSD)) : 0 }
    public static func formatTodayLine(spentMicroUSD: UInt64, limitMicroUSD: UInt64?, pendingMicroUSD: UInt64) -> String { formatPeriodLine("Today", spentMicroUSD, limitMicroUSD, pendingMicroUSD) }
    public static func formatMonthLine(spentMicroUSD: UInt64, limitMicroUSD: UInt64?, pendingMicroUSD: UInt64) -> String { formatPeriodLine("This month", spentMicroUSD, limitMicroUSD, pendingMicroUSD) }

    private static func formatPeriodLine(_ label: String, _ spent: UInt64, _ limit: UInt64?, _ pending: UInt64) -> String {
        let base = "\(label): \(ArcUSDC(microUnits: spent).formattedUSD)" + (limit.map { " of \(ArcUSDC(microUnits: $0).formattedUSD)" } ?? "")
        return pending > 0 ? "\(base) · \(ArcUSDC(microUnits: pending).formattedUSD) pending" : base
    }
}

/// Thread-safe actor enforcing deterministic budgets, atomic concurrent reservations,
/// chain-ID verification, idempotency, clock-rollback protection, and fail-closed quarantine.
public actor SpendLedger {
    private struct PersistedLedger: Codable {
        var receipts: [SpendReceipt], dailyCommittedMicroUSD: [String: UInt64]
        var dailyCommittedByAppMicroUSD: [String: UInt64]?, monthlyCommittedMicroUSD: [String: UInt64]?
        var monthlyCommittedByAppMicroUSD: [String: UInt64]?, highWaterTimestamp: Date?
    }

    private var receipts: [SpendReceipt] = [], dailyCommittedMicroUSD: [String: UInt64] = [:], dailyCommittedByAppMicroUSD: [String: UInt64] = [:]
    private var monthlyCommittedMicroUSD: [String: UInt64] = [:], monthlyCommittedByAppMicroUSD: [String: UInt64] = [:]
    private var corruptState: CorruptLedgerState?, highWaterTimestamp: Date?, lastPersistenceError: String?
    public func persistenceError() -> String? { lastPersistenceError }
    private let file: URL?, maxStoredReceipts: Int
    private static let maxTrackedDays = 14, maxTrackedMonths = 12, allowedClockSkewSeconds: TimeInterval = 300

    public init(file: URL? = nil, maxStoredReceipts: Int = 200) {
        self.file = file; self.maxStoredReceipts = maxStoredReceipts
        guard let file, FileManager.default.fileExists(atPath: file.path) else { return }
        let data: Data
        do { data = try Data(contentsOf: file) } catch {
            corruptState = CorruptLedgerState(quarantinedFile: nil, detectedAt: .now, reason: "unreadable file: \(error.localizedDescription)"); return
        }
        let decoded: PersistedLedger, isLegacy: Bool
        if let ledger = try? JSONDecoder().decode(PersistedLedger.self, from: data) { decoded = ledger; isLegacy = false }
        else if let legacy = try? JSONDecoder().decode([SpendReceipt].self, from: data) { decoded = PersistedLedger(receipts: legacy, dailyCommittedMicroUSD: [:]); isLegacy = true }
        else {
            corruptState = CorruptLedgerState(quarantinedFile: CorruptFileQuarantine.save(data, beside: file, deduplicate: false),
                                              detectedAt: .now, reason: "corrupt JSON ledger (\(data.count) bytes)")
            return
        }
        var promoted: [SpendReceipt] = []
        let loadedReceipts: [SpendReceipt] = decoded.receipts.map { item in
            var copy = item; if copy.status == .reserved { copy.status = .ambiguous; promoted.append(copy) }; return copy
        }
        self.receipts = loadedReceipts
        let daily = isLegacy ? Self.rebuildCommitted(from: loadedReceipts) { Self.dayKey(for: $0.timestamp) }
            : Self.addPromoted(promoted, to: decoded.dailyCommittedMicroUSD) { Self.dayKey(for: $0.timestamp) }
        let dailyByApp = decoded.dailyCommittedByAppMicroUSD.map { Self.addPromoted(promoted, to: $0) { r in r.appID.map { Self.appDayKey(for: r.timestamp, appID: $0) } } }
            ?? Self.rebuildCommitted(from: loadedReceipts) { r in r.appID.map { Self.appDayKey(for: r.timestamp, appID: $0) } }
        dailyCommittedMicroUSD = daily
        dailyCommittedByAppMicroUSD = dailyByApp
        monthlyCommittedMicroUSD = decoded.monthlyCommittedMicroUSD.map { Self.addPromoted(promoted, to: $0) { Self.monthKey(for: $0.timestamp) } }
            ?? Self.aggregateToMonth(daily, hasAppSuffix: false)
        monthlyCommittedByAppMicroUSD = decoded.monthlyCommittedByAppMicroUSD.map { Self.addPromoted(promoted, to: $0) { r in r.appID.map { Self.appMonthKey(for: r.timestamp, appID: $0) } } }
            ?? Self.aggregateToMonth(dailyByApp, hasAppSuffix: true)
        var hwm = decoded.highWaterTimestamp
        for r in self.receipts where hwm == nil || r.timestamp > hwm! { hwm = r.timestamp }
        if let latestDay = dailyCommittedMicroUSD.keys.max(), let dayStart = Self.dateFromDayKey(latestDay), hwm == nil || dayStart > hwm! { hwm = dayStart }
        highWaterTimestamp = hwm
    }

    public func authorize(
        _ quote: SpendQuote, policy: SpendPolicy, appDailyLimitMicroUSD: UInt64? = nil,
        appMonthlyLimitMicroUSD: UInt64? = nil, appPerCallLimitMicroUSD: UInt64? = nil, now: Date = .now
    ) -> SpendDecision {
        if quote.fundingKind == .walletPayment {
            guard let network = quote.network else { return .rejected(.networkNotAllowed(.base)) }
            let spec = PaymentNetwork.network(for: network)
            guard let actualChainID = quote.expectedChainID, actualChainID == spec.chainID else {
                return .rejected(.wrongChain(expected: spec.chainID, actual: quote.expectedChainID ?? 0, network: network))
            }
        }
        if let existing = receipts.first(where: { $0.idempotencyKey == quote.idempotencyKey }) {
            switch existing.status {
            case .settled: return .idempotentReplay(receipt: existing)
            case .reserved, .ambiguous: return .rejected(.duplicateInFlight(idempotencyKey: quote.idempotencyKey))
            case .released, .failed: break
            }
        }
        if let err = lastPersistenceError { return .rejected(.persistenceFailed(reason: err)) }
        let hasPerAppCap = quote.appID != nil && (appDailyLimitMicroUSD != nil || appMonthlyLimitMicroUSD != nil || appPerCallLimitMicroUSD != nil)
        if policy.enabled || hasPerAppCap {
            if let c = corruptState { return .rejected(.ledgerCorrupted(quarantinedPath: c.quarantinedFile?.lastPathComponent, reason: c.reason)) }
            if let hwm = highWaterTimestamp, hwm.timeIntervalSince(now) > Self.allowedClockSkewSeconds
                || Self.dayKey(for: now) < Self.dayKey(for: hwm) || Self.monthKey(for: now) < Self.monthKey(for: hwm) {
                return .rejected(.clockRollback(observed: now, highWaterMark: hwm))
            }
        }
        let effectiveNow = if let hwm = highWaterTimestamp, now < hwm { hwm } else { now }
        if policy.enabled {
            if quote.fundingKind == .walletPayment, !(quote.network.map(policy.allowedNetworks.contains) ?? false) { return .rejected(.networkNotAllowed(quote.network ?? .base)) }
            if !policy.allowedProviders.isEmpty, !policy.allowedProviders.contains(quote.provider.lowercased()) { return .rejected(.providerNotAllowed(quote.provider)) }
            if !policy.allowedRecipients.isEmpty {
                let target = quote.recipient?.lowercased() ?? ""
                guard !target.isEmpty, policy.allowedRecipients.contains(target) else { return .rejected(.recipientNotAllowed(quote.recipient ?? "(missing)")) }
            }
            guard quote.maxMicroUSD <= policy.perCallLimitMicroUSD else { return .rejected(.exceedsPerCallLimit(requested: quote.maxMicroUSD, limit: policy.perCallLimitMicroUSD)) }
            let (spent, reserved) = totalsToday(at: effectiveNow), rem = policy.dailyLimitMicroUSD.saturatingSub(spent.saturatingAdd(reserved))
            guard quote.maxMicroUSD <= rem else { return .rejected(.exceedsDailyLimit(requested: quote.maxMicroUSD, remaining: rem, limit: policy.dailyLimitMicroUSD)) }
            if let monthlyLimit = policy.monthlyLimitMicroUSD {
                let (mSpent, mReserved) = totalsThisMonth(at: effectiveNow), mRem = monthlyLimit.saturatingSub(mSpent.saturatingAdd(mReserved))
                guard quote.maxMicroUSD <= mRem else { return .rejected(.exceedsMonthlyLimit(requested: quote.maxMicroUSD, remaining: mRem, limit: monthlyLimit)) }
            }
        }
        if let appID = quote.appID {
            if let appPerCall = appPerCallLimitMicroUSD, quote.maxMicroUSD > appPerCall { return .rejected(.exceedsPerCallLimit(requested: quote.maxMicroUSD, limit: appPerCall)) }
            let summary = totals(for: appID, at: effectiveNow)
            if let appDaily = appDailyLimitMicroUSD { let rem = summary.remainingTodayMicroUSD(limit: appDaily); guard quote.maxMicroUSD <= rem else { return .rejected(.exceedsDailyLimit(requested: quote.maxMicroUSD, remaining: rem, limit: appDaily)) } }
            if let appMonthly = appMonthlyLimitMicroUSD { let rem = summary.remainingThisMonthMicroUSD(limit: appMonthly); guard quote.maxMicroUSD <= rem else { return .rejected(.exceedsMonthlyLimit(requested: quote.maxMicroUSD, remaining: rem, limit: appMonthly)) } }
        }
        let receipt = SpendReceipt(
            id: UUID(), idempotencyKey: quote.idempotencyKey, appID: quote.appID, timestamp: effectiveNow, service: quote.service, provider: quote.provider,
            recipient: quote.recipient, network: quote.fundingKind == .accountCredit ? nil : quote.network, chainID: quote.fundingKind == .accountCredit ? nil : quote.expectedChainID,
            asset: quote.asset, authorizedMaxMicroUSD: quote.maxMicroUSD, actualChargeMicroUSD: nil, networkFeeMicroUSD: nil, txHash: nil, status: .reserved,
            leavesThisMac: quote.leavesThisMac, fundingKind: quote.fundingKind, costSource: nil, diemCreditsMicroUSD: nil, usdCreditsMicroUSD: nil)
        let prevReceipts = receipts, prevHWM = highWaterTimestamp
        if highWaterTimestamp == nil || effectiveNow > highWaterTimestamp! { highWaterTimestamp = effectiveNow }
        receipts.insert(receipt, at: 0)
        do { try trimAndPersist() } catch {
            receipts = prevReceipts; highWaterTimestamp = prevHWM
            return .rejected(.persistenceFailed(reason: error.localizedDescription))
        }
        return .approved(reservationID: receipt.id)
    }

    public func settle(
        reservationID: UUID, actualMicroUSD: UInt64, networkFeeMicroUSD: UInt64? = nil, txHash: String? = nil,
        costSource: SpendCostSource? = nil, diemCreditsMicroUSD: UInt64? = nil, usdCreditsMicroUSD: UInt64? = nil
    ) {
        guard let i = receipts.firstIndex(where: { $0.id == reservationID }), receipts[i].status == .reserved else { return }
        receipts[i].actualChargeMicroUSD = actualMicroUSD; receipts[i].networkFeeMicroUSD = networkFeeMicroUSD; receipts[i].txHash = txHash
        receipts[i].costSource = costSource; receipts[i].diemCreditsMicroUSD = diemCreditsMicroUSD; receipts[i].usdCreditsMicroUSD = usdCreditsMicroUSD; receipts[i].status = .settled
        recordDailySpend(actualMicroUSD.saturatingAdd(networkFeeMicroUSD ?? 0), on: receipts[i].timestamp, appID: receipts[i].appID); persistMutation { try trimAndPersist() }
    }

    public func markAmbiguous(reservationID: UUID) {
        guard let i = receipts.firstIndex(where: { $0.id == reservationID }), receipts[i].status == .reserved else { return }
        receipts[i].status = .ambiguous; receipts[i].costSource = .unknown
        recordDailySpend(receipts[i].authorizedMaxMicroUSD, on: receipts[i].timestamp, appID: receipts[i].appID); persistMutation { try trimAndPersist() }
    }

    public func recordDirectUsage(
        idempotencyKey: String = UUID().uuidString, service: String, provider: String, fundingKind: SpendFundingKind,
        network: PaymentNetwork.ID? = nil, asset: String, computeMicroUSD: UInt64?, costSource: SpendCostSource,
        diemCreditsMicroUSD: UInt64? = nil, usdCreditsMicroUSD: UInt64? = nil, unresolved: Bool = false, leavesThisMac: String, now: Date = .now
    ) {
        guard corruptState == nil, !receipts.contains(where: { $0.idempotencyKey == idempotencyKey }) else { return }
        let effectiveNow = if let hwm = highWaterTimestamp, now < hwm { hwm } else { now }
        let chainID = fundingKind == .walletPayment ? network.map { PaymentNetwork.network(for: $0).chainID } : nil
        let receipt = SpendReceipt(
            id: UUID(), idempotencyKey: idempotencyKey, appID: nil, timestamp: effectiveNow, service: service, provider: provider, recipient: nil,
            network: fundingKind == .accountCredit ? nil : network, chainID: chainID, asset: asset, authorizedMaxMicroUSD: computeMicroUSD ?? 0,
            actualChargeMicroUSD: computeMicroUSD, networkFeeMicroUSD: nil, txHash: nil, status: (unresolved || costSource == .unknown) ? .ambiguous : .settled,
            leavesThisMac: leavesThisMac, fundingKind: fundingKind, costSource: costSource, diemCreditsMicroUSD: diemCreditsMicroUSD, usdCreditsMicroUSD: usdCreditsMicroUSD)
        if highWaterTimestamp == nil || effectiveNow > highWaterTimestamp! { highWaterTimestamp = effectiveNow }
        receipts.insert(receipt, at: 0)
        if let computeMicroUSD, computeMicroUSD > 0 { recordDailySpend(computeMicroUSD, on: effectiveNow, appID: nil) }
        persistMutation { try trimAndPersist() }
    }

    public func release(reservationID: UUID, failed: Bool = false) {
        guard let i = receipts.firstIndex(where: { $0.id == reservationID }), receipts[i].status == .reserved else { return }
        receipts[i].status = failed ? .failed : .released; persistMutation { try trimAndPersist() }
    }

    public func snapshot(now: Date = .now) -> SpendSnapshot {
        let (spent, reserved) = totalsToday(at: now), (mSpent, mReserved) = totalsThisMonth(at: now)
        return SpendSnapshot(spentTodayMicroUSD: spent, reservedMicroUSD: reserved, spentThisMonthMicroUSD: mSpent, reservedThisMonthMicroUSD: mReserved,
                             recentReceipts: Array(receipts.prefix(30)), appTotals: appTotals(at: now), corruption: corruptState)
    }

    public func allReceipts() -> [SpendReceipt] { receipts }

    @discardableResult
    public func acknowledgeAndResetCorruptLedger(carryForwardSpentTodayMicroUSD: UInt64 = 0, now: Date = .now) -> URL? {
        let backup = corruptState?.quarantinedFile
        corruptState = nil; lastPersistenceError = nil; receipts = []; dailyCommittedMicroUSD = [:]; dailyCommittedByAppMicroUSD = [:]
        monthlyCommittedMicroUSD = [:]; monthlyCommittedByAppMicroUSD = [:]; highWaterTimestamp = now
        if carryForwardSpentTodayMicroUSD > 0 { recordDailySpend(carryForwardSpentTodayMicroUSD, on: now, appID: nil) }
        persistMutation { try persist() }; return backup
    }

    public func clearHistory() { guard corruptState == nil else { return }; receipts.removeAll { $0.status != .reserved }; persistMutation { try persist() } }

    private func totalsToday(at now: Date) -> (UInt64, UInt64) {
        let start = Calendar.current.startOfDay(for: now)
        return (dailyCommittedMicroUSD[Self.dayKey(for: now)] ?? 0, receipts.reduce(0) { $1.status == .reserved && $1.timestamp >= start ? $0.saturatingAdd($1.authorizedMaxMicroUSD) : $0 })
    }

    private func totalsThisMonth(at now: Date) -> (UInt64, UInt64) {
        let key = Self.monthKey(for: now)
        return (monthlyCommittedMicroUSD[key] ?? 0, receipts.reduce(0) { $1.status == .reserved && Self.monthKey(for: $1.timestamp) == key ? $0.saturatingAdd($1.authorizedMaxMicroUSD) : $0 })
    }

    private func totals(for appID: UUID, at now: Date) -> AppSpendSummary {
        let monthKey = Self.monthKey(for: now), start = Calendar.current.startOfDay(for: now); var dRes: UInt64 = 0, mRes: UInt64 = 0
        for r in receipts where r.appID == appID && r.status == .reserved {
            if r.timestamp >= start { dRes = dRes.saturatingAdd(r.authorizedMaxMicroUSD) }
            if Self.monthKey(for: r.timestamp) == monthKey { mRes = mRes.saturatingAdd(r.authorizedMaxMicroUSD) }
        }
        return AppSpendSummary(spentTodayMicroUSD: dailyCommittedByAppMicroUSD[Self.appDayKey(for: now, appID: appID)] ?? 0, reservedMicroUSD: dRes,
                               spentThisMonthMicroUSD: monthlyCommittedByAppMicroUSD[Self.appMonthKey(for: now, appID: appID)] ?? 0, reservedThisMonthMicroUSD: mRes)
    }

    private func appTotals(at now: Date) -> [UUID: AppSpendSummary] {
        let daySpent = Self.extractByApp(from: dailyCommittedByAppMicroUSD, prefix: Self.dayKey(for: now) + "|"), monthKey = Self.monthKey(for: now)
        let monthSpent = Self.extractByApp(from: monthlyCommittedByAppMicroUSD, prefix: monthKey + "|"), start = Calendar.current.startOfDay(for: now)
        var dayRes: [UUID: UInt64] = [:], monthRes: [UUID: UInt64] = [:]
        for r in receipts where r.status == .reserved {
            guard let appID = r.appID else { continue }
            if r.timestamp >= start { dayRes[appID] = (dayRes[appID] ?? 0).saturatingAdd(r.authorizedMaxMicroUSD) }
            if Self.monthKey(for: r.timestamp) == monthKey { monthRes[appID] = (monthRes[appID] ?? 0).saturatingAdd(r.authorizedMaxMicroUSD) }
        }
        let ids = Set(daySpent.keys).union(dayRes.keys).union(monthSpent.keys).union(monthRes.keys)
        return Dictionary(uniqueKeysWithValues: ids.map { ($0, AppSpendSummary(spentTodayMicroUSD: daySpent[$0] ?? 0, reservedMicroUSD: dayRes[$0] ?? 0, spentThisMonthMicroUSD: monthSpent[$0] ?? 0, reservedThisMonthMicroUSD: monthRes[$0] ?? 0)) })
    }

    private func recordDailySpend(_ microUSD: UInt64, on date: Date, appID: UUID?) {
        let dKey = Self.dayKey(for: date), mKey = Self.monthKey(for: date)
        dailyCommittedMicroUSD[dKey] = (dailyCommittedMicroUSD[dKey] ?? 0).saturatingAdd(microUSD)
        monthlyCommittedMicroUSD[mKey] = (monthlyCommittedMicroUSD[mKey] ?? 0).saturatingAdd(microUSD)
        if let appID {
            let ad = Self.appDayKey(for: date, appID: appID), am = Self.appMonthKey(for: date, appID: appID)
            dailyCommittedByAppMicroUSD[ad] = (dailyCommittedByAppMicroUSD[ad] ?? 0).saturatingAdd(microUSD)
            monthlyCommittedByAppMicroUSD[am] = (monthlyCommittedByAppMicroUSD[am] ?? 0).saturatingAdd(microUSD)
        }
        Self.pruneBuckets(&dailyCommittedMicroUSD, appBuckets: &dailyCommittedByAppMicroUSD, maxCount: Self.maxTrackedDays)
        Self.pruneBuckets(&monthlyCommittedMicroUSD, appBuckets: &monthlyCommittedByAppMicroUSD, maxCount: Self.maxTrackedMonths)
    }

    private func persistMutation(_ body: () throws -> Void) {
        do { try body(); lastPersistenceError = nil } catch { lastPersistenceError = error.localizedDescription }
    }

    private func trimAndPersist() throws {
        while receipts.count > maxStoredReceipts, let i = receipts.lastIndex(where: { $0.status != .reserved }) { receipts.remove(at: i) }
        try persist()
    }

    private func persist() throws {
        guard corruptState == nil, let file else { return }
        try Places.makeOwnerOnly(file.deletingLastPathComponent())
        let payload = PersistedLedger(receipts: receipts, dailyCommittedMicroUSD: dailyCommittedMicroUSD, dailyCommittedByAppMicroUSD: dailyCommittedByAppMicroUSD,
                                      monthlyCommittedMicroUSD: monthlyCommittedMicroUSD, monthlyCommittedByAppMicroUSD: monthlyCommittedByAppMicroUSD, highWaterTimestamp: highWaterTimestamp)
        let data = try JSONEncoder().encode(payload)
        try Places.writeOwnerOnlyAtomically(data, to: file)
    }

    private static func addPromoted(_ list: [SpendReceipt], to dict: [String: UInt64], key: (SpendReceipt) -> String?) -> [String: UInt64] {
        var out = dict; for r in list { if let k = key(r) { out[k] = (out[k] ?? 0).saturatingAdd(r.authorizedMaxMicroUSD) } }; return out
    }

    private static func rebuildCommitted(from list: [SpendReceipt], key: (SpendReceipt) -> String?) -> [String: UInt64] {
        var out: [String: UInt64] = [:]
        for r in list {
            guard let k = key(r) else { continue }
            switch r.status {
            case .settled: out[k] = (out[k] ?? 0).saturatingAdd((r.actualChargeMicroUSD ?? r.authorizedMaxMicroUSD).saturatingAdd(r.networkFeeMicroUSD ?? 0))
            case .ambiguous: out[k] = (out[k] ?? 0).saturatingAdd(r.authorizedMaxMicroUSD)
            case .reserved, .released, .failed: break
            }
        }
        return out
    }

    private static func aggregateToMonth(_ daily: [String: UInt64], hasAppSuffix: Bool) -> [String: UInt64] {
        var out: [String: UInt64] = [:]
        for (k, amount) in daily {
            if hasAppSuffix {
                let p = k.split(separator: "|", maxSplits: 1); if p.count == 2, p[0].count >= 7 { let mk = "\(p[0].prefix(7))|\(p[1])"; out[mk] = (out[mk] ?? 0).saturatingAdd(amount) }
            } else if k.count >= 7 { let mk = String(k.prefix(7)); out[mk] = (out[mk] ?? 0).saturatingAdd(amount) }
        }
        return out
    }

    private static func extractByApp(from dict: [String: UInt64], prefix: String) -> [UUID: UInt64] {
        var out: [UUID: UInt64] = [:]
        for (k, amount) in dict where k.hasPrefix(prefix) { if let id = UUID(uuidString: String(k.dropFirst(prefix.count))) { out[id] = amount } }
        return out
    }

    private static func pruneBuckets(_ buckets: inout [String: UInt64], appBuckets: inout [String: UInt64], maxCount: Int) {
        guard buckets.count > maxCount else { return }
        let keep = Set(buckets.keys.sorted().suffix(maxCount))
        buckets = buckets.filter { keep.contains($0.key) }
        appBuckets = appBuckets.filter { $0.key.split(separator: "|").first.map { keep.contains(String($0)) } ?? false }
    }

    private static func dayKey(for date: Date) -> String { let c = Calendar.current.dateComponents([.year, .month, .day], from: date); return String(format: "%04d-%02d-%02d", c.year ?? 0, c.month ?? 0, c.day ?? 0) }
    private static func dateFromDayKey(_ key: String) -> Date? {
        let p = key.split(separator: "-"); guard p.count == 3, let y = Int(p[0]), let m = Int(p[1]), let d = Int(p[2]) else { return nil }
        return Calendar.current.date(from: DateComponents(year: y, month: m, day: d))
    }
    private static func monthKey(for date: Date) -> String { let c = Calendar.current.dateComponents([.year, .month], from: date); return String(format: "%04d-%02d", c.year ?? 0, c.month ?? 0) }
    private static func appDayKey(for date: Date, appID: UUID) -> String { "\(dayKey(for: date))|\(appID.uuidString)" }
    private static func appMonthKey(for date: Date, appID: UUID) -> String { "\(monthKey(for: date))|\(appID.uuidString)" }
}

extension UInt64 {
    func saturatingAdd(_ other: UInt64) -> UInt64 { let (sum, overflow) = addingReportingOverflow(other); return overflow ? .max : sum }
    func saturatingSub(_ other: UInt64) -> UInt64 { self > other ? self - other : 0 }
}
