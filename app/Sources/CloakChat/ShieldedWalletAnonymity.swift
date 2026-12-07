#if CLOAK_SHIELDED_WALLET_DEV || DEBUG
import Foundation

// MARK: - Pool Anonymity Snapshot (`cloak-wallet` JSON-RPC: `pool_stats`)

/// One observed denomination bucket in a shielded pool over a rolling window.
///
/// Counts represent on-chain deposit and exit events—never unique people or
/// distinct depositors.
public struct PoolBucketStat: Codable, Hashable, Sendable, Identifiable {
    public let tokenSymbol: String
    /// Exact decimal amount string (POSIX `.` separator, e.g. `"100"`, `"0.1"`).
    public let bucketAmountDecimal: String
    public let depositCount: Int
    public let exitCount: Int
    public let windowDays: Int

    public init(
        tokenSymbol: String,
        bucketAmountDecimal: String,
        depositCount: Int,
        exitCount: Int,
        windowDays: Int
    ) {
        self.tokenSymbol = tokenSymbol
        self.bucketAmountDecimal = bucketAmountDecimal
        self.depositCount = depositCount
        self.exitCount = exitCount
        self.windowDays = windowDays
    }

    public var id: String {
        let normalizedAmount = Self.canonicalDecimalKey(bucketAmountDecimal)
        return "\(tokenSymbol.uppercased()):\(normalizedAmount):\(windowDays)"
    }

    /// Exact parsed decimal value using POSIX rules (never binary floating point).
    public var parsedAmount: Decimal? {
        ShieldedDecimalParser.parsePOSIX(bucketAmountDecimal)
    }

    /// Combined observed deposit and exit events in the bucket window.
    public var totalEventCount: Int {
        max(0, depositCount) + max(0, exitCount)
    }

    /// Display label such as `"100 USDC"` or `"0.1 ETH"`.
    public var formattedAmountLabel: String {
        "\(ShieldedDecimalParser.formattedDisplay(bucketAmountDecimal)) \(tokenSymbol)"
    }

    static func canonicalDecimalKey(_ raw: String) -> String {
        guard let dec = ShieldedDecimalParser.parsePOSIX(raw) else {
            return raw.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return NSDecimalNumber(decimal: dec).stringValue
    }
}

/// Snapshot returned by `cloak-wallet` JSON-RPC `pool_stats`.
///
/// Carries an explicit freshness cutoff (`staleAfterSeconds`) and an honest
/// disclaimer explaining that event counts are not distinct depositors.
public struct PoolAnonymitySnapshot: Codable, Hashable, Sendable {
    public static let defaultHonestDisclaimer =
        "Event counts measure deposits and withdrawals in the window—not distinct depositors. One participant can create multiple events, and real privacy also depends on timing, gas funding, and surrounding traffic."

    /// Guard against clocks skewed far behind the snapshot timestamp.
    public static let maxFutureClockSkewSeconds: Int64 = 300

    public let chainId: UInt64
    public let asOfUnix: Int64
    public let staleAfterSeconds: Int
    public let buckets: [PoolBucketStat]
    /// Explicitly `false`: on-chain event counts cannot prove distinct depositors.
    public let isDistinctDepositorEstimate: Bool
    public let disclaimer: String

    enum CodingKeys: String, CodingKey {
        case chainId
        case asOfUnix
        case staleAfterSeconds
        case buckets
        case isDistinctDepositorEstimate
        case disclaimer
    }

