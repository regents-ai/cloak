import CloakChat
import CloakControl
import CloakDoor
import CloakFFI
import Foundation
import Observation

struct IMDSnapshot: Equatable, Sendable {
    let page: IMDPageView
    let summary: String
    let previous: String?
    let asOf: Date
    let fromCache: Bool
    let draftFresh, draftStale: String

    func stale(at now: Date) -> Bool { fromCache || now.timeIntervalSince(asOf) >= 60 }
    func draft(stale: Bool) -> String { stale ? draftStale : draftFresh }
}

@MainActor @Observable
final class IMDStore {
    struct PolicyContext: Equatable, Sendable {
        let dataDir, securityProfile: String
        let offline, viaTor: Bool
        let torProxy: String?
    }

    var section: IMDSection =
        AppSettings.standard.lastIMDSection.flatMap(IMDSection.init(rawValue:)) ?? .workers
    {
        didSet {
            guard section != oldValue else { return }
            AppSettings.standard.lastIMDSection = section.rawValue
            if section == .workers && route.section != .workers { show(.workers) }
            else if section == .activity && route.section != .activity { show(.activity) }
        }
    }

    var activityFilter: IMDActivityFilter = .all
    private(set) var path: [IMDRoute] = [.workers]
    private var snapshots: [IMDRoute: IMDSnapshot] = [:]
    private var failures: [IMDRoute: String] = [:]
    private(set) var protocolFailure: String?
    private(set) var versionCommit: String?
    private(set) var versionProtocol: UInt64?
    private(set) var capabilities: IMDCapabilityMatrix?
    private(set) var watchlist: [IMDWatchEntry] = []
    private(set) var retryAfter: Date?
    private(set) var draftCheck: IMDDraftCheckReply?
    private(set) var draftError: String?
    private(set) var watchError: String?
    private(set) var loading = false
    private(set) var walletStatus: IMDLocalWalletStatus?
    private(set) var walletLoadError: String?
    private(set) var onChainStatus: IMDOnChainWalletStatus?
    private(set) var contractUnsupported = false
    private(set) var watchAddSuccessCount: UInt64 = 0
    private(set) var quoteSubmitSuccessCount: UInt64 = 0
    private(set) var permit2SuccessCount: UInt64 = 0
    private(set) var journalPolicy: IMDTokenSpendPolicy?
    private(set) var journalLoadError: String?
    private(set) var orders: [IMDOrderStatusSummary] = []
    private(set) var proposals: [IMDRequestProposal] = []
    private(set) var hasUncertainOrders = false
    private(set) var walletSeatOwnership: [String: IMDWalletSeatOwnership] = [:]
    private(set) var preflight: IMDRemotePreflightResult?
    private(set) var preparedQuote: IMDPreparedQuote?
    var activeProposalID: String?
    private(set) var paidBusy = false
    private(set) var paidError: String?
    private(set) var paidNotice: String?
    private(set) var walletBusy = false
    private(set) var walletError: String?
    private(set) var walletNotice: String?
    private(set) var watchNotice: String?

    private let isBreakUIFixture: Bool
    private var connection: IMDConnection = .hidden

    init(breakUIFixture: Bool = false) {
        self.isBreakUIFixture = breakUIFixture
    }
    private var policy: PolicyContext?
    private var activeTask: Task<Void, Never>?
    private var activeRequestID: String?
    private var draftCheckGen: UInt64 = 0
    private var capabilitiesGen: UInt64 = 0
    private var watchlistGen: UInt64 = 0
    private var journalGen: UInt64 = 0
    private var walletActionGen: UInt64 = 0
    private var paidActionGen: UInt64 = 0
    private var watchlistTask: Task<Void, Never>?
    private var lastCompletedPath: [IMDRoute] = [.workers]

    private struct InspectReq: Encodable, Sendable {
        let dataDir, securityProfile: String
        let route: IMDRoute?
        let offlineSessionEnforced, viaTor: Bool
        let torSocksProxy, requestId: String?
    }

    var route: IMDRoute { path.last ?? .workers }
    var snapshot: IMDSnapshot? { snapshots[route] }
    var failure: String? { protocolFailure ?? failures[route] }

    var available: Bool { connection.canRead }

    func canRead(at now: Date) -> Bool { available && (retryAfter ?? .distantPast) <= now }
    func canInspect(at now: Date) -> Bool { canRead(at: now) && protocolFailure == nil }

    func clearDraftCheck(preserveActiveProposal: Bool = false) {
        draftCheckGen &+= 1
        draftCheck = nil
        draftError = nil
        preflight = nil
        preparedQuote = nil
        paidError = nil
        if !preserveActiveProposal { activeProposalID = nil }
    }

    var pendingProposals: [IMDRequestProposal] { proposals.filter(\.isPending) }
    var uncertainOrders: [IMDOrderStatusSummary] { orders.filter(\.isUncertain) }
    var watchedWallets: [IMDWatchEntry] { watchlist.filter { $0.kind == "wallet" } }
    var watchedSeats: [IMDWatchEntry] { watchlist.filter { $0.kind == "seat" } }

