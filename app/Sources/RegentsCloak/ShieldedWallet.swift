#if CLOAK_SHIELDED_WALLET_DEV
import CloakChat
import CloakControl
import Darwin
import Foundation
import LocalAuthentication

enum ShieldedWalletNetwork: String, CaseIterable, Identifiable {
    case ethereum, arbitrum, polygon, sepolia, testChain

    var id: Self { self }

    var title: String {
        switch self {
        case .ethereum: "Ethereum"
        case .arbitrum: "Arbitrum"
        case .polygon: "Polygon"
        case .sepolia: "Sepolia"
        case .testChain: "Test chain"
        }
    }

    var chainId: UInt64 {
        switch self {
        case .ethereum: 1
        case .arbitrum: 42_161
        case .polygon: 137
        case .sepolia: 11_155_111
        case .testChain: 31_337
        }
    }

    var shieldedChainId: ShieldedChainId {
        switch self {
        case .ethereum: .ethereum
        case .arbitrum: .arbitrum
        case .polygon: .polygon
        case .sepolia: .sepolia
        case .testChain: .localTestchain
        }
    }

    var defaultRPCURL: String {
        switch self {
        case .ethereum: "https://ethereum-rpc.publicnode.com"
        case .arbitrum: "https://arbitrum-one-rpc.publicnode.com"
        case .polygon: "https://polygon-bor-rpc.publicnode.com"
        case .sepolia: "https://ethereum-sepolia-rpc.publicnode.com"
        case .testChain: ""
        }
    }

    /// What `open` takes for this network, with the exact set of HTTPS hosts
    /// the tunnel allowlists (default services + user-configured quorum RPCs +
    /// optional broadcaster/builder/swap/bridge hosts).
    func config(
        testChain file: URL,
        customRPCs: [String] = [],
        extraAllowedHosts: Set<String> = []
    ) throws -> ShieldedWalletNetworkConfig {
        let services: Set = [
            "rail-squid.squids.live",
            "ppoi.fdi.network",
            "raw.githubusercontent.com",
            "api.cow.fi",
            "app.across.to",
        ]
        switch self {
        case .ethereum, .arbitrum, .polygon, .sepolia:
            return try .init(
                chainID: chainId,
                defaultRPC: defaultRPCURL,
                customRPCs: customRPCs,
                services: services.union(extraAllowedHosts))
        case .testChain:
            return try .init(testChain: file, extraAllowedHosts: extraAllowedHosts)
        }
    }
}

struct ShieldedTestChainMetadata: Equatable, Sendable {
    let broadcasterURL: String?
    let broadcasterAddress: String?
    let swapURL: String?
    let aiFundURL: String?
    let aiEscrow: String?
}

struct ShieldedWalletNetworkConfig {
    /// The `network` value of `open`.
    let json: Data
    let hosts: Set<String>
    /// Loopback TCP ports on `127.0.0.1` reachable directly on the local test chain
    /// (Anvil RPC + optional local test broadcaster).
    let localPorts: [UInt16]
    let rpcCount: Int
    let testChainMetadata: ShieldedTestChainMetadata?

    init(
        chainID: UInt64,
        defaultRPC: String,
        customRPCs: [String],
        services: Set<String>
    ) throws {
        let validCustom = Self.validatedHTTPSRPCs(customRPCs)
        let allRPCs = validCustom.isEmpty ? [defaultRPC] : validCustom
        let primary = allRPCs[0]
        let extras = Array(allRPCs.dropFirst())

        var fields: [(key: String, value: Data)] = [
            ("chainID", try ShieldedWalletJSON.value(chainID)),
            ("rpc", try ShieldedWalletJSON.value(primary)),
        ]
        if !extras.isEmpty {
            fields.append(("rpcs", try ShieldedWalletJSON.value(extras)))
        }
        json = ShieldedWalletJSON.object(fields)

        var allowed = services
        for rpc in allRPCs {
            if let host = URLComponents(string: rpc)?.host?.lowercased(), !host.isEmpty {
                allowed.insert(host)
            }
        }
        hosts = allowed
        localPorts = []
        rpcCount = allRPCs.count
        testChainMetadata = nil
    }

    /// Reads the file the test chain writes once it is ready. Its own bytes
    /// go to the engine as `testChain`, on one line.
    init(testChain file: URL, extraAllowedHosts: Set<String> = []) throws {
        struct TestChain: Decodable {
            let chainID: UInt64
            let rpc: String
            let instance: String
            let broadcasterUrl: String?
            let broadcasterAddress: String?
            let swapUrl: String?
            let aiFundUrl: String?
            let aiEscrow: String?
        }
        let data: Data
        do {
            data = try Data(contentsOf: file)
        } catch let error as CocoaError where error.code == .fileReadNoSuchFile {
            throw ShieldedWalletProblem.noTestChain
        } catch {
            throw ShieldedWalletProblem.testChainUnreadable
        }
        guard let chain = try? JSONDecoder().decode(TestChain.self, from: data),
              let rpc = URLComponents(string: chain.rpc), rpc.scheme == "http", rpc.host == "127.0.0.1",
              let port = rpc.port.flatMap({ UInt16(exactly: $0) }) else {
            throw ShieldedWalletProblem.testChainUnreadable
        }
        var ports = [port]
        for localURL in [chain.broadcasterUrl, chain.swapUrl, chain.aiFundUrl].compactMap({ $0 }) {
            if let comps = URLComponents(string: localURL),
               comps.scheme == "http",
               comps.host == "127.0.0.1",
               let localPort = comps.port.flatMap({ UInt16(exactly: $0) }),
               !ports.contains(localPort)
            {
                ports.append(localPort)
            }
        }
        json = ShieldedWalletJSON.object([
            ("chainID", try ShieldedWalletJSON.value(chain.chainID)),
            ("rpc", try ShieldedWalletJSON.value(chain.rpc)),
            ("testChain", Data(data.map { $0 == 0x0A || $0 == 0x0D ? 0x20 : $0 })),
        ])
        hosts = Set(["raw.githubusercontent.com"]).union(extraAllowedHosts)
        localPorts = ports
        rpcCount = 1
        testChainMetadata = ShieldedTestChainMetadata(
            broadcasterURL: chain.broadcasterUrl,
            broadcasterAddress: chain.broadcasterAddress,
            swapURL: chain.swapUrl,
            aiFundURL: chain.aiFundUrl,
            aiEscrow: chain.aiEscrow)
    }

