import CloakControl
import Foundation
import Observation

public struct AntseedLocalModel: Identifiable, Hashable, Sendable, Decodable {
    public var server, baseURL, model: String
    public var managedByCloak: Bool?
    public var isManagedByCloak: Bool { managedByCloak == true }
    public var id: String { baseURL + " " + model }

    public init(server: String, baseURL: String, model: String, managedByCloak: Bool = false) {
        self.server = server
        self.baseURL = baseURL.replacing(/(\/v1)?\/?$/, with: "")
        self.model = model
        self.managedByCloak = managedByCloak
    }
}

public struct AntseedDownloadedModel: Identifiable, Hashable, Sendable {
    public let id, name, format: String
    public let sizeBytes, memoryBytes: UInt64

    public init(id: String, name: String, sizeBytes: UInt64, memoryBytes: UInt64, format: String = "MLX") {
        self.id = id
        self.name = name
        self.sizeBytes = sizeBytes
        self.memoryBytes = memoryBytes
        self.format = format
    }
}

@MainActor @Observable
public final class AntseedMode {
    public struct Parts: Sendable {
        public var find: @Sendable () async throws(AntseedFailure) -> Antseed.Lookup
        public var run: @Sendable (Antseed.Tool, [String], Duration) async throws(AntseedFailure) -> Antseed.Output
        public var perform: @Sendable (Antseed.Tool, AntseedAction) async -> AntseedActionResult
        public var startNode: @Sendable (Antseed.Tool, [String], [String: String], @escaping @Sendable (String) -> Void, @escaping @Sendable (Int32) -> Void) throws(AntseedFailure) -> AntseedProcess
        public var isAlive: @Sendable (AntseedProcess) -> Bool
        public var stop: @Sendable (AntseedProcess, Duration) async -> Void
        public var local: @Sendable (String, Data?) async throws(AntseedFailure) -> (status: Int, data: Data)
        public var fetchMarket: @Sendable () async throws(AntseedFailure) -> AntseedMarket
        public var authorize: @Sendable (String) async -> Bool
        public var allowsCloud, allowsServing: @MainActor @Sendable () -> Bool
        public var localModels: @Sendable () async -> [AntseedLocalModel]
        public var openURL: @MainActor @Sendable (URL) -> Void
        public var loadProcesses: @MainActor @Sendable () -> [String: AntseedProcess]
        public var saveProcesses: @MainActor @Sendable ([String: AntseedProcess]) -> Void
        public var acquireWorkLease: @MainActor @Sendable (UInt64) async -> Result<UInt64, WorkLeaseFailure>
        public var releaseWorkLease: @MainActor @Sendable (UInt64) -> Void

        var colonyDirectories: [URL] = []
        public var colonyCrypto: any ColonyCryptoClient = LiveColonyCryptoClient()
        public var colonyTransport: any ColonyPoolTransport = URLSessionColonyTransport()
        public var colonyInference: any ColonyLocalInferenceClient = LoopbackColonyInferenceClient()
        public var colonyKeyLoader: (@Sendable (Bool) throws -> ColonyWorkerKeys)?
        public var colonyChainFactory: (@Sendable ([URL]) -> ColonyChainClient)?
        public var policySnapshot: @MainActor @Sendable () async -> (epoch: UInt64, postureHash: String) = {
            (1, "sha256:" + String(repeating: "0", count: 64))
        }
        public var detectExternalColony: @MainActor @Sendable () -> ColonyExternalAppStatus = {
            ColonyExternalAppStatus()
        }
        public var detectNetworkConflicts: @Sendable () -> ColonyNetworkConflictStatus = {
            ColonyNetworkConflictStatus()
        }
        public var sampleHostConditions: @Sendable (UInt64) -> AntseedHostConditions = { _ in
            AntseedHostConditions()
        }
        public var colonyProbeTimeout: Duration = .seconds(15)
        public var agentRuntimeDirectory: URL? = nil
        public var downloadedModels: @MainActor @Sendable () -> [AntseedDownloadedModel] = { [] }
        public var startDownloadedModel: @MainActor @Sendable (String) async throws -> AntseedLocalModel = { _ in
            throw AntseedFailure("Local model launch unavailable", detail: "Open Cloak Models to start a local model server.")
        }
        public var inspectVerifier: @Sendable (Antseed.Tool) async -> AntseedVerifierDrift = { _ in .unknown }

        public init(
            find: @escaping @Sendable () async throws(AntseedFailure) -> Antseed.Lookup,
            run: @escaping @Sendable (Antseed.Tool, [String], Duration) async throws(AntseedFailure) -> Antseed.Output,
            perform: @escaping @Sendable (Antseed.Tool, AntseedAction) async -> AntseedActionResult = { _, _ in AntseedActionResult(succeeded: true, output: "OK") },
            startNode: @escaping @Sendable (Antseed.Tool, [String], [String: String], @escaping @Sendable (String) -> Void, @escaping @Sendable (Int32) -> Void) throws(AntseedFailure) -> AntseedProcess = { _, _, _, _, _ in AntseedProcess(pid: 99999, started: 1) },
            isAlive: @escaping @Sendable (AntseedProcess) -> Bool = { _ in false },
            stop: @escaping @Sendable (AntseedProcess, Duration) async -> Void = { _, _ in },
            local: @escaping @Sendable (String, Data?) async throws(AntseedFailure) -> (status: Int, data: Data) = { _, _ in (200, Data("{\"data\":[]}".utf8)) },
            fetchMarket: @escaping @Sendable () async throws(AntseedFailure) -> AntseedMarket,
            authorize: @escaping @Sendable (String) async -> Bool = { _ in true },
            allowsCloud: @escaping @MainActor @Sendable () -> Bool = { true },
            allowsServing: @escaping @MainActor @Sendable () -> Bool = { true },
            localModels: @escaping @Sendable () async -> [AntseedLocalModel] = { [] },
            openURL: @escaping @MainActor @Sendable (URL) -> Void = { _ in },
            loadProcesses: @escaping @MainActor @Sendable () -> [String: AntseedProcess] = { [:] },
            saveProcesses: @escaping @MainActor @Sendable ([String: AntseedProcess]) -> Void = { _ in },
            acquireWorkLease: @escaping @MainActor @Sendable (UInt64) async -> Result<UInt64, WorkLeaseFailure> = { _ in .success(0) },
            releaseWorkLease: @escaping @MainActor @Sendable (UInt64) -> Void = { _ in },
            colonyDirectories: [URL] = []
        ) {
            self.find = find; self.run = run; self.perform = perform; self.startNode = startNode
            self.isAlive = isAlive; self.stop = stop; self.local = local; self.fetchMarket = fetchMarket
            self.authorize = authorize; self.allowsCloud = allowsCloud; self.allowsServing = allowsServing
            self.localModels = localModels; self.openURL = openURL; self.loadProcesses = loadProcesses
            self.saveProcesses = saveProcesses
            self.acquireWorkLease = acquireWorkLease
            self.releaseWorkLease = releaseWorkLease
            self.colonyDirectories = colonyDirectories
        }