    public init(
        chainId: UInt64,
        asOfUnix: Int64,
        staleAfterSeconds: Int,
        buckets: [PoolBucketStat],
        isDistinctDepositorEstimate: Bool = false,
        disclaimer: String = PoolAnonymitySnapshot.defaultHonestDisclaimer
    ) {
        self.chainId = chainId
        self.asOfUnix = asOfUnix
        self.staleAfterSeconds = staleAfterSeconds
        self.buckets = buckets
        self.isDistinctDepositorEstimate = isDistinctDepositorEstimate
        self.disclaimer = disclaimer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? Self.defaultHonestDisclaimer
            : disclaimer
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.chainId = try container.decode(UInt64.self, forKey: .chainId)
        self.asOfUnix = try container.decode(Int64.self, forKey: .asOfUnix)
        self.staleAfterSeconds = try container.decode(Int.self, forKey: .staleAfterSeconds)
        self.buckets = try container.decode([PoolBucketStat].self, forKey: .buckets)
        self.isDistinctDepositorEstimate =
            try container.decodeIfPresent(Bool.self, forKey: .isDistinctDepositorEstimate) ?? false
        let rawDisclaimer = try container.decodeIfPresent(String.self, forKey: .disclaimer) ?? ""
        self.disclaimer = rawDisclaimer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? Self.defaultHonestDisclaimer
            : rawDisclaimer
    }

    /// Decodes a `pool_stats` JSON payload in either `camelCase` or `snake_case`.
    public static func decodeRPC(_ data: Data) throws -> PoolAnonymitySnapshot {
        try ShieldedWalletPhase2Codec.decoder().decode(PoolAnonymitySnapshot.self, from: data)
    }

    /// Seconds elapsed since `asOfUnix` (clamped at zero).
    public func ageSeconds(nowUnix: Int64) -> Int64 {
        max(0, nowUnix - asOfUnix)
    }

    /// True when `asOfUnix` lies abnormally far ahead of this Mac's clock.
    public func isAheadOfClock(nowUnix: Int64) -> Bool {
        asOfUnix > 0 && (asOfUnix - nowUnix) > Self.maxFutureClockSkewSeconds
    }

    /// True when the snapshot is older than `staleAfterSeconds`, has a non-positive
    /// cutoff/timestamp, or lies abnormally far in the future.
    public func isStale(nowUnix: Int64) -> Bool {
        guard asOfUnix > 0, staleAfterSeconds > 0 else { return true }
        if isAheadOfClock(nowUnix: nowUnix) { return true }
        return (nowUnix - asOfUnix) > Int64(staleAfterSeconds)
    }

    /// Distinct token symbols present in this snapshot, preserving stable display order
    /// (highest total event count first, then alphabetical).
    public var availableTokenSymbols: [String] {
        var totalsBySymbol: [String: (display: String, count: Int)] = [:]
        for bucket in buckets {
            let key = bucket.tokenSymbol.uppercased()
            let existing = totalsBySymbol[key]
            totalsBySymbol[key] = (
                display: existing?.display ?? bucket.tokenSymbol,
                count: (existing?.count ?? 0) + bucket.totalEventCount
            )
        }
        return totalsBySymbol.values
            .sorted { lhs, rhs in
                if lhs.count != rhs.count { return lhs.count > rhs.count }
                return lhs.display.localizedStandardCompare(rhs.display) == .orderedAscending
            }
            .map(\.display)
    }

    /// Buckets for a given token symbol, sorted by highest activity count first then ascending amount.
    public func buckets(forTokenSymbol symbol: String) -> [PoolBucketStat] {
        let target = symbol.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
        return buckets
            .filter { $0.tokenSymbol.uppercased() == target }
            .sorted { lhs, rhs in
                if lhs.totalEventCount != rhs.totalEventCount {
                    return lhs.totalEventCount > rhs.totalEventCount
                }
                let la = lhs.parsedAmount ?? 0
                let ra = rhs.parsedAmount ?? 0
                if la != ra { return la < ra }
                return lhs.bucketAmountDecimal < rhs.bucketAmountDecimal
            }
    }

    /// Maximum single-bucket event count for a token (used for proportional bar scaling).
    public func maxBucketEventCount(forTokenSymbol symbol: String) -> Int {
        buckets(forTokenSymbol: symbol).map(\.totalEventCount).max() ?? 0
    }