    var watchPortfolioState: IMDWatchPortfolioState {
        let w = watchedWallets.count, s = watchedSeats.count
        switch (w, s) {
        case (0, 0): return .empty
        case (_, 0): return .walletsOnly(w)
        case (0, _): return .seatsOnly(s)
        default: return .both(wallets: w, seats: s)
        }
    }

    var hasConfiguredSpendPolicy: Bool {
        guard let pol = journalPolicy else { return false }
        return !pol.allowedRecipients.isEmpty && !pol.rules.isEmpty
    }

    var localWalletSeatOwnership: IMDWalletSeatOwnership {
        guard let addr = walletStatus?.address?.lowercased() else { return .unchecked }
        return walletSeatOwnership[addr] ?? .unchecked
    }

    var localAccountReadiness: IMDLocalAccountReadiness {
        if let err = walletLoadError ?? journalLoadError { return .corrupted(err) }
        guard walletStatus?.configured == true else { return .notCreated }
        if hasUncertainOrders { return .lockedByUncertainOrders(uncertainOrders.count) }
        if !hasConfiguredSpendPolicy { return .needsSpendPolicy }
        if contractUnsupported { return .contractUnsupported }
        guard let oc = onChainStatus else { return .createdUnchecked }
        if oc.payerKind.lowercased().contains("unsupported") || oc.payerKind.lowercased().contains("contract") {
            return .contractUnsupported
        }
        if oc.unlimitedAllowanceDetected { return .unlimitedPermit2 }
        let missingIMD = imdCompareAtomic(oc.tokenBalanceAtomic, "0") != .orderedDescending
        let missingGas = !oc.hasMinimumGas
        if missingIMD || missingGas {
            return .needsFunding(missingIMD: missingIMD, missingGas: missingGas)
        }
        if imdCompareAtomic(oc.permit2AllowanceAtomic, "0") != .orderedDescending {
            return .needsPermit2
        }
        return .ready
    }

    func seatOwnership(forWallet address: String) -> IMDWalletSeatOwnership {
        walletSeatOwnership[address.lowercased()] ?? .unchecked
    }

    func isWatched(_ target: IMDRoute) -> Bool {
        switch target {
        case .wallet(let addr):
            watchlist.contains { $0.kind == "wallet" && $0.value.caseInsensitiveCompare(addr) == .orderedSame }
        case .worker(let id):
            watchlist.contains { $0.kind == "seat" && $0.value == String(id) }
        default:
            false
        }
    }

    func toggleWatch(_ target: IMDRoute, label: String? = nil) {
        switch target {
        case .wallet(let addr):
            if let existing = watchlist.first(where: {
                $0.kind == "wallet" && $0.value.caseInsensitiveCompare(addr) == .orderedSame
            }) {
                removeWatchTarget(existing)
            } else {
                addWatchTarget(addr, label: label)
            }
        case .worker(let id):
            if let existing = watchlist.first(where: { $0.kind == "seat" && $0.value == String(id) }) {
                removeWatchTarget(existing)
            } else {
                addWatchTarget("#\(id)", label: label)
            }
        default:
            break
        }
    }

    private func recordSeatOwnershipIfWallet(route: IMDRoute, page: IMDPageView) {
        guard case .wallet(let addr) = route else { return }
        let seats = page.sections.flatMap(\.rows).compactMap { row -> UInt64? in
            if case .worker(let id) = row.target { return id }
            return nil
        }
        walletSeatOwnership[addr.lowercased()] = seats.isEmpty ? .noneOwned : .ownsSeats(seats)
    }

    private func inspectReq(_ p: PolicyContext, route: IMDRoute? = nil, requestId: String? = nil) -> InspectReq {
        InspectReq(
            dataDir: p.dataDir, securityProfile: p.securityProfile, route: route,
            offlineSessionEnforced: p.offline, viaTor: p.viaTor, torSocksProxy: p.torProxy,
            requestId: requestId
        )
    }

    private func makeSnapshot(_ reply: IMDInspectReply, previous: String?, fromCache: Bool) -> IMDSnapshot {
        IMDSnapshot(
            page: reply.page, summary: reply.summary, previous: previous,
            asOf: imdDate(reply.asOf) ?? imdDate(reply.receivedAt) ?? .now, fromCache: fromCache,
            draftFresh: reply.safeChatDraftFresh, draftStale: reply.safeChatDraftStale
        )
    }

    /// Silent cancellation without stamping false `"Refresh cancelled."` error (SM-2).
    private func abortPending(markInterruptedRefresh: Bool) {
        if let reqID = activeRequestID {
            activeRequestID = nil
            Task.detached(priority: .utility) {
                struct CancelReq: Encodable { let requestId: String }
                _ = try? CloakFFI.invokeRawJSONData("imd.cancel", params: CancelReq(requestId: reqID))
            }
        }
        let wasLoading = activeTask != nil
        activeTask?.cancel()
        activeTask = nil
        loading = false
        guard wasLoading else { return }
        if snapshots[route] == nil && path != lastCompletedPath {
            // Interrupted uncached detail lookup restores last completed review (SM-8).
            path = lastCompletedPath
        } else if markInterruptedRefresh && snapshots[route] != nil {
            failures[route] = "Refresh interrupted. Retry to update."
        }
    }

