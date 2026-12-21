import CloakControl
import CloakFFI
import Foundation
import Observation

public struct YukonTrackState: Codable, Sendable {
    public var candidates: [YukonCandidate]
    public var history: YukonHistory?
    public var resultsDate: Date?
    public var savedReceipt: YukonPinnedReceipt?
    public var experiments: [YukonExperiment]

    public init(
        candidates: [YukonCandidate] = [], history: YukonHistory? = nil,
        resultsDate: Date? = nil, savedReceipt: YukonPinnedReceipt? = nil,
        experiments: [YukonExperiment] = []
    ) {
        self.candidates = candidates
        self.history = history
        self.resultsDate = resultsDate
        self.savedReceipt = savedReceipt
        self.experiments = experiments
    }

    private enum CodingKeys: String, CodingKey { case candidates, history, resultsDate, savedReceipt, experiments }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        candidates = try c.decodeIfPresent([YukonCandidate].self, forKey: .candidates) ?? []
        history = try c.decodeIfPresent(YukonHistory.self, forKey: .history)
        resultsDate = try c.decodeIfPresent(Date.self, forKey: .resultsDate)
        savedReceipt = try c.decodeIfPresent(YukonPinnedReceipt.self, forKey: .savedReceipt)
        experiments = try c.decodeIfPresent([YukonExperiment].self, forKey: .experiments) ?? []
    }
}

public struct YukonCacheFile: Codable, Sendable {
    public var tracks: [YukonTrack]
    public var catalogDate: Date?
    public var selected: YukonTrack?
    public var byTrack: [UUID: YukonTrackState]
    public var campaign: YukonCampaignPlan

    public init(
        tracks: [YukonTrack] = [], catalogDate: Date? = nil, selected: YukonTrack? = nil,
        byTrack: [UUID: YukonTrackState] = [:], campaign: YukonCampaignPlan = YukonCampaignPlan()
    ) {
        self.tracks = tracks
        self.catalogDate = catalogDate
        self.selected = selected
        self.byTrack = byTrack
        self.campaign = campaign
    }

    private enum CodingKeys: String, CodingKey { case tracks, catalogDate, selected, byTrack, campaign }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        tracks = try c.decodeIfPresent([YukonTrack].self, forKey: .tracks) ?? []
        catalogDate = try c.decodeIfPresent(Date.self, forKey: .catalogDate)
        selected = try c.decodeIfPresent(YukonTrack.self, forKey: .selected)
        byTrack = try c.decodeIfPresent([UUID: YukonTrackState].self, forKey: .byTrack) ?? [:]
        campaign = try c.decodeIfPresent(YukonCampaignPlan.self, forKey: .campaign) ?? YukonCampaignPlan()
    }
}

public struct YukonFFIReply: Decodable, Sendable {
    public let kind: String
    public var tracks: [YukonTrack]?
    public var submissions: [YukonReceipt]?
    public var leaderboard: YukonLeaderboard?
    public var content, fetchedAt: String?
    public var retryAfterSecs: UInt64?
}

@MainActor @Observable
public final class YukonStore {
    public enum Page: String, CaseIterable, Sendable {
        case challenges = "Challenges", runs = "Runs", submissions = "Submissions", settings = "Settings"
    }

    public enum ActiveOp: Equatable, Sendable {
        case idle, catalog(String), results(String), inspect(Bool), guidance(String)

        public var requestID: String? {
            switch self {
            case .catalog(let id), .results(let id), .guidance(let id): id
            default: nil
            }
        }

        public var label: String? {
            switch self {
            case .idle: nil
            case .catalog: "Reading challenges…"
            case .results: "Reading results…"
            case .inspect(let rev): rev ? "Rechecking files for review…" : "Inspecting local files…"
            case .guidance: "Downloading and verifying Regents guidance (6,946 bytes)…"
            }
        }
    }

    public struct TransportPolicy: Equatable, Sendable {
        public let visible: Bool
        public let securityProfile: String
        public let offline, viaTor: Bool
        public let torProxy: String?

        public init(visible: Bool, securityProfile: String, offline: Bool, viaTor: Bool, torProxy: String?) {
            self.visible = visible
            self.securityProfile = securityProfile
            self.offline = offline
            self.viaTor = viaTor
            self.torProxy = torProxy
        }

        public var isOnline: Bool { visible && !offline && securityProfile == "privateCloud" && (!viaTor || torProxy != nil) }
        public var needsTor: Bool { visible && blockedMessage == nil && viaTor && torProxy == nil }
        public var blockedMessage: String? {
            guard visible else { return nil }
            if offline { return "Offline Session is on. Yukon reads are paused." }
            return securityProfile == "privateCloud" ? nil : "Public Yukon reads require All modes in Settings → General → Connections."
        }
    }

    public typealias ReadHandler = @Sendable (_ request: [String: String], _ policy: TransportPolicy) async throws -> YukonFFIReply
    public typealias CancelHandler = @Sendable (_ requestID: String) -> Void
    public typealias WriteStateHandler = @Sendable (_ data: Data, _ file: URL) throws -> Void
    public typealias WriteSkillHandler = @Sendable (_ content: String) throws -> [URL]
    public typealias PreflightHandler = @Sendable (_ notes: String, _ privateTerms: [String]) async throws -> YukonPreflightReply
    public typealias OwnerAuthHandler = @Sendable (_ reason: String) async throws -> Void
    public typealias OpsHandler = @Sendable (_ action: String, _ requestData: Data) async throws -> Data

    public var page = Page.challenges {
        didSet {
            guard page != oldValue else { return }
            cancelDraft()
            confirmingClear = false
            if case .catalog = activeOp, oldValue == .challenges {
                cancel(notice: "Challenge read stopped when switching sections.")
            } else if case .results = activeOp, oldValue == .submissions {
                cancel(notice: "Results read stopped when switching sections.")
            }
        }
    }
    public var query = "" { didSet { if query.count > 512 { query = String(query.prefix(512)) } } }
    public var crypto = false
    public var status = "All"
    public var host: YukonTrack.Host?
    public var resultQuery = "" { didSet { if resultQuery.count > 256 { resultQuery = String(resultQuery.prefix(256)) } } }
    public var confirmingClear = false
    public var pickingFolder = false
    public var notice: String?

