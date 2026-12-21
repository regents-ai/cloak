import Foundation

enum IMDSection: String, CaseIterable, Identifiable, Sendable {
    case workers, request, activity, settings
    var id: Self { self }

    var title: String {
        switch self {
        case .workers: "Workers"
        case .request: "Request"
        case .activity: "Activity"
        case .settings: "Wallet & Settings"
        }
    }
}

enum IMDActivityFilter: String, CaseIterable, Identifiable, Sendable {
    case all = "Network", watching = "Watching", mine = "Mine"
    var id: Self { self }
}

enum IMDTone: String, Codable, Sendable {
    case ready, working, attention, blocked, off

    var tone: Tone {
        switch self {
        case .ready: .ready
        case .working: .working
        case .attention: .attention
        case .blocked: .blocked
        case .off: .off
        }
    }
}

enum IMDRoute: Hashable, Codable, Sendable {
    case workers, wallet(String), worker(UInt64), activity, job(UUID), goal(UUID)

    var section: IMDSection {
        switch self {
        case .workers, .wallet, .worker: .workers
        case .activity, .job, .goal: .activity
        }
    }

    var title: String {
        switch self {
        case .workers: "Workers"
        case .wallet: "Watched wallet"
        case .worker(let seat): "Seat #\(seat)"
        case .activity: "Activity"
        case .job: "Job"
        case .goal: "Goal"
        }
    }

    var isWatchTarget: Bool {
        switch self {
        case .wallet, .worker: true
        default: false
        }
    }

    /// Cross-tab safe lookup parser (SM-13 trailing `/` + R-1 cross-section routing + BU-14 cap).
    static func lookup(_ input: String) -> Self? {
        let value = input.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !value.isEmpty, value.count <= 256 else { return nil }
        if value.utf8.count == 42,
           value.hasPrefix("0x") || value.hasPrefix("0X"),
           value.dropFirst(2).allSatisfy({ $0.isASCII && $0.isHexDigit }) {
            return .wallet("0x" + value.dropFirst(2).lowercased())
        }
        if value.hasPrefix("https://explorer.imd.fun/") {
            let rest = String(value.dropFirst("https://explorer.imd.fun/".count))
            guard !rest.contains("?"), !rest.contains("#") else { return nil }
            let clean = rest.hasSuffix("/") ? String(rest.dropLast()) : rest
            let parts = clean.split(separator: "/", omittingEmptySubsequences: false)
            guard parts.count == 2, let id = UUID(uuidString: String(parts[1])) else { return nil }
            if parts[0] == "jobs" { return .job(id) }
            if parts[0] == "goals" { return .goal(id) }
            return nil
        }
        if let id = UUID(uuidString: value) { return .job(id) }
        let seatRaw = value.hasPrefix("#") ? String(value.dropFirst()) : value
        if !seatRaw.isEmpty,
           seatRaw.allSatisfy({ $0.isASCII && $0.isNumber }),
           let seat = UInt64(seatRaw) {
            return .worker(seat)
        }
        return nil
    }

    private enum CodingKeys: String, CodingKey { case kind, value }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .kind) {
        case "workers": self = .workers
        case "wallet": self = .wallet(try c.decode(String.self, forKey: .value))
        case "worker": self = .worker(try c.decode(UInt64.self, forKey: .value))
        case "activity": self = .activity
        case "job": self = .job(try c.decode(UUID.self, forKey: .value))
        case "goal": self = .goal(try c.decode(UUID.self, forKey: .value))
        default:
            throw DecodingError.dataCorruptedError(
                forKey: .kind, in: c, debugDescription: "Unknown IMDRoute kind"
            )
        }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .workers:
            try c.encode("workers", forKey: .kind)
        case .wallet(let addr):
            try c.encode("wallet", forKey: .kind)
            try c.encode(addr, forKey: .value)
        case .worker(let seat):
            try c.encode("worker", forKey: .kind)
            try c.encode(seat, forKey: .value)
        case .activity:
            try c.encode("activity", forKey: .kind)
        case .job(let id):
            try c.encode("job", forKey: .kind)
            try c.encode(id.uuidString.lowercased(), forKey: .value)
        case .goal(let id):
            try c.encode("goal", forKey: .kind)
            try c.encode(id.uuidString.lowercased(), forKey: .value)
        }
    }
}

