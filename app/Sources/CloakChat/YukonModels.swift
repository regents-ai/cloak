import Foundation

public struct YukonObjective: Codable, Equatable, Sendable {
    public let name, direction: String
}

public struct YukonDetailLine: Codable, Equatable, Sendable {
    public let text: String
    public let mono: Bool
}

/// Thin Codable DTOs decoded from `cloak-core::yukon` FFI replies and owner-only caches.
public struct YukonTrack: Codable, Identifiable, Equatable, Sendable {
    public enum Host: String, CaseIterable, Sendable {
        case development = "Mac development", linux = "Linux required", unknown = "Check requirements"
    }

    public let id: UUID
    public let name, status, title, requirements, measure, evalKey: String
    public let challengeId: UUID?
    public let page, pilot, description, sourceUrl, closesAt: String?
    public let crypto, linuxRequired, canInspect: Bool
    public let editablePaths: [String]?
    public let objectives: [YukonObjective]?
    public let maxSubmissionBytes: UInt64?
    public let bestScoreValue: Double?
    public let higherIsBetter: Bool?
    public let summaryLines: [String]
    public let ruleLines: [YukonDetailLine]

    public var labinius: Bool { pilot == "arm" || pilot == "x86" }
    public var isArmPilot: Bool { pilot == "arm" }
    public var deadline: Date? { closesAt.flatMap(yukonDate) }
    public var displayTitle: String { let t = title.trimmingCharacters(in: .whitespacesAndNewlines); return t.isEmpty ? "Untitled" : t }

    public var host: Host {
        if linuxRequired { return .linux }
        #if arch(arm64)
        if pilot == "arm" || pilot == "inkling" { return .development }
        #endif
        return .unknown
    }

    public func matches(_ input: String) -> Bool {
        let q = input.trimmingCharacters(in: .whitespacesAndNewlines)
        if q.isEmpty { return true }
        if let uuid = UUID(uuidString: q) { return id == uuid || challengeId == uuid }
        if let url = URL(string: q), let scheme = url.scheme?.lowercased(), !scheme.isEmpty {
            let host = url.host?.lowercased()
            let segs = url.pathComponents.filter { $0 != "/" }
            return scheme == "https" && (host == "yukon.org" || host == "www.yukon.org")
                && segs.count == 1 && page == segs[0].lowercased() && url.query == nil && url.fragment == nil
        }
        return q.contains("/") ? (name == q) : (title.localizedCaseInsensitiveContains(q) || name.localizedCaseInsensitiveContains(q))
    }

    public func state(at now: Date) -> String {
        if status == "closed" || (deadline.map { $0 <= now } == true) { return "Closed" }
        if status == "open" && (closesAt == nil || deadline != nil) { return "Open" }
        if status == "paused" || status == "failed" { return status.capitalized }
        let cleaned = status.components(separatedBy: .newlines).map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }.joined(separator: " ")
        return cleaned.isEmpty ? "Unknown" : "Unknown · \(cleaned)"
    }
}

public struct YukonReceipt: Codable, Identifiable, Equatable, Sendable {
    public let id, benchmarkId: UUID
    public let solver, decision: String
    public let solverAccountId: UUID?
    public let createdAt, promotionStatus, score, claimedScoreText: String?
    public let scoreValue: Double?
    public let objectiveValues: [Double]?
    public let isAccepted: Bool?
    public let submittedRev, evaluatedRev, promotedRev: String?
    public let details: [YukonDetailLine]
    public var displaySolver: String { let s = solver.trimmingCharacters(in: .whitespacesAndNewlines); return s.isEmpty ? "Unknown solver" : s }

    public func matches(_ query: String) -> Bool {
        if query.isEmpty { return true }
        if let uuid = UUID(uuidString: query) { return id == uuid || solverAccountId == uuid }
        return solver.localizedCaseInsensitiveContains(query) || id.uuidString.localizedCaseInsensitiveContains(query)
    }
}

public struct YukonPinnedReceipt: Codable, Equatable, Sendable {
    public let receipt: YukonReceipt
    public let savedAt: Date
    public var lastSeenAt: Date
    public var missingSince: Date?
}

public struct YukonFrontierPoint: Codable, Identifiable, Equatable, Sendable {
    public let id: UUID
    public let solver, scoreText: String
    public let createdAt: String?
    public let scoreValue: Double
    public let isRecord, promoted: Bool