    /// Finds the nearest common bucket meeting `minimumEventCount` for `amount`.
    /// Uses multiplicative ratio distance so `85` prefers `100` over `10`, and `15` prefers `10` over `100`.
    public func nearestCommonBucket(
        forTokenSymbol symbol: String,
        amount: Decimal,
        action: ShieldedActionKind,
        minimumEventCount: Int
    ) -> PoolBucketStat? {
        guard amount > 0 else { return nil }
        let candidates = buckets(forTokenSymbol: symbol).filter { bucket in
            guard let parsed = bucket.parsedAmount, parsed > 0 else { return false }
            let relevantCount = switch action {
            case .shield: bucket.depositCount
            case .unshield, .privateAiFund: max(bucket.depositCount, bucket.exitCount)
            case .privateTransfer: bucket.totalEventCount
            }
            return relevantCount >= minimumEventCount
        }
        guard !candidates.isEmpty else { return nil }

        let targetDouble = NSDecimalNumber(decimal: amount).doubleValue
        return candidates.min { lhs, rhs in
            let lVal = NSDecimalNumber(decimal: lhs.parsedAmount ?? 1).doubleValue
            let rVal = NSDecimalNumber(decimal: rhs.parsedAmount ?? 1).doubleValue
            let lDist = abs(log(lVal) - log(targetDouble))
            let rDist = abs(log(rVal) - log(targetDouble))
            if abs(lDist - rDist) > 1e-9 { return lDist < rDist }
            return lhs.totalEventCount > rhs.totalEventCount
        }
    }

    /// Smallest common bucket meeting `minimumEventCount` (useful for dust recovery suggestions).
    public func smallestCommonBucket(
        forTokenSymbol symbol: String,
        action: ShieldedActionKind,
        minimumEventCount: Int
    ) -> PoolBucketStat? {
        buckets(forTokenSymbol: symbol)
            .filter { bucket in
                guard let parsed = bucket.parsedAmount, parsed > 0 else { return false }
                let relevantCount = switch action {
                case .shield: bucket.depositCount
                case .unshield, .privateAiFund: max(bucket.depositCount, bucket.exitCount)
                case .privateTransfer: bucket.totalEventCount
                }
                return relevantCount >= minimumEventCount
            }
            .min { ($0.parsedAmount ?? 0) < ($1.parsedAmount ?? 0) }
    }
}

// MARK: - Inline Non-Blocking Privacy Hints

/// Severity tier for a non-blocking privacy hint.
public enum PrivacyHintSeverity: String, Codable, Hashable, Sendable, Comparable {
    case caution
    case info

    private var sortOrder: Int {
        switch self {
        case .caution: 0
        case .info: 1
        }
    }

    public static func < (lhs: Self, rhs: Self) -> Bool {
        lhs.sortOrder < rhs.sortOrder
    }
}

/// Typed reason code for deterministic privacy hints and test assertions.
public enum PrivacyHintCode: String, Codable, Hashable, Sendable {
    case uniqueAmount
    case dustAmount
    case roundTripTiming
    case splitBatchOrChange
    case clearnetDegradedTransport
    case stalePoolStats

    var canonicalOrder: Int {
        switch self {
        case .clearnetDegradedTransport: 0
        case .roundTripTiming: 1
        case .dustAmount: 2
        case .uniqueAmount: 3
        case .splitBatchOrChange: 4
        case .stalePoolStats: 5
        }
    }
}

/// Non-blocking advisory hint rendered inline on Shield / Send / Withdraw sheets.
public struct PrivacyHint: Codable, Hashable, Sendable, Identifiable {
    public let severity: PrivacyHintSeverity
    public let code: PrivacyHintCode
    public let title: String
    public let detail: String
    /// Optional common denomination amount the user can click to prefill.
    public let suggestedBucketAmount: String?

    public init(
        severity: PrivacyHintSeverity,
        code: PrivacyHintCode,
        title: String,
        detail: String,
        suggestedBucketAmount: String? = nil
    ) {
        self.severity = severity
        self.code = code
        self.title = title
        self.detail = detail
        self.suggestedBucketAmount = suggestedBucketAmount
    }