        public static func live(
            searchDirectories: [URL], authorize: @escaping @Sendable (String) async -> Bool,
            allowsCloud: @escaping @MainActor @Sendable () -> Bool, allowsServing: @escaping @MainActor @Sendable () -> Bool,
            requireTor: @escaping @MainActor @Sendable () -> Bool = { false },
            torSocket: @escaping @MainActor @Sendable () -> String? = { nil },
            localModels: @escaping @Sendable () async -> [AntseedLocalModel], openURL: @escaping @MainActor @Sendable (URL) -> Void,
            loadProcesses: @escaping @MainActor @Sendable () -> [String: AntseedProcess], saveProcesses: @escaping @MainActor @Sendable ([String: AntseedProcess]) -> Void,
            acquireWorkLease: @escaping @MainActor @Sendable (UInt64) async -> Result<UInt64, WorkLeaseFailure> = { _ in .success(0) },
            releaseWorkLease: @escaping @MainActor @Sendable (UInt64) -> Void = { _ in },
            policySnapshot: (@MainActor @Sendable () async -> (epoch: UInt64, postureHash: String))? = nil,
            agentRuntimeDirectory: URL? = nil,
            downloadedModels: (@MainActor @Sendable () -> [AntseedDownloadedModel])? = nil,
            startDownloadedModel: (@MainActor @Sendable (String) async throws -> AntseedLocalModel)? = nil
        ) -> Parts {
            var built = Parts(
                find: { () async throws(AntseedFailure) in try await Antseed.find(searchDirectories: searchDirectories) },
                run: { tool, args, limit throws(AntseedFailure) in try await Antseed.run(tool, args, timeout: limit) },
                perform: { await Antseed.perform($0, $1) },
                startNode: { tool, args, env, line, exit throws(AntseedFailure) in try Antseed.start(tool, args, extraEnvironment: env, onLine: line, onExit: exit) },
                isAlive: { Antseed.isAlive($0) }, stop: { await Antseed.stop($0, grace: $1) },
                local: { path, body throws(AntseedFailure) in try await Antseed.local(path, body: body) },
                fetchMarket: { () async throws(AntseedFailure) in
                    let (tor, socket) = await MainActor.run { (requireTor(), torSocket()) }
                    return try await Antseed.fetchMarket(requireTor: tor, torSocket: socket)
                },
                authorize: authorize, allowsCloud: allowsCloud, allowsServing: allowsServing, localModels: localModels,
                openURL: openURL, loadProcesses: loadProcesses, saveProcesses: saveProcesses,
                acquireWorkLease: acquireWorkLease, releaseWorkLease: releaseWorkLease,
                colonyDirectories: searchDirectories)
            if let policySnapshot { built.policySnapshot = policySnapshot }
            built.agentRuntimeDirectory = agentRuntimeDirectory
            if let downloadedModels { built.downloadedModels = downloadedModels }
            if let startDownloadedModel { built.startDownloadedModel = startDownloadedModel }
            built.detectExternalColony = { ColonyEnvironmentDiagnostics.detectExternalColony() }
            built.detectNetworkConflicts = { ColonyEnvironmentDiagnostics.detectNetworkConflicts() }
            built.sampleHostConditions = { AntseedLiveHostMonitor.sample(requiredMemoryBytes: $0) }
            built.inspectVerifier = { tool in
                await Task.detached(priority: .utility) { Antseed.inspectVerifierDrift(tool: tool) }.value
            }
            return built
        }
    }

    public enum Setup: Equatable, Sendable { case checking, missing, outdated(String), unreadable(AntseedFailure), ready(Antseed.Tool) }
    public enum Wallet: Equatable, Sendable { case unknown, missing, locked, ready(address: String) }
    public enum Run: Equatable, Sendable { case off, starting, on, stopping, outside, failed(AntseedFailure) }
    public enum Reply: Equatable, Sendable { case asking, answer(String), verifierMismatch, failed(String) }
    public enum Role: String, Codable, Sendable, CaseIterable { case buyer, seller, dashboard }

    public struct Entry: Identifiable, Equatable, Sendable {
        public enum State: Equatable, Sendable { case running, succeeded, failed }
        public let id: UUID, action: AntseedAction, title: String, startedAt: Date, owner: Wallet
        public var state: State, lines: [String], transactions: [URL]
    }

    @ObservationIgnored private let parts: Parts
    public private(set) var setup = Setup.checking; public private(set) var wallet = Wallet.unknown
    public private(set) var verifierDrift: AntseedVerifierDrift = .unknown
    public private(set) var repairingVerifier = false
    public private(set) var market: AntseedMarket?; public private(set) var marketFailure: AntseedFailure?; public private(set) var loadingMarket = false
    public private(set) var marketNeedsTor = false; public private(set) var marketFetchedAt: Date?
    public private(set) var buyer = Run.off; public private(set) var buyerStatus: AntseedBuyerStatus?; public private(set) var models: [AntseedModel] = []
    public private(set) var modelsUnavailable = false
    public private(set) var balanceFailure: AntseedFailure?
    public private(set) var balance: AntseedBalance?; public private(set) var deposit: AntseedDeposits?; public private(set) var reply: Reply?
    public private(set) var seller = Run.off; public private(set) var sellerStatus: AntseedSellerStatus?; public private(set) var sellerConfig: AntseedSellerConfig?
    public private(set) var reach: AntseedReach?
    public private(set) var localModels: [AntseedLocalModel] = []
    public private(set) var downloadedModels: [AntseedDownloadedModel] = []
    public private(set) var startingDownloadedModelID: String?
    public private(set) var startDownloadedModelError: String?
    public private(set) var sellerPaymentsOff = false
    public private(set) var ants: AntseedAntsStatus?; public private(set) var positions: AntseedPositions?; public private(set) var pools: AntseedPools?
    public private(set) var antsFailure: AntseedFailure?; public private(set) var loadingAnts = false
    public private(set) var dashboard = Run.off
    public var preview: [String]? {
        activity.first { entry in
            guard entry.owner == wallet else { return false }
            if case .withdrawPreview = entry.action { return true }
            return false
        }?.lines
    }
    public private(set) var log: [Role: [String]] = [:]; public private(set) var activity: [Entry] = []