    public init(
        id: UUID, solver: String, createdAt: String? = nil,
        scoreText: String, scoreValue: Double, isRecord: Bool, promoted: Bool
    ) {
        self.id = id
        self.solver = solver
        self.createdAt = createdAt
        self.scoreText = scoreText
        self.scoreValue = scoreValue
        self.isRecord = isRecord
        self.promoted = promoted
    }
}

public struct YukonParetoPoint: Codable, Identifiable, Equatable, Sendable {
    public let id: UUID
    public let solver: String
    public let x, y: Double
    public let onFrontier, promoted: Bool

    public init(id: UUID, solver: String, x: Double, y: Double, onFrontier: Bool, promoted: Bool) {
        self.id = id
        self.solver = solver
        self.x = x
        self.y = y
        self.onFrontier = onFrontier
        self.promoted = promoted
    }
}

public struct YukonLeaderboard: Codable, Equatable, Sendable {
    public let leaderIds: [UUID]
    public let unrankedReason: String?
    public let evalKey: String
    public let frontier: [YukonFrontierPoint]
    public let paretoPoints: [YukonParetoPoint]

    public init(
        leaderIds: [UUID], unrankedReason: String? = nil, evalKey: String,
        frontier: [YukonFrontierPoint] = [], paretoPoints: [YukonParetoPoint] = []
    ) {
        self.leaderIds = leaderIds
        self.unrankedReason = unrankedReason
        self.evalKey = evalKey
        self.frontier = frontier
        self.paretoPoints = paretoPoints
    }

    private enum CodingKeys: String, CodingKey { case leaderIds, unrankedReason, evalKey, frontier, paretoPoints }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        leaderIds = try c.decode([UUID].self, forKey: .leaderIds)
        unrankedReason = try c.decodeIfPresent(String.self, forKey: .unrankedReason)
        evalKey = try c.decode(String.self, forKey: .evalKey)
        frontier = try c.decodeIfPresent([YukonFrontierPoint].self, forKey: .frontier) ?? []
        paretoPoints = try c.decodeIfPresent([YukonParetoPoint].self, forKey: .paretoPoints) ?? []
    }
}

public struct YukonHistory: Codable, Equatable, Sendable {
    public let submissions: [YukonReceipt]
    public let leaderboard: YukonLeaderboard
    public init(submissions: [YukonReceipt], leaderboard: YukonLeaderboard) {
        self.submissions = submissions
        self.leaderboard = leaderboard
    }
}

public struct YukonPreflightFinding: Codable, Identifiable, Equatable, Sendable {
    public var id: String { "\(path):\(line):\(kind)" }
    public let path, kind: String
    public let line: Int
}

public struct YukonPreflightReply: Codable, Equatable, Sendable {
    public var findings: [YukonPreflightFinding] = []
    public var scrubbedNotes: String?
    public var scrubbedCount: Int = 0
}

/// First-class local research hypothesis & 5-trial telemetry card persisted per track.
public struct YukonExperiment: Codable, Identifiable, Equatable, Sendable {
    public enum Status: String, CaseIterable, Codable, Sendable {
        case planned = "Planned", running = "Running", deadEnd = "Dead end", win = "Frontier win", promoted = "Promoted"
    }

    public let id: UUID
    public let createdAt: Date
    public var lens: YukonLens
    public var hypothesis, targetFile, notes: String
    public var baselineMs: Double?
    public var trialsMs: [Double]
    public var observedModel, observedRoute, recordedBy: String?
    public var observedSpendMicroUSD: UInt64
    public var status: Status

    public init(
        id: UUID = UUID(), createdAt: Date = .now, lens: YukonLens = .profiler,
        hypothesis: String, targetFile: String = "", baselineMs: Double? = nil,
        trialsMs: [Double] = [], observedModel: String? = nil, observedRoute: String? = nil,
        recordedBy: String? = nil, observedSpendMicroUSD: UInt64 = 0, status: Status = .planned, notes: String = ""
    ) {
        self.id = id
        self.createdAt = createdAt
        self.lens = lens
        self.hypothesis = hypothesis
        self.targetFile = targetFile
        self.baselineMs = baselineMs
        self.trialsMs = trialsMs
        self.observedModel = observedModel
        self.observedRoute = observedRoute
        self.recordedBy = recordedBy
        self.observedSpendMicroUSD = observedSpendMicroUSD
        self.status = status
        self.notes = notes
    }