struct IMDWatchEntry: Decodable, Identifiable, Equatable, Sendable {
    let kind, value: String
    let label: String?
    let addedAt: String

    var id: String { "\(kind):\(value)" }

    var route: IMDRoute? {
        if kind == "wallet" { return .wallet(value) }
        if kind == "seat", let seat = UInt64(value) { return .worker(seat) }
        return nil
    }
}

struct IMDCapabilityMatrix: Decodable, Equatable, Sendable {
    let publicReadsAllowed: Bool
    let unknownServerActions: [String]
    let summary: String
    let blockedReason: String?
}

struct IMDProgress: Decodable, Equatable, Sendable {
    let unit: String
    let accepted, total: UInt64
}

struct IMDFactRow: Decodable, Equatable, Sendable {
    let label, value: String
    let tone: IMDTone?
    let copyable: Bool
}

struct IMDListRow: Decodable, Equatable, Sendable {
    let title, detail, status: String
    let tone: IMDTone
    let target: IMDRoute?
    let fullTitle, middleTruncate: Bool
    let copyLabel, copyValue: String?

    static func simple(
        _ title: String, detail: String, status: String, tone: IMDTone, target: IMDRoute?
    ) -> Self {
        Self(
            title: title, detail: detail, status: status, tone: tone, target: target,
            fullTitle: false, middleTruncate: false, copyLabel: nil, copyValue: nil
        )
    }
}

struct IMDPageSection: Decodable, Equatable, Sendable {
    let title: String
    let headline: String?
    let progress: IMDProgress?
    let facts: [IMDFactRow]
    let rows: [IMDListRow]
    let collapsible: Bool
    let emptyText, footer: String?
}

struct IMDPageView: Decodable, Equatable, Sendable {
    let summary, draftContext: String
    let observedAt, workerState: String?
    let phaseMismatch: Bool
    let sections: [IMDPageSection]

    static func singleSection(title: String, rows: [IMDListRow], emptyText: String) -> Self {
        let sec = IMDPageSection(
            title: title, headline: nil, progress: nil, facts: [], rows: rows,
            collapsible: false, emptyText: emptyText, footer: nil
        )
        return Self(
            summary: title, draftContext: "", observedAt: nil, workerState: nil,
            phaseMismatch: false, sections: [sec]
        )
    }
}

struct IMDInspectReply: Decodable, Equatable, Sendable {
    let route: IMDRoute
    let page: IMDPageView
    let summary: String
    let previousSummary: String?
    let receivedAt, asOf: String
    let fromCache: Bool
    let versionProtocol: UInt64
    let versionCommit: String?
    let capabilities: IMDCapabilityMatrix
    let safeChatDraftFresh, safeChatDraftStale: String
}

struct IMDWorkspaceState: Decodable, Equatable, Sendable {
    let watchedCount: Int
    let capabilities: IMDCapabilityMatrix
    let watchlist: [IMDWatchEntry]
}

struct IMDDraftLeakScan: Decodable, Equatable, Sendable {
    let passed: Bool
    let secretCount, piiCount: Int
    let findings: [String]
    let advisoryDisclaimer: String
}

struct IMDDraftCheckReply: Decodable, Equatable, Sendable {
    let outputKind, draftCheckToken: String
    let disclosureScan: IMDDraftLeakScan
    let browserHandoffUrl: String
    let publicSourceUrl: String?
    let boundaryNotice: String
}

struct IMDSecretBackingStatus: Codable, Equatable, Sendable {
    let backing, label, description: String
    let isOsManaged, degradedFallback: Bool
    let warning: String?
}