    private var procs: [Role: AntseedProcess] = [:]; @ObservationIgnored private var startedAt: [Role: ContinuousClock.Instant] = [:]
    @ObservationIgnored private var halting: [Role: Task<Void, Never>] = [:]
    @ObservationIgnored private var busy: Set<String> = []; @ObservationIgnored private var due: [String: ContinuousClock.Instant] = [:]
    private enum Lane: Hashable { case market, balance, ants, models, question }
    private struct LaneToken: Equatable { let generation: UInt64, revision: UInt64 }
    @ObservationIgnored private var stateGeneration: UInt64 = 1
    @ObservationIgnored private var laneRevisions: [Lane: UInt64] = [:]
    @ObservationIgnored private var laneTasks: [Lane: Task<Void, Never>] = [:]
    @ObservationIgnored private var loop: Task<Void, Never>?
    @ObservationIgnored private var sellerLaunch: Task<Void, Never>?
    @ObservationIgnored private var sellerWorkLeaseId: UInt64?
    @ObservationIgnored private var sellerConsecutiveMisses = 0
    public private(set) var sellerWorkLeaseBytes: UInt64?

    private func beginLane(_ lane: Lane) -> LaneToken {
        laneTasks[lane]?.cancel()
        laneTasks[lane] = nil
        let rev = (laneRevisions[lane] ?? 0) &+ 1
        laneRevisions[lane] = rev
        return LaneToken(generation: stateGeneration, revision: rev)
    }

    private func isCurrentLane(_ lane: Lane, _ token: LaneToken) -> Bool {
        token.generation == stateGeneration && laneRevisions[lane] == token.revision
    }

    private func cancelLane(_ lane: Lane) {
        laneRevisions[lane] = (laneRevisions[lane] ?? 0) &+ 1
        laneTasks[lane]?.cancel()
        laneTasks[lane] = nil
    }

    private func runLane(_ lane: Lane, _ work: @escaping @MainActor (LaneToken) async -> Void) async {
        let token = beginLane(lane)
        let task = Task {
            defer { if isCurrentLane(lane, token) { laneTasks[lane] = nil } }
            await work(token)
        }
        laneTasks[lane] = task
        await withTaskCancellationHandler { await task.value } onCancel: { task.cancel() }
    }

    private func bumpGeneration() {
        stateGeneration &+= 1
        for lane in [Lane.market, .balance, .ants, .models, .question] {
            laneTasks[lane]?.cancel()
            laneTasks[lane] = nil
        }
        loadingMarket = false
        loadingAnts = false
    }

    public let colony: ColonyWorker

    public init(parts: Parts, colonyDefaults: UserDefaults? = nil) {
        self.parts = parts
        colony = ColonyWorker(
            parts: parts,
            defaults: colonyDefaults,
            crypto: parts.colonyCrypto,
            transport: parts.colonyTransport,
            inference: parts.colonyInference,
            keyLoader: parts.colonyKeyLoader,
            chainFactory: parts.colonyChainFactory
        )
        adopt()
        if !procs.isEmpty, !parts.allowsCloud() || !parts.allowsServing() {
            Task { await enforce(allowsCloud: parts.allowsCloud(), allowsServing: parts.allowsServing()) }
        }
    }

    public func refreshModels() async {
        let token = beginLane(.models)
        let models = await parts.localModels()
        guard !Task.isCancelled, isCurrentLane(.models, token) else { return }
        localModels = models
        let runningIDs = Set(models.map(\.model))
        downloadedModels = parts.downloadedModels().filter { !runningIDs.contains($0.id) }
    }

    /// Starts an already-downloaded verified Cloak local model (0 B extra download) and refreshes models.
    @discardableResult
    public func startDownloadedCloakModel(_ id: String) async -> AntseedLocalModel? {
        guard startingDownloadedModelID == nil else { return nil }
        startingDownloadedModelID = id
        startDownloadedModelError = nil
        defer { startingDownloadedModelID = nil }
        let gen = stateGeneration
        do {
            let started = try await parts.startDownloadedModel(id)
            guard stateGeneration == gen else { return nil }
            await refreshModels()
            if !localModels.contains(started) { localModels.insert(started, at: 0) }
            syncAgentRuntimeHealth()
            return started
        } catch {
            if stateGeneration == gen {
                startDownloadedModelError = (error as? AntseedFailure).map { $0.detail ?? $0.words }
                    ?? error.localizedDescription
            }
            return nil
        }
    }

    public func stopServing() async {
        async let stopPool: Void = colony.stop()
        await stopSeller()
        await stopPool
    }

    public func owns(_ role: Role) -> Bool { procs[role] != nil }
    public var servingActive: Bool { owns(.seller) }
    public var restoredSeller: Bool { servingActive && startedAt[.seller] == nil }
    public var canUseWallet: Bool { address != nil && parts.allowsCloud() }
    public func state(of role: Role) -> Run { self[role] }
    public func stop(_ role: Role) async {
        if role == .seller { _ = await stopSellerAndConfirm() }
        else { await halt(role) }
    }
    private var tool: Antseed.Tool? { if case .ready(let tool) = setup { tool } else { nil } }
    private var address: String? { if case .ready(let address) = wallet { address } else { nil } }
    private static let blocked = "Your privacy mode keeps Cloak off the Antseed network."

    public func open() {
        guard loop == nil else { return }
        due = [:]
        loop = Task {
            await withDiscardingTaskGroup { group in
                while !Task.isCancelled {
                    group.addTask { await self.tick() }
                    try? await Task.sleep(for: .seconds(5))
                }
            }
        }
    }

    public func close() {
        loop?.cancel()
        loop = nil
    }

    public func recheck() async {
        due = [:]
        await tick()
    }

    public func reapIfNeeded() {
        colony.reap()
        reap()
    }

    func tick() async {
        defer { syncAgentRuntimeHealth() }
        colony.reap()
        reap()
        if isDue("env", every: .seconds(15)) {
            colony.refreshEnvironmentDiagnostics()
            colony.enforceHostSafetyGuard()
        }
        if dashboard == .starting, overdue(.dashboard) {
            dashboard = .failed(AntseedFailure("Dashboard did not open", detail: "Stop it and open it again."))
        }
        if seller == .starting, address == nil, overdue(.seller) { seller = .on }
        if parts.allowsServing(), isDue("local", every: .seconds(30)) { await refreshModels() }
        await once("tool", lookUp)
        guard tool != nil, !Task.isCancelled else { return }
        if isDue("verifier", every: .seconds(30)) { await once("verifier", readVerifierDrift) }
        if isDue("wallet", every: .seconds(30)) { await once("wallet", readWallet) }
        if sellerConfig == nil, isDue("config", every: .seconds(30)) { await once("config", readConfig) }
        guard parts.allowsCloud(), !Task.isCancelled else { return }
        await once("probe", probe)
        if buyer == .on || buyer == .outside, isDue("buyer", every: .seconds(15)) { await once("buyer", readBuyer) }
        if address != nil, due["seller"] == nil || [.starting, .on, .outside].contains(seller) || owns(.seller), isDue("seller", every: .seconds(15)) { await once("seller", readSeller) }
    }