    public var id: String {
        if let suggestedBucketAmount {
            return "\(code.rawValue):\(suggestedBucketAmount)"
        }
        return code.rawValue
    }
}

/// Transport privacy posture for the wallet session.
public struct ShieldedTransportPosture: Hashable, Sendable {
    public let viaTor: Bool
    public let label: String

    public init(viaTor: Bool, label: String) {
        self.viaTor = viaTor
        self.label = label
    }

    public static let tor = Self(viaTor: true, label: "Tor")
    public static let directClearnet = Self(viaTor: false, label: "Direct HTTPS (clearnet)")
}

/// Inputs to `ShieldedPrivacyHintEngine.evaluate(_:)`.
public struct ShieldedHintContext: Sendable {
    public let action: ShieldedActionKind
    public let tokenSymbol: String
    public let amountDecimal: String
    public let poolSnapshot: PoolAnonymitySnapshot?
    public let recentActivity: [ShieldedActivityEntry]
    public let spendableNotes: [ShieldedNoteRecord]
    public let transport: ShieldedTransportPosture
    public let plannedRecipientCount: Int
    public let nowUnix: Int64

    public init(
        action: ShieldedActionKind,
        tokenSymbol: String,
        amountDecimal: String,
        poolSnapshot: PoolAnonymitySnapshot? = nil,
        recentActivity: [ShieldedActivityEntry] = [],
        spendableNotes: [ShieldedNoteRecord] = [],
        transport: ShieldedTransportPosture = .tor,
        plannedRecipientCount: Int = 1,
        nowUnix: Int64 = Int64(Date().timeIntervalSince1970)
    ) {
        self.action = action
        self.tokenSymbol = tokenSymbol
        self.amountDecimal = amountDecimal
        self.poolSnapshot = poolSnapshot
        self.recentActivity = recentActivity
        self.spendableNotes = spendableNotes
        self.transport = transport
        self.plannedRecipientCount = max(1, plannedRecipientCount)
        self.nowUnix = nowUnix
    }
}

/// Pure, deterministic engine producing non-blocking inline privacy hints.
///
/// Design invariants:
/// - Never blocks a transaction; hints are strictly advisory.
/// - Suppresses all pool-bucket and dust-bucket advice whenever `poolSnapshot`
///   is missing or stale beyond `staleAfterSeconds`.
/// - Never claims event counts equal distinct depositors.
public enum ShieldedPrivacyHintEngine {
    public struct Thresholds: Sendable {
        /// Minimum observed events for a bucket to count as common.
        public let minimumPopularBucketEvents: Int
        /// Relative tolerance around a bucket amount (0.5% covers 0.25% protocol fee drift).
        public let bucketMatchToleranceRatio: Decimal
        /// Window in seconds where shielding then unshielding a similar amount is flagged.
        public let roundTripWindowSeconds: Int64
        /// Relative tolerance for treating an unshield as similar-sized to a recent shield.
        public let roundTripSimilarityRatio: Decimal
        /// Known dust floors per token symbol when comparing tiny amounts.
        public let dustFloors: [String: Decimal]

        public init(
            minimumPopularBucketEvents: Int = 5,
            bucketMatchToleranceRatio: Decimal = Decimal(string: "0.005")!,
            roundTripWindowSeconds: Int64 = 24 * 3600,
            roundTripSimilarityRatio: Decimal = Decimal(string: "0.10")!,
            dustFloors: [String: Decimal] = [
                "USDC": Decimal(5),
                "USDT": Decimal(5),
                "DAI": Decimal(5),
                "ETH": Decimal(string: "0.005")!,
                "WETH": Decimal(string: "0.005")!,
            ]
        ) {
            self.minimumPopularBucketEvents = minimumPopularBucketEvents
            self.bucketMatchToleranceRatio = bucketMatchToleranceRatio
            self.roundTripWindowSeconds = roundTripWindowSeconds
            self.roundTripSimilarityRatio = roundTripSimilarityRatio
            self.dustFloors = dustFloors
        }