    /// Filters user-entered RPC strings to valid deduplicated `https://` URLs.
    static func validatedHTTPSRPCs(_ entries: [String]) -> [String] {
        var result: [String] = []
        for raw in entries {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty,
                  let comps = URLComponents(string: trimmed),
                  comps.scheme?.lowercased() == "https",
                  let host = comps.host, !host.isEmpty,
                  !result.contains(trimmed)
            else { continue }
            result.append(trimmed)
        }
        return result
    }
}

/// The Shielded Wallet: its Keychain secret, its Tor-routed sandboxed engine,
/// and what the window shows. Opening the window opens the saved wallet and
/// shows its last saved snapshot without the network; nothing syncs until the
/// person asks, except that a confirmed deposit, send or withdrawal brings a
/// fresh snapshot. Closing the window ends the engine, tears down Tor, and
/// wipes any Cloak-owned clipboard copy.
@MainActor
@Observable
final class ShieldedWallet {
    static let shared = ShieldedWallet()

    enum Phase {
        case closed
        case noWallet
        /// The test chain is chosen but isn't running.
        case needsTestChain
        case opening
        case ready(ShieldedWalletOpened)
        case failed(String)
    }

    enum TorPosture: Equatable {
        case offline
        case bootstrapping
        case connected
        case directClearnet
        case failed(String)
    }

    /// The control a problem shows beside.
    enum Place {
        case sync, testFunds, testChain, recoveryPhrase, forget, artifacts
    }

    struct Problem {
        let place: Place
        let message: String
    }

    private(set) var phase = Phase.closed
    private(set) var snapshot: ShieldedWalletSnapshot?
    /// Cached Phase 2 read-model snapshots (pool buckets, notes/UTXOs, encrypted activity).
    private(set) var poolSnapshot: PoolAnonymitySnapshot?
    private(set) var notesSnapshot: ShieldedNotesSnapshot?
    private(set) var activitySnapshot: ShieldedActivitySnapshot?
    /// Live one-time Private AI ephemeral vaults, custody posture, and latest privacy audit.
    private(set) var ephemeralVaults: [EphemeralVaultStatus] = []
    private(set) var latestAudit: PrivacyAuditReport?
    private(set) var custodyMetadata: HardwareCustodyMetadata?
    /// Shared session ledger enforcing single-use quotes and zero ephemeral-address reuse
    /// on the client side in lockstep with the engine's persisted `.state2` records.
    @ObservationIgnored let phase3Ledger = ConsumedSwapQuoteLedger()
    /// When this wallet's state on this network was last saved; none before
    /// its first sync here.
    private(set) var savedAt: Date?
    private(set) var syncs = 0
    private(set) var syncProgress: ShieldedWalletSyncProgress?
    private(set) var faucets = 0
    private(set) var prewarming = false
    private(set) var artifactProgress: ShieldedArtifactProgress?
    private(set) var artifactStatus: ShieldedArtifactStatus?
    private(set) var torPosture: TorPosture = .offline
    private(set) var testChainMetadata: ShieldedTestChainMetadata?
    private(set) var problem: Problem?
    private(set) var startingTestChain = false
    /// Counts the window's closings, so each opening starts with fresh screens.
    private(set) var visit = 0

    @ObservationIgnored private var showing = false
    @ObservationIgnored private var session: Task<ShieldedWalletEngine, any Error>?
    @ObservationIgnored private var live: ShieldedWalletEngine?
    @ObservationIgnored private var tor: ShieldedWalletTor?
    @ObservationIgnored private var torStartTask: Task<ShieldedWalletTor, any Error>?
    @ObservationIgnored private var testChain: Process?
    /// Kept for Cloak's life: the test chain stops when this closes.
    @ObservationIgnored private var testChainInput: FileHandle?
    @ObservationIgnored private var watcher: (any DispatchSourceFileSystemObject)?
    @ObservationIgnored private var testChainBytes: Data?

    private let folder = Places.support.appending(path: "Shielded Wallet")
    private var torDataDirectory: URL { folder.appending(path: "tor") }
    private var testChainFile: URL { folder.appending(path: "test-chain.json") }

    private static let networkKey = "shieldedWalletNetwork"
    private static let directOptInKey = "shieldedWalletAllowDirectWithoutTor"
    private static let requirePrewarmedKey = "shieldedWalletRequirePrewarmedArtifacts"
    private static let customRPCsPrefix = "shieldedWalletCustomRPCs."
    private static let broadcasterURLKey = "shieldedWalletBroadcasterURL"
    private static let broadcasterAddressKey = "shieldedWalletBroadcasterAddress"
    private static let fallbackBroadcastersKey = "shieldedWalletFallbackBroadcasters"
    private static let relayAdapt7702ContractKey = "shieldedWalletRelayAdapt7702Contract"
    private static let relayAdapt7702BuilderKey = "shieldedWalletRelayAdapt7702BuilderRPC"

    private init() {}