    private func lookUp() async {
        let previousTool = tool
        do {
            let lookup = try await parts.find()
            guard !Task.isCancelled else { return }
            switch lookup {
            case .missing: setup = .missing
            case .outdated(let version): setup = .outdated(version)
            case .ready(let tool): setup = .ready(tool)
            }
        } catch { if !Task.isCancelled { setup = .unreadable(error) } }
        let currentTool = tool
        if currentTool != previousTool {
            due["wallet"] = nil
            due["config"] = nil
            due["seller"] = nil
            due["verifier"] = nil
            if currentTool == nil {
                readingWallet = false
                wallet = .unknown
                verifierDrift = .unknown
                clearWalletDerivedState()
                sellerConfig = nil
                clearBuyer()
            }
        }
    }

    private func readVerifierDrift() async {
        guard let tool else {
            verifierDrift = .unknown
            return
        }
        let status = await parts.inspectVerifier(tool)
        guard !Task.isCancelled, self.tool == tool else { return }
        verifierDrift = status
    }

    private func recordVerifierMismatch(_ message: String) {
        if let parsed = AntseedVerifierDrift.parseError(message) {
            if let installed = parsed.installed {
                verifierDrift = .drifted(pinned: parsed.pinned, installed: installed)
            } else {
                verifierDrift = .missing(pinned: parsed.pinned)
            }
        }
    }

    private func adopt() {
        let saved = parts.loadProcesses()
        guard !saved.isEmpty else { return }
        for role in Role.allCases {
            guard let p = saved[role.rawValue], parts.isAlive(p) else { continue }
            procs[role] = p
            self[role] = role == .dashboard ? .failed(AntseedFailure("Reopen the dashboard", detail: "Stop the previous process first.")) : .on
        }
        save()
    }

    private func reap() {
        for (role, p) in procs where !parts.isAlive(p) {
            if role == .buyer, self[role] == .starting, Self.verifierMismatch(tail(role)) {
                recordVerifierMismatch(tail(role))
                let detail = "Repair the pinned verifier or restart to load the required version."
                buyer = .failed(AntseedFailure("Verifier unavailable", detail: detail))
            } else {
                self[role] = self[role] == .starting ? .failed(AntseedFailure("Antseed stopped", detail: tail(role))) : .off
            }
            procs[role] = nil
            startedAt[role] = nil
            if role == .buyer { clearBuyer() }
            if role == .seller {
                sellerStatus = nil
                sellerPaymentsOff = false
                releaseSellerWorkLeaseIfHeld()
            }
            save()
        }
    }

    private struct Identity: Decodable { var address: String?; var encrypted: Bool? }
    public private(set) var readingWallet = true

    private func clearWalletDerivedState() {
        cancelLane(.balance)
        cancelLane(.ants)
        loadingAnts = false
        balance = nil
        balanceFailure = nil
        deposit = nil
        ants = nil
        pools = nil
        positions = nil
        antsFailure = nil
        reach = nil
        sellerStatus = nil
        due["seller"] = nil
    }

    private func readWallet() async {
        readingWallet = true
        var completed = false
        defer { if completed || wallet != .unknown { readingWallet = false } }
        let previous = wallet
        do {
            let first = try await read(["buyer", "identity", "list", "--json"], as: [Identity].self, gated: false).first
            guard !Task.isCancelled else { return }
            let trimmed = first?.address?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            wallet = first?.encrypted == true ? .locked : (!trimmed.isEmpty ? .ready(address: trimmed) : .missing)
            completed = true
        } catch {
            if !Task.isCancelled { wallet = .unknown; completed = true }
        }
        if previous != wallet { clearWalletDerivedState() }
    }

    private func readConfig() async { if let config = try? await read(["config", "seller", "show"], as: AntseedSellerConfig.self, gated: false) { sellerConfig = config } }

    private func clearBuyer() {
        cancelQuestion()
        modelsUnavailable = false
        buyerStatus = nil; models = []; deposit = nil; due["buyer"] = nil
    }

    private func overdue(_ role: Role) -> Bool { (startedAt[role]?.duration(to: .now) ?? .zero) > .seconds(90) }

    private func probe() async {
        let child = procs[.buyer]
        let status = try? await loopback("/_antseed/status", as: AntseedBuyerStatus.self)
        guard !Task.isCancelled, parts.allowsCloud(), buyer != .stopping, procs[.buyer] == child else { return }
        if status?.ok == true {
            buyerStatus = status
            buyer = child != nil ? .on : .outside
        } else {
            clearBuyer()
            if buyer == .outside { buyer = .off }
            else if buyer == .on || (buyer == .starting && overdue(.buyer)) {
                buyer = .failed(AntseedFailure("Buyer not responding", detail: "Stop the buyer and try again."))
            }
        }
    }

    private struct Models: Decodable { var data: [AntseedModel] }

    private func readBuyer() async {
        let child = procs[.buyer], owner = wallet
        let list = try? await loopback("/v1/models", as: Models.self)
        guard !Task.isCancelled, parts.allowsCloud(), child == procs[.buyer], buyer == .on || buyer == .outside else { return }
        modelsUnavailable = list == nil
        if let list { models = list.data }
        let result = try? await loopback("/_antseed/deposits/status", as: AntseedDeposits.self)
        guard !Task.isCancelled, parts.allowsCloud(), child == procs[.buyer], wallet == owner, buyer == .on || buyer == .outside else { return }
        deposit = result
    }

    private func readSeller() async {
        let child = procs[.seller], owner = wallet
        let status = try? await read(["seller", "status", "--json"], as: AntseedSellerStatus.self)
        guard !Task.isCancelled, seller != .stopping, child == procs[.seller], wallet == owner, parts.allowsServing() else { return }
        sellerStatus = status
        if status?.health?.running == true {
            sellerConsecutiveMisses = 0
            seller = child != nil ? .on : .outside
        } else if seller == .outside {
            sellerConsecutiveMisses = 0
            seller = .off
        } else if seller == .on && (status == nil || status?.health?.running == false) {
            let dead = child.map { !parts.isAlive($0) } ?? true
            sellerConsecutiveMisses += 1
            if dead || sellerConsecutiveMisses >= 2 {
                seller = .failed(AntseedFailure("Seller not responding", detail: "Stop the seller and check its log."))
            }
        } else if seller == .starting && overdue(.seller) {
            seller = .failed(AntseedFailure("Seller not responding", detail: "Stop the seller and check its log."))
        }
    }

    public func cancelMarketRefresh() {
        if loadingMarket { marketFailure = AntseedFailure("Offer check cancelled") }
        cancelLane(.market)
        loadingMarket = false
    }

