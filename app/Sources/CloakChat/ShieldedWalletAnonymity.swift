import CryptoKit
import Foundation

public protocol ShieldedRPCModel: Codable {}
public extension ShieldedRPCModel {
    func encodeRPC() throws -> Data { try ShieldedWalletPhase2Codec.encoder().encode(self) }
    static func decodeRPC(_ data: Data) throws -> Self { try ShieldedWalletPhase2Codec.decoder().decode(Self.self, from: data) }
}

internal func normalizeEnumToken(_ raw: String) -> String { raw.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "_", with: "").replacingOccurrences(of: "-", with: "").lowercased() }
internal func decodeNormalizedEnum<T>(_ decoder: any Decoder, typeName: String, map: (String) -> T?) throws -> T {
    let c = try decoder.singleValueContainer(), raw = try c.decode(String.self)
    guard let v = map(normalizeEnumToken(raw)) else { throw DecodingError.dataCorruptedError(in: c, debugDescription: "Unknown \(typeName) '\(raw)'.") }
    return v
}
internal func canonicalSha256Hex(_ fields: [String]) -> String { SHA256.hash(data: Data(fields.joined(separator: "\u{1F}").utf8)).map { String(format: "%02x", $0) }.joined() }
internal func formatBps(_ bps: Int) -> String { String(format: "%.2f%%", Double(bps) / 100.0) }
internal func normalizeAddressSet(_ raw: Set<String>) -> Set<String> { Set(raw.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }) }

public struct PoolBucketStat: Codable, Hashable, Sendable, Identifiable {
    public let tokenSymbol, bucketAmountDecimal: String; public let depositCount, exitCount, windowDays: Int
    public init(tokenSymbol: String, bucketAmountDecimal: String, depositCount: Int, exitCount: Int, windowDays: Int) {
        self.tokenSymbol = tokenSymbol; self.bucketAmountDecimal = bucketAmountDecimal; self.depositCount = depositCount; self.exitCount = exitCount; self.windowDays = windowDays
    }
    public var id: String { "\(tokenSymbol.uppercased()):\(Self.canonicalDecimalKey(bucketAmountDecimal)):\(windowDays)" }
    public var parsedAmount: Decimal? { ShieldedDecimalParser.parsePOSIX(bucketAmountDecimal) }
    public var totalEventCount: Int { max(0, depositCount) + max(0, exitCount) }
    public var formattedAmountLabel: String { "\(ShieldedDecimalParser.formattedDisplay(bucketAmountDecimal)) \(tokenSymbol)" }
    static func canonicalDecimalKey(_ raw: String) -> String { ShieldedDecimalParser.parsePOSIX(raw).map { NSDecimalNumber(decimal: $0).stringValue } ?? raw.trimmingCharacters(in: .whitespacesAndNewlines) }
}

public struct PoolTreeStat: Codable, Hashable, Sendable, Identifiable {
    public let treeNumber: UInt32; public let depositCount, fillPercent: Int; public let isCurrent: Bool
    public init(treeNumber: UInt32, depositCount: Int, fillPercent: Int, isCurrent: Bool) {
        self.treeNumber = treeNumber; self.depositCount = depositCount; self.fillPercent = fillPercent; self.isCurrent = isCurrent
    }
    public var id: UInt32 { treeNumber }
}

public struct PoolSizeRangeBucket: Codable, Hashable, Sendable, Identifiable {
    public let minDecimal, maxDecimal: String; public let depositCount, exitCount: Int; public let byTree: [String: Int]
    enum CodingKeys: String, CodingKey { case minDecimal, maxDecimal, depositCount, exitCount, byTree }
    public init(minDecimal: String, maxDecimal: String, depositCount: Int, exitCount: Int, byTree: [String: Int] = [:]) {
        self.minDecimal = minDecimal; self.maxDecimal = maxDecimal; self.depositCount = depositCount; self.exitCount = exitCount; self.byTree = byTree
    }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        minDecimal = try c.decode(String.self, forKey: .minDecimal); maxDecimal = try c.decode(String.self, forKey: .maxDecimal)
        depositCount = try c.decode(Int.self, forKey: .depositCount); exitCount = try c.decode(Int.self, forKey: .exitCount)
        byTree = try c.decodeIfPresent([String: Int].self, forKey: .byTree) ?? [:]
    }
    public var id: String { "\(minDecimal)-\(maxDecimal)" }
    public var minValue: Double { ShieldedDecimalParser.parsePOSIX(minDecimal).map { NSDecimalNumber(decimal: $0).doubleValue } ?? 0 }
    public var maxValue: Double { ShieldedDecimalParser.parsePOSIX(maxDecimal).map { NSDecimalNumber(decimal: $0).doubleValue } ?? 0 }
    public func count(isExit: Bool, tree: UInt32?) -> Int {
        if isExit { return exitCount }
        return tree.map { byTree[String($0)] ?? 0 } ?? depositCount
    }
}

public struct PoolExactAmountStat: Codable, Hashable, Sendable, Identifiable {
    public let amountDecimal: String; public let depositCount, depositCount30d, exitCount, exitCount30d: Int
    public let depositsByTree: [String: Int]
    enum CodingKeys: String, CodingKey { case amountDecimal, depositCount, depositCount30d, exitCount, exitCount30d, depositsByTree }
    public init(amountDecimal: String, depositCount: Int, depositCount30d: Int, exitCount: Int, exitCount30d: Int, depositsByTree: [String: Int] = [:]) {
        self.amountDecimal = amountDecimal; self.depositCount = depositCount; self.depositCount30d = depositCount30d
        self.exitCount = exitCount; self.exitCount30d = exitCount30d; self.depositsByTree = depositsByTree
    }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        amountDecimal = try c.decode(String.self, forKey: .amountDecimal)
        depositCount = try c.decode(Int.self, forKey: .depositCount); depositCount30d = try c.decodeIfPresent(Int.self, forKey: .depositCount30d) ?? depositCount
        exitCount = try c.decode(Int.self, forKey: .exitCount); exitCount30d = try c.decodeIfPresent(Int.self, forKey: .exitCount30d) ?? exitCount
        depositsByTree = try c.decodeIfPresent([String: Int].self, forKey: .depositsByTree) ?? [:]
    }
    public var id: String { PoolBucketStat.canonicalDecimalKey(amountDecimal) }
    public var parsedAmount: Decimal? { ShieldedDecimalParser.parsePOSIX(amountDecimal) }
    public var doubleValue: Double { parsedAmount.map { NSDecimalNumber(decimal: $0).doubleValue } ?? 0 }
    public func count(isExit: Bool, tree: UInt32?) -> Int {
        if isExit { return exitCount }
        return tree.map { depositsByTree[String($0)] ?? 0 } ?? depositCount
    }
}

