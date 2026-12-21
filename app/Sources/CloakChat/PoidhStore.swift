import CloakControl
import CloakFFI
import Foundation
import Observation

public enum PoidhRead: Hashable, Sendable {
    case recent
    case more(cursor: String)
    case detail(PoidhID)

    public var url: URL {
        switch self {
        case .recent:
            return URL(string: "https://poidh.xyz/bounties/data?limit=100")!
        case .more(let cursor):
            var comps = URLComponents(string: "https://poidh.xyz/bounties/data")!
            comps.queryItems = [
                URLQueryItem(name: "limit", value: "100"),
                URLQueryItem(name: "cursor", value: cursor),
            ]
            return comps.url ?? URL(string: "https://poidh.xyz/bounties/data?limit=100")!
        case .detail(let id):
            return id.url.appending(path: "data")
        }
    }

    public var label: String {
        switch self {
        case .recent: "Open bounties"
        case .more: "More bounties"
        case .detail(let id): id.label
        }
    }

    public enum Response: Sendable {
        case recent(PoidhPage)
        case more(PoidhPage)
        case detail(PoidhBounty)
    }

    @concurrent public func fetch(using session: URLSession) async throws -> Response {
        try Task.checkCancellation()
        var request = URLRequest(url: url, timeoutInterval: 12)
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        let isDetail: Bool = if case .detail = self { true } else { false }
        let data: Data
        do {
            let (raw, _) = try await session.cloakBoundedData(for: request, maxBytes: 2_000_000) { http in
                if isDetail && http.statusCode == 404 { throw PoidhError.missing }
                guard http.statusCode == 200 else { throw PoidhError.unavailable }
                guard http.mimeType == "application/json" else { throw PoidhError.invalid }
            }
            data = raw
        } catch let urlErr as URLError where urlErr.code == .dataLengthExceedsMaximum {
            throw PoidhError.oversized
        } catch let urlErr as URLError where urlErr.code == .badServerResponse {
            throw PoidhError.unavailable
        }
        try Task.checkCancellation()
        let decoder = JSONDecoder()
        switch self {
        case .recent:
            return .recent(try decoder.decode(PoidhPage.self, from: data))
        case .more:
            return .more(try decoder.decode(PoidhPage.self, from: data))
        case .detail(let id):
            let row = try decoder.decode(PoidhBounty.Record.self, from: data)
            return .detail(try PoidhBounty(row, expected: id))
        }
    }
}

public struct PoidhPage: Decodable, Sendable {
    public var rows: [PoidhBounty] = []
    public var nextCursor: String?
    public let received: Date
    private var historical = 0, unsupported = 0, invalid = 0
    public var exclusions: String {
        [historical > 0 ? "\(historical.formatted()) Degen or v2" : nil,
         unsupported > 0 ? "\(unsupported.formatted()) on other networks" : nil,
         invalid > 0 ? "\(invalid.formatted()) inconsistent or incomplete" : nil]
            .compactMap { $0 }.joined(separator: " · ")
    }

    public init(received: Date = .now, nextCursor: String? = nil) {
        self.received = received
        self.nextCursor = nextCursor
    }

    private enum CodingKeys: CodingKey { case items, nextCursor, url }
    public init(from decoder: Decoder) throws {
        self.received = .now
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let rawCursor = try container.decodeIfPresent(String.self, forKey: .nextCursor)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        self.nextCursor = (rawCursor?.isEmpty == false) ? rawCursor : nil
        var items = try container.nestedUnkeyedContainer(forKey: .items)
        var seen = Set<PoidhID>()
        // One bad record must not hide its neighbors. Discard both copies of a duplicate.
        while !items.isAtEnd {
            let item = try items.superDecoder()
            do {
                let fields = try item.container(keyedBy: CodingKeys.self)
                let id = try PoidhID(link: fields.decode(String.self, forKey: .url))
                if seen.insert(id).inserted {
                    rows.append(try PoidhBounty(PoidhBounty.Record(from: item)))
                } else {
                    if let i = rows.firstIndex(where: { $0.id == id }) { rows.remove(at: i); invalid += 1 }
                    invalid += 1
                }
            } catch PoidhError.retired, PoidhError.legacy { historical += 1 }
            catch PoidhError.network { unsupported += 1 }
            catch { invalid += 1 }
        }
    }
}

public struct PoidhPendingRead: Hashable, Sendable {
    public let id = UUID()
    public let read: PoidhRead

    public init(read: PoidhRead) { self.read = read }
}

/// Owned by the app's main selection. No card, source file or window is retained here.
@MainActor @Observable
public final class PoidhSaveSession {
    public enum State { case preparing, saving, finished(String) }
    public typealias Notice = (projectID: UUID?, bounty: PoidhID, destination: String, state: State)
    private var active: Notice?
    private var last: Notice?
    private var token: UUID?

    public init() {}
    public var busy: Bool { active != nil }

    public func notice(for projectID: UUID?) -> Notice? {
        guard let notice = active ?? last, notice.projectID == projectID else { return nil }
        return notice
    }

    public func dismiss(for projectID: UUID?) {
        if !busy, last?.projectID == projectID { last = nil }
    }

    fileprivate func prepare(_ id: UUID, projectID: UUID?, bounty: PoidhID, destination: String) {
        token = id
        active = (projectID, bounty, destination, .preparing)
    }

    fileprivate func cancelPreparation(_ id: UUID) {
        if case .preparing = active?.state { finish(id, "Save cancelled before writing.") }
    }

    fileprivate func writing(_ id: UUID) {
        if token == id { active?.state = .saving }
    }

    fileprivate func finish(_ id: UUID, _ message: String, path: String? = nil) {
        guard token == id, var notice = active else { return }
        if let path { notice.destination = path }
        notice.state = .finished(message)
        last = notice
        active = nil
        token = nil
    }
}

@MainActor @Observable
public final class PoidhStore {
    public typealias ClaimsFetcher = @Sendable (PoidhID, UInt64, PoidhPolicyContext) async throws -> [PoidhOnChainClaimDTO]
    public typealias OwnerAuthenticator = @MainActor (String) async throws -> Void
    public typealias TxPreparer = @Sendable (PoidhPrepareTxParams) async throws -> PoidhOpRecordDTO
    public typealias TxExecutor = @Sendable (PoidhExecuteTxParams) async throws -> PoidhOpRecordDTO
    public typealias LiveAuthContextProvider = @MainActor () -> PoidhLiveAuthContext
    public typealias NotificationHandler = @MainActor (_ id: String, _ title: String, _ body: String, _ target: String?) -> Void

    @ObservationIgnored public var liveContextProvider: LiveAuthContextProvider?
    @ObservationIgnored public var onNotifyEvent: NotificationHandler?
    public private(set) var page: PoidhPage?
    public var failure: (read: PoidhRead, reason: PoidhError)?
    public private(set) var pending: PoidhPendingRead?
    public var request: PoidhRead? { pending?.read }
    public var query = "" {
        didSet {
            if query.count > 512 { query = String(query.prefix(512)) }
            if query != oldValue { failure = nil }
        }
    }
    public var network: PoidhID.Network? { didSet { if network != oldValue { failure = nil } } }
    public var sortOrder: PoidhSortOrder = .featured
    public var kindFilter: PoidhKindFilter = .all
    public var albumFilter: String?
    // A cached feed omits issuer corrections and can lag behind a cancellation.
    // Only an explicit detail read replaces an individual snapshot.
    private var details: [PoidhID: Result<PoidhBounty, PoidhError>] = [:]
    private var connection: WorkReadConnection = .hidden
    private var activeSession: URLSession?
    public private(set) var removedPin: PoidhID?
    public var pin: PoidhID? {
        didSet {
            removedPin = nil
            if pin != oldValue { cancelClaimsLoads(keeping: activeReviewIDs) }
        }
    }
    public var focus: PoidhID? {
        didSet {
            if focus != nil { removedPin = nil }
            if focus != oldValue { cancelClaimsLoads(keeping: activeReviewIDs) }
        }
    }
    public private(set) var verifications: [PoidhID: PoidhChainVerificationDTO] = [:]
    public private(set) var verifyingIDs: Set<PoidhID> = []
    public var verificationErrors: [PoidhID: String] = [:]
    public private(set) var withdrawalCheck: PoidhPendingWithdrawalDTO?
    public private(set) var checkingWithdrawal = false
    public var withdrawalError: String?
    public private(set) var proofReview: (report: PoidhProofFileReportDTO, sourcePath: String)?
    public private(set) var proofBountyID: PoidhID?
    public let saves: PoidhSaveSession
    public var proofProjectID: UUID? {
        didSet { if proofProjectID != oldValue { clearProof() } }
    }
    public var savingProof: Bool { saves.busy }
    public var checkingProof: Bool { proofToken != nil || savingProof }
    public var proofError: String?
    public private(set) var walletStatus: PoidhWalletStatusDTO?
    public private(set) var walletBalances: [PoidhID.Network: PoidhChainBalanceDTO] = [:]
    public private(set) var loadingWallet = false
    public private(set) var loadingBalanceNetworks: Set<PoidhID.Network> = []
    public var walletError: String?
    public private(set) var ops: [PoidhOpRecordDTO] = []
    public private(set) var preparedOp: PoidhOpRecordDTO?
    public private(set) var preparingTx = false
    public private(set) var executingTx = false
    public private(set) var reconcilingOpIDs: Set<String> = []
    public private(set) var claimPages: [PoidhID: PoidhClaimsPageState] = [:]
    public var onChainClaims: [PoidhID: [PoidhOnChainClaimDTO]] { claimPages.mapValues(\.items) }
    public private(set) var loadingClaimsIDs: Set<PoidhID> = []
    public private(set) var drafts: [PoidhLocalDraftDTO] = []
    public private(set) var savingDraft = false
    public private(set) var deletingDraftIDs: Set<String> = []
    public var txError: String?