    public static func median(of samples: [Double]) -> Double? {
        let valid = samples.filter { $0.isFinite && $0 > 0 }.sorted()
        guard !valid.isEmpty else { return nil }
        let mid = valid.count / 2
        return valid.count.isMultiple(of: 2) ? (valid[mid - 1] + valid[mid]) / 2.0 : valid[mid]
    }

    public var validTrialsMs: [Double] { trialsMs.filter { $0.isFinite && $0 > 0 }.sorted() }
    public var medianMs: Double? { Self.median(of: trialsMs) }
    public var spreadMs: (min: Double, max: Double)? {
        let valid = validTrialsMs
        guard let lo = valid.first, let hi = valid.last else { return nil }
        return (lo, hi)
    }
    public func gapToOfficial(_ official: Double?, higherWins: Bool) -> Double? {
        guard let median = medianMs, let official, official.isFinite else { return nil }
        return higherWins ? (median - official) : (official - median)
    }
}

/// Cross-Cloak campaign brief preferences persisted locally (never auto-executes or spends funds).
public struct YukonCampaignPlan: Codable, Equatable, Sendable {
    public enum FundingRail: String, CaseIterable, Codable, Sendable {
        case tempoX402 = "Tempo x402", privacyPools = "Privacy Pools v2", railgun = "RAILGUN"
        case zcash = "Zcash Orchard", stealthPayout = "ERC-5564 Stealth"
    }

    public var budgetCapUSD = "10.00"
    public var stealthPrivateCloudOnly = true
    public var localHybridTriage = true
    public var fundingRail: FundingRail = .tempoX402
    public var syncKeyfleet = false
    public var logTechtree = true
    public var usePatchbayFixes = true
    public var requireHumanApproval = true
    public init() {}
}

/// Honest session attribution distilled from live `Door.requests` for the configured agent.
public struct YukonObservedAttribution: Equatable, Sendable {
    public let requestCount, promptTokens, completionTokens, cachedPromptTokens, teeVerifiedCount, secretsBlockedCount: Int
    public let models, routes: [String]
    public let chargedMicroUSD: UInt64

    public static let empty = YukonObservedAttribution(
        requestCount: 0, models: [], routes: [], promptTokens: 0, completionTokens: 0,
        cachedPromptTokens: 0, chargedMicroUSD: 0, teeVerifiedCount: 0, secretsBlockedCount: 0
    )

    public init(
        requestCount: Int, models: [String], routes: [String], promptTokens: Int, completionTokens: Int,
        cachedPromptTokens: Int, chargedMicroUSD: UInt64, teeVerifiedCount: Int, secretsBlockedCount: Int
    ) {
        self.requestCount = requestCount
        self.models = models
        self.routes = routes
        self.promptTokens = promptTokens
        self.completionTokens = completionTokens
        self.cachedPromptTokens = cachedPromptTokens
        self.chargedMicroUSD = chargedMicroUSD
        self.teeVerifiedCount = teeVerifiedCount
        self.secretsBlockedCount = secretsBlockedCount
    }

    public var hasTraffic: Bool { requestCount > 0 }
    public var modelSummary: String { models.isEmpty ? "Unknown" : models.joined(separator: ", ") }
    public var routeSummary: String { routes.isEmpty ? "Unobserved" : routes.joined(separator: ", ") }
}

public enum YukonExportKind: String, Sendable {
    case submissionNote = "Submission note"
    case discussionDraft = "GitHub Discussion draft"
    case trackBrief = "Track research brief"
}

public struct YukonTracePolicyVerdict: Codable, Equatable, Sendable {
    public let cliVersion: String
    public let traceCaptureDisabled: Bool
    public let cliTelemetryDisabled: Bool?
    public let verifiedOff: Bool
}

/// Durable staged / proposed / approved / reconciling Yukon submission record from `cloak-core::yukon_ops`.
public struct YukonSubmissionOpDTO: Codable, Identifiable, Equatable, Sendable {
    public struct ApprovalSummary: Codable, Equatable, Sendable {
        public let expiresAtRfc3339: String
    }