    var network: ShieldedWalletNetwork {
        get {
            access(keyPath: \.network)
            return UserDefaults.standard.string(forKey: Self.networkKey).flatMap(ShieldedWalletNetwork.init(rawValue:))
                ?? .ethereum
        }
        set {
            withMutation(keyPath: \.network) {
                UserDefaults.standard.set(newValue.rawValue, forKey: Self.networkKey)
            }
            reopen()
        }
    }

    /// Explicit degraded clearnet opt-in (honored ONLY under `All modes`;
    /// ignored under `Anon only`, where Tor stays locked ON).
    var allowDirectWithoutTor: Bool {
        get {
            access(keyPath: \.allowDirectWithoutTor)
            return UserDefaults.standard.bool(forKey: Self.directOptInKey)
        }
        set {
            withMutation(keyPath: \.allowDirectWithoutTor) {
                UserDefaults.standard.set(newValue, forKey: Self.directOptInKey)
            }
            if transportDecision != .torRequired {
                stopTor()
            }
            endSession()
            reopen()
        }
    }

    var requirePrewarmedArtifacts: Bool {
        get {
            access(keyPath: \.requirePrewarmedArtifacts)
            return UserDefaults.standard.bool(forKey: Self.requirePrewarmedKey)
        }
        set {
            withMutation(keyPath: \.requirePrewarmedArtifacts) {
                UserDefaults.standard.set(newValue, forKey: Self.requirePrewarmedKey)
            }
            endSession()
            reopen()
        }
    }

    /// User-configured HTTPS RPC endpoints for the selected network (one per line).
    /// When `>= 2` endpoints are configured, the engine requires quorum agreement
    /// across at least 2 independent RPCs for critical chain reads.
    var customRPCsText: String {
        get {
            access(keyPath: \.customRPCsText)
            return UserDefaults.standard.string(forKey: Self.customRPCsPrefix + network.rawValue) ?? ""
        }
        set {
            withMutation(keyPath: \.customRPCsText) {
                UserDefaults.standard.set(newValue, forKey: Self.customRPCsPrefix + network.rawValue)
            }
            endSession()
            reopen()
        }
    }

    var configuredCustomRPCs: [String] {
        let lines = customRPCsText
            .components(separatedBy: CharacterSet.newlines.union(CharacterSet(charactersIn: ",")))
        return ShieldedWalletNetworkConfig.validatedHTTPSRPCs(lines)
    }

    /// Pinned Public Broadcaster endpoint & 0zk fee address (HTTPS on Ethereum/Sepolia;
    /// auto-populated from `test-chain.json` on Test chain).
    var configuredBroadcasterURL: String {
        get {
            access(keyPath: \.configuredBroadcasterURL)
            if network == .testChain, let local = testChainMetadata?.broadcasterURL {
                return local
            }
            return UserDefaults.standard.string(forKey: Self.broadcasterURLKey) ?? ""
        }
        set {
            withMutation(keyPath: \.configuredBroadcasterURL) {
                UserDefaults.standard.set(newValue, forKey: Self.broadcasterURLKey)
            }
            endSession()
        }
    }

    var configuredBroadcasterAddress: String {
        get {
            access(keyPath: \.configuredBroadcasterAddress)
            if network == .testChain, let local = testChainMetadata?.broadcasterAddress {
                return local
            }
            return UserDefaults.standard.string(forKey: Self.broadcasterAddressKey) ?? ""
        }
        set {
            withMutation(keyPath: \.configuredBroadcasterAddress) {
                UserDefaults.standard.set(newValue, forKey: Self.broadcasterAddressKey)
            }
        }
    }

    /// Optional fallback broadcasters for automatic shared-nullifier failover,
    /// formatted one per line as `https://broadcaster.example/submit | 0zk...`.
    var configuredFallbackBroadcastersText: String {
        get {
            access(keyPath: \.configuredFallbackBroadcastersText)
            return UserDefaults.standard.string(forKey: Self.fallbackBroadcastersKey) ?? ""
        }
        set {
            withMutation(keyPath: \.configuredFallbackBroadcastersText) {
                UserDefaults.standard.set(newValue, forKey: Self.fallbackBroadcastersKey)
            }
            endSession()
        }
    }

    var configuredFallbackBroadcasters: [ShieldedBroadcasterFallback] {
        var result: [ShieldedBroadcasterFallback] = []
        for rawLine in configuredFallbackBroadcastersText.components(separatedBy: .newlines) {
            let line = rawLine.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !line.isEmpty else { continue }
            let parts = line.split(separator: "|", maxSplits: 1).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            guard parts.count == 2,
                  !parts[0].isEmpty,
                  parts[1].hasPrefix("0zk"),
                  let comps = URLComponents(string: parts[0]),
                  let scheme = comps.scheme?.lowercased(),
                  scheme == "https" || (network == .testChain && scheme == "http" && comps.host == "127.0.0.1")
            else { continue }
            result.append(ShieldedBroadcasterFallback(url: parts[0], railgunAddress: parts[1]))
        }
        return result
    }

    var configured7702Contract: String {
        get {
            access(keyPath: \.configured7702Contract)
            return UserDefaults.standard.string(forKey: Self.relayAdapt7702ContractKey) ?? ""
        }
        set {
            withMutation(keyPath: \.configured7702Contract) {
                UserDefaults.standard.set(newValue, forKey: Self.relayAdapt7702ContractKey)
            }
        }
    }

    var configured7702BuilderRPC: String {
        get {
            access(keyPath: \.configured7702BuilderRPC)
            return UserDefaults.standard.string(forKey: Self.relayAdapt7702BuilderKey) ?? ""
        }
        set {
            withMutation(keyPath: \.configured7702BuilderRPC) {
                UserDefaults.standard.set(newValue, forKey: Self.relayAdapt7702BuilderKey)
            }
            endSession()
        }
    }