        public static let standard = Self()
    }

    public static func evaluate(
        _ context: ShieldedHintContext,
        thresholds: Thresholds = .standard
    ) -> [PrivacyHint] {
        var hints: [PrivacyHint] = []
        let symbolUpper = context.tokenSymbol.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
        let parsedAmount = ShieldedDecimalParser.parsePOSIX(context.amountDecimal)

        // 1. Clearnet / non-Tor transport warning (always applies regardless of pool snapshot).
        if !context.transport.viaTor {
            hints.append(
                PrivacyHint(
                    severity: .caution,
                    code: .clearnetDegradedTransport,
                    title: "Direct connection without Tor",
                    detail: "This wallet session is using \(context.transport.label). The node or broadcaster can see this Mac’s IP address alongside the request timing."
                )
            )
        }

        // 2. Round-trip timing correlation on unshield / public exit.
        if let amount = parsedAmount, amount > 0,
           context.action == .unshield || context.action == .privateAiFund
        {
            if let correlatedShield = findCorrelatedRecentShield(
                amount: amount,
                symbolUpper: symbolUpper,
                recentActivity: context.recentActivity,
                nowUnix: context.nowUnix,
                thresholds: thresholds
            ) {
                let elapsed = formatElapsedDuration(max(0, context.nowUnix - correlatedShield.timestampUnix))
                hints.append(
                    PrivacyHint(
                        severity: .caution,
                        code: .roundTripTiming,
                        title: "Similar deposit was \(elapsed) ago",
                        detail: "Withdrawing a similar \(context.tokenSymbol) amount shortly after shielding (\(ShieldedDecimalParser.formattedDisplay(correlatedShield.amountDecimal)) \(correlatedShield.tokenSymbol)) makes deposit-to-withdrawal timing easier to link."
                    )
                )
            }
        }

        // 3. Split-batch or note-consolidation / dust-change hints.
        if context.plannedRecipientCount > 1 {
            hints.append(
                PrivacyHint(
                    severity: .caution,
                    code: .splitBatchOrChange,
                    title: "Split across \(context.plannedRecipientCount) recipients in one batch",
                    detail: "Sending to multiple recipients in the same transaction links those outputs together on-chain. Separate transactions spaced apart reduce linkability."
                )
            )
        } else if let amount = parsedAmount, amount > 0, context.action != .shield {
            if let noteHint = evaluateNoteSelectionHint(
                amount: amount,
                symbolUpper: symbolUpper,
                tokenSymbol: context.tokenSymbol,
                action: context.action,
                spendableNotes: context.spendableNotes,
                thresholds: thresholds
            ) {
                hints.append(noteHint)
            }
        }

        // 4. Pool denomination & dust advice (strictly suppressed when snapshot is missing or stale).
        if context.action == .shield || context.action == .unshield,
           let snapshot = context.poolSnapshot
        {
            if snapshot.isStale(nowUnix: context.nowUnix) {
                hints.append(
                    PrivacyHint(
                        severity: .info,
                        code: .stalePoolStats,
                        title: "Pool statistics are out of date",
                        detail: "Common amount guidance is paused because pool stats are older than their freshness limit. Refresh pool stats before relying on denomination counts."
                    )
                )
            } else if let amount = parsedAmount, amount > 0 {
                if let bucketHint = evaluateFreshBucketHint(
                    amount: amount,
                    symbolUpper: symbolUpper,
                    tokenSymbol: context.tokenSymbol,
                    action: context.action,
                    snapshot: snapshot,
                    thresholds: thresholds
                ) {
                    hints.append(bucketHint)
                }
            }
        }

        return hints.sorted { lhs, rhs in
            if lhs.severity != rhs.severity { return lhs.severity < rhs.severity }
            return lhs.code.canonicalOrder < rhs.code.canonicalOrder
        }
    }

