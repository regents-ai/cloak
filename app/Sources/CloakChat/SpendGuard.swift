import CloakControl
import CloakFFI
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

public struct SpendQuote: Encodable, Equatable, Sendable {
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

    private enum CodingKeys: String, CodingKey {
        case id, idempotencyKey, appID, timestamp, service, provider, recipient, network, chainID, asset
        case authorizedMaxMicroUSD, actualChargeMicroUSD, networkFeeMicroUSD, txHash, status
        case leavesThisMac, leavesThisDevice, fundingKind, costSource, diemCreditsMicroUSD, usdCreditsMicroUSD
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(UUID.self, forKey: .id); idempotencyKey = try c.decode(String.self, forKey: .idempotencyKey)
        appID = try c.decodeIfPresent(UUID.self, forKey: .appID); timestamp = try c.decode(Date.self, forKey: .timestamp)
        service = try c.decode(String.self, forKey: .service); provider = try c.decode(String.self, forKey: .provider)
        recipient = try c.decodeIfPresent(String.self, forKey: .recipient); network = try c.decodeIfPresent(PaymentNetwork.ID.self, forKey: .network)
        chainID = try c.decodeIfPresent(UInt64.self, forKey: .chainID); asset = try c.decode(String.self, forKey: .asset)
        authorizedMaxMicroUSD = try c.decode(UInt64.self, forKey: .authorizedMaxMicroUSD)
        actualChargeMicroUSD = try c.decodeIfPresent(UInt64.self, forKey: .actualChargeMicroUSD)
        networkFeeMicroUSD = try c.decodeIfPresent(UInt64.self, forKey: .networkFeeMicroUSD)
        txHash = try c.decodeIfPresent(String.self, forKey: .txHash); status = try c.decode(Status.self, forKey: .status)
        leavesThisMac = try c.decodeIfPresent(String.self, forKey: .leavesThisMac) ?? (try c.decode(String.self, forKey: .leavesThisDevice))
        fundingKind = try c.decodeIfPresent(SpendFundingKind.self, forKey: .fundingKind); costSource = try c.decodeIfPresent(SpendCostSource.self, forKey: .costSource)
        diemCreditsMicroUSD = try c.decodeIfPresent(UInt64.self, forKey: .diemCreditsMicroUSD); usdCreditsMicroUSD = try c.decodeIfPresent(UInt64.self, forKey: .usdCreditsMicroUSD)
    }

    public func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id); try c.encode(idempotencyKey, forKey: .idempotencyKey); try c.encodeIfPresent(appID, forKey: .appID)
        try c.encode(timestamp, forKey: .timestamp); try c.encode(service, forKey: .service); try c.encode(provider, forKey: .provider)
        try c.encodeIfPresent(recipient, forKey: .recipient); try c.encodeIfPresent(network, forKey: .network); try c.encodeIfPresent(chainID, forKey: .chainID)
        try c.encode(asset, forKey: .asset); try c.encode(authorizedMaxMicroUSD, forKey: .authorizedMaxMicroUSD)
        try c.encodeIfPresent(actualChargeMicroUSD, forKey: .actualChargeMicroUSD); try c.encodeIfPresent(networkFeeMicroUSD, forKey: .networkFeeMicroUSD)
        try c.encodeIfPresent(txHash, forKey: .txHash); try c.encode(status, forKey: .status); try c.encode(leavesThisMac, forKey: .leavesThisMac)
        try c.encodeIfPresent(fundingKind, forKey: .fundingKind); try c.encodeIfPresent(costSource, forKey: .costSource)
        try c.encodeIfPresent(diemCreditsMicroUSD, forKey: .diemCreditsMicroUSD); try c.encodeIfPresent(usdCreditsMicroUSD, forKey: .usdCreditsMicroUSD)
    }

    public init(
        id: UUID, idempotencyKey: String, appID: UUID?, timestamp: Date, service: String, provider: String, recipient: String?,
        network: PaymentNetwork.ID?, chainID: UInt64?, asset: String, authorizedMaxMicroUSD: UInt64, actualChargeMicroUSD: UInt64?,
        networkFeeMicroUSD: UInt64?, txHash: String?, status: Status, leavesThisMac: String, fundingKind: SpendFundingKind? = nil,
        costSource: SpendCostSource? = nil, diemCreditsMicroUSD: UInt64? = nil, usdCreditsMicroUSD: UInt64? = nil
    ) {
        self.id = id; self.idempotencyKey = idempotencyKey; self.appID = appID; self.timestamp = timestamp; self.service = service
        self.provider = provider; self.recipient = recipient; self.network = network; self.chainID = chainID; self.asset = asset
        self.authorizedMaxMicroUSD = authorizedMaxMicroUSD; self.actualChargeMicroUSD = actualChargeMicroUSD
        self.networkFeeMicroUSD = networkFeeMicroUSD; self.txHash = txHash; self.status = status; self.leavesThisMac = leavesThisMac
        self.fundingKind = fundingKind; self.costSource = costSource; self.diemCreditsMicroUSD = diemCreditsMicroUSD; self.usdCreditsMicroUSD = usdCreditsMicroUSD
    }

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