public struct PoolTokenStats: Codable, Hashable, Sendable, Identifiable {
    public let tokenSymbol, poolBalanceDecimal: String
    public let deposits24h, deposits30d, exits24h, exits30d, totalDeposits, totalExits: Int
    public let trees: [PoolTreeStat]; public let sizeRanges: [PoolSizeRangeBucket]; public let exactAmounts: [PoolExactAmountStat]
    enum CodingKeys: String, CodingKey { case tokenSymbol, poolBalanceDecimal, deposits24h, deposits30d, exits24h, exits30d, totalDeposits, totalExits, trees, sizeRanges, exactAmounts }
    public init(tokenSymbol: String, poolBalanceDecimal: String, deposits24h: Int, deposits30d: Int, exits24h: Int, exits30d: Int, totalDeposits: Int = 0, totalExits: Int = 0, trees: [PoolTreeStat] = [], sizeRanges: [PoolSizeRangeBucket] = [], exactAmounts: [PoolExactAmountStat] = []) {
        self.tokenSymbol = tokenSymbol; self.poolBalanceDecimal = poolBalanceDecimal
        self.deposits24h = deposits24h; self.deposits30d = deposits30d; self.exits24h = exits24h; self.exits30d = exits30d
        self.totalDeposits = totalDeposits; self.totalExits = totalExits; self.trees = trees; self.sizeRanges = sizeRanges; self.exactAmounts = exactAmounts
    }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        tokenSymbol = try c.decode(String.self, forKey: .tokenSymbol); poolBalanceDecimal = try c.decodeIfPresent(String.self, forKey: .poolBalanceDecimal) ?? "0"
        deposits24h = try c.decodeIfPresent(Int.self, forKey: .deposits24h) ?? 0; deposits30d = try c.decodeIfPresent(Int.self, forKey: .deposits30d) ?? 0
        exits24h = try c.decodeIfPresent(Int.self, forKey: .exits24h) ?? 0; exits30d = try c.decodeIfPresent(Int.self, forKey: .exits30d) ?? 0
        totalDeposits = try c.decodeIfPresent(Int.self, forKey: .totalDeposits) ?? deposits30d; totalExits = try c.decodeIfPresent(Int.self, forKey: .totalExits) ?? exits30d
        trees = try c.decodeIfPresent([PoolTreeStat].self, forKey: .trees) ?? []
        sizeRanges = try c.decodeIfPresent([PoolSizeRangeBucket].self, forKey: .sizeRanges) ?? []
        exactAmounts = try c.decodeIfPresent([PoolExactAmountStat].self, forKey: .exactAmounts) ?? []
    }
    public var id: String { tokenSymbol.uppercased() }
    public var currentTree: PoolTreeStat? { trees.first(where: \.isCurrent) ?? trees.max(by: { $0.treeNumber < $1.treeNumber }) }
    public var poolBalance: Decimal { ShieldedDecimalParser.parsePOSIX(poolBalanceDecimal) ?? 0 }
}

public struct PoolAnonymitySnapshot: ShieldedRPCModel, Hashable, Sendable {
    public static let defaultHonestDisclaimer = "Event counts measure deposits and withdrawals in the window—not distinct depositors. One participant can create multiple events, and real privacy also depends on timing, gas funding, and surrounding traffic."
    public static let maxFutureClockSkewSeconds: Int64 = 300
    public static let maxSafeUnixTimestamp: Int64 = 253_402_300_799
    public let chainId: UInt64; public let asOfUnix: Int64; public let staleAfterSeconds: Int
    public let buckets: [PoolBucketStat]; public let isDistinctDepositorEstimate: Bool; public let disclaimer: String
    public let protocolName: String; public let asOfBlock: UInt64; public let aspApprovedLeafCount: UInt64?; public let tokens: [PoolTokenStats]
    enum CodingKeys: String, CodingKey { case chainId, asOfUnix, staleAfterSeconds, buckets, isDistinctDepositorEstimate, disclaimer, protocolName = "protocol", asOfBlock, aspApprovedLeafCount, tokens }

    public init(chainId: UInt64, asOfUnix: Int64, staleAfterSeconds: Int, buckets: [PoolBucketStat], isDistinctDepositorEstimate: Bool = false, disclaimer: String = PoolAnonymitySnapshot.defaultHonestDisclaimer, protocolName: String = "", asOfBlock: UInt64 = 0, aspApprovedLeafCount: UInt64? = nil, tokens: [PoolTokenStats] = []) {
        self.chainId = chainId; self.asOfUnix = max(0, min(asOfUnix, Self.maxSafeUnixTimestamp)); self.staleAfterSeconds = staleAfterSeconds
        self.buckets = buckets; self.isDistinctDepositorEstimate = isDistinctDepositorEstimate
        self.disclaimer = disclaimer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? Self.defaultHonestDisclaimer : disclaimer
        self.protocolName = protocolName; self.asOfBlock = asOfBlock; self.aspApprovedLeafCount = aspApprovedLeafCount; self.tokens = tokens
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        chainId = try c.decode(UInt64.self, forKey: .chainId)
        asOfUnix = max(0, min(try c.decode(Int64.self, forKey: .asOfUnix), Self.maxSafeUnixTimestamp))
        staleAfterSeconds = try c.decode(Int.self, forKey: .staleAfterSeconds); buckets = try c.decode([PoolBucketStat].self, forKey: .buckets)
        isDistinctDepositorEstimate = try c.decodeIfPresent(Bool.self, forKey: .isDistinctDepositorEstimate) ?? false
        let raw = try c.decodeIfPresent(String.self, forKey: .disclaimer) ?? ""
        disclaimer = raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? Self.defaultHonestDisclaimer : raw
        protocolName = try c.decodeIfPresent(String.self, forKey: .protocolName) ?? ""
        asOfBlock = try c.decodeIfPresent(UInt64.self, forKey: .asOfBlock) ?? 0
        aspApprovedLeafCount = try c.decodeIfPresent(UInt64.self, forKey: .aspApprovedLeafCount)
        tokens = try c.decodeIfPresent([PoolTokenStats].self, forKey: .tokens) ?? []
    }

    public var isPrivacyPoolsV2: Bool { protocolName.lowercased() == "privacy_pools_v2" }
    public func ageSeconds(nowUnix: Int64) -> Int64 { max(0, nowUnix - asOfUnix) }
    public func isAheadOfClock(nowUnix: Int64) -> Bool { asOfUnix > 0 && (asOfUnix - nowUnix) > Self.maxFutureClockSkewSeconds }
    public func isStale(nowUnix: Int64) -> Bool { asOfUnix <= 0 || staleAfterSeconds <= 0 || isAheadOfClock(nowUnix: nowUnix) || (nowUnix - asOfUnix) > Int64(staleAfterSeconds) }

    public var availableTokenSymbols: [String] {
        var totals: [String: (display: String, count: Int)] = [:]
        for t in tokens { let k = t.tokenSymbol.uppercased(); totals[k] = (t.tokenSymbol, max(1, t.totalDeposits + t.totalExits)) }
        for b in buckets { let k = b.tokenSymbol.uppercased(), e = totals[k]; totals[k] = (e?.display ?? b.tokenSymbol, (e?.count ?? 0) + b.totalEventCount) }
        return totals.values.sorted { $0.count != $1.count ? $0.count > $1.count : $0.display.localizedStandardCompare($1.display) == .orderedAscending }.map(\.display)
    }

    public func tokenStats(forSymbol symbol: String) -> PoolTokenStats? {
        let t = Self.normalizeSymbol(symbol)
        return tokens.first { Self.normalizeSymbol($0.tokenSymbol) == t }
    }

    static func normalizeSymbol(_ s: String) -> String {
        let u = s.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
        return u == "WETH" || u == "PPETH" ? "ETH" : (u == "PPUSDC" ? "USDC" : (u == "PPUSDT" ? "USDT" : u))
    }

    public func buckets(forTokenSymbol symbol: String) -> [PoolBucketStat] {
        let target = symbol.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
        return buckets.filter { $0.tokenSymbol.uppercased() == target }.sorted { l, r in
            if l.totalEventCount != r.totalEventCount { return l.totalEventCount > r.totalEventCount }
            let la = l.parsedAmount ?? 0, ra = r.parsedAmount ?? 0
            return la != ra ? la < ra : l.bucketAmountDecimal < r.bucketAmountDecimal
        }
    }

    public func maxBucketEventCount(forTokenSymbol symbol: String) -> Int { buckets(forTokenSymbol: symbol).map(\.totalEventCount).max() ?? 0 }

    private func commonBuckets(forTokenSymbol symbol: String, action: ShieldedActionKind, minimumEventCount: Int) -> [PoolBucketStat] {
        buckets(forTokenSymbol: symbol).filter { b in
            guard let p = b.parsedAmount, p > 0 else { return false }
            let count = switch action { case .shield: b.depositCount; case .unshield, .privateAiFund: max(b.depositCount, b.exitCount); case .privateTransfer: b.totalEventCount }
            return count >= minimumEventCount
        }
    }