    // MARK: - Helpers

    private static func findCorrelatedRecentShield(
        amount: Decimal,
        symbolUpper: String,
        recentActivity: [ShieldedActivityEntry],
        nowUnix: Int64,
        thresholds: Thresholds
    ) -> ShieldedActivityEntry? {
        recentActivity
            .filter { entry in
                entry.kind == .shield
                    && entry.status != .failed
                    && entry.tokenSymbol.uppercased() == symbolUpper
            }
            .filter { entry in
                let elapsed = nowUnix - entry.timestampUnix
                guard elapsed >= 0, elapsed <= thresholds.roundTripWindowSeconds else { return false }
                guard let priorAmount = ShieldedDecimalParser.parsePOSIX(entry.amountDecimal), priorAmount > 0 else {
                    return false
                }
                let diff = absDecimal(amount - priorAmount)
                return diff <= priorAmount * thresholds.roundTripSimilarityRatio
            }
            .max { $0.timestampUnix < $1.timestampUnix }
    }

    private static func evaluateNoteSelectionHint(
        amount: Decimal,
        symbolUpper: String,
        tokenSymbol: String,
        action: ShieldedActionKind,
        spendableNotes: [ShieldedNoteRecord],
        thresholds: Thresholds
    ) -> PrivacyHint? {
        let matchingNotes: [Decimal] = spendableNotes
            .filter { $0.lockReason.isSpendable && $0.tokenSymbol.uppercased() == symbolUpper }
            .compactMap { ShieldedDecimalParser.parsePOSIX($0.amountDecimal) }
            .filter { $0 > 0 }
            .sorted(by: >)

        guard !matchingNotes.isEmpty else { return nil }

        // Exact (or fee-close) single-note match needs no consolidation or change output.
        let hasCleanSingleNote = matchingNotes.contains { noteAmount in
            absDecimal(noteAmount - amount) <= noteAmount * thresholds.bucketMatchToleranceRatio
        }
        if hasCleanSingleNote { return nil }

        // Check whether a single spendable note can cover the spend.
        if let smallestCoveringNote = matchingNotes.reversed().first(where: { $0 > amount }) {
            let change = smallestCoveringNote - amount
            let dustFloor = thresholds.dustFloors[symbolUpper] ?? Decimal(string: "0.01")!
            if change > 0, change < dustFloor {
                let changeDisplay = ShieldedDecimalParser.formattedDisplay(NSDecimalNumber(decimal: change).stringValue)
                return PrivacyHint(
                    severity: .info,
                    code: .splitBatchOrChange,
                    title: "Leaves a small change note",
                    detail: "Spending from a larger note leaves about \(changeDisplay) \(tokenSymbol) in change. Small change notes can be uneconomical to spend later or require combining with another note."
                )
            }
            return nil
        }

        // Amount exceeds any single note: greedy count of notes needed to cover it.
        var accumulated = Decimal(0)
        var notesUsed = 0
        for noteAmount in matchingNotes {
            accumulated += noteAmount
            notesUsed += 1
            if accumulated >= amount { break }
        }
        guard notesUsed >= 2, accumulated >= amount else { return nil }

        let severity: PrivacyHintSeverity = action == .unshield ? .caution : .info
        return PrivacyHint(
            severity: severity,
            code: .splitBatchOrChange,
            title: "Combines \(notesUsed) shielded notes",
            detail: "This amount draws from \(notesUsed) separate notes in one transaction, which links those notes as belonging to the same wallet and creates a change output if anything remains."
        )
    }