    public private(set) var cache = YukonCacheFile()
    public private(set) var stagedOps: [YukonSubmissionOpDTO] = []
    public private(set) var stagingOp = false
    public private(set) var busyOpIDs: Set<UUID> = []
    public private(set) var cacheNeedsSave = false
    public private(set) var retryAfter: Date?
    public private(set) var activeOp: ActiveOp = .idle
    private var pendingReceipts: [UUID: YukonPinnedReceipt] = [:]
    private var task: Task<Void, Never>?
    private var opToken: UInt64 = 0
    private var opsToken: UInt64 = 0
    private var ledgerToken: UInt64 = 0
    private var pendingLedgerWrites = 0
    private var deletedExperimentIDs: Set<UUID> = []
    private var lastMirrorTask: Task<Void, Never>?
    @ObservationIgnored private var draftToken: UInt64 = 0
    private var restored = false
    private var transport = TransportPolicy(visible: false, securityProfile: "localOnly", offline: true, viaTor: true, torProxy: nil)
    private let directory: URL
    private let opsDataDir: URL?
    private let now: @Sendable () -> Date
    private let invokeRead: ReadHandler
    private let invokeCancel: CancelHandler
    private let writeState: WriteStateHandler
    private let writeSkill: WriteSkillHandler
    private let invokePreflight: PreflightHandler
    private let authenticateOwner: OwnerAuthHandler
    private let invokeOpsRaw: OpsHandler?
    private var stateFile: URL { directory.appending(path: "state.json") }
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    @ObservationIgnored private var isBreakUIFixture = false
    public func applyBreakUIFixture(
        cache: YukonCacheFile, notice: String?, retryAfter: Date?, cacheNeedsSave: Bool,
        stagedOps: [YukonSubmissionOpDTO] = [], unsavedReceipt: YukonReceipt? = nil
    ) {
        isBreakUIFixture = true
        restored = true
        self.cache = cache
        self.notice = notice
        self.retryAfter = retryAfter
        self.cacheNeedsSave = cacheNeedsSave
        self.stagedOps = stagedOps
        self.pendingReceipts = [:]
        if let unsavedReceipt, let sel = cache.selected?.id {
            self.pendingReceipts[sel] = YukonPinnedReceipt(receipt: unsavedReceipt, savedAt: now(), lastSeenAt: now())
        }
    }
    #endif

    public var hasUnsavedChanges: Bool { cacheNeedsSave || !pendingReceipts.isEmpty }
    public var selectedInCatalog: Bool { cache.selected.map { sel in cache.tracks.contains { $0.id == sel.id } } ?? false }
    public var trackState: YukonTrackState { cache.selected.flatMap { cache.byTrack[$0.id] } ?? YukonTrackState() }
    public var unsavedReceipt: YukonReceipt? { cache.selected.flatMap { pendingReceipts[$0.id]?.receipt } }
    public var isBusy: Bool { activeOp != .idle }
    public var submissionAllowed: Bool { transport.visible && transport.blockedMessage == nil }
    public var canInspect: Bool { cache.selected?.canInspect == true && selectedInCatalog }
    public var canPreflightInspect: Bool {
        canInspect || (selectedInCatalog && (cache.selected?.editablePaths?.isEmpty == false))
    }

    public var bestLocalExperiment: YukonExperiment? {
        let valid = trackState.experiments.filter { !$0.validTrialsMs.isEmpty }
        let higher = cache.selected?.higherIsBetter == true
        return valid.max { a, b in higher ? (a.medianMs ?? 0) < (b.medianMs ?? 0) : (a.medianMs ?? 0) > (b.medianMs ?? 0) }
    }
    public var bestLocalMedianMs: Double? { bestLocalExperiment?.medianMs }

    public var savedReceiptChanged: Bool {
        guard let saved = trackState.savedReceipt?.receipt,
              let row = trackState.history?.submissions.first(where: { $0.id == saved.id }) else { return false }
        return row != saved
    }

    public var evaluationIssue: String? {
        guard let track = cache.selected, let history = trackState.history else { return nil }
        guard selectedInCatalog, UUID(uuidString: String(track.evalKey.prefix { $0 != ":" })) != nil else {
            return "Current evaluation unknown. Results are unranked. Refresh challenges first."
        }
        return history.leaderboard.evalKey == track.evalKey ? nil : "Track evaluation changed. Refresh results to update rankings."
    }