struct IMDLocalWalletStatus: Codable, Equatable, Sendable {
    let configured: Bool
    let address: String?
    let backing: IMDSecretBackingStatus
}

struct IMDOnChainWalletStatus: Codable, Equatable, Sendable {
    let chainId: UInt64
    let payerAddress, payerKind, tokenAddress, tokenSymbol: String
    let tokenDecimals: UInt8
    let tokenBalanceAtomic, tokenBalanceDisplay: String
    let permit2AllowanceAtomic, permit2AllowanceDisplay: String
    let unlimitedAllowanceDetected: Bool
    let ethBalanceWei, ethBalanceDisplay: String
    let hasMinimumGas: Bool
}

struct IMDPermit2TxReceipt: Codable, Equatable, Sendable {
    let txHash: String
    let chainId: UInt64
    let payer, tokenAddress, spender, amountAtomic: String
    let isRevoke: Bool
}

struct IMDTokenCapRule: Codable, Equatable, Sendable {
    let chainId: UInt64
    let tokenAddress, perRequestCapAtomic, cumulativeCapAtomic, cumulativeSpentAtomic: String
}

struct IMDTokenSpendPolicy: Codable, Equatable, Sendable {
    let allowedChains: [UInt64]
    let allowedRecipients: [String]
    let mainnetOptInRequired: Bool
    let rules: [String: IMDTokenCapRule]
}

struct IMDGoalBounds: Codable, Equatable, Sendable {
    let maxSteps: UInt32
    let allowPurchasedChildJobs: Bool
}

struct IMDProposalStateDTO: Codable, Equatable, Sendable {
    let state: String
    let operationId: String?
    let reason: String?
}

struct IMDRequestProposal: Codable, Equatable, Identifiable, Sendable {
    let proposalId, outputKind, brief: String
    let publicSourceUrl: String?
    let goalBounds: IMDGoalBounds?
    let draftCheckToken, boundaryNotice: String
    let state: IMDProposalStateDTO
    let createdAt, updatedAt: String

    var id: String { proposalId }
    var isPending: Bool { state.state == "prepared" }
}

struct IMDRemotePreflightResult: Codable, Equatable, Sendable {
    let kind, normalizedInputHash: String
    let blockers, suggestions: [String]
    let planSummary: String?
    let effectiveMaxSteps: UInt32?
    let proposesPurchasedChildJobs: Bool
}

struct IMDReviewedPaymentInput: Codable, Equatable, Sendable {
    let normalizedInputHash, payer, quoteId, quoteHash, action: String
    let chainId: UInt64
    let tokenAddress, amountAtomic, payTo: String
    let expiresAt: UInt64
}

struct IMDPreparedQuote: Codable, Equatable, Sendable {
    let operationId, requestKey, orderId, bearerSecretId: String
    let resource, requesterScopeHash, policyVersion: String
    let validAfter: UInt64
    let review: IMDReviewedPaymentInput
    let reviewedPayloadHash: String
}

struct IMDOrderPaymentTrackDTO: Codable, Equatable, Sendable {
    let state: String
    let txHash: String?
    let amountAtomic: String?
    let payer: String?
    let reason: String?
}

struct IMDOrderAdmissionTrackDTO: Codable, Equatable, Sendable {
    let state: String
    let jobId: UUID?
    let goalId: UUID?
    let reason: String?
    let refundStatus: String?
}

struct IMDOrderStatusSummary: Codable, Equatable, Identifiable, Sendable {
    let operationId: String
    let orderId: String?
    let chainId: UInt64
    let tokenAddress, amountAtomic, payTo: String
    let paymentTrack: IMDOrderPaymentTrackDTO
    let admissionTrack: IMDOrderAdmissionTrackDTO
    let createdAt, updatedAt: String