    private static func evaluateFreshBucketHint(
        amount: Decimal,
        symbolUpper: String,
        tokenSymbol: String,
        action: ShieldedActionKind,
        snapshot: PoolAnonymitySnapshot,
        thresholds: Thresholds
    ) -> PrivacyHint? {
        let tokenBuckets = snapshot.buckets(forTokenSymbol: symbolUpper)
        guard !tokenBuckets.isEmpty else { return nil }

        let popularBuckets = tokenBuckets.filter { bucket in
            let relevantCount = action == .shield ? bucket.depositCount : max(bucket.depositCount, bucket.exitCount)
            return relevantCount >= thresholds.minimumPopularBucketEvents
        }
        let smallestPopular = snapshot.smallestCommonBucket(
            forTokenSymbol: symbolUpper,
            action: action,
            minimumEventCount: thresholds.minimumPopularBucketEvents
        )

        // Dust check first.
        let configuredDustFloor = thresholds.dustFloors[symbolUpper]
        let relativeDustFloor: Decimal? = smallestPopular?.parsedAmount.map { $0 * Decimal(string: "0.10")! }
        let effectiveDustFloor: Decimal? = switch (configuredDustFloor, relativeDustFloor) {
        case let (.some(a), .some(b)): max(a, b)
        case let (.some(a), .none): a
        case let (.none, .some(b)): b
        case (.none, .none): nil
        }

        if let dustFloor = effectiveDustFloor, amount < dustFloor {
            let suggestion = smallestPopular?.bucketAmountDecimal
            let suggestionNote = suggestion.map {
                " The smallest active bucket in this window is \(ShieldedDecimalParser.formattedDisplay($0)) \(tokenSymbol)."
            } ?? ""
            return PrivacyHint(
                severity: .caution,
                code: .dustAmount,
                title: "Very small amount stands out",
                detail: "Small \(tokenSymbol) amounts rarely blend with common pool activity and lose a higher share to protocol and network fees.\(suggestionNote)",
                suggestedBucketAmount: suggestion
            )
        }

        // Exact or fee-tolerant match against a popular bucket -> no unique-amount hint.
        let matchesPopularBucket = popularBuckets.contains { bucket in
            guard let bucketVal = bucket.parsedAmount, bucketVal > 0 else { return false }
            let diff = absDecimal(amount - bucketVal)
            return diff <= bucketVal * thresholds.bucketMatchToleranceRatio
        }
        if matchesPopularBucket { return nil }

        let nearest = snapshot.nearestCommonBucket(
            forTokenSymbol: symbolUpper,
            amount: amount,
            action: action,
            minimumEventCount: thresholds.minimumPopularBucketEvents
        )
        let detail: String
        if let nearest {
            let count = action == .shield ? nearest.depositCount : max(nearest.depositCount, nearest.exitCount)
            let dayWord = nearest.windowDays == 1 ? "day" : "days"
            let actionWord = if action == .shield {
                count == 1 ? "deposit" : "deposits"
            } else {
                count == 1 ? "withdrawal" : "withdrawals"
            }
            detail = "This exact \(tokenSymbol) amount is uncommon in the last \(nearest.windowDays) \(dayWord). A rounded amount like \(nearest.formattedAmountLabel) saw \(count) \(actionWord) (events, not distinct depositors)."
        } else {
            detail = "This exact \(tokenSymbol) amount does not match a common pool denomination in the current window, which can make on-chain matching easier."
        }

        return PrivacyHint(
            severity: .caution,
            code: .uniqueAmount,
            title: "Uncommon amount",
            detail: detail,
            suggestedBucketAmount: nearest?.bucketAmountDecimal
        )
    }

    private static func absDecimal(_ value: Decimal) -> Decimal {
        value < 0 ? -value : value
    }

    private static func formatElapsedDuration(_ seconds: Int64) -> String {
        if seconds < 60 { return "less than a minute" }
        let minutes = seconds / 60
        if minutes < 60 { return "\(minutes)m" }
        let hours = minutes / 60
        let remMinutes = minutes % 60
        if remMinutes == 0 { return "\(hours)h" }
        return "\(hours)h \(remMinutes)m"
    }
}

// MARK: - Shared Exact Decimal & Codec Helpers

/// Deterministic POSIX decimal parser & formatter (no binary `Double` money math).
public enum ShieldedDecimalParser {
    private static let posixLocale = Locale(identifier: "en_US_POSIX")