    public func refreshMarket() async {
        guard parts.allowsCloud() else {
            marketNeedsTor = false
            marketFailure = AntseedFailure("Privacy mode", detail: Self.blocked)
            return
        }
        loadingMarket = true
        marketNeedsTor = false
        await runLane(.market) { token in
            defer {
                if self.isCurrentLane(.market, token) {
                    if Task.isCancelled { self.cancelMarketRefresh() } else { self.loadingMarket = false }
                }
            }
            do throws(AntseedFailure) {
                let response = try await self.parts.fetchMarket()
                guard !Task.isCancelled, self.isCurrentLane(.market, token), self.parts.allowsCloud() else { return }
                if Antseed.saneEpochDate(ms: response.updatedAt) == nil {
                    self.marketFailure = AntseedFailure("Antscan returned an invalid snapshot time")
                } else if let market = self.market, response.updatedAt < market.updatedAt {
                    self.marketFailure = AntseedFailure("Antscan returned an older snapshot")
                } else if response.status != "live" {
                    if self.market == nil { self.market = response }
                    self.marketFailure = AntseedFailure("Antscan could not confirm current offers")
                } else {
                    self.market = response
                    self.marketFailure = nil
                    self.marketNeedsTor = false
                    self.marketFetchedAt = .now
                    self.syncAgentMarketCache(response)
                }
            } catch {
                if !Task.isCancelled, self.isCurrentLane(.market, token), self.parts.allowsCloud() {
                    self.marketNeedsTor = error.words == "Tor required"
                    self.marketFailure = error
                }
            }
        }
    }

    public func startBuyer(requireVerifier: Bool = false) {
        // The CLI prepares its own pinned verifier at startup, before binding the proxy.
        if parts.allowsCloud() {
            start(.buyer, requireVerifier ? ["buyer", "start", "--require-verifier"] : ["buyer", "start"])
        }
    }

    private static func verifierMismatch(_ message: String) -> Bool {
        message.contains("@antseed/antseed-verifier") && message.contains("version-locked")
    }

    public func startSeller(paymentsOff: Bool) {
        guard parts.allowsServing(), tool != nil, procs[.seller] == nil, seller != .outside, sellerLaunch == nil else { return }
        if colony.active {
            seller = .failed(AntseedFailure(
                "Colony is active",
                detail: "Stop Antseed Colony before starting the direct P2P Seller so both do not compete for unified memory."
            ))
            return
        }
        sellerConsecutiveMisses = 0
        let serviceNames = sellerConfig?.providers?["local-llm"]?.services?.keys.joined(separator: " ") ?? ""
        let modelNames = localModels.map(\.model).joined(separator: " ")
        let allManaged = !localModels.isEmpty && localModels.allSatisfy(\.isManagedByCloak)
        let requiredBytes = ColonyMemorySizing.estimatedLeaseBytes(
            service: serviceNames, pin: "", modelName: modelNames, managedByCloak: allManaged
        )
        seller = .starting
        sellerLaunch = Task {
            defer { sellerLaunch = nil }
            switch await parts.acquireWorkLease(requiredBytes) {
            case .success(let leaseId):
                guard !Task.isCancelled, parts.allowsServing(), procs[.seller] == nil, seller != .outside else {
                    parts.releaseWorkLease(leaseId)
                    if seller == .starting { seller = .off }
                    return
                }
                sellerWorkLeaseId = leaseId
                sellerWorkLeaseBytes = requiredBytes
                if start(.seller, ["seller", "start"], env: paymentsOff ? ["ANTSEED_ENABLE_SETTLEMENT": "false"] : [:]) {
                    sellerPaymentsOff = paymentsOff
                } else {
                    releaseSellerWorkLeaseIfHeld(expectedLeaseId: leaseId)
                    if seller == .starting { seller = .off }
                }
            case .failure(let denial):
                if !Task.isCancelled {
                    seller = .failed(AntseedFailure("Cannot start seller", detail: denial.message))
                }
            }
        }
    }

    private func releaseSellerWorkLeaseIfHeld(expectedLeaseId: UInt64? = nil) {
        guard let leaseId = sellerWorkLeaseId else { return }
        if let expectedLeaseId, expectedLeaseId != leaseId { return }
        sellerWorkLeaseId = nil
        sellerWorkLeaseBytes = nil
        parts.releaseWorkLease(leaseId)
    }

    public func stopSellerAndConfirm(expectedLeaseId: UInt64? = nil) async -> Bool {
        if let expectedLeaseId, sellerWorkLeaseId != expectedLeaseId {
            return true
        }
        sellerConsecutiveMisses = 0
        sellerLaunch?.cancel()
        await sellerLaunch?.value
        await halt(.seller)
        if let p = procs[.seller], parts.isAlive(p) { return false }
        releaseSellerWorkLeaseIfHeld(expectedLeaseId: expectedLeaseId)
        syncAgentRuntimeHealth()
        return true
    }

    public func openDashboard() { if parts.allowsCloud() { start(.dashboard, ["ants", "--no-open"]) } }

    public func stopBuyer() async { await halt(.buyer) }
    public func stopSeller() async { _ = await stopSellerAndConfirm() }

    public func enforce(allowsCloud: Bool, allowsServing: Bool) async {
        if !allowsCloud {
            bumpGeneration()
            cancelMarketRefresh()
            marketNeedsTor = false
            clearBuyer()
        }
        if !allowsServing {
            cancelSellerUpdate()
            sellerLaunch?.cancel()
        }
        await withDiscardingTaskGroup { group in
            if !allowsCloud || !allowsServing {
                group.addTask { await self.colony.stop(reason: "Privacy mode changed. Choose All modes to share again.") }
            }
            if !allowsServing { group.addTask { _ = await self.stopSellerAndConfirm() } }
            if !allowsCloud {
                group.addTask { await self.halt(.buyer) }
                group.addTask { await self.halt(.dashboard) }
            }
        }
    }

    public func stopForQuit() async {
        close()
        bumpGeneration()
        cancelMarketRefresh()
        cancelQuestion()
        cancelSellerUpdate()
        sellerLaunch?.cancel()
        await withDiscardingTaskGroup { group in
            group.addTask { await self.colony.stop() }
            group.addTask { _ = await self.stopSellerAndConfirm() }
            for role in Role.allCases where role != .seller { group.addTask { await self.halt(role) } }
        }
    }

    @discardableResult private func start(_ role: Role, _ arguments: [String], env: [String: String] = [:]) -> Bool {
        guard let tool, procs[role] == nil, self[role] != .outside else { return false }
        let (lines, sink) = AsyncStream.makeStream(of: String.self)
        do {
            let child = try parts.startNode(tool, arguments, env, { sink.yield($0) }, { _ in sink.finish() })
            procs[role] = child
            log[role] = []; self[role] = .starting; startedAt[role] = .now; due["wallet"] = nil; save()
            Task {
                for await line in lines where procs[role] == child && self[role] != .stopping { heard(line, role) }
                reap()
            }
            return true
        } catch { self[role] = .failed(error); return false }
    }