    public var leaderboardStatus: (leaders: [YukonReceipt], reason: String?) {
        guard let history = trackState.history else { return ([], nil) }
        let board = history.leaderboard
        if let evaluationIssue { return ([], evaluationIssue) }
        if let reason = board.unrankedReason { return ([], reason) }
        let byID = Dictionary(history.submissions.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        return (board.leaderIds.compactMap { byID[$0] }, nil)
    }

    public init(
        directory: URL = Places.support.appending(path: "Yukon/v1"),
        opsDataDir: URL? = nil,
        now: @escaping @Sendable () -> Date = { .now },
        invokeRead: ReadHandler? = nil,
        invokeCancel: CancelHandler? = nil,
        writeState: WriteStateHandler? = nil,
        writeSkill: WriteSkillHandler? = nil,
        invokePreflight: PreflightHandler? = nil,
        authenticateOwner: OwnerAuthHandler? = nil,
        invokeOps: OpsHandler? = nil
    ) {
        self.directory = directory
        let defaultDir = Places.support.appending(path: "Yukon/v1")
        self.opsDataDir = opsDataDir ?? (directory == defaultDir ? nil : directory)
        self.now = now
        self.invokeRead = invokeRead ?? Self.defaultRead
        self.invokeCancel = invokeCancel ?? Self.defaultCancel
        self.writeState = writeState ?? { try Places.writeOwnerOnlyAtomically($0, to: $1) }
        self.writeSkill = writeSkill ?? { try YukonRunner.writeSkill($0) }
        self.invokePreflight = invokePreflight ?? Self.defaultPreflight
        self.authenticateOwner = authenticateOwner ?? { reason in
            try await OwnerAuth.authenticateForSigning(reason: reason, bypassGrace: true)
        }
        self.invokeOpsRaw = invokeOps
    }

    public func isRateLimited(at date: Date? = nil) -> Bool {
        retryAfter.map { $0 > (date ?? now()) } ?? false
    }

    public func scheduleDates(at date: Date? = nil) -> [Date] {
        let base = date ?? now()
        let fixed: [Date?] = [
            retryAfter, cache.catalogDate?.addingTimeInterval(300),
            trackState.resultsDate?.addingTimeInterval(300), cache.selected?.deadline,
        ]
        let approvals = stagedOps.filter { $0.phase == "approved" }.compactMap { $0.approval.flatMap { yukonDate($0.expiresAtRfc3339) } }
        let future = Set((fixed.compactMap { $0 } + cache.tracks.compactMap(\.deadline) + approvals).filter { $0 > base })
        return [base] + future.sorted().prefix(256)
    }

    public func matchingTracks(at date: Date) -> [YukonTrack] {
        cache.tracks.filter {
            (!crypto || $0.crypto) && (status == "All" || status == $0.state(at: date))
                && (host == nil || host == $0.host) && $0.matches(query)
        }
    }

    public func connect(_ policy: TransportPolicy) {
        if transport.visible != policy.visible {
            cancelDraft()
            if !policy.visible { opsToken &+= 1 }
        }
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { transport = policy; return }
        #endif
        if transport != policy {
            transport = policy
            confirmingClear = false
            cancelNetwork(notice: policy.visible ? "Read paused because connection settings changed." : "Read stopped because Work closed.")
        }
        guard !restored else { return }
        restored = true
        var readIssue = false
        do {
            cache = try JSONDecoder().decode(YukonCacheFile.self, from: Data(contentsOf: stateFile))
        } catch CocoaError.fileReadNoSuchFile {
            cache = YukonCacheFile()
        } catch {
            readIssue = true
            notice = "Saved Yukon data couldn’t be read. Refresh to recover it from Yukon."
        }
        if let sel = cache.selected, let updated = cache.tracks.first(where: { $0.id == sel.id }) {
            cache.selected = updated
        }
        if !readIssue, cache.catalogDate == nil, policy.isOnline, !isRateLimited() {
            refresh()
        }
    }

    public func disconnect() {
        connect(.init(visible: false, securityProfile: transport.securityProfile, offline: transport.offline, viaTor: transport.viaTor, torProxy: transport.torProxy))
    }

    public func clearExpiredRetry(at date: Date) {
        if let until = retryAfter, until <= date { retryAfter = nil }
    }

    public func resetCatalogFilters() {
        query = ""
        crypto = false
        status = "All"
        host = nil
    }

    public func cancel(notice message: String = "Cancelled. Previous results are unchanged.") {
        guard activeOp != .idle else { return }
        if let reqID = activeOp.requestID {
            invokeCancel(reqID)
        }
        opToken &+= 1
        task?.cancel()
        task = nil
        activeOp = .idle
        notice = message
    }

    public func waitForIdle() async {
        while let current = task {
            await current.value
        }
    }

    private func cancelNetwork(notice message: String) {
        if activeOp.requestID != nil { cancel(notice: message) }
    }

    public func select(_ track: YukonTrack) {
        guard !pickingFolder else { return }
        let changingTrack = track.id != cache.selected?.id
        let stoppedOp = changingTrack ? (activeOp != .idle) : (activeOp.requestID != nil)
        if stoppedOp { cancel(notice: "Previous operation stopped when changing tracks.") }
        confirmingClear = false
        if !stoppedOp { notice = nil }
        if changingTrack {
            cancelDraft()
            opsToken &+= 1
            stagedOps = []
            resultQuery = ""
            if track.labinius, let existing = cache.byTrack[track.id], !existing.candidates.allSatisfy({ $0.matches(arm: track.isArmPilot) }) {
                cache.byTrack[track.id]?.candidates = []
                notice = "Saved inspection doesn’t match this track. Inspect the checkout again."
            }
        }
        cache.selected = track
        persistCache()
    }

    public func pin(_ receipt: YukonReceipt) {
        guard let id = cache.selected?.id, receipt.benchmarkId == id, trackState.history?.submissions.contains(receipt) == true else {
            notice = "This result changed. Choose it again in the current history."
            return
        }
        let timestamp = now()
        let pinned = YukonPinnedReceipt(receipt: receipt, savedAt: timestamp, lastSeenAt: trackState.resultsDate ?? timestamp)
        let previous = cache.byTrack[id]?.savedReceipt
        cache.byTrack[id, default: .init()].savedReceipt = pinned
        if persistCache() {
            pendingReceipts[id] = nil
        } else {
            cache.byTrack[id]?.savedReceipt = previous
            pendingReceipts[id] = pinned
        }
    }

    public func retrySave() {
        let snapshot = pendingReceipts
        var previous: [UUID: YukonPinnedReceipt?] = [:]
        var staleCount = 0
        for (id, pending) in snapshot {
            if cache.byTrack[id]?.history?.submissions.contains(pending.receipt) == true {
                previous[id] = cache.byTrack[id]?.savedReceipt
                cache.byTrack[id, default: .init()].savedReceipt = pending
            } else {
                pendingReceipts[id] = nil
                staleCount += 1
            }
        }
        if staleCount > 0 {
            notice = "An unsaved receipt changed or disappeared. Review the latest history."
        }
        if persistCache() {
            for id in previous.keys {
                pendingReceipts[id] = nil
            }
        } else {
            for (id, prev) in previous {
                cache.byTrack[id]?.savedReceipt = prev
            }
        }
    }

    @discardableResult
    public func addExperiment(lens: YukonLens, hypothesis: String, targetFile: String = "", baselineMs: Double? = nil) -> YukonExperiment? {
        guard let trackID = cache.selected?.id else { return nil }
        let trimmed = hypothesis.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let validBaseline = baselineMs.flatMap { ($0.isFinite && $0 > 0) ? $0 : nil }
        let exp = YukonExperiment(
            createdAt: now(),
            lens: lens,
            hypothesis: String(trimmed.prefix(240)),
            targetFile: String(targetFile.trimmingCharacters(in: .whitespacesAndNewlines).prefix(160)),
            baselineMs: validBaseline
        )
        var list = cache.byTrack[trackID]?.experiments ?? []
        list.insert(exp, at: 0)
        if list.count > 100 { list = Array(list.prefix(100)) }
        cache.byTrack[trackID, default: .init()].experiments = list
        persistCache()
        mirrorLedgerUpsert(exp, trackID: trackID)
        return exp
    }

    private func mutateExperiment(_ experimentID: UUID, _ mutate: (inout YukonExperiment) -> Void) {
        guard let trackID = cache.selected?.id,
              let idx = cache.byTrack[trackID]?.experiments.firstIndex(where: { $0.id == experimentID }) else { return }
        mutate(&cache.byTrack[trackID]!.experiments[idx])
        let updated = cache.byTrack[trackID]!.experiments[idx]
        persistCache()
        mirrorLedgerUpsert(updated, trackID: trackID)
    }

    public func recordTrial(_ valueMs: Double, for experimentID: UUID) {
        guard valueMs.isFinite, valueMs > 0 else { return }
        mutateExperiment(experimentID) { exp in
            if exp.trialsMs.count >= 20 { exp.trialsMs.removeFirst() }
            exp.trialsMs.append(valueMs)
        }
    }

    public func updateExperimentStatus(_ status: YukonExperiment.Status, for experimentID: UUID, attribution: YukonObservedAttribution? = nil) {
        mutateExperiment(experimentID) { exp in
            exp.status = status
            if let attr = attribution, attr.hasTraffic {
                exp.observedModel = attr.modelSummary
                exp.observedRoute = attr.routeSummary
                exp.observedSpendMicroUSD = attr.chargedMicroUSD
            }
        }
    }

    public func updateExperimentNotes(_ notes: String, for experimentID: UUID) {
        mutateExperiment(experimentID) { $0.notes = String(notes.prefix(600)) }
    }

    public func deleteExperiment(_ experimentID: UUID) {
        guard let trackID = cache.selected?.id else { return }
        deletedExperimentIDs.insert(experimentID)
        cache.byTrack[trackID]?.experiments.removeAll { $0.id == experimentID }
        persistCache()
        struct DelP: Encodable, Sendable { let entryId: String }
        struct DelR: Decodable, Sendable { let deleted: Bool }
        mirrorLedger("ledger_delete", payload: DelP(entryId: experimentID.uuidString.lowercased()), as: DelR.self)
    }

    private func mirrorLedgerUpsert(_ exp: YukonExperiment, trackID: UUID) {
        struct UpsertR: Decodable, Sendable { let entry: YukonSharedLedgerEntryDTO }
        mirrorLedger("ledger_upsert", payload: YukonSharedLedgerEntryDTO(from: exp, trackID: trackID), as: UpsertR.self)
    }

    private func mirrorLedger<P: Encodable & Sendable, R: Decodable & Sendable>(_ action: String, payload: P, as _: R.Type) {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        ledgerToken &+= 1
        pendingLedgerWrites += 1
        let prev = lastMirrorTask
        lastMirrorTask = Task { @MainActor [weak self] in
            await prev?.value
            guard let self else { return }
            defer { self.pendingLedgerWrites = max(0, self.pendingLedgerWrites - 1) }
            let _: R? = try? await self.invokeOps(action, payload: payload)
        }
    }

    public func updateCampaign(_ mutate: (inout YukonCampaignPlan) -> Void) {
        mutate(&cache.campaign)
        persistCache()
    }

    public func cancelDraft() { draftToken &+= 1 }

    public func buildScrubbedExport(
        kind: YukonExportKind,
        track: YukonTrack,
        experiment: YukonExperiment? = nil,
        receipt: YukonReceipt? = nil,
        attribution: YukonObservedAttribution = .empty,
        privateTerms: [String] = []
    ) async -> (text: String, scrubbedCount: Int)? {
        cancelDraft()
        let token = draftToken
        var lines: [String] = [
            "## Yukon \(kind.rawValue) — \(track.title)",
            "- Benchmark: `\(track.name)` (`\(track.id.uuidString.lowercased())`)",
            "- Metric: \(track.measure)",
        ]
        if let exp = experiment {
            lines.append("- Lens: \(exp.lens.title) · Status: \(exp.status.rawValue)")
            lines.append("- Hypothesis: \(exp.hypothesis)")
            if !exp.targetFile.isEmpty { lines.append("- Target path: `\(exp.targetFile)`") }
            if let med = exp.medianMs {
                let unit = track.labinius ? " ms" : "", n = exp.validTrialsMs.count
                lines.append("- Local dev estimate (UNVERIFIED, \(n == 1 ? "1 trial" : "\(n.formatted()) trials")): \(med.formatted(.number.precision(.fractionLength(3))))\(unit) p50")
            }
            if !exp.notes.isEmpty { lines.append("- Notes: \(exp.notes)") }
        }
        if let row = receipt {
            lines.append("- Receipt: `\(row.id.uuidString.lowercased())` · Decision: \(row.decision) · Official score: \(row.score ?? "Unavailable")")
            if let claimed = row.claimedScoreText { lines.append("- Claimed score: \(claimed)") }
            if let rev = row.evaluatedRev ?? row.submittedRev { lines.append("- Revision: `\(rev)`") }
        }
        let deadEnds = (cache.byTrack[track.id]?.experiments ?? []).filter { $0.status == .deadEnd }.prefix(5)
        if !deadEnds.isEmpty {
            lines.append("- Dead ends falsified:")
            for dead in deadEnds { lines.append("  - [\(dead.lens.title)] \(dead.hypothesis)") }
        }
        if attribution.hasTraffic {
            let usd = ArcUSDC(microUnits: attribution.chargedMicroUSD).formattedUSD
            lines.append("- Observed via Cloak Incognito (this session): model=\(attribution.modelSummary); route=\(attribution.routeSummary); requests=\(attribution.requestCount); tokens=\(attribution.promptTokens + attribution.completionTokens); spend=\(usd); TEE-verified=\(attribution.teeVerifiedCount)")
        } else {
            lines.append("- Actual solver model: Unknown (no Cloak Incognito traffic observed this session)")
        }
        lines.append("- Trace capture: Unknown (Cloak does not invoke the Yukon CLI)")
        let raw = lines.joined(separator: "\n")
        do {
            let reply = try await invokePreflight(raw, privateTerms)
            if token != draftToken || Task.isCancelled { return nil }
            guard let clean = reply.scrubbedNotes else {
                notice = "Privacy Shield couldn’t scrub this draft. Retry before copying or sending."
                return nil
            }
            return (clean, reply.scrubbedCount)
        } catch {
            if token != draftToken || Task.isCancelled { return nil }
            notice = "Privacy Shield couldn’t scrub this draft. Retry before copying or sending."
            return nil
        }
    }

    private static func safeComment(_ raw: String, limit: Int = 120) -> String {
        let scalars = raw.unicodeScalars.map { CharacterSet.controlCharacters.contains($0) ? " " : String($0) }.joined()
        return String(scalars.trimmingCharacters(in: .whitespaces).prefix(limit))
    }

    public static let commandWarning = "Review only. Running this can start a background agent after local checks. Trace capture may be on. Isolation, spending limits and owner approval are unverified."

    public func buildGuardedAgentCommand(
        config: YukonRunnerConfig, track: YukonTrack, doorPort: UInt16 = 8742, apiKey: String = "<cloak-app-key>"
    ) -> String {
        let campaign = cache.campaign
        let title = Self.safeComment(track.title)
        let cap = ArcUSDC.parseUSD(campaign.budgetCapUSD)?.formattedUSD ?? "unset"
        var tuned = config
        tuned.benchmark = Self.safeComment(track.name)
        tuned.fleetID = "" // Fleet sharing is unavailable. Keep the saved ID out of the prompt.
        let base = YukonRunner.launchCommand(config: tuned, doorPort: doorPort, apiKey: apiKey)
        let header = [
            "# \(Self.commandWarning)",
            "# Track: \(title) (\(track.id.uuidString.lowercased()))",
            "# Plan only: cap=\(cap) · funding=\(campaign.fundingRail.rawValue) · stealth_cloud=\(campaign.stealthPrivateCloudOnly ? "on" : "off") · local_hybrid=\(campaign.localHybridTriage ? "on" : "off")",
            "# Preferences only (fleet sharing unavailable): keyfleet=\(campaign.syncKeyfleet ? "on" : "off") · techtree=\(campaign.logTechtree ? "on" : "off") · patchbay=\(campaign.usePatchbayFixes ? "on" : "off")",
        ].joined(separator: "\n")
        return "\(header)\n\(base)"
    }

    public func inspect(_ root: URL, for track: YukonTrack, reviewing: YukonCandidate? = nil) {
        let pinnedMode = canInspect
        let unpinnedPaths = track.editablePaths ?? []
        guard activeOp == .idle, track.id == cache.selected?.id, pinnedMode || (reviewing == nil && !unpinnedPaths.isEmpty && selectedInCatalog) else { return }
        if let reviewing, reviewing != trackState.candidates.first { return }
        startOp(.inspect(reviewing != nil)) { token in
            do {
                var cand = if pinnedMode {
                    try await YukonCandidate.inspect(root, arm: track.isArmPilot)
                } else {
                    try await YukonCandidate.inspectUnpinned(root, editablePaths: unpinnedPaths)
                }
                guard self.isCurrent(token), self.cache.selected?.id == track.id else { return }
                var list = self.cache.byTrack[track.id]?.candidates ?? []
                if let prev = list.first, prev.files == cand.files {
                    cand.reviewedAt = (pinnedMode && reviewing != nil) ? cand.date : prev.reviewedAt
                    list[0] = cand
                } else {
                    if reviewing != nil || list.first?.reviewedAt != nil {
                        self.notice = "Files changed. Review the new inventory before marking it reviewed."
                    }
                    list = [cand] + list.prefix(1)
                }
                self.cache.byTrack[track.id, default: .init()].candidates = list
                self.persistCache()
            } catch {
                guard self.isCurrent(token) else { return }
                self.notice = pinnedMode
                    ? "Inspection failed. Choose the supported benchmark.json and solution folder. Links, environment files, nested Git metadata and folders over 16 MiB or 4,096 entries aren’t supported. Previous inspections remain historical."
                    : "Pre-flight inspection failed. Choose the repository folder containing the track’s editable paths. Symlinks, hard links, .env files, .git metadata, and scopes over 16 MiB or 4,096 entries are blocked."
            }
        }
    }

    public func withdrawReview() {
        guard activeOp == .idle, !pickingFolder,
              let id = cache.selected?.id,
              cache.byTrack[id]?.candidates.first?.reviewedAt != nil else { return }
        cache.byTrack[id]?.candidates[0].reviewedAt = nil
        persistCache()
    }

    public func installGuidance() {
        fetchFFI(request: ["op": "guidance"], makeOp: ActiveOp.guidance) { reply in
            guard reply.kind == "guidance", let content = reply.content else { return }
            do {
                _ = try self.writeSkill(content)
                self.notice = "Regents guidance verified and installed."
            } catch {
                self.notice = "Couldn’t write guidance. Check folder permissions and retry."
            }
        }
    }

    public func refresh(results: Bool = false) {
        guard !pickingFolder else { return }
        let track = results ? cache.selected : nil
        if results && !selectedInCatalog {
            notice = "This track isn’t in the current catalog. Refresh challenges first."
            return
        }
        var req: [String: String] = ["op": track == nil ? "catalog" : "history"]
        if let track {
            req["trackId"] = track.id.uuidString.lowercased()
            req["evalKey"] = track.evalKey
        }
        fetchFFI(request: req, makeOp: track == nil ? ActiveOp.catalog : ActiveOp.results) { reply in
            let fetched = reply.fetchedAt.flatMap(yukonDate) ?? self.now()
            if let track, reply.kind == "history", let rows = reply.submissions, let board = reply.leaderboard, self.cache.selected?.id == track.id {
                let next = YukonHistory(submissions: rows, leaderboard: board)
                self.cache.byTrack[track.id, default: .init()].history = next
                self.cache.byTrack[track.id, default: .init()].resultsDate = fetched
                self.reconcilePinnedReceipt(afterRefresh: next, fetchedAt: fetched, trackID: track.id)
                self.persistCache()
            } else if track == nil, reply.kind == "catalog", let nextTracks = reply.tracks {
                self.cache.tracks = nextTracks
                self.cache.catalogDate = fetched
                if let current = nextTracks.first(where: { $0.id == self.cache.selected?.id }) {
                    self.cache.selected = current
                }
                self.persistCache()
            }
        }
    }

    private func fetchFFI(
        request: [String: String],
        makeOp: (String) -> ActiveOp,
        onReply: @escaping @MainActor (YukonFFIReply) -> Void
    ) {
        let current = now()
        guard transport.isOnline, activeOp == .idle, !isRateLimited(at: current) else { return }
        retryAfter = nil
        let reqID = "yukon-\(UUID().uuidString.lowercased())"
        var payload = request
        payload["requestId"] = reqID
        let activeTransport = transport
        let reader = invokeRead
        startOp(makeOp(reqID)) { token in
            do {
                let reply = try await reader(payload, activeTransport)
                guard self.isCurrent(token) else { return }
                if reply.kind == "cancelled" { return }
                if reply.kind == "rateLimited" {
                    let until = self.now().addingTimeInterval(Double(min(max(reply.retryAfterSecs ?? 60, 1), 3600)))
                    self.retryAfter = until
                    self.notice = "Yukon paused requests. Retry after \(until.formatted(date: .omitted, time: .standard))."
                    return
                }
                onReply(reply)
            } catch let err as CloakFFIError where err.code.hasPrefix("yukon_") {
                guard self.isCurrent(token) else { return }
                self.notice = err.message
            } catch {
                guard self.isCurrent(token) else { return }
                self.notice = "Couldn’t reach Yukon. Check your connection and retry."
            }
        }
    }

    private func isCurrent(_ token: UInt64) -> Bool {
        opToken == token && !Task.isCancelled
    }

    private func startOp(_ op: ActiveOp, work: @escaping @MainActor (UInt64) async -> Void) {
        confirmingClear = false
        notice = nil
        opToken &+= 1
        let myToken = opToken
        activeOp = op
        task = Task {
            defer {
                if self.opToken == myToken {
                    self.activeOp = .idle
                    self.task = nil
                }
            }
            await work(myToken)
        }
    }

    private func reconcilePinnedReceipt(afterRefresh nextHistory: YukonHistory, fetchedAt: Date, trackID: UUID) {
        if let pending = pendingReceipts[trackID], !nextHistory.submissions.contains(pending.receipt) {
            pendingReceipts[trackID] = nil
            notice = "The unsaved receipt changed or disappeared. Review the latest history."
        }
        guard var pinned = cache.byTrack[trackID]?.savedReceipt else { return }
        if let match = nextHistory.submissions.first(where: { $0.id == pinned.receipt.id }) {
            pinned.missingSince = nil
            if match == pinned.receipt {
                pinned.lastSeenAt = fetchedAt
            }
            cache.byTrack[trackID]?.savedReceipt = pinned
        } else if pinned.missingSince == nil {
            pinned.missingSince = fetchedAt
            cache.byTrack[trackID]?.savedReceipt = pinned
        }
    }

    public func clearSavedData() {
        guard activeOp == .idle, !pickingFolder else { return }
        confirmingClear = false
        if FileManager.default.fileExists(atPath: directory.path) {
            do { try FileManager.default.removeItem(at: directory) }
            catch {
                notice = "Couldn’t clear saved Yukon data. Check folder permissions and retry."
                return
            }
        }
        cancelDraft()
        opsToken &+= 1
        ledgerToken &+= 1
        deletedExperimentIDs.removeAll()
        stagedOps = []
        cache = YukonCacheFile()
        pendingReceipts = [:]
        cacheNeedsSave = false
        retryAfter = nil
        resetCatalogFilters()
        resultQuery = ""
        notice = "Saved Yukon data cleared from this Mac. Active submission recovery records, if any, are preserved."
        struct EmptyP: Encodable, Sendable {}
        struct ClearReply: Decodable, Sendable { let cleared: Int }
        Task { @MainActor [weak self] in
            guard let self else { return }
            let _: ClearReply? = try? await self.invokeOps("clear_local", payload: EmptyP())
        }
    }

    @discardableResult
    private func persistCache() -> Bool {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return true }
        #endif
        do {
            try writeState(JSONEncoder().encode(cache), stateFile)
            cacheNeedsSave = false
            return true
        } catch {
            cacheNeedsSave = true
            return false
        }
    }