public struct AppSpendSummary: Codable, Equatable, Sendable {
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

/// Thread-safe actor delegating deterministic spend budgets, idempotency, clock-rollback, and fail-closed quarantine to `cloak-core::spend_guard` via `CloakFFI`.
public actor SpendLedger {
    private struct OpenCfg: Encodable { let inMemory: Bool; let path: String?; let maxStoredReceipts: Int }
    private struct AuthReq: Encodable {
        let quote: SpendQuote; let policy: SpendPolicy
        let appDailyLimitMicroUsd, appMonthlyLimitMicroUsd, appPerCallLimitMicroUsd: UInt64?; let now: String
    }
    private struct AuthRes: Decodable {
        let kind: String; let reservationId: UUID?; let receipt: SpendReceipt?; let code, reason, detail, provider, recipient, idempotencyKey, quarantinedPath: String?
        let expected, actual, requested, remaining, limit: UInt64?; let network: PaymentNetwork.ID?; let observed, highWaterMark: Date?
    }
    private struct SettleReq: Encodable { let reservationId: UUID; let actualMicroUsd: UInt64; let networkFeeMicroUsd: UInt64?; let txHash: String?; let costSource: SpendCostSource?; let diemCreditsMicroUsd, usdCreditsMicroUsd: UInt64? }
    private struct DirectReq: Encodable {
        let idempotencyKey, service, provider: String; let fundingKind: SpendFundingKind; let network: PaymentNetwork.ID?
        let asset: String; let computeMicroUsd: UInt64?; let costSource: SpendCostSource; let diemCreditsMicroUsd, usdCreditsMicroUsd: UInt64?
        let unresolved: Bool; let leavesThisDevice, now: String
    }
    private struct SnapRes: Decodable {
        struct WireCorrupt: Decodable { let quarantinedFile: String?; let detectedAt: Date; let reason: String }
        let spentTodayMicroUSD, reservedMicroUSD, spentThisMonthMicroUSD, reservedThisMonthMicroUSD: UInt64
        let recentReceipts: [SpendReceipt]; let appTotals: [String: AppSpendSummary]; let corruption: WireCorrupt?; let quarantinedFullPath: String?
    }
    private struct AckRes: Decodable { let quarantinedBackup: String? }
    private struct ErrRes: Decodable { let error: String? }
    private struct OkRes: Decodable {}

    private let handle: CloakFFIHandle
    private static func iso(_ d: Date) -> String { Date.ISO8601FormatStyle(includingFractionalSeconds: true).format(d) }

    public init(file: URL? = nil, maxStoredReceipts: Int = 200) {
        handle = try! CloakFFIHandle(kind: "spend_ledger", config: OpenCfg(inMemory: file == nil, path: file?.path, maxStoredReceipts: maxStoredReceipts))
    }

    public func persistenceError() -> String? { (try? handle.call("persistence_error") as ErrRes)?.error }

    public func authorize(
        _ quote: SpendQuote, policy: SpendPolicy, appDailyLimitMicroUSD: UInt64? = nil,
        appMonthlyLimitMicroUSD: UInt64? = nil, appPerCallLimitMicroUSD: UInt64? = nil, now: Date = .now
    ) -> SpendDecision {
        guard let res: AuthRes = try? handle.call("authorize", params: AuthReq(
            quote: quote, policy: policy, appDailyLimitMicroUsd: appDailyLimitMicroUSD,
            appMonthlyLimitMicroUsd: appMonthlyLimitMicroUSD, appPerCallLimitMicroUsd: appPerCallLimitMicroUSD, now: Self.iso(now)))
        else { return .rejected(.persistenceFailed(reason: "FFI bridge failed")) }
        switch res.kind {
        case "approved": return res.reservationId.map { .approved(reservationID: $0) } ?? .rejected(.persistenceFailed(reason: "missing reservationId"))
        case "idempotentReplay": return res.receipt.map { .idempotentReplay(receipt: $0) } ?? .rejected(.persistenceFailed(reason: "missing receipt"))
        default:
            let rej: SpendRejection = switch res.code {
            case "wrongChain": .wrongChain(expected: res.expected ?? 0, actual: res.actual ?? 0, network: res.network ?? .base)
            case "networkNotAllowed": .networkNotAllowed(res.network ?? .base)
            case "providerNotAllowed": .providerNotAllowed(res.provider ?? "")
            case "recipientNotAllowed": .recipientNotAllowed(res.recipient ?? "(missing)")
            case "exceedsPerCallLimit": .exceedsPerCallLimit(requested: res.requested ?? 0, limit: res.limit ?? 0)
            case "exceedsDailyLimit": .exceedsDailyLimit(requested: res.requested ?? 0, remaining: res.remaining ?? 0, limit: res.limit ?? 0)
            case "exceedsMonthlyLimit": .exceedsMonthlyLimit(requested: res.requested ?? 0, remaining: res.remaining ?? 0, limit: res.limit ?? 0)
            case "duplicateInFlight": .duplicateInFlight(idempotencyKey: res.idempotencyKey ?? quote.idempotencyKey)
            case "ledgerCorrupted": .ledgerCorrupted(quarantinedPath: res.quarantinedPath, reason: res.detail ?? res.reason ?? "corrupt ledger")
            case "clockRollback": .clockRollback(observed: res.observed ?? now, highWaterMark: res.highWaterMark ?? now)
            default: .persistenceFailed(reason: res.detail ?? res.reason ?? "unknown spend error")
            }
            return .rejected(rej)
        }
    }

    public func settle(
        reservationID: UUID, actualMicroUSD: UInt64, networkFeeMicroUSD: UInt64? = nil, txHash: String? = nil,
        costSource: SpendCostSource? = nil, diemCreditsMicroUSD: UInt64? = nil, usdCreditsMicroUSD: UInt64? = nil
    ) {
        let _: OkRes? = try? handle.call("settle", params: SettleReq(
            reservationId: reservationID, actualMicroUsd: actualMicroUSD, networkFeeMicroUsd: networkFeeMicroUSD,
            txHash: txHash, costSource: costSource, diemCreditsMicroUsd: diemCreditsMicroUSD, usdCreditsMicroUsd: usdCreditsMicroUSD))
    }

    public func markAmbiguous(reservationID: UUID) {
        struct P: Encodable { let reservationId: UUID }
        let _: OkRes? = try? handle.call("mark_ambiguous", params: P(reservationId: reservationID))
    }

    public func recordDirectUsage(
        idempotencyKey: String = UUID().uuidString, service: String, provider: String, fundingKind: SpendFundingKind,
        network: PaymentNetwork.ID? = nil, asset: String, computeMicroUSD: UInt64?, costSource: SpendCostSource,
        diemCreditsMicroUSD: UInt64? = nil, usdCreditsMicroUSD: UInt64? = nil, unresolved: Bool = false, leavesThisMac: String, now: Date = .now
    ) {
        let _: OkRes? = try? handle.call("record_direct_usage", params: DirectReq(
            idempotencyKey: idempotencyKey, service: service, provider: provider, fundingKind: fundingKind, network: network,
            asset: asset, computeMicroUsd: computeMicroUSD, costSource: costSource, diemCreditsMicroUsd: diemCreditsMicroUSD,
            usdCreditsMicroUsd: usdCreditsMicroUSD, unresolved: unresolved, leavesThisDevice: leavesThisMac, now: Self.iso(now)))
    }

    public func release(reservationID: UUID, failed: Bool = false) {
        struct P: Encodable { let reservationId: UUID; let failed: Bool }
        let _: OkRes? = try? handle.call("release", params: P(reservationId: reservationID, failed: failed))
    }

    public func snapshot(now: Date = .now) -> SpendSnapshot {
        struct P: Encodable { let now: String }
        guard let r: SnapRes = try? handle.call("snapshot", params: P(now: Self.iso(now))) else { return .empty }
        let byApp = Dictionary(uniqueKeysWithValues: r.appTotals.compactMap { k, v in UUID(uuidString: k).map { ($0, v) } })
        let corr = r.corruption.map { CorruptLedgerState(quarantinedFile: r.quarantinedFullPath.map(URL.init(fileURLWithPath:)), detectedAt: $0.detectedAt, reason: $0.reason) }
        return SpendSnapshot(spentTodayMicroUSD: r.spentTodayMicroUSD, reservedMicroUSD: r.reservedMicroUSD,
                             spentThisMonthMicroUSD: r.spentThisMonthMicroUSD, reservedThisMonthMicroUSD: r.reservedThisMonthMicroUSD,
                             recentReceipts: r.recentReceipts, appTotals: byApp, corruption: corr)
    }

    public func allReceipts() -> [SpendReceipt] { (try? handle.call("all_receipts")) ?? [] }

    @discardableResult
    public func acknowledgeAndResetCorruptLedger(carryForwardSpentTodayMicroUSD: UInt64 = 0, now: Date = .now) -> URL? {
        struct P: Encodable { let carryForwardSpentTodayMicroUsd: UInt64; let now: String }
        return (try? handle.call("acknowledge_and_reset", params: P(carryForwardSpentTodayMicroUsd: carryForwardSpentTodayMicroUSD, now: Self.iso(now))) as AckRes)?.quarantinedBackup.map(URL.init(fileURLWithPath:))
    }

    public func clearHistory() { let _: OkRes? = try? handle.call("clear_history") }
}

extension UInt64 {
    func saturatingAdd(_ other: UInt64) -> UInt64 { let (sum, overflow) = addingReportingOverflow(other); return overflow ? .max : sum }
    func saturatingSub(_ other: UInt64) -> UInt64 { self > other ? self - other : 0 }
}