    public func nearestCommonBucket(forTokenSymbol symbol: String, amount: Decimal, action: ShieldedActionKind, minimumEventCount: Int) -> PoolBucketStat? {
        guard amount > 0 else { return nil }; let target = NSDecimalNumber(decimal: amount).doubleValue
        return commonBuckets(forTokenSymbol: symbol, action: action, minimumEventCount: minimumEventCount).min { l, r in
            let ld = abs(log(NSDecimalNumber(decimal: l.parsedAmount ?? 1).doubleValue) - log(target)), rd = abs(log(NSDecimalNumber(decimal: r.parsedAmount ?? 1).doubleValue) - log(target))
            return abs(ld - rd) > 1e-9 ? ld < rd : l.totalEventCount > r.totalEventCount
        }
    }

    public func smallestCommonBucket(forTokenSymbol symbol: String, action: ShieldedActionKind, minimumEventCount: Int) -> PoolBucketStat? {
        commonBuckets(forTokenSymbol: symbol, action: action, minimumEventCount: minimumEventCount).min { ($0.parsedAmount ?? 0) < ($1.parsedAmount ?? 0) }
    }
}

public enum PrivacyHintSeverity: String, Codable, Hashable, Sendable, Comparable {
    case caution, info
    private var sortOrder: Int { self == .caution ? 0 : 1 }
    public static func < (lhs: Self, rhs: Self) -> Bool { lhs.sortOrder < rhs.sortOrder }
}

public enum PrivacyHintCode: String, Codable, Hashable, Sendable {
    case uniqueAmount, dustAmount, roundTripTiming, splitBatchOrChange, clearnetDegradedTransport, stalePoolStats
    var canonicalOrder: Int { switch self { case .clearnetDegradedTransport: 0; case .roundTripTiming: 1; case .dustAmount: 2; case .uniqueAmount: 3; case .splitBatchOrChange: 4; case .stalePoolStats: 5 } }
}

public struct PrivacyHint: Codable, Hashable, Sendable, Identifiable {
    public let severity: PrivacyHintSeverity; public let code: PrivacyHintCode; public let title, detail: String; public let suggestedBucketAmount: String?
    public init(severity: PrivacyHintSeverity, code: PrivacyHintCode, title: String, detail: String, suggestedBucketAmount: String? = nil) {
        self.severity = severity; self.code = code; self.title = title; self.detail = detail; self.suggestedBucketAmount = suggestedBucketAmount
    }
    public var id: String { suggestedBucketAmount.map { "\(code.rawValue):\($0)" } ?? code.rawValue }
}

public struct ShieldedTransportPosture: Hashable, Sendable {
    public let viaTor: Bool; public let label: String
    public init(viaTor: Bool, label: String) { self.viaTor = viaTor; self.label = label }
    public static let tor = Self(viaTor: true, label: "Tor"), directClearnet = Self(viaTor: false, label: "Direct HTTPS (clearnet)")
}

public struct ShieldedHintContext: Sendable {
    public let action: ShieldedActionKind; public let tokenSymbol, amountDecimal: String; public let poolSnapshot: PoolAnonymitySnapshot?
    public let recentActivity: [ShieldedActivityEntry]; public let spendableNotes: [ShieldedNoteRecord]
    public let transport: ShieldedTransportPosture; public let plannedRecipientCount: Int; public let nowUnix: Int64

    public init(action: ShieldedActionKind, tokenSymbol: String, amountDecimal: String, poolSnapshot: PoolAnonymitySnapshot? = nil, recentActivity: [ShieldedActivityEntry] = [], spendableNotes: [ShieldedNoteRecord] = [], transport: ShieldedTransportPosture = .tor, plannedRecipientCount: Int = 1, nowUnix: Int64 = Int64(Date().timeIntervalSince1970)) {
        self.action = action; self.tokenSymbol = tokenSymbol; self.amountDecimal = amountDecimal; self.poolSnapshot = poolSnapshot
        self.recentActivity = recentActivity; self.spendableNotes = spendableNotes; self.transport = transport; self.plannedRecipientCount = max(1, plannedRecipientCount); self.nowUnix = nowUnix
    }
}

public enum ShieldedPrivacyHintEngine {
    public struct Thresholds: Sendable {
        public let minimumPopularBucketEvents: Int; public let bucketMatchToleranceRatio, roundTripSimilarityRatio: Decimal
        public let roundTripWindowSeconds: Int64; public let dustFloors: [String: Decimal]

        public init(minimumPopularBucketEvents: Int = 5, bucketMatchToleranceRatio: Decimal = Decimal(string: "0.005")!, roundTripWindowSeconds: Int64 = 24 * 3600, roundTripSimilarityRatio: Decimal = Decimal(string: "0.10")!, dustFloors: [String: Decimal] = ["USDC": Decimal(5), "USDT": Decimal(5), "DAI": Decimal(5), "ETH": Decimal(string: "0.005")!, "WETH": Decimal(string: "0.005")!]) {
            self.minimumPopularBucketEvents = minimumPopularBucketEvents; self.bucketMatchToleranceRatio = bucketMatchToleranceRatio
            self.roundTripWindowSeconds = roundTripWindowSeconds; self.roundTripSimilarityRatio = roundTripSimilarityRatio; self.dustFloors = dustFloors
        }
        public static let standard = Self()
    }

    public static func evaluate(_ context: ShieldedHintContext, thresholds: Thresholds = .standard) -> [PrivacyHint] {
        var hints: [PrivacyHint] = []
        let sym = context.tokenSymbol.trimmingCharacters(in: .whitespacesAndNewlines).uppercased(), parsed = ShieldedDecimalParser.parsePOSIX(context.amountDecimal)
        if !context.transport.viaTor {
            hints.append(.init(severity: .caution, code: .clearnetDegradedTransport, title: "Direct connection without Tor", detail: "This wallet session is using \(context.transport.label). The node or broadcaster can see this Mac’s IP address alongside the request timing."))
        }
        if let amount = parsed, amount > 0, context.action == .unshield || context.action == .privateAiFund,
           let corr = findCorrelatedRecentShield(amount: amount, symbolUpper: sym, recentActivity: context.recentActivity, nowUnix: context.nowUnix, thresholds: thresholds) {
            hints.append(.init(severity: .caution, code: .roundTripTiming, title: "Similar deposit was \(formatElapsedDuration(max(0, context.nowUnix - corr.timestampUnix))) ago",
                detail: "Withdrawing a similar \(context.tokenSymbol) amount shortly after shielding (\(ShieldedDecimalParser.formattedDisplay(corr.amountDecimal)) \(corr.tokenSymbol)) makes deposit-to-withdrawal timing easier to link."))
        }
        if context.plannedRecipientCount > 1 {
            hints.append(.init(severity: .caution, code: .splitBatchOrChange, title: "Split across \(context.plannedRecipientCount) recipients in one batch",
                detail: "Sending to multiple recipients in the same transaction links those outputs together on-chain. Separate transactions spaced apart reduce linkability."))
        } else if let amount = parsed, amount > 0, context.action != .shield,
                  let noteHint = evaluateNoteSelectionHint(amount: amount, symbolUpper: sym, tokenSymbol: context.tokenSymbol, action: context.action, spendableNotes: context.spendableNotes, thresholds: thresholds) { hints.append(noteHint) }
        if context.action == .shield || context.action == .unshield, let snapshot = context.poolSnapshot {
            if snapshot.isStale(nowUnix: context.nowUnix) {
                hints.append(.init(severity: .info, code: .stalePoolStats, title: "Pool statistics are out of date", detail: "Common amount guidance is paused because pool stats are older than their freshness limit. Refresh pool stats before relying on denomination counts."))
            } else if let amount = parsed, amount > 0, let bucketHint = evaluateFreshBucketHint(amount: amount, symbolUpper: sym, tokenSymbol: context.tokenSymbol, action: context.action, snapshot: snapshot, thresholds: thresholds) { hints.append(bucketHint) }
        }
        return hints.sorted { $0.severity != $1.severity ? $0.severity < $1.severity : $0.code.canonicalOrder < $1.code.canonicalOrder }
    }