    nonisolated private static func defaultRead(_ request: [String: String], _ policy: TransportPolicy) async throws -> YukonFFIReply {
        struct Call: Encodable, Sendable {
            let securityProfile: String; let offlineSessionEnforced, viaTor: Bool; let torSocksProxy: String?; let request: [String: String]
        }
        return try await CloakFFI.invokeDetached("yukon.read", params: Call(
            securityProfile: policy.securityProfile, offlineSessionEnforced: policy.offline,
            viaTor: policy.viaTor, torSocksProxy: policy.torProxy, request: request
        ))
    }

    nonisolated private static func defaultCancel(_ reqID: String) {
        struct Cancel: Encodable, Sendable { let requestId: String }
        Task.detached(priority: .userInitiated) { _ = try? CloakFFI.invoke("yukon.cancel", params: Cancel(requestId: reqID)) as YukonFFIReply }
    }

    nonisolated private static func defaultPreflight(_ notes: String, _ privateTerms: [String]) async throws -> YukonPreflightReply {
        struct Payload: Encodable, Sendable { let notes: String; let privateTerms: [String] }
        return try await CloakFFI.invokeDetached("yukon.preflight_scan", params: Payload(notes: notes, privateTerms: privateTerms))
    }

    // MARK: - Durable Frozen Candidate & Review Operations (`cloak-core::yukon_ops`)