    // Wave A-C: Safe media cache, Chainlink ETH/USD quotes, user-owned IPFS pinning, My POIDH account, Watchtower
    public private(set) var claimMedia: [String: PoidhClaimMediaDTO] = [:]
    public private(set) var loadingMediaURIs: Set<String> = []
    public private(set) var mediaErrors: [String: String] = [:]
    public private(set) var ethUsdRates: [PoidhID.Network: PoidhEthUsdQuoteDTO] = [:]
    public private(set) var pinningStatus: PoidhPinningStatusDTO?
    public private(set) var pinningProof = false
    public internal(set) var pinnedRecord: PoidhPinnedProofRecord?
    public var pinnedArtifact: PoidhPinnedClaimArtifactDTO? { pinnedRecord?.artifact }
    public var pinningError: String?
    public private(set) var accountActivity: PoidhAccountActivityDTO?
    public private(set) var loadingAccount = false
    public var accountError: String?
    public var inspectedAccountAddress = ""

    private var verifyTokens: [PoidhID: UUID] = [:]
    private var withdrawalToken: UUID?
    private var proofToken: UUID?
    private var balanceTokens: [PoidhID.Network: UUID] = [:]
    private var claimsTokens: [PoidhID: UUID] = [:]
    @ObservationIgnored private var claimsTasks: [PoidhID: Task<Void, Never>] = [:]
    private var prepareToken: UUID?
    private var pinToken: UUID?
    private var accountToken: UUID?
    private var mediaGeneration: UInt64 = 0
    private var opsGeneration: UInt64 = 0
    private var networkGeneration: UInt64 = 0
    private var claimMediaOrder: [String] = []
    private var loadingPriceNetworks: Set<PoidhID.Network> = []
    private var userCancelledInitialLoad = false
    private var loadedDataDir: String?
    @ObservationIgnored private var watchtowerTask: Task<Void, Never>?
    @ObservationIgnored private var notifiedEventIDs: Set<String> = []

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    @ObservationIgnored private var isBreakUIFixture = false
    public func applyBreakUIFixture(
        page: PoidhPage?,
        pin: PoidhID?,
        focus: PoidhID?,
        withdrawalError: String?,
        proofError: String?,
        walletStatus: PoidhWalletStatusDTO? = nil,
        walletBalances: [PoidhID.Network: PoidhChainBalanceDTO] = [:],
        ops: [PoidhOpRecordDTO] = [],
        drafts: [PoidhLocalDraftDTO] = [],
        claimPages: [PoidhID: PoidhClaimsPageState] = [:],
        verifications: [PoidhID: PoidhChainVerificationDTO] = [:],
        ethUsdRates: [PoidhID.Network: PoidhEthUsdQuoteDTO] = [:],
        pinningStatus: PoidhPinningStatusDTO? = nil,
        accountActivity: PoidhAccountActivityDTO? = nil,
        mediaErrors: [String: String] = [:]
    ) {
        isBreakUIFixture = true
        self.page = page
        self.pin = pin
        self.focus = focus
        self.withdrawalError = withdrawalError
        self.proofError = proofError
        self.walletStatus = walletStatus
        self.walletBalances = walletBalances
        self.ops = ops
        self.drafts = drafts
        self.claimPages = claimPages
        self.verifications = verifications
        self.ethUsdRates = ethUsdRates
        self.pinningStatus = pinningStatus
        self.accountActivity = accountActivity
        self.mediaErrors = mediaErrors
    }
    #endif

    public init(saves: PoidhSaveSession = .init()) { self.saves = saves }

    deinit {
        watchtowerTask?.cancel()
    }

    public var primaryEthUsdRate: Double? {
        ethUsdRates[.base]?.priceUsd
            ?? ethUsdRates[.ethereum]?.priceUsd
            ?? ethUsdRates[.arbitrum]?.priceUsd
    }

    public var availableAlbums: [String] {
        let albums = Set((page?.rows ?? []).compactMap(\.album))
        return albums.sorted { $0.localizedCaseInsensitiveCompare($1) == .orderedAscending }
    }

    public var pendingAgentProposals: [PoidhOpRecordDTO] {
        ops.filter { $0.status == .prepared && ($0.proposedBy?.isEmpty == false) }
    }

    public var totalWithdrawableCount: Int {
        walletBalances.values.filter(\.hasWithdrawable).count
    }

    public var allLoadedBalancesZero: Bool {
        walletStatus?.configured == true && !walletBalances.isEmpty && walletBalances.values.allSatisfy(\.isZeroBalance)
    }

    public func matchingPinnedArtifact(
        bountyID: PoidhID,
        sourcePath: String,
        claimName: String,
        claimDescription: String
    ) -> PoidhPinnedClaimArtifactDTO? {
        guard let rec = pinnedRecord,
              rec.bountyID == bountyID,
              rec.sourcePath == sourcePath,
              rec.claimName == claimName.trimmingCharacters(in: .whitespacesAndNewlines),
              rec.claimDescription == claimDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        else { return nil }
        return rec.artifact
    }

    public func start(_ read: PoidhRead) {
        if case .recent = read { userCancelledInitialLoad = false }
        removedPin = nil
        pending = PoidhPendingRead(read: read)
    }

    public func cancel() {
        if case .recent = pending?.read, page == nil {
            userCancelledInitialLoad = true
        }
        pending = nil
    }

    public func autoLoadIfNeeded() {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        guard connection.canRead, !userCancelledInitialLoad, page == nil, pending == nil, failure == nil, !isLink else {
            return
        }
        start(.recent)
    }

    public func connect(_ next: WorkReadConnection) {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        guard connection != next else { return }
        let wasReadable = connection.canRead
        connection = next
        networkGeneration &+= 1
        pending = nil
        if next.canRead && !wasReadable {
            mediaErrors.removeAll()
        }
        if next == .hidden {
            clearProof()
            stopWatchtower()
        }
        if !next.canRead || wasReadable {
            verifyTokens.removeAll()
            verifyingIDs.removeAll()
            withdrawalToken = nil
            checkingWithdrawal = false
            balanceTokens.removeAll()
            loadingBalanceNetworks.removeAll()
            cancelAllClaimsLoads()
            prepareToken = nil
            preparingTx = false
            pinToken = nil
            pinningProof = false
            accountToken = nil
            loadingAccount = false
            mediaGeneration &+= 1
            loadingMediaURIs.removeAll()
            loadingPriceNetworks.removeAll()
            reconcilingOpIDs.removeAll()
        }
        if !next.canRead {
            stopWatchtower()
            opsGeneration &+= 1
        }
        activeSession?.invalidateAndCancel()
        activeSession = next.session(.ephemeral)
    }

    private var activeReviewIDs: Set<PoidhID> {
        Set([focus, pin].compactMap { $0 })
    }

    public func cancelClaimsLoad(for bountyID: PoidhID) {
        claimsTokens[bountyID] = nil
        claimsTasks.removeValue(forKey: bountyID)?.cancel()
        loadingClaimsIDs.remove(bountyID)
    }