    public let opId: UUID
    public let createdAt, updatedAt, phase, proposedBy: String
    public let trackId: UUID
    public let trackName, trackTitle, scopeLabel, candidateSha256: String
    public let manifestVerified: Bool
    public let totalBytes: Int
    public let files: [YukonCandidate.Entry]
    public let model, harness: String?
    public let publicNote: String
    public let coauthors, disclosures, reusedSubmissionIds: [String]?
    public let approval: ApprovalSummary?
    public let approvalDigest: String?
    public let dispatchCount: Int
    public let remoteSubmissionId: UUID?
    public let officialScore, rejectionReason, promotionStatus, statusNote: String?
    public let nativeCliSubmitEnabled: Bool

    public var id: UUID { opId }
    public static let tracePolicyCommand = "yukon version && yukon config --json"

    public func submitCommand(dryRun: Bool) -> String {
        func quote(_ value: String) -> String {
            let line = value.components(separatedBy: CharacterSet.controlCharacters.union(.newlines)).joined(separator: " ")
            return "'" + line.replacingOccurrences(of: "'", with: "'\"'\"'", options: .literal) + "'"
        }
        var parts = ["yukon", "submit"]
        let authors = (coauthors ?? []).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        if !authors.isEmpty {
            parts.append("--coauthors")
            parts.append(contentsOf: authors.map(quote))
        }
        if let reused = reusedSubmissionIds, !reused.isEmpty {
            parts.append(contentsOf: ["--dependencies-file", "dependencies.json"])
        }
        parts.append(contentsOf: ["--model", quote(model ?? ""), "--harness", quote(harness ?? ""), "--note", quote(publicNote)])
        if dryRun {
            parts.append(contentsOf: ["--dry-run", "--json"])
        } else {
            parts.append(contentsOf: ["--idempotency-key", opId.uuidString.lowercased(), "--json"])
        }
        parts.append(contentsOf: ["--", quote(trackName)])
        return parts.joined(separator: " ")
    }

    public func isApprovalExpired(at now: Date) -> Bool {
        guard phase == "approved", let raw = approval?.expiresAtRfc3339, let exp = yukonDate(raw) else { return false }
        return exp <= now
    }
    private static let phaseLabels: [String: String] = [
        "staged": "Staged", "pendingOwnerApproval": "Awaiting review", "approved": "Approved locally",
        "dispatched": "Dispatched", "checkingSubmission": "Checking receipt", "needsAttention": "Needs attention",
        "accepted": "Accepted", "rejected": "Rejected", "promoted": "Promoted", "cancelled": "Cancelled", "withdrawn": "Withdrawn",
    ]
    public var phaseLabel: String { Self.phaseLabels[phase] ?? "Unknown" }
}

public struct YukonSharedLedgerEntryDTO: Codable, Equatable, Sendable {
    public let id: UUID
    public let trackId: String
    public let createdAt: String
    public let lens: String
    public let hypothesis: String
    public let targetFile: String
    public let status: String
    public let notes: String
    public let baselineMs: Double?
    public let trialsMs: [Double]
    public let recordedBy: String?
    private static let statusPairs: [(YukonExperiment.Status, String)] = [
        (.planned, "planned"),
        (.running, "running"),
        (.deadEnd, "deadEnd"),
        (.win, "win"),
        (.promoted, "promoted"),
    ]
    public init(from exp: YukonExperiment, trackID: UUID) {
        self.id = exp.id
        self.trackId = trackID.uuidString.lowercased()
        self.createdAt = exp.createdAt.ISO8601Format()
        self.lens = exp.lens.rawValue
        self.hypothesis = exp.hypothesis
        self.targetFile = exp.targetFile
        self.baselineMs = exp.baselineMs
        self.trialsMs = exp.validTrialsMs
        self.notes = exp.notes
        self.recordedBy = exp.recordedBy
        self.status = Self.statusPairs.first { $0.0 == exp.status }?.1 ?? "planned"
    }
    public func toExperiment() -> YukonExperiment {
        YukonExperiment(
            id: id,
            createdAt: yukonDate(createdAt) ?? .now,
            lens: YukonLens(rawValue: lens) ?? .profiler,
            hypothesis: hypothesis,
            targetFile: targetFile,
            baselineMs: baselineMs,
            trialsMs: trialsMs,
            recordedBy: recordedBy,
            status: Self.statusPairs.first { $0.1 == status }?.0 ?? .planned,
            notes: notes
        )
    }
}