    private struct OpsEnvelope<P: Encodable & Sendable>: Encodable, Sendable {
        let dataDir: String?
        let action: String
        let payload: P
        let securityProfile: String
        let offlineSessionEnforced: Bool
        let policyEpoch: UInt64?
        let privateTerms: [String]
    }
    private struct OpsListReply: Decodable, Sendable { let ops: [YukonSubmissionOpDTO] }
    private struct OpsSingleReply: Decodable, Sendable { let op: YukonSubmissionOpDTO }

    private func invokeOps<P: Encodable & Sendable, R: Decodable & Sendable>(
        _ action: String, payload: P, privateTerms: [String] = []
    ) async throws -> R {
        let req = OpsEnvelope(
            dataDir: opsDataDir?.path, action: action, payload: payload,
            securityProfile: transport.securityProfile, offlineSessionEnforced: transport.offline,
            policyEpoch: nil, privateTerms: privateTerms
        )
        if let custom = invokeOpsRaw {
            return try JSONDecoder().decode(R.self, from: try await custom(action, try JSONEncoder().encode(req)))
        }
        return try await CloakFFI.invokeDetached("yukon.ops", params: req)
    }

    public func refreshOps(for trackID: UUID? = nil) async {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        struct ListP: Encodable, Sendable { let trackId: String? }
        struct LedgerListR: Decodable, Sendable { let entries: [YukonSharedLedgerEntryDTO] }
        let target = trackID ?? cache.selected?.id
        let token = opsToken
        let idStr = target?.uuidString.lowercased()
        if let reply: OpsListReply = try? await invokeOps("list", payload: ListP(trackId: idStr)) {
            guard token == opsToken, target == cache.selected?.id else { return }
            stagedOps = reply.ops
        }
        guard let target else { return }
        await lastMirrorTask?.value
        let myLedgerToken = ledgerToken
        guard token == opsToken, target == cache.selected?.id else { return }
        if let ledger: LedgerListR = try? await invokeOps("ledger_list", payload: ListP(trackId: idStr)) {
            guard token == opsToken, myLedgerToken == ledgerToken, pendingLedgerWrites == 0, target == cache.selected?.id else { return }
            mergeSharedLedger(ledger.entries, for: target)
        }
    }