    var id: String { operationId }
    var isUncertain: Bool {
        paymentTrack.state == "signedPending" || paymentTrack.state == "uncertain"
    }
    var needsReconcile: Bool {
        if paymentTrack.state == "refunded" { return false }
        if paymentTrack.state == "confirmed" && admissionTrack.state == "accepted"
            && (admissionTrack.jobId != nil || admissionTrack.goalId != nil)
        {
            return false
        }
        return isUncertain
            || (paymentTrack.state == "confirmed" && admissionTrack.state == "refusedAfterPayment")
            || (paymentTrack.state == "confirmed" && admissionTrack.state == "accepted")
    }
    var targetRoute: IMDRoute? {
        if let jid = admissionTrack.jobId { return .job(jid) }
        if let gid = admissionTrack.goalId { return .goal(gid) }
        return nil
    }
}

struct IMDJournalSnapshot: Codable, Equatable, Sendable {
    let policy: IMDTokenSpendPolicy
    let orders: [IMDOrderStatusSummary]
    let proposals: [IMDRequestProposal]
    let hasUncertain: Bool
}

/// Verified Ethereum Mainnet IMD treasury recipient (`api.imd.fun/openapi.json`).
let imdCanonicalPayTo = "0x4e0fA57bDe726079356537e2f34D671e9F41adbc"

enum IMDWatchPortfolioState: Equatable, Sendable {
    case empty
    case walletsOnly(Int)
    case seatsOnly(Int)
    case both(wallets: Int, seats: Int)
}

enum IMDWalletSeatOwnership: Equatable, Sendable {
    case unchecked
    case noneOwned
    case ownsSeats([UInt64])
}

enum IMDLocalAccountReadiness: Equatable, Sendable {
    case corrupted(String)
    case notCreated
    case createdUnchecked
    case contractUnsupported
    case needsFunding(missingIMD: Bool, missingGas: Bool)
    case needsSpendPolicy
    case lockedByUncertainOrders(Int)
    case unlimitedPermit2
    case needsPermit2
    case ready
}

/// Parses a single target or a batch of comma/semicolon/whitespace-separated external `0x`
/// wallets and/or numeric `#seat` IDs (1..50 items). Returns `nil` if empty or any item is invalid.
func imdParseWatchBatch(_ raw: String) -> [IMDRoute]? {
    let tokens = raw
        .split { $0 == "," || $0 == ";" || $0.isWhitespace }
        .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
        .filter { !$0.isEmpty }
    guard !tokens.isEmpty, tokens.count <= 50 else { return nil }
    var out: [IMDRoute] = []
    for tok in tokens {
        guard let route = IMDRoute.lookup(tok), route.isWatchTarget else { return nil }
        if !out.contains(route) { out.append(route) }
    }
    return out
}

func imdCount(_ n: Int, _ singular: String, _ plural: String? = nil) -> String {
    "\(n.formatted()) \(n == 1 ? singular : (plural ?? "\(singular)s"))"
}

/// Exact unsigned integer string comparison (zero Double coercion).
func imdCompareAtomic(_ lhs: String, _ rhs: String) -> ComparisonResult {
    let aRaw = lhs.trimmingCharacters(in: .whitespacesAndNewlines).drop(while: { $0 == "0" })
    let bRaw = rhs.trimmingCharacters(in: .whitespacesAndNewlines).drop(while: { $0 == "0" })
    let a = aRaw.isEmpty ? "0" : String(aRaw)
    let b = bRaw.isEmpty ? "0" : String(bRaw)
    if a.count != b.count { return a.count < b.count ? .orderedAscending : .orderedDescending }
    if a == b { return .orderedSame }
    return a < b ? .orderedAscending : .orderedDescending
}

private func imdGroupWholeDigits(_ whole: String) -> String {
    guard whole.count > 3 else { return whole }
    var grouped = ""
    let chars = Array(whole)
    for (idx, ch) in chars.enumerated() {
        let remaining = chars.count - idx
        if idx > 0 && remaining % 3 == 0 { grouped.append(",") }
        grouped.append(ch)
    }
    return grouped
}