    private func halt(_ role: Role) async {
        if let pending = halting[role] { await pending.value; return }
        guard let p = procs[role] else { return }
        self[role] = .stopping
        if role == .buyer { clearBuyer() }
        let task = Task {
            defer { halting[role] = nil }
            await parts.stop(p, role == .buyer ? .seconds(80) : .seconds(20))
            guard procs[role] == p else { return }
            reap()
            if procs[role] == p {
                self[role] = .failed(AntseedFailure("Stop unconfirmed", detail: "Antseed is still running. Retry Stop."))
            }
        }
        halting[role] = task
        await task.value
    }

    private func heard(_ line: String, _ role: Role) {
        var kept: String? = line
        if line.contains("#token=") {
            kept = nil
            if role == .dashboard, dashboard == .starting, parts.allowsCloud(),
               let match = line.firstMatch(of: /http:\/\/127\.0\.0\.1:[0-9]+\S*/) {
                let raw = String(match.output).trimmingCharacters(in: CharacterSet(charactersIn: ".,;)\"'<>]}"))
                if let url = URL(string: raw) {
                    parts.openURL(url); dashboard = .on; kept = "Dashboard opened in your browser"
                }
            }
        }
        guard let kept else { return }
        log[role, default: []].append(kept)
        if let count = log[role]?.count, count > 200 { log[role]?.removeFirst(count - 200) }
    }

    private struct Chat: Decodable {
        struct Choice: Decodable { struct Message: Decodable { var content: String? }; var message: Message? }
        struct Problem: Decodable { var message: String? }
        var choices: [Choice]?; var error: Problem?
    }

    public func cancelQuestion() {
        cancelLane(.question)
        reply = nil
    }

    public func ask(model: String, prompt: String) {
        let trimmed = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        guard parts.allowsCloud(), laneTasks[.question] == nil, !trimmed.isEmpty, models.contains(where: { $0.id == model }) else { return }
        let token = beginLane(.question)
        reply = .asking
        laneTasks[.question] = Task {
            defer { if isCurrentLane(.question, token) { laneTasks[.question] = nil } }
            await requestReply(token: token, model: model, prompt: trimmed)
        }
    }

    private func requestReply(token: LaneToken, model: String, prompt: String) async {
        do {
            let body = try JSONSerialization.data(
                withJSONObject: ["model": model, "messages": [["role": "user", "content": prompt]], "max_tokens": 512, "stream": false]
            )
            let (status, data) = try await parts.local("/v1/chat/completions", body)
            guard !Task.isCancelled, isCurrentLane(.question, token) else { return }
            guard parts.allowsCloud() else {
                reply = nil
                return
            }
            // The buyer returns a plain-text 502 for a pinned peer, before an OpenAI response exists.
            if status == 502 || status == 503 {
                let message = String(decoding: data.prefix(4096), as: UTF8.self)
                if Self.verifierMismatch(message) {
                    recordVerifierMismatch(message)
                    reply = .verifierMismatch
                    return
                }
                if message.contains("failed required verification") {
                    reply = .failed("Antseed couldn’t verify this seller.")
                    return
                }
            }
            let chat = try JSONDecoder().decode(Chat.self, from: data)
            if let message = chat.error?.message, Self.verifierMismatch(message) {
                recordVerifierMismatch(message)
                reply = .verifierMismatch
            } else if status == 200 {
                let text = chat.choices?.first?.message?.content ?? ""
                reply = !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    ? .answer(text)
                    : .failed(chat.error?.message ?? "Antseed returned an empty answer. Reasoning models may need more tokens.")
            } else {
                let rawErr = chat.error?.message ?? ""
                let low = rawErr.lowercased()
                if status == 400
                    && (low.contains("context_length") || low.contains("context length") || low.contains("maximum context")) {
                    reply = .failed("Prompt exceeds the selected model’s context window. Shorten or compact the prompt.")
                } else if status == 404 {
                    reply = .failed("No connected Antseed peer currently serves that model.")
                } else if low.contains("maxstreambufferbytes")
                    || (low.contains("buffer") && (low.contains("limit") || low.contains("exceeded"))) {
                    reply = .failed("Streamed answer hit Antseed’s safety buffer limit.")
                } else {
                    reply = .failed(rawErr.isEmpty ? "Antseed answered \(status)." : rawErr)
                }
            }
        } catch {
            guard !Task.isCancelled, isCurrentLane(.question, token) else { return }
            let failure = error as? AntseedFailure
            reply = .failed(failure?.detail ?? failure?.words ?? "Antseed's answer was unreadable.")
        }
    }

    public func refreshBalance() async {
        await runLane(.balance) { token in
            do throws(AntseedFailure) {
                let funds = try await self.read(["buyer", "balance", "--json"], as: AntseedBalance.self)
                guard !Task.isCancelled, self.isCurrentLane(.balance, token) else { return }
                self.balance = funds
                self.balanceFailure = nil
            } catch {
                if self.isCurrentLane(.balance, token), !Task.isCancelled {
                    self.balance = nil
                    self.balanceFailure = error
                }
            }
        }
    }

    public func refreshAnts() async {
        loadingAnts = true
        await runLane(.ants) { token in
            defer { if self.isCurrentLane(.ants, token) { self.loadingAnts = false } }
            do throws(AntseedFailure) {
                let status = try await self.read(["ants", "status", "--json"], as: AntseedAntsStatus.self)
                guard !Task.isCancelled, self.isCurrentLane(.ants, token) else { return }
                let holdings = try await self.read(["ants", "positions", "--json"], as: AntseedPositions.self)
                guard !Task.isCancelled, self.isCurrentLane(.ants, token) else { return }
                let list = try await self.read(["ants", "pools", "--json"], as: AntseedPools.self)
                guard !Task.isCancelled, self.isCurrentLane(.ants, token) else { return }
                self.ants = status
                self.positions = holdings
                self.pools = list
                self.antsFailure = nil
            } catch {
                if self.isCurrentLane(.ants, token), !Task.isCancelled {
                    self.ants = nil
                    self.positions = nil
                    self.pools = nil
                    self.antsFailure = error
                }
            }
        }
    }

    public private(set) var sellerUpdate: Task<Void, Never>?
    public private(set) var sellerMessage: String?
    public private(set) var savingPlugin = false
    public private(set) var cancellingSellerUpdate = false
    public var sellerFailure: AntseedFailure?

    public func changeSeller(_ success: String, plugin: Bool = false, action: @escaping @MainActor () async -> AntseedFailure?) {
        guard sellerUpdate == nil else { return }
        savingPlugin = plugin
        cancellingSellerUpdate = false
        sellerFailure = nil
        sellerMessage = "Updating seller settings…"
        sellerUpdate = Task {
            sellerFailure = await action()
            sellerMessage = sellerFailure == nil ? success : nil
            if Task.isCancelled {
                sellerMessage = "Update interrupted. Check the listed services before retrying."
                sellerFailure = nil
            }
            sellerUpdate = nil
            savingPlugin = false
            cancellingSellerUpdate = false
        }
    }