    private func mergeSharedLedger(_ entries: [YukonSharedLedgerEntryDTO], for trackID: UUID) {
        guard !entries.isEmpty else { return }
        var list = cache.byTrack[trackID]?.experiments ?? []
        var changed = false
        for incoming in entries.map({ $0.toExperiment() }) where !deletedExperimentIDs.contains(incoming.id) {
            if let idx = list.firstIndex(where: { $0.id == incoming.id }) {
                var merged = list[idx]
                if merged.trialsMs.count < incoming.trialsMs.count { merged.trialsMs = incoming.trialsMs }
                merged.status = incoming.status
                merged.notes = incoming.notes
                merged.recordedBy = merged.recordedBy ?? incoming.recordedBy
                if merged != list[idx] {
                    list[idx] = merged
                    changed = true
                }
            } else {
                list.insert(incoming, at: 0)
                changed = true
            }
        }
        if changed {
            cache.byTrack[trackID, default: .init()].experiments = Array(list.prefix(100))
            persistCache()
        }
    }

    @discardableResult
    public func stageCandidate(_ candidate: YukonCandidate, for track: YukonTrack) async -> YukonSubmissionOpDTO? {
        guard !stagingOp, !isBusy, !pickingFolder else { return nil }
        guard let findings = candidate.preflightFindings, findings.isEmpty else {
            notice = "Privacy Shield pre-flight is missing or flagged secrets. Re-inspect before freezing."
            return nil
        }
        stagingOp = true
        defer { stagingOp = false }
        let token = opsToken
        struct InspectionPayload: Encodable, Sendable {
            let inspectedAt, scopeLabel: String
            let manifestSha256: String?
            let manifestVerified: Bool
            let totalBytes: Int
            let files: [YukonCandidate.Entry]
            let preflightFindings: [YukonPreflightFinding]
        }
        struct StageP: Encodable, Sendable {
            let trackId, trackName, trackTitle: String
            let evaluationId, closesAt: String?
            let maxSubmissionBytes: UInt64?
            let inspection: InspectionPayload
        }
        let evalID = UUID(uuidString: String(track.evalKey.prefix { $0 != ":" }))?.uuidString.lowercased()
        let insp = InspectionPayload(
            inspectedAt: candidate.date.ISO8601Format(), scopeLabel: candidate.folder,
            manifestSha256: candidate.isManifestVerified ? candidate.manifest : nil,
            manifestVerified: candidate.isManifestVerified, totalBytes: candidate.totalBytes,
            files: candidate.files, preflightFindings: findings
        )
        do {
            let reply: OpsSingleReply = try await invokeOps(
                "stage",
                payload: StageP(
                    trackId: track.id.uuidString.lowercased(), trackName: track.name, trackTitle: track.displayTitle,
                    evaluationId: evalID, closesAt: track.closesAt, maxSubmissionBytes: track.maxSubmissionBytes, inspection: insp
                )
            )
            if token == opsToken, cache.selected?.id == track.id {
                await refreshOps(for: track.id)
                notice = "Candidate frozen (\(String(reply.op.candidateSha256.prefix(19)))). Add model, harness, and review in Submissions."
            }
            return reply.op
        } catch {
            if token == opsToken, transport.visible, cache.selected?.id == track.id {
                notice = error.localizedDescription
            }
            return nil
        }
    }