    func connect(_ next: IMDConnection, policy nextPolicy: PolicyContext) {
        if isBreakUIFixture {
            connection = next
            return
        }
        let prevPolicy = policy
        let changed = connection != next || prevPolicy != nextPolicy
        let postureChanged = !next.canRead
            || prevPolicy?.securityProfile != nextPolicy.securityProfile
            || prevPolicy?.offline != nextPolicy.offline
            || prevPolicy?.viaTor != nextPolicy.viaTor
            || prevPolicy?.torProxy != nextPolicy.torProxy
            || prevPolicy?.dataDir != nextPolicy.dataDir
        connection = next
        policy = nextPolicy
        if postureChanged {
            walletActionGen &+= 1
            paidActionGen &+= 1
            preparedQuote = nil
            preflight = nil
        }
        if changed {
            abortPending(markInterruptedRefresh: next == .hidden)
            if next != .hidden { loadPersistedState() }
        }
        guard next != .hidden, snapshot == nil else { return }
        let onRootList = path.count == 1 && (section == .workers || section == .activity)
        if available && protocolFailure == nil && failure == nil && onRootList {
            refresh()
        } else if !available {
            loadCachedSnapshot(for: route)
        }
    }

    func show(_ next: IMDRoute) {
        abortPending(markInterruptedRefresh: false)
        if next == .workers || next == .activity {
            path = [next]
            section = next.section
        } else if let index = path.firstIndex(of: next) {
            path = Array(path.prefix(through: index))
            section = next.section
        } else {
            if path.first?.section != next.section {
                path = [next.section == .workers ? .workers : .activity, next]
            } else {
                path.append(next)
            }
            section = next.section
        }
        snapshots = snapshots.filter {
            $0.key == .workers || $0.key == .activity || path.contains($0.key)
        }
        failures = failures.filter { snapshots[$0.key] != nil }
        if snapshots[next] != nil {
            lastCompletedPath = path
        } else if available && protocolFailure == nil {
            refresh()
        } else if !available {
            loadCachedSnapshot(for: next)
        }
    }

    func back() {
        if let parent = path.dropLast().last { show(parent) }
    }

    func cancel() {
        guard activeTask != nil else { return }
        let cancelledRoute = route
        abortPending(markInterruptedRefresh: false)
        if route == cancelledRoute && snapshots[cancelledRoute] == nil {
            failures[cancelledRoute] = "Refresh cancelled."
        }
    }

    func refresh() {
        guard !isBreakUIFixture, let policy, !loading, canRead(at: .now) else { return }
        retryAfter = nil
        let target = route
        let prevSummary = snapshots[target]?.summary
        let requestID = UUID().uuidString.lowercased()
        activeRequestID = requestID
        loading = true
        let req = inspectReq(policy, route: target, requestId: requestID)
        activeTask = Task {
            defer {
                if activeRequestID == requestID {
                    activeRequestID = nil
                    activeTask = nil
                    loading = false
                }
            }
            do {
                let reply: IMDInspectReply = try await CloakFFI.invokeDetached("imd.inspect", params: req)
                guard !Task.isCancelled, activeRequestID == requestID else { return }
                // Atomic publication after all sub-reads complete (SM-7).
                protocolFailure = nil
                versionProtocol = reply.versionProtocol
                versionCommit = reply.versionCommit
                capabilitiesGen &+= 1
                capabilities = reply.capabilities
                let previous = reply.previousSummary ?? (prevSummary == reply.summary ? nil : prevSummary)
                snapshots[target] = makeSnapshot(reply, previous: previous, fromCache: reply.fromCache)
                recordSeatOwnershipIfWallet(route: target, page: reply.page)
                failures[target] = nil
                if route == target { lastCompletedPath = path }
            } catch let err as CloakFFIError {
                guard !Task.isCancelled, activeRequestID == requestID else { return }
                if err.code.hasPrefix("imd_unsupported_protocol:") {
                    versionProtocol = nil
                    versionCommit = nil
                    protocolFailure = err.message
                } else if err.code.hasPrefix("imd_rate_limited:") {
                    let iso = String(err.code.dropFirst("imd_rate_limited:".count))
                    retryAfter = imdDate(iso) ?? .now.addingTimeInterval(60)
                    failures[target] = "IMD paused reads. You can retry now."
                } else if err.code != "imd_cancelled" {
                    failures[target] = err.message
                }
            } catch {
                guard !Task.isCancelled, activeRequestID == requestID else { return }
                failures[target] = "Can’t reach IMD. Check the connection and retry."
            }
        }
    }

    func addWatchTarget(_ input: String, label: String? = nil) {
        guard !isBreakUIFixture, let policy else { return }
        let parsedCount = imdParseWatchBatch(input)?.count ?? 0
        struct Req: Encodable, Sendable {
            let dataDir, input: String
            let label: String?
        }
        updateWatchlist(
            "imd.watch_add",
            params: Req(dataDir: policy.dataDir, input: input, label: label),
            isAdd: true,
            successNotice: parsedCount > 1
                ? "Saved \(imdCount(parsedCount, "watched target")) (zero private keys)."
                : "Saved to public watchlist (zero private keys)."
        )
    }