public struct YukonActionStep: Identifiable, Equatable, Sendable {
    public enum State: String, Equatable, Sendable {
        case ready
        case needsAction
        case blocked
        case unavailable
    }
    public enum Target: Equatable, Sendable {
        case openGeneral
        case refreshCatalog
        case refreshResults
        case openChallenges
        case openRuns
        case openSubmissions
        case openConnectedApps
        case openLocalModels
        case openCloudAI
        case openPrivateFunds
        case openYukonSetup
    }
    public let id: String
    public let title: String
    public let detail: String
    public let state: State
    public let ctaLabel: String?
    public let ctaTarget: Target?
}

public enum YukonActionGraph {
    public struct Context: Sendable {
        public var online = false
        public var needsTor = false
        public var hasCatalog = false
        public var selectedInCatalog = false
        public var canPreflightInspect = false
        public var blockedMessage: String?
        public var evaluationIssue: String?
        public var yukonCLIPath: String?
        public var selectedTrack: YukonTrack?
        public var currentCandidate: YukonCandidate?
        public var stagedOps: [YukonSubmissionOpDTO] = []
        public var gatewayOpen = false
        public var preferredAppRegistered = false
        public var preferredAppPaused = false
        public var spendCapSet = false
        public var spendCorrupt = false
        public var privateMaskOn = true
        public var stealthWanted = false
        public var stealthRouteReady = false
        public var privateFundsReady = false
        public var now: Date = .now
        public init() {}
    }