    /// Atomically updates all Privacy & Nodes settings and restarts the engine at most ONCE
    /// (preventing concurrent subprocess races when saving multiple fields together).
    func updatePrivacyNodes(
        customRPCs: String,
        broadcasterURL: String?,
        broadcasterAddress: String?,
        fallbackBroadcasters: String,
        contract7702: String,
        builderRPC: String
    ) {
        withMutation(keyPath: \.customRPCsText) {
            UserDefaults.standard.set(customRPCs, forKey: Self.customRPCsPrefix + network.rawValue)
        }
        if let broadcasterURL {
            withMutation(keyPath: \.configuredBroadcasterURL) {
                UserDefaults.standard.set(broadcasterURL, forKey: Self.broadcasterURLKey)
            }
        }
        if let broadcasterAddress {
            withMutation(keyPath: \.configuredBroadcasterAddress) {
                UserDefaults.standard.set(broadcasterAddress, forKey: Self.broadcasterAddressKey)
            }
        }
        withMutation(keyPath: \.configuredFallbackBroadcastersText) {
            UserDefaults.standard.set(fallbackBroadcasters, forKey: Self.fallbackBroadcastersKey)
        }
        withMutation(keyPath: \.configured7702Contract) {
            UserDefaults.standard.set(contract7702, forKey: Self.relayAdapt7702ContractKey)
        }
        withMutation(keyPath: \.configured7702BuilderRPC) {
            UserDefaults.standard.set(builderRPC, forKey: Self.relayAdapt7702BuilderKey)
        }
        endSession()
        reopen()
    }

    var securityProfile: SecurityProfile {
        AppSettings.standard.securityProfile
    }

    var transportDecision: ShieldedWalletTransportDecision {
        ShieldedWalletTransportPolicy.decide(
            profile: securityProfile,
            allowDirectWithoutTor: allowDirectWithoutTor)
    }

    /// True whenever the active SecurityProfile permits network access
    /// (`Anon only` over mandatory Tor, or `All modes` over default Tor / opt-in direct).
    var online: Bool { transportDecision != .offline }

    /// True when `Anon only` locks Tor ON and hides/disables clearnet opt-in.
    var isTorLocked: Bool { securityProfile == .anonCloud }

    var phase2TransportPosture: ShieldedTransportPosture {
        switch transportDecision {
        case .torRequired: .tor
        case .directClearnetOptIn: .directClearnet
        case .offline: ShieldedTransportPosture(viaTor: true, label: "Offline (Local only)")
        }
    }

    var liveDataSource: ShieldedWalletLiveDataSource {
        ShieldedWalletLiveDataSource(wallet: self)
    }

    /// The window opened.
    func open() {
        guard !showing else { return }
        showing = true
        reopen()
    }

    /// The window closed.
    func close() {
        showing = false
        ShieldedWalletClipboard.shared.clearNowIfOwned()
        stopEngine()
        stopTor()
        stopWatching()
        phase = .closed
        snapshot = nil
        poolSnapshot = nil
        notesSnapshot = nil
        activitySnapshot = nil
        ephemeralVaults = []
        latestAudit = nil
        custodyMetadata = ShieldedWalletVault.custodyMetadata()
        savedAt = nil
        artifactStatus = nil
        artifactProgress = nil
        problem = nil
        visit += 1
    }

    /// Stops the window session, Tor, and any local test chain before the app quits
    /// so `test-chain.json` and `anvil` are removed cleanly before exit.
    func stopForQuit() {
        close()
        startingTestChain = false
        guard let process = testChain else { return }
        testChain = nil
        try? testChainInput?.close()
        testChainInput = nil
        if process.isRunning {
            let deadline = Date.now.addingTimeInterval(2)
            while process.isRunning, Date.now < deadline {
                Thread.sleep(forTimeInterval: 0.05)
            }
            if process.isRunning {
                process.terminate()
                process.waitUntilExit()
            }
        }
    }

    /// Ends the engine and its tunnel, for Cancel and for a change of
    /// security profile. The next request starts a new engine, so the new
    /// profile applies at once; a wallet still opening opens again under it.
    func endSession() {
        ShieldedWalletClipboard.shared.clearNowIfOwned()
        stopEngine()
        if transportDecision != .torRequired {
            stopTor()
        }
        if case .opening = phase { reopen() }
    }

    /// A new recovery phrase from an engine that opens no wallet.
    func newPhrase() async throws -> String {
        let engine = try await ShieldedWalletEngine.start(network: nil, allowArtifactLoopback: false)
        defer { engine.end() }
        return try await engine.phrase()
    }

    func create(phrase: String) throws {
        var secret = try ShieldedWalletJSON.value(ShieldedWalletSecret.phrase(phrase))
        defer { Places.zeroize(&secret) }
        try ShieldedWalletVault.add(secret)
        reopen()
    }

    /// Saves a phrase or viewing key once an engine has opened a wallet with
    /// it, so a secret the engine refuses is never saved.
    func add(_ secret: ShieldedWalletSecret) async throws {
        var data = try ShieldedWalletJSON.value(secret)
        defer { Places.zeroize(&data) }
        let config = try activeNetworkConfig()
        let folder = try preparedFolder()
        let engine = try await ShieldedWalletEngine.start(network: nil, allowArtifactLoopback: true)
        defer { engine.end() }
        _ = try await engine.open(secret: data, network: config.json, stateDirectory: folder)
        try ShieldedWalletVault.add(data)
        reopen()
    }