    private static func findCorrelatedRecentShield(amount: Decimal, symbolUpper: String, recentActivity: [ShieldedActivityEntry], nowUnix: Int64, thresholds: Thresholds) -> ShieldedActivityEntry? {
        recentActivity.filter { e in
            guard e.kind == .shield, e.status != .failed, e.tokenSymbol.uppercased() == symbolUpper else { return false }
            let elapsed = nowUnix - e.timestampUnix
            guard elapsed >= 0, elapsed <= thresholds.roundTripWindowSeconds, let prior = ShieldedDecimalParser.parsePOSIX(e.amountDecimal), prior > 0 else { return false }
            return absDecimal(amount - prior) <= prior * thresholds.roundTripSimilarityRatio
        }.max { $0.timestampUnix < $1.timestampUnix }
    }

    private static func evaluateNoteSelectionHint(amount: Decimal, symbolUpper: String, tokenSymbol: String, action: ShieldedActionKind, spendableNotes: [ShieldedNoteRecord], thresholds: Thresholds) -> PrivacyHint? {
        let notes = spendableNotes.filter { $0.lockReason.isSpendable && $0.tokenSymbol.uppercased() == symbolUpper }.compactMap { ShieldedDecimalParser.parsePOSIX($0.amountDecimal) }.filter { $0 > 0 }.sorted(by: >)
        guard !notes.isEmpty, !notes.contains(where: { absDecimal($0 - amount) <= $0 * thresholds.bucketMatchToleranceRatio }) else { return nil }
        if let cover = notes.reversed().first(where: { $0 > amount }) {
            let change = cover - amount, dust = thresholds.dustFloors[symbolUpper] ?? Decimal(string: "0.01")!
            guard change > 0, change < dust else { return nil }
            return .init(severity: .info, code: .splitBatchOrChange, title: "Leaves a small change note",
                detail: "Spending from a larger note leaves about \(ShieldedDecimalParser.formattedDisplay(NSDecimalNumber(decimal: change).stringValue)) \(tokenSymbol) in change. Small change notes can be uneconomical to spend later or require combining with another note.")
        }
        var acc = Decimal(0), used = 0; for n in notes { acc += n; used += 1; if acc >= amount { break } }
        guard used >= 2, acc >= amount else { return nil }
        return .init(severity: action == .unshield ? .caution : .info, code: .splitBatchOrChange, title: "Combines \(used) shielded notes",
            detail: "This amount draws from \(used) separate notes in one transaction, which links those notes as belonging to the same wallet and creates a change output if anything remains.")
    }

    private static func evaluateFreshBucketHint(amount: Decimal, symbolUpper: String, tokenSymbol: String, action: ShieldedActionKind, snapshot: PoolAnonymitySnapshot, thresholds: Thresholds) -> PrivacyHint? {
        let tokenBuckets = snapshot.buckets(forTokenSymbol: symbolUpper); guard !tokenBuckets.isEmpty else { return nil }
        let popular = tokenBuckets.filter { (action == .shield ? $0.depositCount : max($0.depositCount, $0.exitCount)) >= thresholds.minimumPopularBucketEvents }
        let smallest = snapshot.smallestCommonBucket(forTokenSymbol: symbolUpper, action: action, minimumEventCount: thresholds.minimumPopularBucketEvents)
        if let dustFloor = [thresholds.dustFloors[symbolUpper], smallest?.parsedAmount.map { $0 * Decimal(string: "0.10")! }].compactMap({ $0 }).max(), amount < dustFloor {
            let sug = smallest?.bucketAmountDecimal, note = sug.map { " The smallest active bucket in this window is \(ShieldedDecimalParser.formattedDisplay($0)) \(tokenSymbol)." } ?? ""
            return .init(severity: .caution, code: .dustAmount, title: "Very small amount stands out", detail: "Small \(tokenSymbol) amounts rarely blend with common pool activity and lose a higher share to protocol and network fees.\(note)", suggestedBucketAmount: sug)
        }
        if popular.contains(where: { b in b.parsedAmount.map { $0 > 0 && absDecimal(amount - $0) <= $0 * thresholds.bucketMatchToleranceRatio } == true }) { return nil }
        let nearest = snapshot.nearestCommonBucket(forTokenSymbol: symbolUpper, amount: amount, action: action, minimumEventCount: thresholds.minimumPopularBucketEvents)
        let detail: String
        if let nearest {
            let count = action == .shield ? nearest.depositCount : max(nearest.depositCount, nearest.exitCount)
            let actW = action == .shield ? (count == 1 ? "deposit" : "deposits") : (count == 1 ? "withdrawal" : "withdrawals")
            detail = "This exact \(tokenSymbol) amount is uncommon in the last \(nearest.windowDays) \(nearest.windowDays == 1 ? "day" : "days"). A rounded amount like \(nearest.formattedAmountLabel) saw \(count) \(actW) (events, not distinct depositors)."
        } else { detail = "This exact \(tokenSymbol) amount does not match a common pool denomination in the current window, which can make on-chain matching easier." }
        return .init(severity: .caution, code: .uniqueAmount, title: "Uncommon amount", detail: detail, suggestedBucketAmount: nearest?.bucketAmountDecimal)
    }

    private static func absDecimal(_ v: Decimal) -> Decimal { v < 0 ? -v : v }
    private static func formatElapsedDuration(_ s: Int64) -> String {
        if s < 60 { return "less than a minute" }; let m = s / 60; if m < 60 { return "\(m)m" }
        let h = m / 60, r = m % 60; return r == 0 ? "\(h)h" : "\(h)h \(r)m"
    }
}

// MARK: - Live Per-Factor Pool Privacy Advisor (RAILGUN + Privacy Pools v2)

public enum PrivacyFactorLevel: String, Hashable, Sendable { case good, caution, bad }
public enum PrivacyFactorDetailKind: String, Hashable, Sendable { case none, commonAmounts, railgunTrees, privacyPoolsAsp }
public enum PrivacyLinkabilityRisk: String, Hashable, Sendable { case low, medium, high }
public struct KnownPersonaAddress: Hashable, Sendable { public let label, address: String; public init(label: String, address: String) { self.label = label; self.address = address } }
public struct OwnDepositSignal: Hashable, Sendable {
    public let amount: Decimal; public let timestampUnix: Int64; public let depositorAddress: String?; public let poolLeavesAtDeposit: UInt64?
    public init(amount: Decimal, timestampUnix: Int64, depositorAddress: String? = nil, poolLeavesAtDeposit: UInt64? = nil) {
        self.amount = amount; self.timestampUnix = timestampUnix; self.depositorAddress = depositorAddress; self.poolLeavesAtDeposit = poolLeavesAtDeposit
    }
}
public struct OwnExitSignal: Hashable, Sendable { public let amount: Decimal; public let timestampUnix: Int64; public init(amount: Decimal, timestampUnix: Int64) { self.amount = amount; self.timestampUnix = timestampUnix } }
public struct CleanBucketSnap: Hashable, Sendable { public let suggestedAmount: String; public let remainderText: String?; public let crowdCount: Int }
public struct OfflineScheduleLeg: Identifiable, Hashable, Sendable { public let id: Int; public let amount: String; public let waitHours: Int; public let note: String }
public struct OfflinePrivacySchedule: Hashable, Sendable {
    public let tokenSymbol: String; public let legs: [OfflineScheduleLeg]; public let remainderText: String?; public let totalWaitHours: Int
    public let totalLegsNeeded: Int; public let truncatedCyclesNote: String?
}