    private func runOpAction<P: Encodable & Sendable>(
        _ opId: UUID, action: String, payload: P, privateTerms: [String] = [],
        noticeFor: (YukonSubmissionOpDTO) -> String
    ) async -> YukonSubmissionOpDTO? {
        guard !busyOpIDs.contains(opId) else { return nil }
        busyOpIDs.insert(opId)
        defer { busyOpIDs.remove(opId) }
        let token = opsToken
        let expectedTrack = cache.selected?.id
        do {
            let reply: OpsSingleReply = try await invokeOps(action, payload: payload, privateTerms: privateTerms)
            guard token == opsToken, transport.visible, cache.selected?.id == reply.op.trackId else { return nil }
            if let index = stagedOps.firstIndex(where: { $0.opId == opId }) { stagedOps[index] = reply.op }
            if action != "begin_dispatch" { await refreshOps(for: reply.op.trackId) }
            guard token == opsToken, transport.visible else { return nil }
            notice = noticeFor(reply.op)
            return reply.op
        } catch {
            if token == opsToken, transport.visible, cache.selected?.id == expectedTrack { notice = error.localizedDescription }
            return nil
        }
    }

    @discardableResult
    public func proposeSubmission(
        opId: UUID, model: String, harness: String, publicNote: String, privateTerms: [String] = []
    ) async -> YukonSubmissionOpDTO? {
        struct ProposeP: Encodable, Sendable {
            let opId, model, harness, publicNote: String
            let coauthors, disclosures, reusedSubmissionIds: [String]
        }
        let frozen = stagedOps.first { $0.opId == opId }
        return await runOpAction(
            opId, action: "propose",
            payload: ProposeP(
                opId: opId.uuidString.lowercased(), model: model, harness: harness, publicNote: publicNote,
                coauthors: frozen?.coauthors ?? [], disclosures: frozen?.disclosures ?? [],
                reusedSubmissionIds: frozen?.reusedSubmissionIds ?? []
            ),
            privateTerms: privateTerms
        ) { _ in "Proposal ready for explicit owner review." }
    }