    func sync() {
        guard online else {
            show(ShieldedWalletProblem.offline, at: .sync)
            return
        }
        syncs += 1
        problem = nil
        Task {
            defer {
                syncs -= 1
                if syncs == 0 { syncProgress = nil }
            }
            do {
                let fresh = try await engine().sync { self.syncProgress = $0 }
                apply(fresh, justSaved: true)
                await refreshPhase2ReadModelsQuietly()
            } catch {
                show(error, at: .sync)
            }
        }
    }

    /// Downloads and SHA-256-verifies the core RAILGUN + POI `.br` circuit
    /// artifacts into owner-only local storage (`0o700`/`0o600`) so future
    /// proving leaks zero artifact-shape metadata to GitHub.
    func prewarmArtifacts() {
        guard online else {
            show(ShieldedWalletProblem.offline, at: .artifacts)
            return
        }
        guard !prewarming else { return }
        prewarming = true
        artifactProgress = nil
        problem = nil
        Task {
            defer {
                prewarming = false
                artifactProgress = nil
            }
            do {
                artifactStatus = try await engine().prewarm { self.artifactProgress = $0 }
            } catch {
                show(error, at: .artifacts)
            }
        }
    }

    func addTestFunds() {
        guard online else {
            show(ShieldedWalletProblem.offline, at: .testFunds)
            return
        }
        faucets += 1
        problem = nil
        Task {
            defer { faucets -= 1 }
            do {
                let fresh = try await engine().faucet()
                apply(fresh, justSaved: true)
            } catch {
                show(error, at: .testFunds)
            }
        }
    }

    func quote(
        _ action: ShieldedWalletAction,
        broadcast: ShieldedBroadcastOptions = .selfEoa
    ) async throws -> ShieldedQuote {
        guard online else { throw ShieldedWalletProblem.offline }
        return try await engine().quote(action, broadcast: broadcast)
    }

    /// Confirms owner identity via Touch ID / macOS password before private
    /// sends or unshields/withdrawals, then broadcasts the reviewed quote.
    func send(
        _ quote: ShieldedQuote,
        progress: @escaping (ShieldedWalletSendStep) -> Void
    ) async throws -> [String] {
        guard online else { throw ShieldedWalletProblem.offline }
        let kind = quote.terms.action.kind
        if kind == .send || kind == .withdraw {
            try await authenticateOwner(
                reason: kind == .send
                    ? "approve this private Shielded Wallet send"
                    : "approve this Shielded Wallet withdrawal")
        }
        let sent = try await engine().send(quote, progress: progress)
        apply(sent.snapshot, justSaved: true)
        await refreshPhase2ReadModelsQuietly()
        return sent.transactions
    }

    // MARK: - Phase 2 Read Models & Phase 3 Private Swaps / Private AI Funding

    func loadPoolStats() async throws -> PoolAnonymitySnapshot {
        let stats = try await engine().poolStats()
        poolSnapshot = stats
        return stats
    }

    func loadNotesAndUTXOs() async throws -> ShieldedNotesSnapshot {
        let notes = try await engine().notesAndUTXOs()
        notesSnapshot = notes
        return notes
    }

    func loadActivityHistory() async throws -> ShieldedActivitySnapshot {
        let activity = try await engine().activityHistory()
        activitySnapshot = activity
        return activity
    }

    func refreshPhase2ReadModelsQuietly() async {
        guard case .ready = phase else { return }
        if let stats = try? await engine().poolStats() {
            poolSnapshot = stats
        }
        if let notes = try? await engine().notesAndUTXOs() {
            notesSnapshot = notes
        }
        if let activity = try? await engine().activityHistory() {
            activitySnapshot = activity
        }
    }

    func loadSupportedChains() async throws -> SupportedChainsResponse {
        try await engine().supportedChains()
    }

    func requestPrivateSwapQuote(_ request: PrivateSwapQuoteRequest) async throws -> PrivateSwapQuote {
        guard online else { throw ShieldedWalletProblem.offline }
        return try await engine().privateSwapQuote(request)
    }

    func executePrivateSwap(_ request: PrivateSwapExecuteRequest) async throws -> PrivateSwapExecuteResponse {
        guard online else { throw ShieldedWalletProblem.offline }
        try await authenticateOwner(reason: "confirm this private swap from your Shielded Wallet")
        let response = try await engine().privateSwapExecute(request)
        do {
            let fresh = try await engine().sync(progress: { _ in })
            apply(fresh, justSaved: true)
        } catch {
            show(error, at: .sync)
        }
        await refreshPhase2ReadModelsQuietly()
        return response
    }

    func requestPrivateAIFundingQuote(_ request: PrivateAIFundingQuoteRequest) async throws -> PrivateAIFundingQuote {
        guard online else { throw ShieldedWalletProblem.offline }
        return try await engine().privateAIFundQuote(request)
    }

    func executePrivateAIFunding(_ request: PrivateAIFundingExecuteRequest) async throws -> PrivateAIFundingExecuteResponse {
        guard online else { throw ShieldedWalletProblem.offline }
        try await authenticateOwner(reason: "confirm 1-click Private AI funding from your Shielded Wallet")
        let response = try await engine().privateAIFundExecute(request)
        do {
            let fresh = try await engine().sync(progress: { _ in })
            apply(fresh, justSaved: true)
        } catch {
            show(error, at: .sync)
        }
        await refreshPhase2ReadModelsQuietly()
        _ = try? await loadEphemeralVaults()
        return response
    }

    func loadEphemeralVaults() async throws -> [EphemeralVaultStatus] {
        let resp = try await engine().ephemeralVaults()
        ephemeralVaults = resp.vaults
        return resp.vaults
    }