public struct PrivacyFactorRow: Identifiable, Hashable, Sendable {
    public let id: String; public let level: PrivacyFactorLevel; public let text: String; public let detailKind: PrivacyFactorDetailKind
    public init(id: String, level: PrivacyFactorLevel, text: String, detailKind: PrivacyFactorDetailKind = .none) {
        self.id = id; self.level = level; self.text = text; self.detailKind = detailKind
    }
}

public struct CommonAmountOption: Identifiable, Hashable, Sendable {
    public let id, amountDecimal: String; public let count: Int; public let isEntered, withinBalance: Bool
    public init(amountDecimal: String, count: Int, isEntered: Bool, withinBalance: Bool) {
        self.id = "\(isEntered ? "yours:" : "")\(PoolBucketStat.canonicalDecimalKey(amountDecimal))"; self.amountDecimal = amountDecimal
        self.count = count; self.isEntered = isEntered; self.withinBalance = withinBalance
    }
}

public struct PoolAdviceReport: Hashable, Sendable {
    public let factors: [PrivacyFactorRow]; public let commonAmounts: [CommonAmountOption]
    public let isExitMode: Bool; public let tokenSymbol: String; public let activeTreeNumber: UInt32?; public let aspLeafCount: UInt64?
    public let linkabilityRisk: PrivacyLinkabilityRisk; public let requiresExplicitAck: Bool
    public let suggestedSafeAmount: String?; public let recommendedWaitHours: Int?
}

public enum ShieldedPoolAdvisor {
    private static let fallbackUsdBuckets: [Decimal] = [5, 10, 25, 50, 100, 250, 500, 1000]
    private static let fallbackEthBuckets: [Decimal] = [Decimal(string: "0.01")!, Decimal(string: "0.05")!, Decimal(string: "0.1")!, Decimal(string: "0.25")!, Decimal(string: "0.5")!, 1, 5]

    public static func snapToCleanBucket(amountDecimal: String, tokenSymbol: String, snapshot: PoolAnonymitySnapshot?, isExit: Bool = false) -> CleanBucketSnap? {
        guard let amt = ShieldedDecimalParser.parsePositiveAmount(amountDecimal) else { return nil }
        let sym = PoolAnonymitySnapshot.normalizeSymbol(tokenSymbol), isEth = sym == "ETH" || sym == "WETH", dp = isEth ? 4 : 2
        var cands: [(Decimal, String, Int)] = (snapshot?.buckets(forTokenSymbol: sym) ?? []).compactMap { b in guard let d = b.parsedAmount, d > 0 else { return nil }; let c = isExit ? max(b.exitCount, b.depositCount) : b.depositCount; return c >= 5 ? (d, b.bucketAmountDecimal, c) : nil }
        if cands.isEmpty { cands = (isEth ? fallbackEthBuckets : fallbackUsdBuckets).map { ($0, ShieldedDecimalParser.formattedDisplay(NSDecimalNumber(decimal: $0).stringValue, maxFractionDigits: dp).replacingOccurrences(of: ",", with: ""), 10) } }
        if cands.contains(where: { absDec($0.0 - amt) <= amt * Decimal(string: "0.005")! }) { return nil }
        cands.sort { $0.0 < $1.0 }; guard let best = cands.last(where: { $0.0 <= amt }) else { return nil }
        let rem = amt - best.0, eps = isEth ? Decimal(string: "0.0001")! : Decimal(string: "0.005")!
        return CleanBucketSnap(suggestedAmount: best.1, remainderText: rem > eps ? "\(ShieldedDecimalParser.formattedDisplay(NSDecimalNumber(decimal: rem).stringValue, maxFractionDigits: dp)) \(sym)" : nil, crowdCount: best.2)
    }

    public static func planOfflineSchedule(totalDecimal: String, tokenSymbol: String, snapshot: PoolAnonymitySnapshot?, seedUnix: Int64 = Int64(Date().timeIntervalSince1970)) -> OfflinePrivacySchedule? {
        guard let total = ShieldedDecimalParser.parsePositiveAmount(totalDecimal) else { return nil }
        let sym = PoolAnonymitySnapshot.normalizeSymbol(tokenSymbol), isEth = sym == "ETH" || sym == "WETH", dp = isEth ? 4 : 2
        var denoms: [Decimal] = (snapshot?.buckets(forTokenSymbol: sym) ?? []).compactMap(\.parsedAmount).filter { $0 > 0 }
        if denoms.isEmpty { denoms = isEth ? fallbackEthBuckets : fallbackUsdBuckets }
        var rem = total, legs: [OfflineScheduleLeg] = [], totalWait = 0, scheduled = Decimal(0), st = UInt64(bitPattern: seedUnix) &* 6364136223846793005 &+ 1442695040888963407
        let sortedDenoms = Array(Set(denoms)).sorted(by: >)
        for d in sortedDenoms {
            while rem >= d && legs.count < 8 {
                st = st &* 6364136223846793005 &+ 1; let wait = legs.isEmpty ? 0 : Int(6 + ((st >> 32) % 25)); totalWait += wait; scheduled += d
                let amtStr = ShieldedDecimalParser.formattedDisplay(NSDecimalNumber(decimal: d).stringValue, maxFractionDigits: dp).replacingOccurrences(of: ",", with: "")
                legs.append(OfflineScheduleLeg(id: legs.count + 1, amount: amtStr, waitHours: wait, note: legs.isEmpty ? "Initial popular-bucket leg (fresh address)" : "Wait ~\(wait)h with jitter before next leg"))
                rem -= d
            }
        }
        let eps = isEth ? Decimal(string: "0.0001")! : Decimal(string: "0.005")!
        var extraLegs = 0, tailRem = rem
        for d in sortedDenoms where tailRem >= d {
            var q = Decimal(0), num = tailRem, den = d; NSDecimalDivide(&q, &num, &den, .down)
            var fl = Decimal(0); NSDecimalRound(&fl, &q, 0, .down)
            let k = NSDecimalNumber(decimal: fl).intValue
            if k > 0 { extraLegs = min(1_000_000, extraLegs + k); tailRem -= Decimal(k) * d }
        }
        let totalNeeded = legs.count + extraLegs
        let schedStr = ShieldedDecimalParser.formattedDisplay(NSDecimalNumber(decimal: scheduled).stringValue, maxFractionDigits: dp)
        let remStr = ShieldedDecimalParser.formattedDisplay(NSDecimalNumber(decimal: rem).stringValue, maxFractionDigits: dp)
        let cycles = (totalNeeded + 7) / 8
        let truncNote = extraLegs > 0 ? "Showing first \(legs.count) legs (\(schedStr) \(sym)) of \(totalNeeded.formatted()) total legs (~\(cycles.formatted()) cycles). Repeat across spaced cycles instead of leaving \(remStr) \(sym) unshielded." : nil
        return OfflinePrivacySchedule(tokenSymbol: sym, legs: legs, remainderText: tailRem > eps ? "\(ShieldedDecimalParser.formattedDisplay(NSDecimalNumber(decimal: tailRem).stringValue, maxFractionDigits: dp)) \(sym)" : nil, totalWaitHours: totalWait, totalLegsNeeded: totalNeeded, truncatedCyclesNote: truncNote)
    }