    private func confirmOwner(_ opId: UUID, _ prompt: String) async -> Bool {
        guard !busyOpIDs.contains(opId) else { return false }
        busyOpIDs.insert(opId)
        defer { busyOpIDs.remove(opId) }
        let token = opsToken
        let selectedTrack = cache.selected?.id
        do {
            try await authenticateOwner(prompt)
            return token == opsToken && transport.visible && cache.selected?.id == selectedTrack
        } catch {
            if token == opsToken, transport.visible, cache.selected?.id == selectedTrack { notice = error.localizedDescription }
            return false
        }
    }

    @discardableResult
    public func approveSubmission(opId: UUID) async -> YukonSubmissionOpDTO? {
        guard await confirmOwner(opId, "Approve frozen Yukon submission plan locally (no automatic CLI submit).") else { return nil }
        struct ApproveP: Encodable, Sendable {
            let opId, approvingDeviceId: String
            let ttlSecs: Int
        }
        return await runOpAction(
            opId, action: "approve",
            payload: ApproveP(opId: opId.uuidString.lowercased(), approvingDeviceId: "cloak-macos-owner", ttlSecs: 300)
        ) { _ in "Plan approved locally. Verify trace capture and the dry run before submitting." }
    }

    @discardableResult
    public func verifyTracePolicy(cliVersion: String, policyJson: String) async -> YukonTracePolicyVerdict? {
        struct Reply: Decodable, Sendable { let verdict: YukonTracePolicyVerdict }
        let token = opsToken
        do {
            let payload = ["cliVersion": cliVersion, "policyJson": policyJson]
            let reply: Reply = try await invokeOps("verify_trace_policy", payload: payload)
            guard token == opsToken, transport.visible else { return nil }
            notice = nil
            return reply.verdict
        } catch {
            if token == opsToken, transport.visible { notice = error.localizedDescription }
            return nil
        }
    }

    @discardableResult
    public func verifyDryRunManifest(opId: UUID, dryRunJson: String) async -> Bool {
        struct Reply: Decodable, Sendable {
            let ok: Bool
            let opId: UUID
        }
        guard busyOpIDs.insert(opId).inserted else { return false }
        defer { busyOpIDs.remove(opId) }
        let token = opsToken
        do {
            let payload = ["opId": opId.uuidString.lowercased(), "dryRunJson": dryRunJson]
            let reply: Reply = try await invokeOps("verify_dry_run", payload: payload)
            guard token == opsToken, transport.visible else { return false }
            notice = nil
            return reply.ok && reply.opId == opId
        } catch {
            if token == opsToken, transport.visible { notice = error.localizedDescription }
            return false
        }
    }

    @discardableResult
    public func beginSingleDispatch(
        opId: UUID, candidateSha256: String, cliVersion: String, policyJson: String, dryRunJson: String
    ) async -> YukonSubmissionOpDTO? {
        guard await confirmOwner(opId, "Lock at-most-once Yukon submission dispatch and copy submit command.") else { return nil }
        struct Dispatch: Encodable, Sendable {
            let opId: UUID
            let liveCandidateSha256, cliVersion, policyJson, dryRunJson: String
        }
        let payload = Dispatch(
            opId: opId, liveCandidateSha256: candidateSha256,
            cliVersion: cliVersion, policyJson: policyJson, dryRunJson: dryRunJson
        )
        return await runOpAction(opId, action: "begin_dispatch", payload: payload) { _ in "Dispatch locked." }
    }

    @discardableResult
    public func recordDispatchOutcome(opId: UUID, rawSubmitOutput: String?, ambiguousReason: String?) async -> YukonSubmissionOpDTO? {
        let payload: [String: String?] = [
            "opId": opId.uuidString.lowercased(), "rawSubmitOutput": rawSubmitOutput, "ambiguousReason": ambiguousReason,
        ]
        return await runOpAction(opId, action: "record_outcome", payload: payload) { $0.statusNote ?? "Outcome recorded." }
    }

    public func withdrawProposal(opId: UUID) async {
        struct WithdrawP: Encodable, Sendable { let opId: String }
        _ = await runOpAction(
            opId, action: "withdraw", payload: WithdrawP(opId: opId.uuidString.lowercased())
        ) { _ in "Proposal withdrawn." }
    }

    public func reconcileSubmission(opId: UUID) async {
        struct ReconcileP: Encodable, Sendable {
            let opId: String
            let receipts: [YukonReceipt]
        }
        let rows = trackState.history?.submissions ?? []
        _ = await runOpAction(opId, action: "reconcile", payload: ReconcileP(opId: opId.uuidString.lowercased(), receipts: rows)) {
            $0.statusNote ?? "Reconciliation updated."
        }
    }

    @discardableResult
    public func resolveNeedsAttention(opId: UUID, remoteSubmissionId: UUID?, resolutionNote: String) async -> YukonSubmissionOpDTO? {
        struct ResolveP: Encodable, Sendable {
            let opId, resolutionNote: String
            let remoteSubmissionId: String?
        }
        return await runOpAction(
            opId, action: "resolve",
            payload: ResolveP(
                opId: opId.uuidString.lowercased(), resolutionNote: resolutionNote,
                remoteSubmissionId: remoteSubmissionId?.uuidString.lowercased()
            )
        ) { $0.statusNote ?? "Resolved manually." }
    }
}