    func sweepEphemeralVault(addressIndex: UInt32) async throws -> SweepEphemeralResponse {
        guard online else { throw ShieldedWalletProblem.offline }
        try await authenticateOwner(
            reason: "sweep leftover funds from one-time ephemeral vault #\(addressIndex) back into your shielded pool"
        )
        let response = try await engine().sweepEphemeral(addressIndex: addressIndex)
        do {
            let fresh = try await engine().sync(progress: { _ in })
            apply(fresh, justSaved: true)
        } catch {
            show(error, at: .sync)
        }
        await refreshPhase2ReadModelsQuietly()
        _ = try? await loadEphemeralVaults()
        return response
    }

    func runPrivacyAudit() async throws -> PrivacyAuditReport {
        let report = try await engine().privacyAudit()
        latestAudit = report
        return report
    }

    func runLeanPcsWhirClaim(numVariables: UInt8 = 15) async throws -> LeanPcsWhirResponse {
        try await engine().leanPcsProveWhirClaim(numVariables: numVariables)
    }

    /// Queries the sandboxed engine for the canonical hardware-custody policy & challenge
    /// without requiring an already-open wallet.
    func queryHardwareDevices(accountIndex: UInt32 = 0) async throws -> HardwareDevicesResponse {
        let eng = try await ShieldedWalletEngine.start(network: nil, allowArtifactLoopback: false)
        defer { eng.end() }
        return try await eng.hardwareDevices(accountIndex: accountIndex)
    }

    /// Verifies a USB Ledger/Trezor signature inside the sandboxed engine, derives the
    /// deterministic RAILGUN `0zk` wallet, wraps it with Secure Enclave / Touch ID Keychain
    /// protection, zeroizes temporary buffers, and opens the wallet.
    func deriveAndSaveHardwareWallet(_ req: HardwareDeriveWalletRequest) async throws {
        let eng = try await ShieldedWalletEngine.start(network: nil, allowArtifactLoopback: false)
        defer { eng.end() }
        let derived = try await eng.hardwareDeriveWallet(req)
        var secret = try ShieldedWalletJSON.value(ShieldedWalletSecret.phrase(derived.phrase))
        defer { Places.zeroize(&secret) }
        let meta = HardwareCustodyMetadata(
            custodyModel: derived.custodyModel,
            vendor: derived.vendor,
            model: derived.model,
            transport: derived.transport,
            firmwareVersion: derived.firmwareVersion,
            appVersion: derived.appVersion,
            accountIndex: derived.accountIndex,
            derivationPath: derived.derivationPath,
            deviceAddress: derived.deviceAddress,
            secureEnclaveWrapped: false
        )
        try ShieldedWalletVault.addHardwareDerived(secret, metadata: meta)
        custodyMetadata = ShieldedWalletVault.custodyMetadata() ?? meta
        reopen()
    }

    /// Returns a verified default provider deposit address for automatic 2-hop AI activation
    /// when known (local testchain `aiEscrow`, Cloak's active Boundless/Tempo wallet, or Venice wallet).
    func suggestedAIDestinationAddress(for target: PrivateAIFundingTarget) async -> String? {
        if network == .testChain, let escrow = testChainMetadata?.aiEscrow, !escrow.isEmpty {
            return escrow
        }
        guard !Places.isWalletPreview else { return nil }
        let candidate: String? = switch target {
        case .boundlessTempoUsdce:
            try? await WalletKeychain.address()
        case .veniceBaseUsdc:
            try? await VeniceWalletKeychain.address()
        case .zkapiEth:
            nil
        }
        guard let candidate, case .valid(let checksummed) = ShieldedEIP55.validate(candidate) else {
            return nil
        }
        return checksummed
    }

    /// The recovery phrase, after the Mac's own owner check; none when the
    /// person cancels the check, or with a problem beside the button.
    func recoveryPhrase() async -> String? {
        problem = nil
        do {
            try await authenticateOwner(reason: "show the wallet’s recovery phrase")
            guard var data = try ShieldedWalletVault.read() else { throw ShieldedWalletProblem.noWallet }
            defer { Places.zeroize(&data) }
            guard case .phrase(let phrase) = try JSONDecoder().decode(ShieldedWalletSecret.self, from: data) else {
                throw ShieldedWalletProblem.noPhrase
            }
            return phrase
        } catch let problem as ShieldedWalletProblem where problem.message == ShieldedWalletProblem.authenticationCancelled.message {
            return nil
        } catch {
            show(error, at: .recoveryPhrase)
            return nil
        }
    }