    public static func evaluate(
        isPrivacyPoolsV2: Bool, isDeposit: Bool, isPrivateTransfer: Bool = false, usesRelayerOrBroadcaster: Bool, isRagequit: Bool = false,
        tokenSymbol: String, amountDecimal: String, availableBalanceDecimal: String? = nil, poolSnapshot: PoolAnonymitySnapshot?,
        ownDepositAmounts: [Decimal] = [], ownDepositSignals: [OwnDepositSignal] = [], recentExitSignals: [OwnExitSignal] = [],
        recipientAddress: String? = nil, ownDepositAddress: String? = nil, knownPersonas: [KnownPersonaAddress] = [],
        viaTor: Bool, isOffline: Bool = false, aspLeafCount: UInt64? = nil, nowUnix: Int64 = Int64(Date().timeIntervalSince1970)
    ) -> PoolAdviceReport {
        let entered = ShieldedDecimalParser.parsePositiveAmount(amountDecimal)
        let balance = availableBalanceDecimal.flatMap { ShieldedDecimalParser.parsePOSIX($0) }
        let fresh = poolSnapshot.map { !$0.isStale(nowUnix: nowUnix) } ?? false
        let tokenStats = poolSnapshot?.tokenStats(forSymbol: tokenSymbol)
        let effectiveAspLeaves = aspLeafCount ?? poolSnapshot?.aspApprovedLeafCount
        let isExit = !isDeposit && !isPrivateTransfer
        let common = buildCommonAmounts(tokenSymbol: tokenSymbol, isExit: isExit, entered: entered, enteredRaw: amountDecimal.trimmingCharacters(in: .whitespacesAndNewlines), balance: balance, tokenStats: tokenStats, snapshot: poolSnapshot)
        var rows: [PrivacyFactorRow] = []

        if isDeposit {
            if fresh, let amt = entered {
                let c = exactMatchCount(amount: amt, isExit: false, use30d: false, tokenStats: tokenStats, snapshot: poolSnapshot, tokenSymbol: tokenSymbol)
                let (lvl, msg): (PrivacyFactorLevel, String) = c <= 1
                    ? (.bad, "At most one other deposit has used this amount.")
                    : (c < 30 ? (.caution, "\(c.formatted()) deposits have used this exact amount.") : (.good, "\(c.formatted()) deposits have used this exact amount."))
                rows.append(.init(id: "amount-crowd", level: lvl, text: msg, detailKind: .commonAmounts))
            } else if !common.isEmpty {
                rows.append(.init(id: "amount-crowd", level: .good, text: "Choose a common \(tokenSymbol) amount to blend into pool deposits.", detailKind: .commonAmounts))
            }
            rows.append(torRow(viaTor: viaTor, isOffline: isOffline))
            if isPrivacyPoolsV2 {
                if let leaves = effectiveAspLeaves, leaves > 0 {
                    rows.append(.init(id: "asp-set", level: leaves >= 50 ? .good : .caution, text: "Your deposit joins the verified ASP association set (\(leaves.formatted()) approved deposits).", detailKind: .privacyPoolsAsp))
                } else {
                    rows.append(.init(id: "asp-set", level: .caution, text: "Sync the ASP association set to verify approved pool crowd size.", detailKind: .privacyPoolsAsp))
                }
            } else if let tree = tokenStats?.currentTree {
                rows.append(.init(id: "railgun-tree", level: tree.depositCount >= 100 ? .good : .caution, text: "Your deposit joins tree #\(tree.treeNumber), which holds \(tree.depositCount.formatted()) deposits of this token.", detailKind: .railgunTrees))
            }
            if let amt = entered, let ts = tokenStats, ts.poolBalance > 0 {
                let pct = NSDecimalNumber(decimal: amt / ts.poolBalance * 100).doubleValue
                let pctText = (!pct.isFinite || pct > 100) ? ">100%" : (pct < 0.01 ? "less than 0.01%" : String(format: "%.2f%%", pct))
                rows.append(.init(id: "tvl-share", level: (!pct.isFinite || pct >= 10) ? .caution : .good, text: "The pool holds \(ShieldedDecimalParser.formattedDisplay(ts.poolBalanceDecimal, maxFractionDigits: 2)) \(ts.tokenSymbol). This deposit is \(pctText) of it."))
            }
        } else {
            if isRagequit {
                rows.append(.init(id: "sender", level: .bad, text: "Ragequit publicly links this exit directly to your original deposit address on-chain."))
            } else if usesRelayerOrBroadcaster {
                rows.append(.init(id: "sender", level: .good, text: "A \(isPrivacyPoolsV2 ? "relayer" : "broadcaster") submits this transaction, so none of your public accounts appear as sender."))
            } else {
                rows.append(.init(id: "sender", level: .bad, text: "Self-broadcast pays gas from your public wallet and links it to this transaction on-chain. Pin a broadcaster or use a relayer."))
            }
            rows.append(torRow(viaTor: viaTor, isOffline: isOffline))
            var requiresAck = isRagequit || (!isPrivateTransfer && !usesRelayerOrBroadcaster)
            var waitHours: Int? = nil
            if isExit, !isRagequit, let rcpt = recipientAddress?.trimmingCharacters(in: .whitespacesAndNewlines), !rcpt.isEmpty {
                if let own = ownDepositAddress, !own.isEmpty, own.caseInsensitiveCompare(rcpt) == .orderedSame {
                    requiresAck = true
                    rows.append(.init(id: "self-address-collision", level: .bad, text: "Destination is your own deposit address — withdrawing back to it directly links deposit and exit on-chain. Use a fresh address instead."))
                } else if let persona = knownPersonas.first(where: { $0.address.caseInsensitiveCompare(rcpt) == .orderedSame }) {
                    requiresAck = true
                    rows.append(.init(id: "persona-collision", level: .bad, text: "Destination is your \(clipPersonaLabel(persona.label)) wallet — withdrawing straight into it links this shielded exit to that Cloak persona. Use a fresh ephemeral address."))
                }
            }
            let snap = entered != nil ? snapToCleanBucket(amountDecimal: amountDecimal, tokenSymbol: tokenSymbol, snapshot: poolSnapshot, isExit: isExit) : nil
            let mergedDeposits: [Decimal] = !ownDepositSignals.isEmpty ? ownDepositSignals.map(\.amount) : ownDepositAmounts
            if isExit, let amt = entered {
                if fresh {
                    let fundCount = fundingDepositsAtLeast(amount: amt, tokenStats: tokenStats, snapshot: poolSnapshot, tokenSymbol: tokenSymbol)
                    if fundCount > 0 || tokenStats != nil {
                        let lvl: PrivacyFactorLevel = fundCount >= 50 ? .good : (fundCount >= 10 ? .caution : .bad)
                        let scope = isPrivacyPoolsV2 ? (fundCount == 1 ? "observed pool deposit is" : "observed pool deposits are") : (tokenStats?.currentTree.map { fundCount == 1 ? "deposit in tree #\($0.treeNumber) is" : "deposits in tree #\($0.treeNumber) are" } ?? (fundCount == 1 ? "pool deposit is" : "pool deposits are"))
                        rows.append(.init(id: "funding-crowd", level: lvl, text: "At least \(fundCount.formatted()) \(scope) large enough to have funded this exit.", detailKind: isPrivacyPoolsV2 ? .privacyPoolsAsp : .railgunTrees))
                    }
                    let exits30 = exactMatchCount(amount: amt, isExit: true, use30d: true, tokenStats: tokenStats, snapshot: poolSnapshot, tokenSymbol: tokenSymbol)
                    let exitLvl: PrivacyFactorLevel = exits30 >= 10 ? .good : (exits30 >= 2 ? .caution : .bad)
                    let exitMsg = exits30 == 0 ? "No exits in the last 30 days used this exact amount." : "\(exits30.formatted()) \(exits30 == 1 ? "exit" : "exits") in the last 30 days used this amount."
                    rows.append(.init(id: "recent-exits", level: exitLvl, text: exitMsg, detailKind: .commonAmounts))
                }
                if let bal = balance, bal > 0, amt >= bal * Decimal(string: "0.98")!, snap != nil {
                    rows.append(.init(id: "jagged-full-exit", level: .caution, text: "Withdrawing 100% of an odd balance skips change notes and makes amount matching easy. Snap to a common bucket and leave change shielded.", detailKind: .commonAmounts))
                }
                var matchedOwn = mergedDeposits.first(where: { $0 > 0 && absDec(amt - $0) * 20 <= $0 }), subsetMatch = false
                if matchedOwn == nil, mergedDeposits.count >= 2 {
                    let n = min(mergedDeposits.count, 12)
                    outer: for i in 0..<n { for j in (i + 1)..<n { let s2 = mergedDeposits[i] + mergedDeposits[j]; if s2 > 0 && absDec(amt - s2) * 20 <= s2 { matchedOwn = s2; subsetMatch = true; break outer }; for k in (j + 1)..<n { let s3 = s2 + mergedDeposits[k]; if s3 > 0 && absDec(amt - s3) * 20 <= s3 { matchedOwn = s3; subsetMatch = true; break outer } } } }
                }
                if let matchOwn = matchedOwn {
                    let others = fresh ? max(0, depositsWithin5Percent(of: matchOwn, tokenStats: tokenStats, snapshot: poolSnapshot, tokenSymbol: tokenSymbol) - 1) : 0
                    let corrLvl: PrivacyFactorLevel = (fresh && others >= 30) ? .good : ((fresh && others >= 5) ? .caution : .bad)
                    if !fresh || others < 20 { requiresAck = true }
                    let ownStr = ShieldedDecimalParser.formattedDisplay(NSDecimalNumber(decimal: matchOwn).stringValue)
                    let crowdPhrase = others == 0 ? "with no observed deposits by others in that range." : ((fresh && others >= 30) ? "but at least \(others.formatted()) deposits by others in that range." : "with only \(others.formatted()) \(others == 1 ? "deposit" : "deposits") by others in that range.")
                    rows.append(.init(id: "own-deposit-5pct", level: corrLvl, text: "\(subsetMatch ? "This exit matches the sum of your recent deposits (\(ownStr) \(tokenSymbol))" : "This exit is within 5% of your \(ownStr) \(tokenSymbol) deposit"), \(crowdPhrase)"))
                }
                if recentExitSignals.contains(where: { ex in let dt = nowUnix - ex.timestampUnix; return dt >= 0 && dt <= 86_400 && mergedDeposits.contains(where: { d in d > 0 && absDec((amt + ex.amount) - d) * 20 <= d }) }) {
                    requiresAck = true; rows.append(.init(id: "split-exit-round-trip", level: .bad, text: "Combining this exit with another withdrawal within 24h reconstructs one of your prior deposits. Space exits further apart or change the amount."))
                }
                if let newest = ownDepositSignals.max(by: { $0.timestampUnix < $1.timestampUnix }) {
                    let age = max(0, nowUnix - newest.timestampUnix), curL = effectiveAspLeaves ?? tokenStats?.currentTree.map { UInt64($0.depositCount) }
                    let inter = (curL != nil && newest.poolLeavesAtDeposit != nil && curL! >= newest.poolLeavesAtDeposit!) ? (curL! - newest.poolLeavesAtDeposit!) : nil
                    if age < 6 * 3600 || (inter != nil && inter! < 15) {
                        requiresAck = true; waitHours = age < 6 * 3600 ? 12 : 24
                        let ageText = age < 3600 ? "\(max(1, age / 60))m" : (age % 3600 >= 60 ? "\(age / 3600)h \((age % 3600) / 60)m" : "\(age / 3600)h")
                        rows.append(.init(id: "cooldown-too-soon", level: .bad, text: "Deposit was only \(ageText) ago\(inter.map { " and only \($0) newer \($0 == 1 ? "deposit" : "deposits") entered since yours" } ?? ""). Wait 12–36h or until 15+ newer deposits enter the pool."))
                    } else if age < 24 * 3600 { waitHours = max(1, Int(24 - age / 3600)); rows.append(.init(id: "cooldown-window", level: .caution, text: "Deposit is under 24h old (\(age / 3600)h). Waiting 24h+ with random jitter reduces timing correlation.")) }
                }
                let depositorSet = Set(ownDepositSignals.compactMap { $0.depositorAddress?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }.filter { !$0.isEmpty })
                if depositorSet.count >= 2, let maxSingle = ownDepositSignals.map(\.amount).max(), amt > maxSingle * Decimal(string: "1.005")! {
                    rows.append(.init(id: "cross-depositor-merge", level: .caution, text: "This withdrawal merges notes funded by \(depositorSet.count) different public addresses, linking those depositors together. Exit per-note separately."))
                }
            }
            let risk: PrivacyLinkabilityRisk = rows.contains(where: { $0.level == .bad }) || requiresAck ? .high : (rows.contains(where: { $0.level == .caution }) ? .medium : .low)
            return PoolAdviceReport(factors: rows, commonAmounts: common, isExitMode: isExit, tokenSymbol: tokenSymbol, activeTreeNumber: tokenStats?.currentTree?.treeNumber, aspLeafCount: effectiveAspLeaves, linkabilityRisk: risk, requiresExplicitAck: requiresAck, suggestedSafeAmount: snap?.suggestedAmount, recommendedWaitHours: waitHours)
        }
        let depSnap = entered != nil ? snapToCleanBucket(amountDecimal: amountDecimal, tokenSymbol: tokenSymbol, snapshot: poolSnapshot, isExit: false) : nil
        let depRisk: PrivacyLinkabilityRisk = rows.contains(where: { $0.level == .bad }) ? .high : (rows.contains(where: { $0.level == .caution }) ? .medium : .low)
        return PoolAdviceReport(factors: rows, commonAmounts: common, isExitMode: isExit, tokenSymbol: tokenSymbol, activeTreeNumber: tokenStats?.currentTree?.treeNumber, aspLeafCount: effectiveAspLeaves, linkabilityRisk: depRisk, requiresExplicitAck: false, suggestedSafeAmount: depSnap?.suggestedAmount, recommendedWaitHours: nil)
    }