    func removeWatchTarget(_ entry: IMDWatchEntry) {
        guard !isBreakUIFixture, let policy else { return }
        struct Req: Encodable, Sendable { let dataDir, kind, value: String }
        updateWatchlist(
            "imd.watch_remove",
            params: Req(dataDir: policy.dataDir, kind: entry.kind, value: entry.value),
            successNotice: "Removed from watchlist."
        )
    }

    private func updateWatchlist<P: Encodable & Sendable>(
        _ op: String,
        params: P,
        isAdd: Bool = false,
        successNotice: String? = nil
    ) {
        watchlistGen &+= 1
        let gen = watchlistGen
        watchError = nil
        watchNotice = nil
        let prior = watchlistTask
        watchlistTask = Task {
            _ = await prior?.value
            do {
                let updated: [IMDWatchEntry] = try await CloakFFI.invokeDetached(op, params: params)
                guard gen == watchlistGen else { return }
                watchlist = updated
                if isAdd { watchAddSuccessCount &+= 1 }
                watchNotice = successNotice
            } catch let err as CloakFFIError {
                guard gen == watchlistGen else { return }
                watchError = err.message
            } catch {
                guard gen == watchlistGen else { return }
                watchError = error.localizedDescription
            }
        }
    }

    private func policyParams(_ p: PolicyContext, extra: [String: Any] = [:]) -> [String: Any] {
        var out: [String: Any] = [
            "dataDir": p.dataDir,
            "securityProfile": p.securityProfile,
            "offlineSessionEnforced": p.offline,
            "viaTor": p.viaTor,
        ]
        if let tor = p.torProxy { out["torSocksProxy"] = tor }
        for (k, v) in extra { out[k] = v }
        return out
    }

    private func isWalletActionCurrent(gen: UInt64, initialPolicy: PolicyContext, requireReadable: Bool) -> Bool {
        guard requireReadable else { return self.policy?.dataDir == initialPolicy.dataDir }
        return gen == walletActionGen && self.policy == initialPolicy && canRead(at: .now)
    }

    private func isPaidActionCurrent(
        draftGen: UInt64?,
        paidGen: UInt64?,
        initialPolicy: PolicyContext,
        requireReadable: Bool
    ) -> Bool {
        if let draftGen, draftGen != draftCheckGen { return false }
        guard requireReadable else { return self.policy?.dataDir == initialPolicy.dataDir }
        return paidGen == paidActionGen && self.policy == initialPolicy && canRead(at: .now)
    }

    private func runWalletAction(
        requireReadable: Bool = false,
        _ work: @escaping @MainActor (PolicyContext, UInt64) async throws -> Void
    ) {
        guard !isBreakUIFixture, let initialPolicy = policy, !walletBusy,
              (!requireReadable || canRead(at: .now)) else { return }
        walletBusy = true
        walletError = nil
        walletNotice = nil
        let gen: UInt64
        if requireReadable {
            walletActionGen &+= 1
            gen = walletActionGen
        } else {
            gen = walletActionGen
        }
        Task {
            defer { walletBusy = false }
            do {
                try await work(initialPolicy, gen)
            } catch OwnerAuth.Failure.cancelled {
                guard !requireReadable || gen == walletActionGen else { return }
                walletError = "Touch ID cancelled — Permit2 transaction was not signed."
            } catch let err as CloakFFIError {
                guard isWalletActionCurrent(gen: gen, initialPolicy: initialPolicy, requireReadable: requireReadable) else { return }
                walletError = err.message
            } catch {
                guard isWalletActionCurrent(gen: gen, initialPolicy: initialPolicy, requireReadable: requireReadable) else { return }
                walletError = error.localizedDescription
            }
        }
    }

    private func runPaidAction(
        requireReadable: Bool = true,
        trackDraftGen: Bool = false,
        reloadOnError: Bool = false,
        _ work: @escaping @MainActor (PolicyContext, UInt64?, UInt64) async throws -> Void
    ) {
        guard !isBreakUIFixture, let initialPolicy = policy, !paidBusy,
              (!requireReadable || canRead(at: .now)) else { return }
        paidBusy = true
        paidError = nil
        paidNotice = nil
        let dGen: UInt64? = trackDraftGen ? draftCheckGen : nil
        if requireReadable { paidActionGen &+= 1 }
        let pGen = paidActionGen
        Task {
            defer { paidBusy = false }
            do {
                try await work(initialPolicy, dGen, pGen)
            } catch OwnerAuth.Failure.cancelled {
                guard pGen == paidActionGen else { return }
                paidError = "Touch ID cancelled — nothing was signed or sent."
            } catch let err as CloakFFIError {
                if reloadOnError { reloadPaidState() }
                guard isPaidActionCurrent(
                    draftGen: dGen, paidGen: pGen, initialPolicy: initialPolicy, requireReadable: requireReadable
                ) else { return }
                if requireReadable { handlePaidError(err) } else { paidError = err.message }
            } catch {
                if reloadOnError { reloadPaidState() }
                guard isPaidActionCurrent(
                    draftGen: dGen, paidGen: pGen, initialPolicy: initialPolicy, requireReadable: requireReadable
                ) else { return }
                paidError = error.localizedDescription
            }
        }
    }