/// Exact decimal string to atomic integer string converter (zero Double/f64 coercion).
func imdDecimalToAtomicString(_ raw: String, decimals: Int = 18) -> String? {
    let t = raw.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: ",", with: "")
    guard !t.isEmpty, !t.hasPrefix("-"), !t.hasPrefix("+") else { return nil }
    let parts = t.split(separator: ".", maxSplits: 2, omittingEmptySubsequences: false)
    guard parts.count <= 2 else { return nil }
    let whole = String(parts[0])
    let frac = parts.count == 2 ? String(parts[1]) : ""
    guard (!whole.isEmpty || !frac.isEmpty),
          whole.allSatisfy({ $0.isASCII && $0.isNumber }),
          frac.allSatisfy({ $0.isASCII && $0.isNumber }),
          frac.count <= decimals
    else { return nil }
    let paddedFrac = frac + String(repeating: "0", count: decimals - frac.count)
    let combined = (whole.isEmpty ? "0" : whole) + paddedFrac
    let trimmed = String(combined.drop(while: { $0 == "0" }))
    return trimmed.isEmpty ? "0" : trimmed
}

/// Exact atomic integer string to human-readable token display (zero Double/f64 coercion).
func imdFormatAtomicDisplay(
    _ atomic: String,
    decimals: Int = 18,
    symbol: String = "IMD",
    grouped: Bool = true,
    maxFractionDigits: Int? = 6
) -> String {
    let digits = atomic.trimmingCharacters(in: .whitespacesAndNewlines)
    let suffix = symbol.isEmpty ? "" : " \(symbol)"
    guard !digits.isEmpty, digits.allSatisfy({ $0.isASCII && $0.isNumber }) else {
        return "\(atomic)\(suffix)"
    }
    if decimals == 0 {
        let clean = String(digits.drop(while: { $0 == "0" }))
        let shown = clean.isEmpty ? "0" : (grouped ? imdGroupWholeDigits(clean) : clean)
        return "\(shown)\(suffix)"
    }
    let padded = digits.count <= decimals
        ? String(repeating: "0", count: decimals - digits.count + 1) + digits
        : digits
    let splitIdx = padded.index(padded.endIndex, offsetBy: -decimals)
    let whole = String(padded[..<splitIdx]).drop(while: { $0 == "0" })
    let wholeRaw = whole.isEmpty ? "0" : String(whole)
    let wholeStr = grouped ? imdGroupWholeDigits(wholeRaw) : wholeRaw
    let fracRaw = String(padded[splitIdx...])
    let fracTrimmed = String(fracRaw.reversed().drop(while: { $0 == "0" }).reversed())
    if fracTrimmed.isEmpty { return "\(wholeStr)\(suffix)" }
    let shownFrac = if let cap = maxFractionDigits, fracTrimmed.count > cap {
        String(fracTrimmed.prefix(cap))
    } else {
        fracTrimmed
    }
    return "\(wholeStr).\(shownFrac)\(suffix)"
}

/// Verified Ethereum Mainnet IMD ERC-20 token address (`eip155:1`).
let imdMainnetTokenAddress = "0xd34a99bc0f67ae1bbd63c660e6d0b0dd03e263b7"

/// Lossless atomic integer formatting: preserves all significant trimmed decimal digits (zero Double).
func imdFormatExactAtomic(
    _ atomic: String,
    decimals: Int = 18,
    symbol: String = "IMD",
    grouped: Bool = true
) -> String {
    imdFormatAtomicDisplay(
        atomic, decimals: decimals, symbol: symbol, grouped: grouped, maxFractionDigits: nil
    )
}

private let imdISOFractional = Date.ISO8601FormatStyle(includingFractionalSeconds: true)
private let imdISOStandard = Date.ISO8601FormatStyle()

func imdDate(_ value: String) -> Date? {
    let parsed = (try? imdISOFractional.parse(value)) ?? (try? imdISOStandard.parse(value))
    guard let parsed, parsed.timeIntervalSince1970 >= 1_577_836_800 else { return nil }
    return parsed
}