    private static func clipPersonaLabel(_ raw: String, maxChars: Int = 40) -> String {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return t.count <= maxChars ? t : String(t.prefix(max(1, maxChars - 1))) + "…"
    }

    private static func torRow(viaTor: Bool, isOffline: Bool = false) -> PrivacyFactorRow {
        if isOffline { return .init(id: "transport", level: .caution, text: "Wallet is offline or Tor is not connected yet — connect Tor before preparing or broadcasting.") }
        return viaTor ? .init(id: "transport", level: .good, text: "RPC traffic routes through an isolated Tor circuit per operation.")
            : .init(id: "transport", level: .caution, text: "Direct HTTPS mode is on — the RPC node can observe your IP address.")
    }

    private static func exactMatchCount(amount: Decimal, isExit: Bool, use30d: Bool, tokenStats: PoolTokenStats?, snapshot: PoolAnonymitySnapshot?, tokenSymbol: String) -> Int {
        let tol = amount * Decimal(string: "0.005")!
        if let exact = tokenStats?.exactAmounts, !exact.isEmpty {
            return exact.filter { $0.parsedAmount.map { absDec($0 - amount) <= tol } == true }
                .reduce(0) { $0 + (isExit ? (use30d ? $1.exitCount30d : $1.exitCount) : (use30d ? $1.depositCount30d : $1.depositCount)) }
        }
        guard let snapshot else { return 0 }
        return snapshot.buckets(forTokenSymbol: PoolAnonymitySnapshot.normalizeSymbol(tokenSymbol))
            .filter { $0.parsedAmount.map { absDec($0 - amount) <= tol } == true }
            .reduce(0) { $0 + (isExit ? $1.exitCount : $1.depositCount) }
    }

    private static func fundingDepositsAtLeast(amount: Decimal, tokenStats: PoolTokenStats?, snapshot: PoolAnonymitySnapshot?, tokenSymbol: String) -> Int {
        let amtD = NSDecimalNumber(decimal: amount).doubleValue
        if let ts = tokenStats {
            let tree = ts.currentTree?.treeNumber
            if !ts.sizeRanges.isEmpty {
                return ts.sizeRanges.filter { $0.minValue >= amtD }.reduce(0) { $0 + $1.count(isExit: false, tree: tree) }
                    + ts.exactAmounts.filter { e in e.doubleValue >= amtD && !ts.sizeRanges.contains(where: { r in e.doubleValue >= r.minValue && e.doubleValue < r.maxValue && r.minValue >= amtD }) }
                        .reduce(0) { $0 + $1.count(isExit: false, tree: tree) }
            }
            return ts.exactAmounts.filter { ($0.parsedAmount ?? 0) >= amount }.reduce(0) { $0 + $1.count(isExit: false, tree: tree) }
        }
        return snapshot?.buckets(forTokenSymbol: PoolAnonymitySnapshot.normalizeSymbol(tokenSymbol)).filter { ($0.parsedAmount ?? 0) >= amount }.reduce(0) { $0 + $1.depositCount } ?? 0
    }