    /// Runs local Two-Way Disclosure Firewall against secrets, PII, merged private terms,
    /// USER.md, MEMORY.md, active project notes, and approved Library folders.
    func runDraftDisclosureCheck(
        outputKind: String,
        brief: String,
        publicSourceURL: String,
        settings: AppSettings
    ) {
        draftCheckGen &+= 1
        let gen = draftCheckGen
        draftCheck = nil
        draftError = nil
        let trimmedURL = publicSourceURL.trimmingCharacters(in: .whitespacesAndNewlines)
        Task {
            do {
                let ctx = await ScienceUI.buildDisclosureContext(
                    settings: settings,
                    probeText: "\(brief) \(trimmedURL)"
                )
                guard gen == draftCheckGen else { return }
                var params: [String: Any] = [
                    "outputKind": outputKind,
                    "brief": brief,
                    "privateTerms": ctx.terms,
                    "privateCorpus": ctx.corpus,
                ]
                if !trimmedURL.isEmpty { params["publicSourceUrl"] = trimmedURL }
                let reply: IMDDraftCheckReply = try await ScienceFFI.call("imd.check_draft", params)
                guard gen == draftCheckGen else { return }
                draftCheck = reply
            } catch let err as CloakFFIError {
                guard gen == draftCheckGen else { return }
                draftCheck = nil
                draftError = err.message
            } catch {
                guard gen == draftCheckGen else { return }
                draftCheck = nil
                draftError = error.localizedDescription
            }
        }
    }

    private func loadPersistedState() {
        guard !isBreakUIFixture, let policy else { return }
        capabilitiesGen &+= 1
        journalGen &+= 1
        let capGen = capabilitiesGen
        let watchGen = watchlistGen
        let jGen = journalGen
        let req = inspectReq(policy)
        let dirReq = CloakFFIDataDirParams(dataDir: policy.dataDir)
        Task {
            if let st: IMDWorkspaceState = try? await CloakFFI.invokeDetached("imd.state", params: req) {
                if capGen == capabilitiesGen { capabilities = st.capabilities }
                if watchGen == watchlistGen { watchlist = st.watchlist }
            }
            await refreshLocalCustodyState(dirReq: dirReq, jGen: jGen)
        }
    }

    private func refreshLocalCustodyState(
        dirReq: CloakFFIDataDirParams,
        jGen: UInt64
    ) async {
        do {
            let ws: IMDLocalWalletStatus = try await CloakFFI.invokeDetached("imd.wallet_status", params: dirReq)
            if jGen == journalGen {
                walletStatus = ws
                walletLoadError = nil
            }
        } catch {
            if jGen == journalGen { walletLoadError = (error as? CloakFFIError)?.message ?? error.localizedDescription }
        }
        do {
            let j: IMDJournalSnapshot = try await CloakFFI.invokeDetached("imd.journal_state", params: dirReq)
            if jGen == journalGen {
                journalLoadError = nil
                applyJournal(j)
            }
        } catch {
            if jGen == journalGen { journalLoadError = (error as? CloakFFIError)?.message ?? error.localizedDescription }
        }
    }

    private func applyJournal(_ snap: IMDJournalSnapshot) {
        journalPolicy = snap.policy
        orders = snap.orders
        proposals = snap.proposals
        hasUncertainOrders = snap.hasUncertain
    }

    func reloadPaidState() {
        guard !isBreakUIFixture, let policy else { return }
        journalGen &+= 1
        let jGen = journalGen
        let dirReq = CloakFFIDataDirParams(dataDir: policy.dataDir)
        Task {
            await refreshLocalCustodyState(dirReq: dirReq, jGen: jGen)
        }
    }

    func createDedicatedWallet() {
        runWalletAction { [self] initialPolicy, _ in
            let ws: IMDLocalWalletStatus = try await CloakFFI.invokeDetached(
                "imd.wallet_create",
                params: CloakFFIDataDirParams(dataDir: initialPolicy.dataDir)
            )
            guard self.policy?.dataDir == initialPolicy.dataDir else { return }
            journalGen &+= 1
            walletActionGen &+= 1
            paidActionGen &+= 1
            walletStatus = ws
            walletLoadError = nil
            onChainStatus = nil
            contractUnsupported = false
            walletNotice = "Dedicated IMD Ethereum wallet ready. Back it up via Wallet Recovery (.cloakvault)."
            reloadPaidState()
        }
    }

    func clearOnChainStatus() {
        onChainStatus = nil
        contractUnsupported = false
        preparedQuote = nil
    }