    /// Parses a decimal string strictly under POSIX rules (`"."` separator, digits only).
    public static func parsePOSIX(_ raw: String) -> Decimal? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        // Reject scientific notation, whitespace, or grouping commas to avoid ambiguous input.
        var seenDot = false
        for (idx, scalar) in trimmed.unicodeScalars.enumerated() {
            if idx == 0, scalar == "-" { continue }
            if scalar == "." {
                if seenDot { return nil }
                seenDot = true
                continue
            }
            guard scalar.value >= 48 && scalar.value <= 57 else { return nil }
        }
        guard let decimal = Decimal(string: trimmed, locale: posixLocale), !decimal.isNaN else {
            return nil
        }
        return decimal
    }

    /// Parses a strictly positive (`> 0`) user-entered amount string, stripping benign
    /// grouping commas and rejecting negative, zero, non-numeric, or overlong strings.
    public static func parsePositiveAmount(_ raw: String) -> Decimal? {
        let cleaned = raw
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: ",", with: "")
        guard !cleaned.isEmpty, cleaned.count <= 64, !cleaned.hasPrefix("-") else { return nil }
        guard let value = parsePOSIX(cleaned), value > 0 else { return nil }
        return value
    }

    /// Formats a POSIX decimal string cleanly with grouping separators and trimmed trailing zeros.
    /// Positive dust below the display precision renders `"<0.000001"` (or `"<0.01"` for 2 places)
    /// instead of silently rounding to `"0"`, and tiny negative values never render `"−0"`.
    public static func formattedDisplay(_ raw: String, maxFractionDigits: Int = 6) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let parsed = parsePOSIX(trimmed) else { return trimmed }

        let places = max(0, maxFractionDigits)
        let isNegative = trimmed.hasPrefix("-")
        let unsigned = isNegative ? String(trimmed.dropFirst()) : trimmed
        let parts = unsigned.split(separator: ".", maxSplits: 1, omittingEmptySubsequences: false)
        let rawWhole = parts.first.map(String.init) ?? "0"
        let wholeClean = String(rawWhole.drop(while: { $0 == "0" }))
        let whole = wholeClean.isEmpty ? "0" : wholeClean

        var fraction = parts.count > 1 ? String(parts[1].prefix(places)) : ""
        while fraction.last == "0" { fraction.removeLast() }

        let displaysZero = whole == "0" && fraction.isEmpty
        if displaysZero {
            if parsed > 0 {
                if places == 0 { return "<1" }
                return "<0.\(String(repeating: "0", count: places - 1))1"
            }
            return "0"
        }

        let groupedWhole = groupDigits(whole)
        let prefix = isNegative ? "−" : ""
        return fraction.isEmpty ? "\(prefix)\(groupedWhole)" : "\(prefix)\(groupedWhole).\(fraction)"
    }

    private static func groupDigits(_ digits: String) -> String {
        var groups: [Substring] = []
        var end = digits.endIndex
        while end > digits.startIndex {
            let start = digits.index(end, offsetBy: -3, limitedBy: digits.startIndex) ?? digits.startIndex
            groups.insert(digits[start..<end], at: 0)
            end = start
        }
        return groups.joined(separator: ",")
    }
}

/// Shared JSON codec configuration for `cloak-wallet` Phase 2 JSON-RPC contracts.
public enum ShieldedWalletPhase2Codec {
    /// Returns a `JSONDecoder` that accepts both `camelCase` and `snake_case` keys.
    public static func decoder() -> JSONDecoder {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }

    /// Returns a deterministic `JSONEncoder` using `camelCase` keys matching `wallet/engine/src/protocol.rs`.
    public static func encoder() -> JSONEncoder {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        return encoder
    }
}
#endif