    public func cancelSellerUpdate() {
        guard let sellerUpdate else { return }
        cancellingSellerUpdate = true
        sellerMessage = "Cancelling…"
        sellerUpdate.cancel()
    }

    @discardableResult public func checkReach() async -> AntseedFailure? {
        reach = nil
        do { reach = try await read(["seller", "doctor", "--json"], as: AntseedReach.self, anyStatus: true); return nil } catch { return error }
    }

    public func saveService(model: AntseedLocalModel, inputUsd: String, outputUsd: String) async -> AntseedFailure? {
        guard parts.allowsServing() else { return AntseedFailure("Privacy mode", detail: Self.blocked) }
        guard let input = AntseedAction.decimal(inputUsd, decimals: 6), let output = AntseedAction.decimal(outputUsd, decimals: 6) else {
            return AntseedFailure("Check the prices", detail: "Use dollars per million tokens, with up to 6 decimal places.")
        }
        let provider = sellerConfig?.providers?["local-llm"] == nil ? [(["config", "seller", "add-provider", "local-llm", "--plugin", "local-llm", "--base-url", model.baseURL], Duration.seconds(300))] : []
        let service = ["config", "seller", "add-service", "local-llm", model.model, "--input", input, "--output", output, "--base-url", model.baseURL, "--categories", "chat"]
        for (arguments, limit) in provider + [(service, .seconds(60)), (["seller", "settings", "set", "--max-buyers", "1"], .seconds(60))] {
            if let failure = await command(arguments, timeout: limit) {
                sellerConfig = nil; due["config"] = nil
                return failure
            }
        }
        return await reloadSellerConfig()
    }

    private func reloadSellerConfig() async -> AntseedFailure? {
        sellerConfig = nil; due["config"] = nil
        guard !Task.isCancelled else { return AntseedFailure("Update interrupted") }
        await readConfig()
        return sellerConfig == nil ? AntseedFailure("Check seller settings", detail: "Antseed accepted the change but did not return updated settings.") : nil
    }

    public func removeService(_ id: String) async -> AntseedFailure? {
        if let failure = await command(["config", "seller", "remove-service", "local-llm", id]) { return failure }
        return await reloadSellerConfig()
    }

    public static func validPublicAddress(_ address: String) -> Bool {
        guard let match = address.wholeMatch(of: /([A-Za-z0-9][A-Za-z0-9.\-]{0,252}):([0-9]{1,5})/), let port = Int(match.2) else { return false }
        return (1...65535).contains(port)
    }

    public func setPublicAddress(_ address: String) async -> AntseedFailure? {
        guard Self.validPublicAddress(address) else {
            return AntseedFailure("Check the address", detail: "Use the form host:port, with a port from 1 to 65535.")
        }
        if let failure = await command(["config", "seller", "set", "publicAddress", address]) { return failure }
        reach = nil
        return await reloadSellerConfig()
    }

    public func press(_ action: AntseedAction, title: String, reason: String, id: UUID = UUID()) async {
        let allowed = action.requiresWallet ? canUseWallet : parts.allowsCloud()
        guard let tool, action.valid, allowed else { return }
        guard !activity.contains(where: { $0.id == id }) else { return }
        let isVerifierRepair: Bool = if case .repairVerifier = action { true } else { false }
        if isVerifierRepair {
            guard !repairingVerifier else { return }
            repairingVerifier = true
        }
        defer { if isVerifierRepair { repairingVerifier = false } }
        let owner = wallet
        var approvedBinding: ApprovalBindingV3?
        let actionStage = AntseedApprovalPreflight.stage(for: action)
        let actionDestination = Self.bindingDestination(for: action)
        let actionArgs = Self.bindingArguments(for: action, wallet: owner)
        if action.movesValue {
            let livePolicy = await parts.policySnapshot()
            approvedBinding = AntseedApprovalPreflight.makeBinding(
                opId: isVerifierRepair ? "antseed.verifier_repair" : "antseed.value_action",
                stage: actionStage,
                destination: actionDestination,
                arguments: actionArgs,
                policyEpoch: livePolicy.epoch,
                postureHash: livePolicy.postureHash
            )
            guard await parts.authorize(reason) else { return }
        }
        guard !Task.isCancelled else { return }
        if !parts.allowsCloud() || self.tool != tool || (action.requiresWallet && owner != wallet) {
            let reason = !parts.allowsCloud()
                ? "Security posture changed during owner authorization. Choose All modes and retry."
                : "Antseed setup or wallet changed during owner authorization. Review and retry."
            recordActionEntry(id: id, action: action, title: title, owner: owner, state: .failed, lines: [reason])
            return
        }
        if let binding = approvedBinding {
            let postPolicy = await parts.policySnapshot()
            if let drift = AntseedApprovalPreflight.revalidateBeforeExecution(
                binding,
                expectedStage: actionStage,
                liveDestination: actionDestination,
                liveArguments: Self.bindingArguments(for: action, wallet: action.requiresWallet ? wallet : owner),
                livePolicyEpoch: postPolicy.epoch,
                livePostureHash: postPolicy.postureHash
            ) {
                recordActionEntry(id: id, action: action, title: title, owner: owner, state: .failed, lines: [drift])
                return
            }
        }
        recordActionEntry(id: id, action: action, title: title, owner: owner, state: .running, lines: [])
        let result = await parts.perform(tool, action)
        if let i = activity.firstIndex(where: { $0.id == id }) {
            activity[i].state = result.succeeded ? .succeeded : .failed; activity[i].lines = result.lines; activity[i].transactions = result.transactions
        }
        guard !Task.isCancelled, parts.allowsCloud() else { return }
        if isVerifierRepair {
            await readVerifierDrift()
            if result.succeeded && owns(.buyer) {
                await stopBuyer()
                if buyer == .off, parts.allowsCloud() {
                    startBuyer(requireVerifier: true)
                }
            }
            return
        }
        await once("wallet", readWallet)
        guard !Task.isCancelled, parts.allowsCloud(), address != nil else { return }
        await refreshBalance()
        if action.arguments.first == "ants", parts.allowsCloud(), address != nil { await refreshAnts() }
    }

    private static func bindingDestination(for action: AntseedAction) -> String {
        switch action {
        case .authorizeSelf, .buyerWithdraw: "antseed://buyer-deposits"
        case .sellerRegister: "antseed://seller-registry"
        case .stake, .extend, .maxLock, .claimRewards, .withdraw, .withdrawPreview: "antseed://ants-staking"
        case .repairVerifier(let pinned, _): "npm:\(AntseedVerifierDrift.packageName)@\(pinned)"
        }
    }