    func saveDefaultVerifiedTreasuryPolicy() {
        saveSpendPolicy(
            allowedRecipient: imdCanonicalPayTo,
            perRequestCapAtomic: "5000000000000000000",
            cumulativeCapAtomic: "25000000000000000000",
            mainnetOptInRequired: true
        )
    }

    private func fetchOnChainStatus(
        policy: PolicyContext,
        rpcURL: String?
    ) async throws -> IMDOnChainWalletStatus {
        let trimmed = rpcURL?.trimmingCharacters(in: .whitespacesAndNewlines)
        var extra: [String: Any] = [:]
        if let trimmed, !trimmed.isEmpty { extra["rpcUrl"] = trimmed }
        return try await ScienceFFI.call("imd.onchain_status", policyParams(policy, extra: extra))
    }

    func refreshOnChainWallet(rpcURL: String? = nil) {
        runWalletAction(requireReadable: true) { [self] initialPolicy, gen in
            do {
                let status = try await fetchOnChainStatus(policy: initialPolicy, rpcURL: rpcURL)
                guard isWalletActionCurrent(gen: gen, initialPolicy: initialPolicy, requireReadable: true) else { return }
                contractUnsupported = false
                onChainStatus = status
            } catch let err as CloakFFIError {
                if isWalletActionCurrent(gen: gen, initialPolicy: initialPolicy, requireReadable: true) {
                    contractUnsupported = err.message.lowercased().contains("contract wallets are unsupported")
                    if contractUnsupported {
                        onChainStatus = nil
                        preparedQuote = nil
                    }
                }
                throw err
            }
        }
    }

    func saveSpendPolicy(
        allowedRecipient: String,
        perRequestCapAtomic: String,
        cumulativeCapAtomic: String,
        mainnetOptInRequired: Bool = true
    ) {
        let recips = allowedRecipient
            .split { $0 == "," || $0 == "\n" || $0 == ";" }
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        runWalletAction { [self] initialPolicy, _ in
            let updated: IMDTokenSpendPolicy = try await ScienceFFI.call("imd.policy_set", [
                "dataDir": initialPolicy.dataDir,
                "allowedRecipients": recips,
                "perRequestCapAtomic": perRequestCapAtomic,
                "cumulativeCapAtomic": cumulativeCapAtomic,
                "mainnetOptInRequired": mainnetOptInRequired,
            ])
            guard self.policy?.dataDir == initialPolicy.dataDir else { return }
            journalPolicy = updated
            walletNotice = "Saved IMD spend caps and recipient allowlist."
        }
    }

    func approvePermit2(amountAtomic: String, mainnetOptIn: Bool, rpcURL: String? = nil) {
        let reason = amountAtomic == "0"
            ? "Authenticate to revoke IMD Permit2 allowance on Ethereum."
            : "Authenticate to approve bounded IMD Permit2 allowance (\(imdFormatExactAtomic(amountAtomic)))."
        let trimmed = rpcURL?.trimmingCharacters(in: .whitespacesAndNewlines)
        runWalletAction(requireReadable: true) { [self] initialPolicy, gen in
            try await OwnerAuth.authenticateForSigning(reason: reason, bypassGrace: true)
            guard isWalletActionCurrent(gen: gen, initialPolicy: initialPolicy, requireReadable: true),
                  let livePolicy = self.policy else {
                walletError = "Connection settings changed during authentication. Review posture and retry."
                return
            }
            onChainStatus = nil
            var extra: [String: Any] = ["amountAtomic": amountAtomic, "mainnetOptIn": mainnetOptIn]
            if let trimmed, !trimmed.isEmpty { extra["rpcUrl"] = trimmed }
            let receipt: IMDPermit2TxReceipt = try await ScienceFFI.call(
                "imd.permit2_approve",
                policyParams(livePolicy, extra: extra)
            )
            permit2SuccessCount &+= 1
            walletNotice = receipt.isRevoke
                ? "Permit2 revoke broadcast (\(receipt.txHash.prefix(12))…)."
                : "Bounded Permit2 approve broadcast (\(receipt.txHash.prefix(12))…)."
            if isWalletActionCurrent(gen: gen, initialPolicy: initialPolicy, requireReadable: true),
               let postPolicy = self.policy,
               let refreshed = try? await fetchOnChainStatus(policy: postPolicy, rpcURL: rpcURL),
               isWalletActionCurrent(gen: gen, initialPolicy: initialPolicy, requireReadable: true) {
                onChainStatus = refreshed
            }
        }
    }