    private func cancelClaimsLoads(keeping keep: Set<PoidhID>) {
        let staleIDs = Set(claimsTokens.keys).union(claimsTasks.keys).union(loadingClaimsIDs).subtracting(keep)
        for id in staleIDs {
            cancelClaimsLoad(for: id)
        }
    }

    private func cancelAllClaimsLoads() {
        let allIDs = Set(claimsTokens.keys).union(claimsTasks.keys).union(loadingClaimsIDs)
        for id in allIDs {
            cancelClaimsLoad(for: id)
        }
    }

    private func resolveLiveAuthContext(
        fallbackPolicy: PoidhPolicyContext,
        provider: LiveAuthContextProvider?
    ) -> PoidhLiveAuthContext {
        if let provider { return provider() }
        if let liveContextProvider { return liveContextProvider() }
        return PoidhLiveAuthContext(connection: connection, policy: fallbackPolicy)
    }

    public var search: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }
    public var isLink: Bool { search.contains("://") || search.lowercased().hasPrefix("poidh.xyz/") }
    public var lookup: Result<PoidhID, PoidhError> {
        let normalized: String
        if !search.contains("://"), search.lowercased().hasPrefix("poidh.xyz/") {
            normalized = "https://poidh.xyz/" + search.dropFirst("poidh.xyz/".count)
        } else {
            normalized = search
        }
        do { return .success(try PoidhID(link: normalized)) }
        catch { return .failure(error) }
    }

    public var results: [PoidhBounty] {
        let text = search
        let filtered = (page?.rows ?? []).filter { b in
            if let network, b.id.network != network { return false }
            switch kindFilter {
            case .all: break
            case .solo: if b.multiplayer { return false }
            case .openPool: if !b.multiplayer { return false }
            case .voting: if b.stage != .voting { return false }
            }
            if let albumFilter, b.album?.caseInsensitiveCompare(albumFilter) != .orderedSame {
                return false
            }
            return b.matches(text)
        }
        switch sortOrder {
        case .featured:
            return filtered
        case .highestReward:
            return filtered.sorted { a, b in
                let aUsd = PoidhMoney.usdValue(amountWei: a.amountWei, indexedPriceUsd: a.priceUsd, ethUsdRate: ethUsdRates[a.id.network]?.priceUsd) ?? 0
                let bUsd = PoidhMoney.usdValue(amountWei: b.amountWei, indexedPriceUsd: b.priceUsd, ethUsdRate: ethUsdRates[b.id.network]?.priceUsd) ?? 0
                if aUsd != bUsd { return aUsd > bUsd }
                let aEth = PoidhMoney.ethDouble(fromWei: a.amountWei) ?? 0
                let bEth = PoidhMoney.ethDouble(fromWei: b.amountWei) ?? 0
                if aEth != bEth { return aEth > bEth }
                return a.id.number > b.id.number
            }
        case .newest:
            return filtered.sorted { a, b in
                let at = a.createdAt?.timeIntervalSince1970 ?? 0
                let bt = b.createdAt?.timeIntervalSince1970 ?? 0
                if at != bt { return at > bt }
                return a.id.number > b.id.number
            }
        case .votingSoon:
            return filtered.sorted { a, b in
                let av = a.stage == .voting
                let bv = b.stage == .voting
                if av != bv { return av }
                let ad = a.voteDeadline?.timeIntervalSince1970 ?? .greatestFiniteMagnitude
                let bd = b.voteDeadline?.timeIntervalSince1970 ?? .greatestFiniteMagnitude
                if ad != bd { return ad < bd }
                return a.id.number > b.id.number
            }
        case .zeroClaims:
            return filtered.sorted { a, b in
                let aEmpty = !(a.hasClaims || (a.claimCount ?? 0) > 0)
                let bEmpty = !(b.hasClaims || (b.claimCount ?? 0) > 0)
                if aEmpty != bEmpty { return aEmpty }
                let aEth = PoidhMoney.ethDouble(fromWei: a.amountWei) ?? 0
                let bEth = PoidhMoney.ethDouble(fromWei: b.amountWei) ?? 0
                return aEth > bEth
            }
        }
    }

    public var pinned: PoidhBounty? { page?.rows.first { $0.id == pin } }
    public var pinHiddenByFilter: Bool {
        guard let pin, pinned != nil else { return false }
        return !results.contains { $0.id == pin }
    }
    public var review: [PoidhBounty] {
        guard let current = page?.rows.first(where: { $0.id == focus }) else { return [] }
        if let pinned, pinned.id != current.id { return [pinned, current] }
        return [current]
    }

    private func invalidateChecks(for id: PoidhID) {
        verifyTokens[id] = nil
        verifyingIDs.remove(id)
        verifications[id] = nil
        verificationErrors[id] = nil
        cancelClaimsLoad(for: id)
        claimPages[id] = nil
        if proofBountyID == id { clearProof() }
    }

    public func load(_ item: PoidhPendingRead, using session: URLSession? = nil) async {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { pending = nil; return }
        #endif
        let read = item.read
        guard !Task.isCancelled, pending == item else { return }
        guard let resolved = session ?? activeSession else { pending = nil; return }
        do {
            let response = try await read.fetch(using: resolved)
            guard !Task.isCancelled, pending == item else { return }
            failure = nil
            removedPin = nil
            switch response {
            case .recent(var recent):
                for index in recent.rows.indices {
                    let id = recent.rows[index].id
                    switch details[id] {
                    case .success(let snapshot): recent.rows[index] = snapshot
                    case .failure: recent.rows[index].detailUnavailable = true
                    case nil: break
                    }
                }
                for row in page?.rows ?? [] { invalidateChecks(for: row.id) }
                page = recent
                if let current = focus, !recent.rows.contains(where: { $0.id == current }) { focus = nil }
            case .more(let extra):
                if var existing = page {
                    var seen = Set(existing.rows.map(\.id))
                    for var row in extra.rows {
                        if seen.insert(row.id).inserted {
                            if case .success(let cached) = details[row.id] { row = cached }
                            existing.rows.append(row)
                        }
                    }
                    existing.nextCursor = extra.nextCursor
                    page = existing
                } else {
                    page = extra
                }
            case .detail(let bounty):
                details[bounty.id] = .success(bounty)
                invalidateChecks(for: bounty.id)
                if page == nil { page = PoidhPage() }
                if let index = page?.rows.firstIndex(where: { $0.id == bounty.id }) {
                    page?.rows[index] = bounty
                } else {
                    page?.rows.insert(bounty, at: 0)
                }
                if focus == nil || (focus != bounty.id && pin != bounty.id) {
                    focus = bounty.id
                    if isLink { query = ""; network = nil }
                }
            }
            if let previous = pin, pinned == nil {
                pin = nil
                removedPin = previous
            }
        } catch {
            guard !(error is CancellationError), !Task.isCancelled, pending == item else { return }
            let reason = (error as? PoidhError) ?? (error is DecodingError ? .invalid : .unavailable)
            failure = (read, reason)
            if case .detail(let id) = read {
                invalidateChecks(for: id)
                if reason == .unavailable, let index = page?.rows.firstIndex(where: { $0.id == id }) {
                    page?.rows[index].detailUnavailable = true
                    if case .success(var cached) = details[id] {
                        cached.detailUnavailable = true
                        details[id] = .success(cached)
                    } else {
                        details[id] = .failure(.unavailable)
                    }
                } else {
                    details[id] = .failure(reason)
                    page?.rows.removeAll { $0.id == id }
                    if pin == id { pin = nil }
                    if focus == id { focus = nil }
                }
            }
        }
        if pending == item { pending = nil }
    }

    /// Zero click-tax hydration when opening a bounty: loads detail first (preventing
    /// `invalidateChecks` race), then runs live on-chain verification, claims, and ETH/USD price.
    public func autoHydrate(_ bounty: PoidhBounty, policy: PoidhPolicyContext) async {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        guard connection.canRead, policy.allowsEgress else { return }
        if ethUsdRates[bounty.id.network] == nil {
            Task { await self.refreshEthUsdPrice(network: bounty.id.network, policy: policy) }
        }
        if bounty.claimCount == nil && !bounty.detailUnavailable {
            if pending == nil {
                start(.detail(bounty.id))
            }
            return
        }
        let needVerify = verifications[bounty.id] == nil && !verifyingIDs.contains(bounty.id)
        let needClaims = claimPages[bounty.id] == nil && !loadingClaimsIDs.contains(bounty.id)
        let verifyTask = needVerify ? Task { @MainActor in await self.verifyOnChain(bounty, policy: policy) } : nil
        let claimsTask = needClaims ? Task { @MainActor in await self.loadOnChainClaims(for: bounty.id, policy: policy) } : nil
        await verifyTask?.value
        await claimsTask?.value
    }

    private static func ffiErrorMessage(_ error: Error) -> String {
        (error as? CloakFFIError)?.message ?? error.localizedDescription
    }

    private func isCurrent(_ bounty: PoidhBounty) -> Bool {
        review.contains { $0.id == bounty.id && $0.received == bounty.received && $0.detailUnavailable == bounty.detailUnavailable }
    }

    public func verifyOnChain(_ bounty: PoidhBounty, policy: PoidhPolicyContext) async {
        guard connection.canRead, isCurrent(bounty) else { return }
        let token = UUID()
        verifyTokens[bounty.id] = token
        verifyingIDs.insert(bounty.id)
        verifications[bounty.id] = nil
        verificationErrors[bounty.id] = nil
        struct VerifyParams: Encodable, Sendable {
            let url, securityProfile, expectedIssuer, expectedAmountWei, expectedStage: String
            let offlineSessionEnforced, preferTor: Bool
            let torSocksProxy: String?
        }
        let params = VerifyParams(
            url: bounty.id.url.absoluteString, securityProfile: policy.securityProfile.rawValue,
            expectedIssuer: bounty.issuer, expectedAmountWei: bounty.amountWei, expectedStage: bounty.stage.rawValue,
            offlineSessionEnforced: policy.offlineSessionEnforced, preferTor: policy.preferTor, torSocksProxy: policy.torSocksProxy
        )
        do {
            let result: PoidhChainVerificationDTO = try await CloakFFI.invokeDetached("poidh.verify_bounty", params: params)
            guard verifyTokens[bounty.id] == token else { return }
            verifications[bounty.id] = result
        } catch {
            guard verifyTokens[bounty.id] == token else { return }
            verifications[bounty.id] = nil
            verificationErrors[bounty.id] = Self.ffiErrorMessage(error)
        }
        if verifyTokens[bounty.id] == token { verifyingIDs.remove(bounty.id) }
    }

    private struct PolicyRpcRequest: Encodable, Sendable {
        let securityProfile: String
        let offlineSessionEnforced, preferTor: Bool
        let torSocksProxy: String?
        let dataDir, network, address, uri, url, opId: String?
        let offset: UInt64?

        init(
            policy: PoidhPolicyContext,
            includeDataDir: Bool = false,
            network: String? = nil,
            address: String? = nil,
            uri: String? = nil,
            url: String? = nil,
            opId: String? = nil,
            offset: UInt64? = nil
        ) {
            self.securityProfile = policy.securityProfile.rawValue
            self.offlineSessionEnforced = policy.offlineSessionEnforced
            self.preferTor = policy.preferTor
            self.torSocksProxy = policy.torSocksProxy
            self.dataDir = includeDataDir ? policy.dataDir : nil
            self.network = network
            self.address = address
            self.uri = uri
            self.url = url
            self.opId = opId
            self.offset = offset
        }
    }

    public func refreshEthUsdPrice(network: PoidhID.Network = .base, policy: PoidhPolicyContext) async {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        guard connection.canRead, policy.allowsEgress, !loadingPriceNetworks.contains(network) else { return }
        let netGen = networkGeneration
        loadingPriceNetworks.insert(network)
        defer {
            if netGen == networkGeneration {
                loadingPriceNetworks.remove(network)
            }
        }
        let req = PolicyRpcRequest(policy: policy, network: network.rpcKey)
        if let quote: PoidhEthUsdQuoteDTO = try? await CloakFFI.invokeDetached("poidh.eth_usd_price", params: req),
           netGen == networkGeneration,
           connection.canRead
        {
            ethUsdRates[network] = quote
        }
    }

    public func loadClaimMedia(uri: String, policy: PoidhPolicyContext) async {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        let clean = uri.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty, connection.canRead, policy.allowsEgress else { return }
        guard claimMedia[clean] == nil, !loadingMediaURIs.contains(clean), mediaErrors[clean] == nil else { return }
        let gen = mediaGeneration
        loadingMediaURIs.insert(clean)
        defer { loadingMediaURIs.remove(clean) }

        do {
            let media: PoidhClaimMediaDTO = try await CloakFFI.invokeDetached(
                "poidh.fetch_media",
                params: PolicyRpcRequest(policy: policy, uri: clean)
            )
            guard gen == mediaGeneration, connection.canRead else { return }
            if claimMedia[clean] == nil {
                while claimMedia.count >= 48, let oldest = claimMediaOrder.first {
                    claimMediaOrder.removeFirst()
                    claimMedia.removeValue(forKey: oldest)
                }
                claimMediaOrder.append(clean)
            }
            claimMedia[clean] = media
        } catch {
            guard gen == mediaGeneration, connection.canRead else { return }
            mediaErrors[clean] = Self.ffiErrorMessage(error)
        }
    }

    public func retryClaimMedia(uri: String, policy: PoidhPolicyContext) async {
        let clean = uri.trimmingCharacters(in: .whitespacesAndNewlines)
        mediaErrors[clean] = nil
        await loadClaimMedia(uri: clean, policy: policy)
    }

    public func loadAccountActivity(address: String, policy: PoidhPolicyContext) async {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        let clean = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard connection.canRead, policy.allowsEgress, !clean.isEmpty else { return }
        let token = UUID()
        accountToken = token
        loadingAccount = true
        accountError = nil
        defer {
            if accountToken == token { loadingAccount = false }
        }
        struct Wrapper: Decodable, Sendable {
            let account: PoidhAccountActivityDTO
            let verifiedViaTor: Bool
        }
        do {
            let res: Wrapper = try await CloakFFI.invokeDetached(
                "poidh.fetch_account",
                params: PolicyRpcRequest(policy: policy, address: clean)
            )
            guard accountToken == token, connection.canRead else { return }
            accountActivity = res.account
        } catch {
            guard accountToken == token else { return }
            accountError = Self.ffiErrorMessage(error)
        }
    }

    public func checkPendingWithdrawals(network: PoidhID.Network, address: String, policy: PoidhPolicyContext) async {
        guard connection.canRead else { return }
        let token = UUID()
        withdrawalToken = token
        checkingWithdrawal = true
        withdrawalError = nil
        let clean = address.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            let result: PoidhPendingWithdrawalDTO = try await CloakFFI.invokeDetached(
                "poidh.pending_withdrawals",
                params: PolicyRpcRequest(policy: policy, network: network.slug, address: clean)
            )
            guard withdrawalToken == token else { return }
            withdrawalCheck = result
        } catch {
            guard withdrawalToken == token else { return }
            withdrawalCheck = nil
            withdrawalError = Self.ffiErrorMessage(error)
        }
        if withdrawalToken == token { checkingWithdrawal = false }
    }

    public func clearProof() {
        if let proofToken { saves.cancelPreparation(proofToken) }
        proofToken = nil
        proofReview = nil
        proofBountyID = nil
        proofError = nil
        pinnedRecord = nil
        pinningError = nil
    }

    public func preflightProofFile(
        for bounty: PoidhBounty,
        projectID: UUID?,
        sourcePath: String,
        exportPath: String? = nil,
        policy: PoidhPolicyContext = .init()
    ) async {
        guard projectID == proofProjectID, !savingProof, !Task.isCancelled,
              connection != .hidden, isCurrent(bounty), !bounty.detailUnavailable else { return }
        await runProofPreflight(
            bountyID: bounty.id,
            projectID: projectID,
            sourcePath: sourcePath,
            exportPath: exportPath,
            policy: policy
        )
    }

    public func preflightProofFile(
        forID bountyID: PoidhID,
        projectID: UUID?,
        sourcePath: String,
        policy: PoidhPolicyContext = .init()
    ) async {
        guard projectID == proofProjectID, !savingProof, !Task.isCancelled,
              connection != .hidden else { return }
        await runProofPreflight(
            bountyID: bountyID,
            projectID: projectID,
            sourcePath: sourcePath,
            exportPath: nil,
            policy: policy
        )
    }

    private struct PreflightFileParams: Encodable, Sendable {
        let dataDir, exportPath, reviewedSha256: String?
        let filePath: String
        let privateTerms: [String]
        let privateCorpus: [[String]]
    }

    private nonisolated static func buildPrivateCorpus(
        probeText: String,
        policy: PoidhPolicyContext
    ) async -> [[String]] {
        await Task.detached(priority: .userInitiated) {
            let mem = policy.useMemory ? LocalMemoryStore().load(syncHermes: policy.syncHermesMemory) : .init()
            return LocalFolderRAGIndex.shared.buildPrivateCorpus(
                probeText: String(probeText.prefix(8_000)),
                userMarkdown: mem.user,
                memoryMarkdown: mem.memory,
                projectName: policy.projectName,
                projectNotes: policy.projectNotes,
                folders: policy.approvedFolders
            )
        }.value
    }

    private func runProofPreflight(
        bountyID: PoidhID,
        projectID: UUID?,
        sourcePath: String,
        exportPath: String?,
        policy: PoidhPolicyContext
    ) async {
        let reviewedSha256 = proofReview?.report.originalSha256
        if exportPath != nil {
            guard proofBountyID == bountyID, proofReview?.sourcePath == sourcePath, proofReview?.report.ready == true else { return }
        }
        clearProof()
        let token = UUID()
        if let exportPath { saves.prepare(token, projectID: projectID, bounty: bountyID, destination: exportPath) }
        proofToken = token
        proofBountyID = bountyID
        defer { if proofToken == token { proofToken = nil } }
        struct ProbeReq: Encodable, Sendable { let dataDir: String?; let sourcePath: String }
        struct ProbeRes: Decodable, Sendable { let text: String }
        let probed: String = await Task.detached(priority: .userInitiated) {
            let req = ProbeReq(dataDir: policy.dataDir, sourcePath: sourcePath)
            let res: ProbeRes? = try? CloakFFI.invoke("taskmarket.safe_staging_probe", params: req)
            return res?.text ?? ""
        }.value
        let corpus = await Self.buildPrivateCorpus(probeText: probed, policy: policy)
        guard proofToken == token else { return }
        if Task.isCancelled { clearProof(); return }
        let params = PreflightFileParams(
            dataDir: policy.dataDir, exportPath: exportPath, reviewedSha256: exportPath == nil ? nil : reviewedSha256,
            filePath: sourcePath,
            privateTerms: policy.privateTerms, privateCorpus: corpus
        )
        let uncertain = "Save unconfirmed. Check the destination before trying again."
        if exportPath != nil { saves.writing(token) }
        do {
            let resp: PoidhProofPreflightResponseDTO = try await CloakFFI.invokeDetached("poidh.preflight_proof", params: params)
            if exportPath != nil {
                if let path = resp.fileReport?.exportedPath {
                    saves.finish(token, "Copy saved.", path: path)
                } else {
                    saves.finish(token, uncertain)
                    return
                }
            }
            guard proofToken == token, !Task.isCancelled else { return }
            guard let report = resp.fileReport else {
                proofError = "No file report returned. Check the file again."
                return
            }
            proofReview = (report, sourcePath)
        } catch {
            if exportPath != nil {
                if let error = error as? CloakFFIError, ["poidh_blocked", "unsafe_path", "poidh_oversized_file"].contains(error.code) {
                    saves.finish(token, "Copy not saved. \(error.message)")
                } else {
                    saves.finish(token, uncertain)
                }
            } else if proofToken == token, !Task.isCancelled {
                proofError = Self.ffiErrorMessage(error)
            }
        }
    }

    public func refreshPinningStatus(policy: PoidhPolicyContext) async {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        if let st: PoidhPinningStatusDTO = try? await CloakFFI.invokeDetached("poidh.pinning_status", params: DirReq(dataDir: policy.dataDir)) {
            pinningStatus = st
        }
    }

    @discardableResult
    public func savePinningConfig(provider: String, jwt: String?, kuboURL: String?, policy: PoidhPolicyContext) async -> Bool {
        pinningError = nil
        struct Req: Encodable, Sendable {
            let dataDir, jwt, kuboUrl: String?
            let provider: String
        }
        do {
            pinningStatus = try await CloakFFI.invokeDetached(
                "poidh.pinning_save",
                params: Req(dataDir: policy.dataDir, jwt: jwt, kuboUrl: kuboURL, provider: provider)
            )
            return true
        } catch {
            pinningError = Self.ffiErrorMessage(error)
            return false
        }
    }

    public func clearPinningConfig(policy: PoidhPolicyContext) async {
        pinningError = nil
        do {
            pinningStatus = try await CloakFFI.invokeDetached("poidh.pinning_clear", params: DirReq(dataDir: policy.dataDir))
        } catch {
            pinningError = Self.ffiErrorMessage(error)
        }
    }

    @discardableResult
    public func pinReviewedProof(
        bountyID: PoidhID,
        sourcePath: String,
        reviewedSha256: String,
        claimName: String,
        claimDescription: String,
        policy: PoidhPolicyContext
    ) async -> PoidhPinnedClaimArtifactDTO? {
        guard !pinningProof else { return nil }
        let cleanSha = reviewedSha256.trimmingCharacters(in: .whitespacesAndNewlines)
        guard cleanSha.count == 64 else {
            pinningError = "Inspect and pass local proof preflight review before pinning to IPFS."
            return nil
        }
        let token = UUID()
        pinToken = token
        pinningProof = true
        pinningError = nil
        pinnedRecord = nil
        defer {
            if pinToken == token { pinningProof = false }
        }
        let corpus = await Self.buildPrivateCorpus(probeText: "\(claimName)\n\(claimDescription)", policy: policy)
        guard pinToken == token else { return nil }
        struct Req: Encodable, Sendable {
            let dataDir, torSocksProxy: String?
            let filePath, reviewedSha256, claimName, claimDescription, securityProfile: String
            let offlineSessionEnforced, preferTor: Bool
            let privateTerms: [String]
            let privateCorpus: [[String]]
        }
        let req = Req(
            dataDir: policy.dataDir,
            torSocksProxy: policy.torSocksProxy,
            filePath: sourcePath,
            reviewedSha256: cleanSha,
            claimName: claimName,
            claimDescription: claimDescription,
            securityProfile: policy.securityProfile.rawValue,
            offlineSessionEnforced: policy.offlineSessionEnforced,
            preferTor: policy.preferTor,
            privateTerms: policy.privateTerms,
            privateCorpus: corpus
        )
        do {
            let artifact: PoidhPinnedClaimArtifactDTO = try await CloakFFI.invokeDetached("poidh.pin_proof", params: req)
            guard pinToken == token else { return nil }
            pinnedRecord = PoidhPinnedProofRecord(
                bountyID: bountyID,
                sourcePath: sourcePath,
                claimName: claimName.trimmingCharacters(in: .whitespacesAndNewlines),
                claimDescription: claimDescription.trimmingCharacters(in: .whitespacesAndNewlines),
                artifact: artifact
            )
            return artifact
        } catch {
            guard pinToken == token else { return nil }
            pinningError = Self.ffiErrorMessage(error)
            return nil
        }
    }

    /// Removes stale `cloak-poidh-vision-*` scrubbed copies from the temporary directory
    /// (older than 30 minutes or beyond the 8 newest files) so Vision Coach attachments don't accumulate.
    private nonisolated static func cleanupStaleVisionTempFiles() {
        let fm = FileManager.default
        let tmpDir = fm.temporaryDirectory
        guard let entries = try? fm.contentsOfDirectory(
            at: tmpDir,
            includingPropertiesForKeys: [.contentModificationDateKey, .isRegularFileKey],
            options: [.skipsHiddenFiles]
        ) else { return }
        let cutoff = Date.now.addingTimeInterval(-1_800)
        var visionFiles: [(url: URL, modified: Date)] = []
        for url in entries where url.lastPathComponent.hasPrefix("cloak-poidh-vision-") {
            guard let vals = try? url.resourceValues(forKeys: [.contentModificationDateKey, .isRegularFileKey]),
                  vals.isRegularFile == true else { continue }
            let mod = vals.contentModificationDate ?? .distantPast
            if mod < cutoff {
                try? fm.removeItem(at: url)
            } else {
                visionFiles.append((url, mod))
            }
        }
        if visionFiles.count > 8 {
            visionFiles.sort { $0.modified > $1.modified }
            for stale in visionFiles.dropFirst(8) {
                try? fm.removeItem(at: stale.url)
            }
        }
    }

    /// Exports a `0600` EXIF-scrubbed copy to a unique temporary file (verified against
    /// `reviewedSha256`) so Local Vision chat never attaches un-scrubbed EXIF/GPS metadata.
    public func exportScrubbedTempCopy(
        for bounty: PoidhBounty,
        sourcePath: String,
        policy: PoidhPolicyContext
    ) async -> URL? {
        guard proofBountyID == bounty.id,
              proofReview?.sourcePath == sourcePath,
              let review = proofReview?.report,
              review.ready else { return nil }
        await Task.detached(priority: .utility) { Self.cleanupStaleVisionTempFiles() }.value
        let ext = URL(fileURLWithPath: review.fileName).pathExtension
        let suffix = ext.isEmpty ? "png" : ext
        let dest = FileManager.default.temporaryDirectory
            .appendingPathComponent("cloak-poidh-vision-\(UUID().uuidString).\(suffix)")
        let params = PreflightFileParams(
            dataDir: policy.dataDir,
            exportPath: dest.path,
            reviewedSha256: review.originalSha256,
            filePath: sourcePath,
            privateTerms: policy.privateTerms,
            privateCorpus: []
        )
        guard let resp: PoidhProofPreflightResponseDTO = try? await CloakFFI.invokeDetached("poidh.preflight_proof", params: params),
              let exported = resp.fileReport?.exportedPath else {
            return nil
        }
        return URL(fileURLWithPath: exported)
    }

    private struct DirReq: Encodable, Sendable { let dataDir: String? }

    public func refreshWalletStatus(policy: PoidhPolicyContext) async {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        if loadedDataDir != policy.dataDir {
            loadedDataDir = policy.dataDir
            opsGeneration &+= 1
            ops = []
            walletBalances = [:]
            accountActivity = nil
            accountError = nil
            inspectedAccountAddress = ""
            withdrawalCheck = nil
            withdrawalError = nil
            pinnedRecord = nil
            pinningError = nil
            clearPreparedTransaction()
        }
        do {
            walletStatus = try await CloakFFI.invokeDetached("poidh.wallet_status", params: DirReq(dataDir: policy.dataDir))
            walletError = nil
        } catch {
            walletError = Self.ffiErrorMessage(error)
        }
        await refreshPinningStatus(policy: policy)
        await refreshOps(policy: policy)
        await refreshDrafts(policy: policy)
        if let addr = walletStatus?.walletAddress, inspectedAccountAddress.isEmpty {
            inspectedAccountAddress = addr
        }
    }

    public func createWallet(policy: PoidhPolicyContext) async {
        guard !loadingWallet else { return }
        loadingWallet = true
        walletError = nil
        defer { loadingWallet = false }
        do {
            walletStatus = try await CloakFFI.invokeDetached("poidh.wallet_create", params: DirReq(dataDir: policy.dataDir))
            if let addr = walletStatus?.walletAddress, inspectedAccountAddress.isEmpty {
                inspectedAccountAddress = addr
            }
        } catch {
            walletError = Self.ffiErrorMessage(error)
        }
    }

    @discardableResult
    public func importWallet(privateKeyHex: String, policy: PoidhPolicyContext) async -> Bool {
        guard !loadingWallet else { return false }
        let trimmed = privateKeyHex.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            walletError = "Enter a 64-character hex private key to import."
            return false
        }
        loadingWallet = true
        walletError = nil
        defer { loadingWallet = false }
        struct ImportReq: Encodable, Sendable {
            let dataDir: String?
            let privateKeyHex: String
        }
        do {
            let status: PoidhWalletStatusDTO = try await CloakFFI.invokeDetached(
                "poidh.wallet_import",
                params: ImportReq(dataDir: policy.dataDir, privateKeyHex: trimmed)
            )
            guard loadedDataDir == nil || loadedDataDir == policy.dataDir else { return false }
            walletStatus = status
            walletBalances.removeAll()
            if let addr = status.walletAddress, inspectedAccountAddress.isEmpty {
                inspectedAccountAddress = addr
            }
            return true
        } catch {
            guard loadedDataDir == nil || loadedDataDir == policy.dataDir else { return false }
            walletError = Self.ffiErrorMessage(error)
            return false
        }
    }

    public func exportWalletPrivateKey(
        policy: PoidhPolicyContext,
        policyProvider: LiveAuthContextProvider? = nil,
        authenticate: OwnerAuthenticator? = nil
    ) async -> String? {
        guard !loadingWallet, walletStatus?.configured == true else { return nil }
        let pre = resolveLiveAuthContext(fallbackPolicy: policy, provider: policyProvider)
        walletError = nil
        let auth: OwnerAuthenticator = authenticate ?? { reason in
            try await OwnerAuth.authenticateForSigning(reason: reason, bypassGrace: true)
        }
        do {
            try await auth("Export your POIDH Work Wallet private key to the concealed clipboard (auto-clears in 30s).")
        } catch OwnerAuth.Failure.cancelled {
            return nil
        } catch OwnerAuth.Failure.unavailable(let detail) {
            walletError = "Device authentication is unavailable: \(detail)"
            return nil
        } catch {
            walletError = "Device authentication failed."
            return nil
        }
        let post = resolveLiveAuthContext(fallbackPolicy: policy, provider: policyProvider)
        guard post.policy.dataDir == pre.policy.dataDir, walletStatus?.configured == true else {
            walletError = "Active profile changed during authentication; key export was cancelled."
            return nil
        }
        struct ExportEntryDTO: Decodable, Sendable { let privateKeyHex: String }
        do {
            let entry: ExportEntryDTO? = try await CloakFFI.invokeDetached(
                "poidh.wallet_export_entry",
                params: DirReq(dataDir: post.policy.dataDir)
            )
            guard loadedDataDir == nil || loadedDataDir == post.policy.dataDir else { return nil }
            guard let key = entry?.privateKeyHex, !key.isEmpty else {
                walletError = "POIDH wallet key is unavailable in the local vault."
                return nil
            }
            return key
        } catch {
            guard loadedDataDir == nil || loadedDataDir == post.policy.dataDir else { return nil }
            walletError = Self.ffiErrorMessage(error)
            return nil
        }
    }

    public func refreshWalletBalance(network: PoidhID.Network, policy: PoidhPolicyContext) async {
        guard connection.canRead else { return }
        let token = UUID()
        balanceTokens[network] = token
        loadingBalanceNetworks.insert(network)
        walletError = nil
        defer {
            if balanceTokens[network] == token {
                loadingBalanceNetworks.remove(network)
            }
        }
        do {
            let bal: PoidhChainBalanceDTO = try await CloakFFI.invokeDetached(
                "poidh.wallet_balance",
                params: PolicyRpcRequest(policy: policy, includeDataDir: true, network: network.rpcKey)
            )
            guard balanceTokens[network] == token else { return }
            walletBalances[network] = bal
            if bal.hasWithdrawable {
                emitNotificationOnce(
                    id: "poidh-withdrawable-\(network.slug)-\(bal.pendingWithdrawalWei)",
                    title: "POIDH Payout Ready to Withdraw",
                    body: "\(bal.pendingWithdrawalEth) is waiting in pendingWithdrawals on \(network.name).",
                    target: "wallet"
                )
            }
        } catch {
            guard balanceTokens[network] == token else { return }
            walletError = Self.ffiErrorMessage(error)
        }
    }

    public typealias OpsLoader = @Sendable (PoidhPolicyContext) async throws -> [PoidhOpRecordDTO]

    public func refreshOps(policy: PoidhPolicyContext, loader: OpsLoader? = nil) async {
        opsGeneration &+= 1
        let gen = opsGeneration
        let runLoad: OpsLoader = loader ?? { pol in
            try await CloakFFI.invokeDetached("poidh.list_ops", params: DirReq(dataDir: pol.dataDir))
        }
        do {
            let loaded = try await runLoad(policy)
            guard opsGeneration == gen,
                  !Task.isCancelled,
                  loadedDataDir == nil || loadedDataDir == policy.dataDir else { return }
            ops = loaded
            let liveEpoch = walletStatus?.livePolicyEpoch
            for prop in pendingAgentProposals
                where !prop.isExpired && !prop.isPolicyEpochDrifted(livePolicyEpoch: liveEpoch)
            {
                let who = prop.proposedBy ?? "Agent"
                emitNotificationOnce(
                    id: "poidh-proposal-\(prop.opId)",
                    title: "POIDH Agent Proposal Ready",
                    body: "\(who) proposed \(prop.actionLabel) on \(prop.network.capitalized). Review & approve with Touch ID.",
                    target: "proposal:\(prop.opId)"
                )
            }
        } catch {
            guard opsGeneration == gen,
                  !Task.isCancelled,
                  loadedDataDir == nil || loadedDataDir == policy.dataDir else { return }
            txError = Self.ffiErrorMessage(error)
        }
    }

    public func stageExistingPreparedOp(_ op: PoidhOpRecordDTO) {
        prepareToken = nil
        preparingTx = false
        txError = nil
        preparedOp = op
    }

    public func dismissPreparedOp(_ opID: String, policy: PoidhPolicyContext) async {
        opsGeneration &+= 1
        struct Req: Encodable, Sendable { let dataDir: String?; let opId: String }
        do {
            let _: Bool = try await CloakFFI.invokeDetached(
                "poidh.dismiss_op",
                params: Req(dataDir: policy.dataDir, opId: opID)
            )
            guard loadedDataDir == nil || loadedDataDir == policy.dataDir else { return }
            opsGeneration &+= 1
            if preparedOp?.opId == opID { preparedOp = nil }
            ops.removeAll { $0.opId == opID }
        } catch {
            guard loadedDataDir == nil || loadedDataDir == policy.dataDir else { return }
            txError = Self.ffiErrorMessage(error)
        }
    }

    public func clearPreparedTransaction() {
        prepareToken = nil
        preparingTx = false
        preparedOp = nil
        txError = nil
    }

    @discardableResult
    public func prepareTransaction(
        _ action: PoidhTxActionRequest,
        policy: PoidhPolicyContext,
        policyProvider: LiveAuthContextProvider? = nil,
        preparer: TxPreparer? = nil
    ) async -> PoidhOpRecordDTO? {
        let pre = resolveLiveAuthContext(fallbackPolicy: policy, provider: policyProvider)
        guard connection.canRead, pre.connection.canRead else {
            txError = "Connect to POIDH before preparing an on-chain transaction."
            return nil
        }
        if let reason = pre.policy.egressBlockReason {
            txError = reason
            return nil
        }
        let token = UUID()
        prepareToken = token
        preparingTx = true
        txError = nil
        preparedOp = nil

        let probeText: String? = switch action {
        case .createClaim(_, let name, let description, let proofUrl):
            String("\(name)\n\(description)\n\(proofUrl)".prefix(8_000))
        case .createSoloBounty(_, let name, let description, _),
             .createOpenBounty(_, let name, let description, _):
            String("\(name)\n\(description)".prefix(8_000))
        default:
            nil
        }
        let corpus: [[String]] = if let probeText, preparer == nil {
            await Self.buildPrivateCorpus(probeText: probeText, policy: pre.policy)
        } else {
            []
        }
        guard prepareToken == token else { return nil }

        let live = resolveLiveAuthContext(fallbackPolicy: policy, provider: policyProvider)
        guard connection.canRead, live.connection.canRead else {
            txError = "Connection changed while preparing transaction; quote cancelled."
            preparingTx = false
            return nil
        }
        if let reason = live.policy.egressBlockReason {
            txError = reason
            preparingTx = false
            return nil
        }

        let req = PoidhPrepareTxParams(
            action: action,
            dataDir: live.policy.dataDir,
            torSocksProxy: live.policy.torSocksProxy,
            securityProfile: live.policy.securityProfile.rawValue,
            offlineSessionEnforced: live.policy.offlineSessionEnforced,
            preferTor: live.policy.preferTor,
            privateTerms: live.policy.privateTerms,
            privateCorpus: corpus
        )
        let runPrepare: TxPreparer = preparer ?? { params in
            try await CloakFFI.invokeDetached("poidh.prepare_tx", params: params)
        }
        do {
            let op = try await runPrepare(req)
            guard prepareToken == token else { return nil }
            preparedOp = op
            upsertOp(op)
            preparingTx = false
            return op
        } catch {
            guard prepareToken == token else { return nil }
            txError = Self.ffiErrorMessage(error)
            preparingTx = false
            return nil
        }
    }

    @discardableResult
    public func executePreparedTransaction(
        _ op: PoidhOpRecordDTO,
        policy: PoidhPolicyContext,
        policyProvider: LiveAuthContextProvider? = nil,
        authenticate: OwnerAuthenticator? = nil,
        executor: TxExecutor? = nil
    ) async -> PoidhOpRecordDTO? {
        guard !executingTx else { return nil }
        let pre = resolveLiveAuthContext(fallbackPolicy: policy, provider: policyProvider)
        guard connection.canRead, pre.connection.canRead else {
            txError = "Connection is unavailable; transaction was not signed."
            return nil
        }
        if let reason = pre.policy.egressBlockReason {
            txError = reason
            return nil
        }
        guard preparedOp?.opId == op.opId, preparedOp?.reviewedIntentHash == op.reviewedIntentHash else {
            txError = "Prepared transaction is no longer active; prepare a fresh quote."
            return nil
        }
        executingTx = true
        txError = nil
        defer { executingTx = false }

        let auth: OwnerAuthenticator = authenticate ?? { reason in
            try await OwnerAuth.authenticateForSigning(reason: reason, bypassGrace: true)
        }
        do {
            try await auth("Approve POIDH \(op.actionLabel.lowercased()) on \(op.network.capitalized).")
        } catch OwnerAuth.Failure.cancelled {
            return nil
        } catch OwnerAuth.Failure.unavailable(let detail) {
            txError = "Device authentication is unavailable: \(detail)"
            return nil
        } catch {
            txError = "Device authentication failed."
            return nil
        }

        // Re-read authoritative posture, offline, Tor, dataDir, and prepared-op state AFTER async owner-auth.
        let post = resolveLiveAuthContext(fallbackPolicy: policy, provider: policyProvider)
        guard connection.canRead, post.connection.canRead else {
            txError = "Connection or security policy changed during approval; transaction was not signed."
            return nil
        }
        if let reason = post.policy.egressBlockReason {
            txError = reason
            return nil
        }
        guard post.policy.dataDir == pre.policy.dataDir else {
            txError = "Active profile changed during approval; transaction was not signed."
            return nil
        }
        guard post.policy.securityProfile == pre.policy.securityProfile,
              post.policy.preferTor == pre.policy.preferTor,
              post.policy.torSocksProxy == pre.policy.torSocksProxy else {
            txError = "Security or Tor settings changed during approval; transaction was not signed."
            return nil
        }
        guard preparedOp?.opId == op.opId, preparedOp?.reviewedIntentHash == op.reviewedIntentHash else {
            txError = "Prepared transaction was cancelled or replaced during approval; transaction was not signed."
            return nil
        }

        let req = PoidhExecuteTxParams(
            opId: op.opId,
            reviewedIntentHash: op.reviewedIntentHash,
            securityProfile: post.policy.securityProfile.rawValue,
            humanApproved: true,
            offlineSessionEnforced: post.policy.offlineSessionEnforced,
            preferTor: post.policy.preferTor,
            dataDir: post.policy.dataDir,
            torSocksProxy: post.policy.torSocksProxy
        )
        let runExecute: TxExecutor = executor ?? { params in
            try await CloakFFI.invokeDetached("poidh.execute_tx", params: params)
        }
        do {
            let updated = try await runExecute(req)
            upsertOp(updated)
            preparedOp = nil
            if updated.status.needsReconciliation, let provider = liveContextProvider {
                startWatchtower(policyProvider: provider)
            }
            return updated
        } catch {
            txError = Self.ffiErrorMessage(error)
            if executor == nil {
                await refreshOps(policy: post.policy)
            }
            return nil
        }
    }

    public func reconcileOp(_ opID: String, policy: PoidhPolicyContext) async {
        guard connection.canRead, !reconcilingOpIDs.contains(opID) else { return }
        let netGen = networkGeneration
        reconcilingOpIDs.insert(opID)
        defer {
            if netGen == networkGeneration {
                reconcilingOpIDs.remove(opID)
            }
        }

        let previousStatus = ops.first(where: { $0.opId == opID })?.status
        do {
            let updated: PoidhOpRecordDTO = try await CloakFFI.invokeDetached(
                "poidh.reconcile_op",
                params: PolicyRpcRequest(policy: policy, includeDataDir: true, opId: opID)
            )
            guard netGen == networkGeneration,
                  connection.canRead,
                  loadedDataDir == nil || loadedDataDir == policy.dataDir else { return }
            upsertOp(updated)
            if previousStatus != updated.status {
                if updated.status == .confirmed {
                    emitNotificationOnce(
                        id: "poidh-confirmed-\(updated.opId)",
                        title: "POIDH Transaction Confirmed",
                        body: "\(updated.actionLabel) confirmed on \(updated.network.capitalized).",
                        target: updated.canonicalBountyUrl ?? "wallet"
                    )
                } else if updated.status == .reverted {
                    emitNotificationOnce(
                        id: "poidh-reverted-\(updated.opId)",
                        title: "POIDH Transaction Reverted",
                        body: "\(updated.actionLabel) reverted on \(updated.network.capitalized).",
                        target: "wallet"
                    )
                }
            }
            if updated.status == .confirmed,
               let net = PoidhID.Network.allCases.first(where: { $0.rpcKey == updated.network.lowercased() })
            {
                await refreshWalletBalance(network: net, policy: policy)
            }
        } catch {
            guard netGen == networkGeneration,
                  connection.canRead,
                  loadedDataDir == nil || loadedDataDir == policy.dataDir else { return }
            txError = Self.ffiErrorMessage(error)
        }
    }

    /// Background watchtower: reconciles in-flight ops with backoff (5s -> 15s -> 45s) and checks urgent votes.
    /// Strictly bounded to a single Task and stopped immediately when hidden or offline.
    public func startWatchtower(policyProvider: @escaping LiveAuthContextProvider) {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        stopWatchtower()
        guard connection.canRead else { return }
        watchtowerTask = Task { @MainActor [weak self] in
            var delaySeconds: UInt64 = 5
            while !Task.isCancelled {
                guard let self, self.connection.canRead else { return }
                let live = policyProvider()
                guard live.connection.canRead, live.policy.allowsEgress else { return }
                await self.refreshOps(policy: live.policy)
                let inflight = self.ops.filter { $0.status.needsReconciliation }
                if !inflight.isEmpty {
                    for op in inflight.prefix(4) {
                        guard !Task.isCancelled, self.connection.canRead else { return }
                        await self.reconcileOp(op.opId, policy: live.policy)
                    }
                    delaySeconds = min(delaySeconds == 5 ? 15 : 45, 45)
                } else {
                    // Check for urgent active votes (<2h remaining) on visible bounties
                    let now = Date.now
                    for b in (self.page?.rows ?? []) where b.stage == .voting {
                        if let dl = b.voteDeadline, dl > now, dl.timeIntervalSince(now) <= 7_200 {
                            self.emitNotificationOnce(
                                id: "poidh-vote-soon-\(b.id.network.slug)-\(b.id.number)",
                                title: "POIDH Vote Ending Soon",
                                body: "\(b.id.label) (\(b.displayTitle)) vote ends \(dl.formatted(date: .omitted, time: .shortened)).",
                                target: b.id.url.absoluteString
                            )
                        }
                    }
                    delaySeconds = 45
                }
                do {
                    try await Task.sleep(for: .seconds(delaySeconds))
                } catch {
                    return
                }
            }
        }
    }

    public func stopWatchtower() {
        watchtowerTask?.cancel()
        watchtowerTask = nil
    }

    private func emitNotificationOnce(id: String, title: String, body: String, target: String?) {
        guard notifiedEventIDs.insert(id).inserted else { return }
        if notifiedEventIDs.count > 200 {
            notifiedEventIDs.removeAll()
            notifiedEventIDs.insert(id)
        }
        onNotifyEvent?(id, title, body, target)
    }

    private func upsertOp(_ op: PoidhOpRecordDTO) {
        opsGeneration &+= 1
        if let idx = ops.firstIndex(where: { $0.opId == op.opId }) {
            ops[idx] = op
        } else {
            ops.insert(op, at: 0)
        }
    }

    public func loadOnChainClaims(
        for bountyID: PoidhID,
        policy: PoidhPolicyContext,
        loadMore: Bool = false,
        fetcher: ClaimsFetcher? = nil
    ) async {
        guard connection.canRead, policy.allowsEgress else { return }
        let requestOffset: UInt64
        if loadMore {
            guard !loadingClaimsIDs.contains(bountyID),
                  let existing = claimPages[bountyID],
                  existing.hasMore,
                  existing.nextOffset < PoidhClaimsPageState.maxPaginationOffset else { return }
            requestOffset = existing.nextOffset
        } else {
            cancelClaimsLoad(for: bountyID)
            requestOffset = 0
        }

        let token = UUID()
        claimsTokens[bountyID] = token
        loadingClaimsIDs.insert(bountyID)
        if loadMore {
            claimPages[bountyID]?.lastError = nil
        }

        let resolvedFetcher: ClaimsFetcher = fetcher ?? { id, offset, pol in
            try await CloakFFI.invokeDetached(
                "poidh.bounty_claims",
                params: PolicyRpcRequest(policy: pol, url: id.url.absoluteString, offset: offset)
            )
        }

        let task: Task<Void, Never> = Task { [weak self] in
            guard let self else { return }
            await self.runClaimsLoad(
                for: bountyID,
                offset: requestOffset,
                loadMore: loadMore,
                token: token,
                policy: policy,
                fetcher: resolvedFetcher
            )
        }
        claimsTasks[bountyID] = task
        await task.value
    }

    private func runClaimsLoad(
        for bountyID: PoidhID,
        offset: UInt64,
        loadMore: Bool,
        token: UUID,
        policy: PoidhPolicyContext,
        fetcher: ClaimsFetcher
    ) async {
        defer {
            if claimsTokens[bountyID] == token {
                claimsTokens[bountyID] = nil
                claimsTasks[bountyID] = nil
                loadingClaimsIDs.remove(bountyID)
            }
        }
        do {
            let loaded = try await fetcher(bountyID, offset, policy)
            guard !Task.isCancelled, claimsTokens[bountyID] == token, connection.canRead else { return }
            var merged: [PoidhOnChainClaimDTO] = loadMore ? (claimPages[bountyID]?.items ?? []) : []
            var seen = Set(merged.map(\.id))
            var addedNew = 0
            for claim in loaded {
                if seen.insert(claim.id).inserted {
                    merged.append(claim)
                    addedNew += 1
                }
            }
            let (advanced, overflow) = offset.addingReportingOverflow(UInt64(loaded.count))
            let nextOffset = overflow ? PoidhClaimsPageState.maxPaginationOffset : min(advanced, PoidhClaimsPageState.maxPaginationOffset)
            let pageFull = UInt64(loaded.count) >= PoidhClaimsPageState.pageSize
            let canContinue = pageFull && (!loadMore || addedNew > 0) && nextOffset < PoidhClaimsPageState.maxPaginationOffset
            claimPages[bountyID] = PoidhClaimsPageState(
                items: merged,
                nextOffset: nextOffset,
                hasMore: canContinue,
                totalKnown: false,
                lastError: nil
            )
        } catch {
            guard !Task.isCancelled, !(error is CancellationError), claimsTokens[bountyID] == token else { return }
            let message = Self.ffiErrorMessage(error)
            if loadMore || claimPages[bountyID] != nil {
                claimPages[bountyID]?.lastError = message
            } else {
                verificationErrors[bountyID] = message
            }
        }
    }

    public func refreshDrafts(policy: PoidhPolicyContext) async {
        do {
            drafts = try await CloakFFI.invokeDetached("poidh.list_drafts", params: DirReq(dataDir: policy.dataDir))
        } catch {
            txError = Self.ffiErrorMessage(error)
        }
    }

    @discardableResult
    public func saveDraft(
        draftID: String? = nil,
        network: PoidhID.Network,
        isOpen: Bool,
        name: String,
        description: String,
        amountWei: String,
        policy: PoidhPolicyContext
    ) async -> PoidhLocalDraftDTO? {
        guard !savingDraft else { return nil }
        savingDraft = true
        defer { savingDraft = false }
        struct Req: Encodable, Sendable {
            let dataDir, draftId: String?
            let network, name, description, amountWei: String
            let isOpen: Bool
        }
        let req = Req(
            dataDir: policy.dataDir,
            draftId: draftID,
            network: network.rpcKey,
            name: name,
            description: description,
            amountWei: amountWei,
            isOpen: isOpen
        )
        do {
            let saved: PoidhLocalDraftDTO = try await CloakFFI.invokeDetached("poidh.save_draft", params: req)
            await refreshDrafts(policy: policy)
            return saved
        } catch {
            txError = Self.ffiErrorMessage(error)
            return nil
        }
    }

    public func deleteDraft(_ draftID: String, policy: PoidhPolicyContext) async {
        guard !deletingDraftIDs.contains(draftID) else { return }
        deletingDraftIDs.insert(draftID)
        defer { deletingDraftIDs.remove(draftID) }
        struct Req: Encodable, Sendable { let dataDir: String?; let draftId: String }
        do {
            let _: Bool = try await CloakFFI.invokeDetached(
                "poidh.delete_draft",
                params: Req(dataDir: policy.dataDir, draftId: draftID)
            )
            await refreshDrafts(policy: policy)
        } catch {
            txError = Self.ffiErrorMessage(error)
        }
    }
}