    public static func evaluate(_ c: Context) -> [YukonActionStep] {
        func mk(
            _ id: String, _ title: String, _ detail: String,
            _ st: YukonActionStep.State, _ cta: String? = nil, _ tgt: YukonActionStep.Target? = nil
        ) -> YukonActionStep { .init(id: id, title: title, detail: detail, state: st, ctaLabel: cta, ctaTarget: tgt) }
        func pl(_ n: Int, _ s: String, _ p: String) -> String { n == 1 ? "1 \(s)" : "\(n.formatted()) \(p)" }

        let access: YukonActionStep = if let blocked = c.blockedMessage {
            mk("access", "Public catalog & results", "\(blocked) Offline pre-flight and ledger still work.",
               .blocked, "Open Settings…", .openGeneral)
        } else if c.needsTor {
            mk("access", "Public catalog & results", "Start Tor to read public Yukon data (no account or funds needed).",
               .blocked, "Open Settings…", .openGeneral)
        } else if !c.hasCatalog {
            mk("access", "Public catalog & results", "No catalog saved yet. Refresh challenges (no account or funds needed).",
               .needsAction, "Refresh challenges", .refreshCatalog)
        } else {
            mk("access", "Public catalog & results", "Ready — browsing and offline pre-flight need no account or funds.", .ready)
        }
        let trackStep: YukonActionStep = {
            guard let t = c.selectedTrack else {
                return mk("track", "Choose a benchmark track", "Pick a track in Challenges for pre-flight, ledger, and rankings.",
                          .needsAction, "Choose track", .openChallenges)
            }
            if !c.selectedInCatalog {
                return mk("track", "Selected track", "Track missing from current catalog. Refresh challenges first.",
                          .blocked, "Refresh challenges", .refreshCatalog)
            }
            if let issue = c.evaluationIssue {
                return mk("track", "Track rankings", issue, .needsAction, "Refresh results", .refreshResults)
            }
            let closed = t.state(at: c.now) == "Closed"
            if let cand = c.currentCandidate {
                guard let hits = cand.preflightFindings else {
                    return mk("preflight", "Local pre-flight", "Older inventory lacks a Privacy Shield scan. Re-inspect to freeze.",
                              .needsAction, "Open Runs", .openRuns)
                }
                if !hits.isEmpty {
                    let msg = "Blocked by \(pl(hits.count, "flagged secret", "flagged secrets")). Remove secrets and re-inspect."
                    return mk("preflight", "Local pre-flight", msg, .blocked, "Open Runs", .openRuns)
                }
                if let maxB = t.maxSubmissionBytes, UInt64(cand.totalBytes) > maxB {
                    let over = (UInt64(cand.totalBytes) - maxB).formatted()
                    return mk("preflight", "Upload byte budget", "Over track upload limit by \(over) bytes. Trim files and re-inspect.",
                              .blocked, "Open Runs", .openRuns)
                }
                if closed {
                    return mk("preflight", "Track deadline passed", "Local archive is clean, but approval is blocked on closed tracks.",
                              .blocked, "Choose track", .openChallenges)
                }
                return mk("preflight", "Local pre-flight", "Clean inventory within upload budget — ready to freeze for review.", .ready)
            }
            if c.canPreflightInspect {
                let d = closed ? "Track is closed; you can still inspect locally for archival research."
                    : "Inspect your local checkout to hash files, check byte budget, and scan for secrets offline."
                return mk("preflight", "Local pre-flight", d, .needsAction, "Open Runs", .openRuns)
            }
            return mk("preflight", "Local pre-flight", "Track declared no editablePaths for local pre-flight.", .unavailable)
        }()
        let agentReasons = [
            (!c.gatewayOpen, "gateway closed or paused"), (!c.preferredAppRegistered, "agent not uniquely connected"),
            (c.preferredAppPaused, "agent paused"), (!c.spendCapSet, "daily spend cap off"),
            (c.spendCorrupt, "spend ledger needs attention"), (!c.privateMaskOn, "Private Data Mask off"),
        ].compactMap { $0.0 ? $0.1 : nil }
        let agentStep: YukonActionStep = if !agentReasons.isEmpty {
            mk("agent", "Coding agent & Incognito",
               "Needs setup before agent runs: \(agentReasons.joined(separator: ", ")). Local Models run at $0 offline.",
               .needsAction, "Connected Apps", .openConnectedApps)
        } else if c.stealthWanted && !c.stealthRouteReady {
            mk("agent", "Stealth cloud route", "Stealth cloud is on, but route is not TEE/ZDR or Local.",
               .needsAction, "Cloud AI", .openCloudAI)
        } else {
            mk("agent", "Coding agent & inference",
               c.privateFundsReady ? "Cloak Incognito, guardrails, and Private Funds ready."
                   : "Cloak Incognito ready. Local Models run at $0 or open Private Funds for cloud R&D.",
               .ready, c.privateFundsReady ? nil : "Local Models", c.privateFundsReady ? nil : .openLocalModels)
        }
        let attention = c.stagedOps.filter { $0.phase == "needsAttention" }.count
        let expired = c.stagedOps.filter { $0.isApprovalExpired(at: c.now) }.count
        let pending = c.stagedOps.filter { $0.phase == "pendingOwnerApproval" }.count
        let staged = c.stagedOps.filter { $0.phase == "staged" }.count
        let opsStep: YukonActionStep = if attention > 0 {
            mk("ops", "Submission recovery",
               "\(pl(attention, "attempt needs", "attempts need")) manual reconciliation against Yukon history (never auto-retrying).",
               .blocked, "Review submissions", .openSubmissions)
        } else if expired > 0 {
            mk("ops", "Expired local approval",
               "\(pl(expired, "local approval expired", "local approvals expired")). Re-open in Submissions for fresh review.",
               .needsAction, "Review submissions", .openSubmissions)
        } else if pending > 0 {
            mk("ops", "Owner review waiting",
               "\(pl(pending, "proposal awaits", "proposals await")) your explicit approval in Submissions.",
               .needsAction, "Review submissions", .openSubmissions)
        } else if staged > 0 {
            mk("ops", "Staged candidate",
               "\(pl(staged, "frozen candidate needs", "frozen candidates need")) explicit model/harness attribution before review.",
               .needsAction, "Review submissions", .openSubmissions)
        } else if c.yukonCLIPath == nil {
            mk("ops", "External Yukon submission",
               "Yukon CLI not detected. Browsing & pre-flight work without it; set up yukon.org when ready to submit.",
               .unavailable, c.online ? "Yukon setup" : nil, c.online ? .openYukonSetup : nil)
        } else {
            mk("ops", "Manual submission",
               "Check trace capture and the dry run in Submissions. Only you can run the submit command.", .unavailable)
        }
        return [access, trackStep, agentStep, opsStep]
    }
}

public func yukonDate(_ value: String) -> Date? {
    let parsed = (try? Date(value, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)))
        ?? (try? Date(value, strategy: .iso8601))
    return parsed.flatMap { $0.timeIntervalSince1970 >= 1_577_836_800 ? $0 : nil }
}
