#if CLOAK_SHIELDED_WALLET_DEV || DEBUG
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

public struct PoolAnonymitySnapshot: ShieldedRPCModel, Hashable, Sendable {
    public static let defaultHonestDisclaimer = "Event counts measure deposits and withdrawals in the window—not distinct depositors. One participant can create multiple events, and real privacy also depends on timing, gas funding, and surrounding traffic."
    public static let maxFutureClockSkewSeconds: Int64 = 300
    public let chainId: UInt64; public let asOfUnix: Int64; public let staleAfterSeconds: Int
    public let buckets: [PoolBucketStat]; public let isDistinctDepositorEstimate: Bool; public let disclaimer: String
    enum CodingKeys: String, CodingKey { case chainId, asOfUnix, staleAfterSeconds, buckets, isDistinctDepositorEstimate, disclaimer }

    public init(chainId: UInt64, asOfUnix: Int64, staleAfterSeconds: Int, buckets: [PoolBucketStat], isDistinctDepositorEstimate: Bool = false, disclaimer: String = PoolAnonymitySnapshot.defaultHonestDisclaimer) {
        self.chainId = chainId; self.asOfUnix = asOfUnix; self.staleAfterSeconds = staleAfterSeconds; self.buckets = buckets; self.isDistinctDepositorEstimate = isDistinctDepositorEstimate
        self.disclaimer = disclaimer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? Self.defaultHonestDisclaimer : disclaimer
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        chainId = try c.decode(UInt64.self, forKey: .chainId); asOfUnix = try c.decode(Int64.self, forKey: .asOfUnix)
        staleAfterSeconds = try c.decode(Int.self, forKey: .staleAfterSeconds); buckets = try c.decode([PoolBucketStat].self, forKey: .buckets)
        isDistinctDepositorEstimate = try c.decodeIfPresent(Bool.self, forKey: .isDistinctDepositorEstimate) ?? false
        let raw = try c.decodeIfPresent(String.self, forKey: .disclaimer) ?? ""
        disclaimer = raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? Self.defaultHonestDisclaimer : raw
    }

    public func ageSeconds(nowUnix: Int64) -> Int64 { max(0, nowUnix - asOfUnix) }
    public func isAheadOfClock(nowUnix: Int64) -> Bool { asOfUnix > 0 && (asOfUnix - nowUnix) > Self.maxFutureClockSkewSeconds }
    public func isStale(nowUnix: Int64) -> Bool { asOfUnix <= 0 || staleAfterSeconds <= 0 || isAheadOfClock(nowUnix: nowUnix) || (nowUnix - asOfUnix) > Int64(staleAfterSeconds) }

    public var availableTokenSymbols: [String] {
        var totals: [String: (display: String, count: Int)] = [:]
        for b in buckets { let k = b.tokenSymbol.uppercased(), e = totals[k]; totals[k] = (e?.display ?? b.tokenSymbol, (e?.count ?? 0) + b.totalEventCount) }
        return totals.values.sorted { $0.count != $1.count ? $0.count > $1.count : $0.display.localizedStandardCompare($1.display) == .orderedAscending }.map(\.display)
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
        let cleaned = raw.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: ",", with: "")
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
#endif