    private func authenticateOwner(reason: String) async throws {
        let context = LAContext()
        do {
            let ok = try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)
            guard ok else { throw ShieldedWalletProblem.authenticationCancelled }
        } catch let error as LAError where [.userCancel, .appCancel, .systemCancel].contains(error.code) {
            throw ShieldedWalletProblem.authenticationCancelled
        }
    }

    /// Deletes this wallet's saved state (v1 `.state` and opaque v2 `.state2`),
    /// then its secret. Saved state is only a record of the chain a sync rebuilds,
    /// so it goes first.
    func forget() {
        ShieldedWalletClipboard.shared.clearNowIfOwned()
        stopEngine()
        problem = nil
        do {
            for file in try FileManager.default.contentsOfDirectory(at: preparedFolder(), includingPropertiesForKeys: nil)
            where file.pathExtension == "state" || file.pathExtension == "state2" {
                try FileManager.default.removeItem(at: file)
            }
        } catch {
            show(ShieldedWalletProblem.cleanup, at: .forget)
            return
        }
        do {
            try ShieldedWalletVault.delete()
        } catch {
            show(error, at: .forget)
            return
        }
        reopen()
    }

    /// Runs the test chain unsandboxed. Its input stays open for Cloak's
    /// life, so the chain stops when Cloak does; the window sees its file
    /// appear once it is ready.
    func startTestChain() {
        problem = nil
        do {
            let input = Pipe()
            let process = Process()
            process.executableURL = Bundle.main.bundleURL.appending(path: "Contents/Helpers/cloak-wallet-testchain")
            process.arguments = ["--file", try preparedFolder().appending(path: "test-chain.json").path]
            process.standardInput = input.fileHandleForReading
            process.standardOutput = FileHandle.nullDevice
            process.standardError = FileHandle.nullDevice
            process.terminationHandler = { ended in
                let id = ended.processIdentifier
                Task { @MainActor in ShieldedWallet.shared.testChainStopped(id) }
            }
            try process.run()
            try input.fileHandleForReading.close()
            testChain = process
            testChainInput = input.fileHandleForWriting
            startingTestChain = true
        } catch {
            show(ShieldedWalletProblem.testChainStart, at: .testChain)
        }
    }

    /// What to say about a failure: the engine's own sentence, Cloak's own,
    /// or nothing for a cancel.
    static func message(for error: any Error) -> String? {
        switch error {
        case is CancellationError: nil
        case let failure as ShieldedWalletFailure: failure.message
        case let problem as ShieldedWalletProblem: problem.message
        default: "Cloak couldn’t finish that. Try again."
        }
    }

    /// Ends any engine and opens the saved wallet on the chosen network.
    func reopen() {
        guard showing else { return }
        stopEngine()
        snapshot = nil
        poolSnapshot = nil
        notesSnapshot = nil
        activitySnapshot = nil
        ephemeralVaults = []
        latestAudit = nil
        custodyMetadata = ShieldedWalletVault.custodyMetadata()
        savedAt = nil
        artifactStatus = nil
        testChainMetadata = nil
        problem = nil
        do {
            if network == .testChain {
                try watchFolder()
                guard FileManager.default.fileExists(atPath: testChainFile.path) else {
                    phase = .needsTestChain
                    return
                }
            } else {
                stopWatching()
            }
            guard try ShieldedWalletVault.exists() else {
                phase = .noWallet
                return
            }
        } catch {
            phase = .failed(error.message)
            return
        }
        phase = .opening
        let opening = startSession()
        Task {
            do {
                _ = try await opening.value
            } catch {
                // A newer opening has taken over, or this one was cancelled.
                guard session == opening, let message = Self.message(for: error) else { return }
                session = nil
                phase = .failed(message)
            }
        }
    }

    /// The running engine, or a new one with the wallet opened again: after
    /// a cancel, a crash, or a change of network or security profile.
    private func engine() async throws -> ShieldedWalletEngine {
        if let live, !live.isRunning { stopEngine() }
        let current = session ?? startSession()
        do {
            return try await current.value
        } catch {
            if session == current { session = nil }
            throw error
        }
    }

    private func stopEngine() {
        session?.cancel()
        session = nil
        live?.end()
        live = nil
    }

    private func stopTor() {
        torStartTask?.cancel()
        torStartTask = nil
        tor?.stop()
        tor = nil
        if !online {
            torPosture = .offline
        } else if transportDecision == .directClearnetOptIn {
            torPosture = .directClearnet
        }
    }

    private func ensureTor() async throws -> ShieldedWalletTor {
        if let existing = tor, existing.isRunning {
            torPosture = .connected
            return existing
        }
        if let inFlight = torStartTask {
            return try await inFlight.value
        }
        torPosture = .bootstrapping
        let dataDir = torDataDirectory
        let executable = ShieldedWalletTor.bundledExecutable
        let task = Task {
            try await ShieldedWalletTor.start(executable: executable, dataDirectory: dataDir)
        }
        torStartTask = task
        do {
            let started = try await task.value
            torStartTask = nil
            tor = started
            torPosture = .connected
            return started
        } catch {
            torStartTask = nil
            if let message = Self.message(for: error) {
                torPosture = .failed(message)
            }
            throw error
        }
    }

    private func startSession() -> Task<ShieldedWalletEngine, any Error> {
        let task = Task { try await launch() }
        session = task
        return task
    }

    private func extraAllowedHTTPSHosts() -> Set<String> {
        var hosts: Set<String> = []
        let candidates = [configuredBroadcasterURL, configured7702BuilderRPC]
            + configuredFallbackBroadcasters.map(\.url)
        for candidate in candidates {
            if let comps = URLComponents(string: candidate.trimmingCharacters(in: .whitespacesAndNewlines)),
               comps.scheme?.lowercased() == "https",
               let host = comps.host?.lowercased(), !host.isEmpty
            {
                hosts.insert(host)
            }
        }
        return hosts
    }

    private func activeNetworkConfig() throws -> ShieldedWalletNetworkConfig {
        try network.config(
            testChain: testChainFile,
            customRPCs: configuredCustomRPCs,
            extraAllowedHosts: extraAllowedHTTPSHosts())
    }

    private func launch() async throws -> ShieldedWalletEngine {
        let config = try activeNetworkConfig()
        testChainMetadata = config.testChainMetadata
        let folder = try preparedFolder()
        guard var secret = try ShieldedWalletVault.read() else { throw ShieldedWalletProblem.noWallet }
        defer { Places.zeroize(&secret) }

        let decision = transportDecision
        let engineNetwork: ShieldedWalletNetworkConfig?
        let engineTransport: ShieldedWalletTransport?

        switch decision {
        case .offline:
            torPosture = .offline
            engineNetwork = nil
            engineTransport = nil
        case .directClearnetOptIn:
            torPosture = .directClearnet
            engineNetwork = config
            engineTransport = .directClearnet
        case .torRequired:
            let runningTor = try await ensureTor()
            engineNetwork = config
            engineTransport = .tor(socketPath: runningTor.socketPath)
        }

        // Bail before spawning a subprocess if a newer reopen/close cancelled this task while Tor started.
        try Task.checkCancellation()

        let engine = try await ShieldedWalletEngine.start(
            network: engineNetwork,
            transport: engineTransport,
            allowArtifactLoopback: true)
        do {
            let opened = try await engine.open(
                secret: secret,
                network: config.json,
                stateDirectory: folder,
                requirePrewarmedArtifacts: requirePrewarmedArtifacts)
            try Task.checkCancellation()
            live = engine
            artifactStatus = opened.artifacts
            phase = .ready(opened)
            apply(opened.snapshot, justSaved: false)
            return engine
        } catch {
            engine.end()
            throw error
        }
    }

    private func apply(_ snapshot: ShieldedWalletSnapshot?, justSaved: Bool) {
        self.snapshot = snapshot
        if justSaved {
            savedAt = Date()
        } else if snapshot != nil {
            savedAt = latestStateModificationDate()
        } else {
            savedAt = nil
        }
    }

    private func latestStateModificationDate() -> Date? {
        guard let entries = try? FileManager.default.contentsOfDirectory(
            at: folder,
            includingPropertiesForKeys: [.contentModificationDateKey])
        else { return nil }
        let isTest = network == .testChain
        var newest: Date?
        for file in entries where file.pathExtension == "state2" || file.pathExtension == "state" {
            if isTest && file.pathExtension == "state2" && !file.lastPathComponent.hasPrefix("tc-") {
                continue
            }
            if !isTest && file.lastPathComponent.hasPrefix("tc-") {
                continue
            }
            if let date = (try? FileManager.default.attributesOfItem(atPath: file.path)[.modificationDate]) as? Date {
                if newest == nil || date > newest! {
                    newest = date
                }
            }
        }
        return newest
    }

    private func show(_ error: any Error, at place: Place) {
        guard let message = Self.message(for: error) else { return }
        problem = Problem(place: place, message: message)
    }

    /// The wallet's owner-only folder: the engine's saved state, Tor state,
    /// SHA-256-verified circuit artifacts, and the test chain's file.
    private func preparedFolder() throws(ShieldedWalletProblem) -> URL {
        do {
            try Places.makeOwnerOnly(folder)
        } catch {
            throw .folder
        }
        return folder
    }

    /// Watches the folder while the test chain is chosen: the chain's file
    /// appears once it is ready, changes when it restarts, and goes when it stops.
    private func watchFolder() throws(ShieldedWalletProblem) {
        guard watcher == nil else { return }
        let descriptor = Darwin.open(try preparedFolder().path, O_EVTONLY)
        guard descriptor >= 0 else { throw .folder }
        let source = DispatchSource.makeFileSystemObjectSource(fileDescriptor: descriptor, eventMask: .write, queue: .main)
        source.setEventHandler {
            MainActor.assumeIsolated { ShieldedWallet.shared.folderChanged() }
        }
        source.setCancelHandler { _ = Darwin.close(descriptor) }
        source.resume()
        watcher = source
        testChainBytes = try? Data(contentsOf: testChainFile)
    }

    private func stopWatching() {
        watcher?.cancel()
        watcher = nil
        testChainBytes = nil
    }

    /// The engine's saves change the folder too; only a change to the test
    /// chain's file opens the wallet again.
    private func folderChanged() {
        let bytes = try? Data(contentsOf: testChainFile)
        guard bytes != testChainBytes else { return }
        testChainBytes = bytes
        if bytes != nil { startingTestChain = false }
        reopen()
    }

    private func testChainStopped(_ id: Int32) {
        guard testChain?.processIdentifier == id else { return }
        testChain = nil
        testChainInput = nil
        guard startingTestChain else { return }
        startingTestChain = false
        show(ShieldedWalletProblem.testChainStopped, at: .testChain)
    }
}