    func runRemotePreflight(
        outputKind: String,
        brief: String,
        publicSourceURL: String,
        requestedGoalSteps: UInt32?,
        settings: AppSettings
    ) {
        guard let check = draftCheck, check.disclosureScan.passed else { return }
        let trimmedURL = publicSourceURL.trimmingCharacters(in: .whitespacesAndNewlines)
        preparedQuote = nil
        runPaidAction(trackDraftGen: true) { [self] initialPolicy, dGen, pGen in
            let ctx = await ScienceUI.buildDisclosureContext(
                settings: settings,
                probeText: "\(brief) \(trimmedURL)"
            )
            guard isPaidActionCurrent(draftGen: dGen, paidGen: pGen, initialPolicy: initialPolicy, requireReadable: true),
                  let livePolicy = self.policy else { return }
            var extra: [String: Any] = [
                "outputKind": outputKind,
                "brief": brief,
                "draftCheckToken": check.draftCheckToken,
                "allowPurchasedChildJobs": false,
                "privateTerms": ctx.terms,
                "privateCorpus": ctx.corpus,
            ]
            if !trimmedURL.isEmpty { extra["publicSourceUrl"] = trimmedURL }
            if outputKind == "research_goal", let steps = requestedGoalSteps {
                extra["requestedGoalSteps"] = steps
            }
            let res: IMDRemotePreflightResult = try await ScienceFFI.call(
                "imd.preflight",
                policyParams(livePolicy, extra: extra)
            )
            guard isPaidActionCurrent(draftGen: dGen, paidGen: pGen, initialPolicy: initialPolicy, requireReadable: true) else { return }
            preflight = res
        }
    }

    func requestPaidQuote(
        outputKind: String,
        brief: String,
        publicSourceURL: String,
        requestedGoalSteps: UInt32?,
        mainnetOptIn: Bool
    ) {
        guard let pre = preflight, pre.blockers.isEmpty else { return }
        let trimmedURL = publicSourceURL.trimmingCharacters(in: .whitespacesAndNewlines)
        preparedQuote = nil
        runPaidAction(trackDraftGen: true) { [self] initialPolicy, dGen, pGen in
            var extra: [String: Any] = [
                "outputKind": outputKind,
                "brief": brief,
                "normalizedInputHash": pre.normalizedInputHash,
                "allowPurchasedChildJobs": false,
                "mainnetOptIn": mainnetOptIn,
            ]
            if !trimmedURL.isEmpty { extra["publicSourceUrl"] = trimmedURL }
            if outputKind == "research_goal", let steps = requestedGoalSteps {
                extra["requestedGoalSteps"] = steps
            }
            let q: IMDPreparedQuote = try await ScienceFFI.call(
                "imd.quote",
                policyParams(initialPolicy, extra: extra)
            )
            guard isPaidActionCurrent(draftGen: dGen, paidGen: pGen, initialPolicy: initialPolicy, requireReadable: true) else { return }
            preparedQuote = q
        }
    }

    func setWalletError(_ message: String) {
        walletError = message
        walletNotice = nil
    }

    func approveAndSubmitQuote(mainnetOptIn: Bool, rpcURL: String? = nil) {
        guard let quote = preparedQuote else { return }
        if quote.review.expiresAt < 1_577_836_800
            || TimeInterval(quote.review.expiresAt) <= Date.now.timeIntervalSince1970 {
            preparedQuote = nil
            paidError = "This quote has expired. Request a fresh quote before paying."
            return
        }
        let amtLabel = imdFormatExactAtomic(quote.review.amountAtomic)
        let reason = "Authenticate to authorize \(amtLabel) on Ethereum for IMD order \(quote.orderId)."
        let trimmedRPC = rpcURL?.trimmingCharacters(in: .whitespacesAndNewlines)
        struct SubmitReq: Encodable, Sendable {
            let dataDir, securityProfile, expectedReviewedPayloadHash: String
            let offlineSessionEnforced, viaTor, mainnetOptIn: Bool
            let torSocksProxy: String?
            let prepared: IMDPreparedQuote
            let proposalId, rpcUrl: String?
        }
        runPaidAction(trackDraftGen: true, reloadOnError: true) { [self] initialPolicy, dGen, pGen in
            try await OwnerAuth.authenticateForSigning(reason: reason, bypassGrace: true)
            guard dGen == draftCheckGen else {
                paidError = "Request changed during authentication. Re-check and request a fresh quote."
                return
            }
            guard pGen == paidActionGen,
                  let livePolicy = self.policy,
                  self.canRead(at: .now),
                  livePolicy == initialPolicy else {
                preparedQuote = nil
                paidError = "Connection settings changed during authentication. Request a fresh quote."
                return
            }
            guard quote.review.expiresAt >= 1_577_836_800,
                  TimeInterval(quote.review.expiresAt) > Date.now.timeIntervalSince1970 else {
                preparedQuote = nil
                paidError = "This quote expired during authentication. Request a fresh quote before paying."
                return
            }
            let req = SubmitReq(
                dataDir: livePolicy.dataDir,
                securityProfile: livePolicy.securityProfile,
                expectedReviewedPayloadHash: quote.reviewedPayloadHash,
                offlineSessionEnforced: livePolicy.offline,
                viaTor: livePolicy.viaTor,
                mainnetOptIn: mainnetOptIn,
                torSocksProxy: livePolicy.torProxy,
                prepared: quote,
                proposalId: activeProposalID,
                rpcUrl: trimmedRPC?.isEmpty == false ? trimmedRPC : nil
            )
            let summary: IMDOrderStatusSummary = try await CloakFFI.invokeDetached("imd.submit_approved", params: req)
            preparedQuote = nil
            preflight = nil
            onChainStatus = nil
            activeProposalID = nil
            quoteSubmitSuccessCount &+= 1
            let orderRef = summary.orderId ?? summary.operationId
            paidNotice = "Order \(orderRef) submitted (\(summary.paymentTrack.state))."
            reloadPaidState()
            await UnifiedAgentProposalsStore.shared.refresh(settings: AppSettings.standard)
            Notifier.shared.post(
                id: "imd-order-\(summary.operationId)",
                title: "IMD Order Updated",
                body: "Order \(orderRef): \(summary.paymentTrack.state) / \(summary.admissionTrack.state).",
                imdTarget: orderRef
            )
        }
    }