    private static func bindingArguments(for action: AntseedAction, wallet: Wallet) -> [String: String] {
        let addr: String = if case .ready(let a) = wallet { a.lowercased() } else { "" }
        return [
            "args": action.arguments.joined(separator: " "),
            "wallet": addr,
        ]
    }

    private func recordActionEntry(
        id: UUID, action: AntseedAction, title: String, owner: Wallet, state: Entry.State, lines: [String]
    ) {
        activity.insert(
            Entry(id: id, action: action, title: title, startedAt: .now, owner: owner, state: state, lines: lines, transactions: []),
            at: 0
        )
        trimActivity()
    }

    private func trimActivity() {
        var finished = 0
        activity = activity.filter { entry in
            if entry.state == .running { return true }
            finished += 1
            return finished <= 50
        }
    }

    private func read<Answer: Decodable>(_ arguments: [String], as _: Answer.Type, gated: Bool = true, anyStatus: Bool = false) async throws(AntseedFailure) -> Answer {
        guard let tool else { throw AntseedFailure("Antseed missing") }
        guard !gated || address != nil else { throw AntseedFailure("No wallet", detail: "Antseed makes its wallet the first time it starts.") }
        guard !gated || parts.allowsCloud() else { throw AntseedFailure("Privacy mode", detail: Self.blocked) }
        let owner = wallet
        let out = try await parts.run(tool, arguments, .seconds(60))
        guard !Task.isCancelled, self.tool == tool, !gated || (parts.allowsCloud() && wallet == owner) else {
            throw AntseedFailure("Setup changed", detail: "Refresh after checking the wallet and privacy mode.")
        }
        return try Antseed.decode(out, as: Answer.self, anyStatus: anyStatus)
    }

    private func command(_ arguments: [String], timeout: Duration = .seconds(60)) async -> AntseedFailure? {
        guard !Task.isCancelled, parts.allowsServing() else { return AntseedFailure("Setup interrupted", detail: "Review the seller settings before retrying.") }
        guard let tool else { return AntseedFailure("Antseed missing") }
        do {
            let out = try await parts.run(tool, arguments, timeout)
            return out.status == 0 ? nil : AntseedFailure("Antseed refused", detail: Antseed.lastLine(out))
        } catch { return error }
    }

    private func loopback<Answer: Decodable>(_ path: String, as _: Answer.Type) async throws -> Answer {
        let (status, data) = try await parts.local(path, nil)
        guard status == 200 else { throw AntseedFailure("Antseed answered \(status)") }
        return try JSONDecoder().decode(Answer.self, from: data)
    }

    private func once(_ kind: String, _ work: @MainActor () async -> Void) async {
        guard busy.insert(kind).inserted else { return }
        await work(); busy.remove(kind)
    }

    private func isDue(_ kind: String, every interval: Duration) -> Bool {
        if let last = due[kind], last.duration(to: .now) < interval { return false }
        due[kind] = .now; return true
    }

    private func tail(_ role: Role) -> String { (log[role] ?? []).suffix(12).joined(separator: "\n") }
    private func save() { parts.saveProcesses(Dictionary(uniqueKeysWithValues: procs.map { ($0.key.rawValue, $0.value) })) }

    /// Syncs strict Plane-A (zero financial fields) operational health to `<support>/antseed/runtime-health.json`
    /// so Rust `cloak_antseed_health` and connected coding agents see live readiness and action-graph blockers.
    public func syncAgentRuntimeHealth() {
        guard let root = parts.agentRuntimeDirectory else { return }
        let version: String? = if case .ready(let t) = setup { t.version } else { nil }
        let chosenColonyModel = localModels.first { $0.id == colony.plan.modelID }
        var payload: [String: Any] = [
            "toolInstalled": version != nil,
            "nativeColonyReady": colony.installed,
            "buyerState": AntseedOperationalHealthDTO.runLabel(buyer),
            "sellerState": AntseedOperationalHealthDTO.runLabel(seller),
            "colonyPhase": AntseedOperationalHealthDTO.colonyLabel(colony.phase),
            "availableModelIds": models.map(\.id),
            "localModelCount": localModels.count,
            "downloadedCloakModelCount": downloadedModels.count,
            "hostOnBattery": colony.hostConditions.onBattery,
            "hostHighThermal": colony.hostConditions.thermalSeriousOrCritical,
            "colonyPlanReady": colony.plan.problem(model: chosenColonyModel) == nil,
            "externalColonyRunning": colony.externalColony.isRunning,
            "colonyFreeLimitNeeded": colony.poolIsFreePool && colony.plan.freePerHour == 0,
            "servingYieldState": "inactive",
            "activeDeviceReservation": false,
            "lastObservedAt": ISO8601DateFormatter().string(from: .now),
        ]
        if let lease = colony.activeLeaseBytes { payload["colonyMemoryLeaseBytes"] = lease }
        if let version { payload["toolVersion"] = version }
        if let peers = buyerStatus?.peerCount { payload["peerCount"] = peers }
        writeOwnerOnlyJSON(payload, to: root.appending(path: "antseed/runtime-health.json"))
    }

    private func syncAgentMarketCache(_ snapshot: AntseedMarket) {
        guard let root = parts.agentRuntimeDirectory else { return }
        let offers: [[String: Any]] = snapshot.offerings.prefix(250).map { offer in
            var row: [String: Any] = [
                "id": offer.id,
                "service": offer.service,
                "displayName": offer.serviceDisplayName ?? offer.service,
                "sellerName": offer.sellerName,
                "provider": offer.provider,
                "route": offer.route,
                "inputUsdPerMillion": offer.inputUsdPerMillion,
                "outputUsdPerMillion": offer.outputUsdPerMillion,
                "isFree": offer.isFree,
                "spareCapacity": offer.maxConcurrency > 0 && offer.currentLoad >= 0 && offer.currentLoad < offer.maxConcurrency,
                "lastSeenAtMs": offer.lastSeenAtMs,
                "categories": offer.categories,
                "protocols": offer.protocols,
            ]
            if let rep = offer.sellerOnChainReputationScore, rep.isFinite { row["reputationScore"] = rep }
            return row
        }
        let payload: [String: Any] = [
            "updatedAt": snapshot.updatedAt,
            "status": snapshot.status,
            "offers": offers,
        ]
        writeOwnerOnlyJSON(payload, to: root.appending(path: "antseed/market-cache.json"))
    }

    private func writeOwnerOnlyJSON(_ object: [String: Any], to url: URL) {
        guard JSONSerialization.isValidJSONObject(object),
              let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return }
        ColonyMemorySizing.writeOwnerOnly(data, to: url)
    }

    private subscript(role: Role) -> Run {
        get { switch role { case .buyer: buyer; case .seller: seller; case .dashboard: dashboard } }
        set { switch role { case .buyer: buyer = newValue; case .seller: seller = newValue; case .dashboard: dashboard = newValue } }
    }
}