/// Live `cloak-wallet` JSON-RPC bridge conforming to both Phase 2 and Phase 3
/// SwiftUI data-source seams (`ShieldedWalletPhase2DataSource`, `ShieldedWalletPhase3DataSource`).
struct ShieldedWalletLiveDataSource: ShieldedWalletPhase2DataSource, ShieldedWalletPhase3DataSource {
    let wallet: ShieldedWallet

    func loadPoolStats(chainId _: UInt64) async throws -> PoolAnonymitySnapshot {
        try await wallet.loadPoolStats()
    }

    func loadNotesAndUTXOs(chainId _: UInt64) async throws -> ShieldedNotesSnapshot {
        try await wallet.loadNotesAndUTXOs()
    }

    func loadActivityHistory(chainId _: UInt64) async throws -> ShieldedActivitySnapshot {
        try await wallet.loadActivityHistory()
    }

    func loadSupportedChains() async throws -> SupportedChainsResponse {
        try await wallet.loadSupportedChains()
    }

    func requestPrivateSwapQuote(_ request: PrivateSwapQuoteRequest) async throws -> PrivateSwapQuote {
        try await wallet.requestPrivateSwapQuote(request)
    }

    func executePrivateSwap(_ request: PrivateSwapExecuteRequest) async throws -> PrivateSwapExecuteResponse {
        try await wallet.executePrivateSwap(request)
    }

    func requestPrivateAIFundingQuote(_ request: PrivateAIFundingQuoteRequest) async throws -> PrivateAIFundingQuote {
        try await wallet.requestPrivateAIFundingQuote(request)
    }

    func executePrivateAIFunding(_ request: PrivateAIFundingExecuteRequest) async throws -> PrivateAIFundingExecuteResponse {
        try await wallet.executePrivateAIFunding(request)
    }
}
#endif