    private static func depositsWithin5Percent(of target: Decimal, tokenStats: PoolTokenStats?, snapshot: PoolAnonymitySnapshot?, tokenSymbol: String) -> Int {
        let lo = target * Decimal(string: "0.95")!, hi = target * Decimal(string: "1.05")!
        if let ts = tokenStats, !ts.exactAmounts.isEmpty {
            let exactSum = ts.exactAmounts.filter { ($0.parsedAmount ?? 0) >= lo && ($0.parsedAmount ?? 0) <= hi }.reduce(0) { $0 + $1.depositCount }
            if exactSum > 0 { return exactSum }
            let loD = NSDecimalNumber(decimal: lo).doubleValue, hiD = NSDecimalNumber(decimal: hi).doubleValue
            return ts.sizeRanges.filter { $0.maxValue >= loD && $0.minValue <= hiD }.reduce(0) { $0 + $1.depositCount }
        }
        return snapshot?.buckets(forTokenSymbol: PoolAnonymitySnapshot.normalizeSymbol(tokenSymbol)).filter { ($0.parsedAmount ?? 0) >= lo && ($0.parsedAmount ?? 0) <= hi }.reduce(0) { $0 + $1.depositCount } ?? 0
    }

    private static func buildCommonAmounts(tokenSymbol: String, isExit: Bool, entered: Decimal?, enteredRaw: String, balance: Decimal?, tokenStats: PoolTokenStats?, snapshot: PoolAnonymitySnapshot?) -> [CommonAmountOption] {
        var pairs: [(amount: Decimal, raw: String, count: Int)] = []
        if let exact = tokenStats?.exactAmounts, !exact.isEmpty {
            pairs = exact.compactMap { e in
                guard let d = e.parsedAmount, d > 0 else { return nil }
                let c = isExit ? (e.exitCount > 0 ? e.exitCount : e.depositCount) : e.depositCount
                return c >= 2 ? (d, e.amountDecimal, c) : nil
            }
        }
        if pairs.isEmpty, let snapshot {
            pairs = snapshot.buckets(forTokenSymbol: PoolAnonymitySnapshot.normalizeSymbol(tokenSymbol)).compactMap { b in
                guard let d = b.parsedAmount, d > 0 else { return nil }
                let c = isExit ? max(b.exitCount, b.depositCount) : b.depositCount
                return c > 0 ? (d, b.bucketAmountDecimal, c) : nil
            }
        }
        pairs.sort { $0.amount < $1.amount }
        guard let entered else {
            return Array(pairs.prefix(10)).map { CommonAmountOption(amountDecimal: $0.raw, count: $0.count, isEntered: false, withinBalance: balance == nil || $0.amount <= balance!) }
        }
        let tol = entered * Decimal(string: "0.005")!
        let exactIdx = pairs.firstIndex { absDec($0.amount - entered) <= tol }
        let below = pairs.filter { $0.amount < entered && absDec($0.amount - entered) > tol }.suffix(5)
        let above = pairs.filter { $0.amount > entered && absDec($0.amount - entered) > tol }.prefix(5)
        var out: [CommonAmountOption] = below.map { .init(amountDecimal: $0.raw, count: $0.count, isEntered: false, withinBalance: balance == nil || $0.amount <= balance!) }
        let matched = exactIdx.map { pairs[$0] }
        out.append(.init(amountDecimal: matched?.raw ?? enteredRaw, count: matched?.count ?? 0, isEntered: true, withinBalance: balance == nil || entered <= balance!))
        out.append(contentsOf: above.map { .init(amountDecimal: $0.raw, count: $0.count, isEntered: false, withinBalance: balance == nil || $0.amount <= balance!) })
        return out
    }

    private static func absDec(_ v: Decimal) -> Decimal { v < 0 ? -v : v }
}

public enum ShieldedDecimalParser {
    private static let posixLocale = Locale(identifier: "en_US_POSIX")

    public static func parsePOSIX(_ raw: String) -> Decimal? {
        let s = raw.trimmingCharacters(in: .whitespacesAndNewlines); guard !s.isEmpty else { return nil }
        var seenDot = false
        for (i, sc) in s.unicodeScalars.enumerated() {
            if i == 0, sc == "-" { continue }
            if sc == "." { if seenDot { return nil }; seenDot = true; continue }
            guard (48...57).contains(sc.value) else { return nil }
        }
        guard let d = Decimal(string: s, locale: posixLocale), !d.isNaN else { return nil }
        return d
    }

    public static func parsePositiveAmount(_ raw: String) -> Decimal? {
        var cleaned = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if let lastComma = cleaned.lastIndex(of: ","), let lastDot = cleaned.lastIndex(of: ".") {
            cleaned = lastComma > lastDot
                ? cleaned.replacingOccurrences(of: ".", with: "").replacingOccurrences(of: ",", with: ".")
                : cleaned.replacingOccurrences(of: ",", with: "")
        } else if cleaned.contains(",") {
            let parts = cleaned.split(separator: ",", omittingEmptySubsequences: false)
            let isGrouping = parts.count >= 2 && (1...3).contains(parts[0].count) && parts[0] != "0" && parts.dropFirst().allSatisfy { $0.count == 3 }
            cleaned = isGrouping ? cleaned.replacingOccurrences(of: ",", with: "") : (parts.count == 2 ? cleaned.replacingOccurrences(of: ",", with: ".") : cleaned)
        }
        guard !cleaned.isEmpty, cleaned.count <= 64, !cleaned.hasPrefix("-"), let v = parsePOSIX(cleaned), v > 0 else { return nil }
        return v
    }

    public static func formattedDisplay(_ raw: String, maxFractionDigits: Int = 6) -> String {
        let s = raw.trimmingCharacters(in: .whitespacesAndNewlines); guard let parsed = parsePOSIX(s) else { return s }
        let places = max(0, maxFractionDigits), neg = s.hasPrefix("-")
        let parts = (neg ? String(s.dropFirst()) : s).split(separator: ".", maxSplits: 1, omittingEmptySubsequences: false)
        let wholeClean = String((parts.first.map(String.init) ?? "0").drop(while: { $0 == "0" })), whole = wholeClean.isEmpty ? "0" : wholeClean
        var frac = parts.count > 1 ? String(parts[1].prefix(places)) : ""; while frac.last == "0" { frac.removeLast() }
        if whole == "0" && frac.isEmpty { return parsed > 0 ? (places == 0 ? "<1" : "<0.\(String(repeating: "0", count: places - 1))1") : "0" }
        let grouped = groupDigits(whole), pfx = neg ? "−" : ""
        return frac.isEmpty ? "\(pfx)\(grouped)" : "\(pfx)\(grouped).\(frac)"
    }

    private static func groupDigits(_ digits: String) -> String {
        var groups: [Substring] = [], end = digits.endIndex
        while end > digits.startIndex { let start = digits.index(end, offsetBy: -3, limitedBy: digits.startIndex) ?? digits.startIndex; groups.insert(digits[start..<end], at: 0); end = start }
        return groups.joined(separator: ",")
    }
}

public enum ShieldedWalletPhase2Codec {
    public static func decoder() -> JSONDecoder { let d = JSONDecoder(); d.keyDecodingStrategy = .convertFromSnakeCase; return d }
    public static func encoder() -> JSONEncoder { let e = JSONEncoder(); e.outputFormatting = [.sortedKeys]; return e }
}