    func dismissProposal(_ proposalID: String, reason: String = "Dismissed by user") {
        runPaidAction(requireReadable: false) { [self] initialPolicy, _, _ in
            let _: IMDRequestProposal = try await ScienceFFI.call("imd.proposal_dismiss", [
                "dataDir": initialPolicy.dataDir,
                "proposalId": proposalID,
                "reason": reason,
            ])
            guard self.policy?.dataDir == initialPolicy.dataDir else { return }
            if activeProposalID == proposalID { activeProposalID = nil }
            reloadPaidState()
            await UnifiedAgentProposalsStore.shared.refresh(settings: AppSettings.standard)
        }
    }

    func reconcileOrder(_ operationID: String) {
        runPaidAction { [self] initialPolicy, _, pGen in
            let updated: IMDOrderStatusSummary = try await ScienceFFI.call(
                "imd.reconcile_order",
                policyParams(initialPolicy, extra: ["operationId": operationID])
            )
            guard isPaidActionCurrent(draftGen: nil, paidGen: pGen, initialPolicy: initialPolicy, requireReadable: true) else { return }
            let ref = updated.orderId ?? updated.operationId
            paidNotice = "Reconciled \(ref): \(updated.paymentTrack.state)."
            reloadPaidState()
        }
    }

    func recoverOrdersByPayer() {
        struct Res: Decodable, Sendable { let merged: Int }
        runPaidAction { [self] initialPolicy, _, pGen in
            let res: Res = try await ScienceFFI.call("imd.recover_paid_by", policyParams(initialPolicy))
            guard isPaidActionCurrent(draftGen: nil, paidGen: pGen, initialPolicy: initialPolicy, requireReadable: true) else { return }
            paidNotice = res.merged > 0
                ? "Recovered \(imdCount(res.merged, "paid order")) from IMD index."
                : "No new orders found on IMD paid-by index."
            reloadPaidState()
        }
    }

    private func handlePaidError(_ err: CloakFFIError) {
        if err.code.hasPrefix("imd_rate_limited:") {
            let iso = String(err.code.dropFirst("imd_rate_limited:".count))
            retryAfter = imdDate(iso) ?? .now.addingTimeInterval(60)
        }
        paidError = err.message
    }

    private func loadCachedSnapshot(for target: IMDRoute) {
        guard !isBreakUIFixture, let policy else { return }
        let req = inspectReq(policy, route: target, requestId: nil)
        Task {
            if let reply: IMDInspectReply = try? await CloakFFI.invokeDetached("imd.inspect", params: req),
               connection != .hidden, reply.fromCache, !available, snapshots[target] == nil,
               target == .workers || target == .activity || path.contains(target) {
                snapshots[target] = makeSnapshot(reply, previous: reply.previousSummary, fromCache: true)
                recordSeatOwnershipIfWallet(route: target, page: reply.page)
            }
        }
    }

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    func applyBreakUIFixture(
        workersSnapshot: IMDSnapshot?,
        activitySnapshot: IMDSnapshot?,
        watchlist: [IMDWatchEntry],
        walletSeatOwnership: [String: IMDWalletSeatOwnership],
        walletStatus: IMDLocalWalletStatus?,
        walletLoadError: String? = nil,
        onChainStatus: IMDOnChainWalletStatus?,
        journalPolicy: IMDTokenSpendPolicy?,
        orders: [IMDOrderStatusSummary],
        proposals: [IMDRequestProposal],
        draftCheck: IMDDraftCheckReply? = nil,
        preflight: IMDRemotePreflightResult? = nil,
        preparedQuote: IMDPreparedQuote? = nil,
        capabilities: IMDCapabilityMatrix? = nil,
        retryAfter: Date? = nil
    ) {
        if let ws = workersSnapshot { snapshots[.workers] = ws }
        if let act = activitySnapshot { snapshots[.activity] = act }
        self.watchlist = watchlist
        self.walletSeatOwnership = walletSeatOwnership
        self.walletStatus = walletStatus
        self.walletLoadError = walletLoadError
        self.onChainStatus = onChainStatus
        self.journalPolicy = journalPolicy
        self.orders = orders
        self.proposals = proposals
        self.hasUncertainOrders = orders.contains(where: \.isUncertain)
        self.draftCheck = draftCheck
        self.preflight = preflight
        self.preparedQuote = preparedQuote
        self.capabilities = capabilities
        self.retryAfter = retryAfter
        self.versionProtocol = 1
        self.versionCommit = "6c47636f1848"
    }
    #endif
}
