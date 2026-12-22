import AppKit
import CloakChat
import CloakControl
import CloakSupervisor
import Darwin
import Foundation

enum ShieldedWalletNetwork: String, CaseIterable, Identifiable {
    case base, ethereum, arbitrum, polygon, sepolia, testChain
    var id: Self { self }
    static var userVisibleCases: [Self] {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        [.base, .ethereum, .arbitrum, .polygon, .sepolia, .testChain]
        #else
        [.base, .ethereum, .arbitrum, .polygon, .sepolia]
        #endif
    }
    var title: String { switch self { case .base: "Base"; case .ethereum: "Ethereum"; case .arbitrum: "Arbitrum"; case .polygon: "Polygon"; case .sepolia: "Sepolia"; case .testChain: "Test chain" } }
    var chainId: UInt64 { switch self { case .base: 8_453; case .ethereum: 1; case .arbitrum: 42_161; case .polygon: 137; case .sepolia: 11_155_111; case .testChain: 31_337 } }
    var shieldedChainId: ShieldedChainId { switch self { case .base: .base; case .ethereum: .ethereum; case .arbitrum: .arbitrum; case .polygon: .polygon; case .sepolia: .sepolia; case .testChain: .localTestchain } }
    var hasRailgunPool: Bool { self != .base }
    var hasPrivacyPoolsV2: Bool { self == .base || self == .ethereum || self == .sepolia }
    static var privacyPoolsCases: [Self] { userVisibleCases.filter(\.hasPrivacyPoolsV2) }
    static var railgunCases: [Self] { userVisibleCases.filter(\.hasRailgunPool) }
    var defaultRPCURL: String {
        switch self {
        case .base: "https://base-rpc.publicnode.com"
        case .ethereum: "https://ethereum-rpc.publicnode.com"
        case .arbitrum: "https://arbitrum-one-rpc.publicnode.com"
        case .polygon: "https://polygon-bor-rpc.publicnode.com"
        case .sepolia: "https://ethereum-sepolia-rpc.publicnode.com"
        case .testChain: ""
        }
    }
    func config(testChain file: URL, customRPCs: [String] = [], extraAllowedHosts: Set<String> = []) throws -> ShieldedWalletNetworkConfig {
        let services: Set = [
            "rail-squid.squids.live", "ppoi.fdi.network", "raw.githubusercontent.com", "api.cow.fi", "app.across.to",
            "api-v2.0xbow.io", "api-dev.0xbow.io",
            "relayer-v2-prod-149184580131.us-east1.run.app", "relayer-v2-staging-149184580131.us-east1.run.app",
            "gateway.pinata.cloud", "ethereum-rpc.publicnode.com",
        ]
        return self == .testChain
            ? try .init(testChain: file, extraAllowedHosts: extraAllowedHosts)
            : try .init(chainID: chainId, defaultRPC: defaultRPCURL, customRPCs: customRPCs, services: services.union(extraAllowedHosts))
    }
}

struct ShieldedTestChainMetadata: Equatable, Sendable {
    let broadcasterURL, broadcasterAddress, swapURL, aiFundURL, aiEscrow: String?
}

struct ShieldedWalletNetworkConfig {
    let json: Data; let hosts: Set<String>; let localPorts: [UInt16]; let rpcCount: Int; let testChainMetadata: ShieldedTestChainMetadata?

    init(chainID: UInt64, defaultRPC: String, customRPCs: [String], services: Set<String>) throws {
        let validCustom = Self.validatedHTTPSRPCs(customRPCs)
        let allRPCs = validCustom.isEmpty ? [defaultRPC] : validCustom
        var fields: [(key: String, value: Data)] = [("chainID", try ShieldedWalletJSON.value(chainID)), ("rpc", try ShieldedWalletJSON.value(allRPCs[0]))]
        if allRPCs.count > 1 { fields.append(("rpcs", try ShieldedWalletJSON.value(Array(allRPCs.dropFirst())))) }
        json = ShieldedWalletJSON.object(fields)
        hosts = services.union(allRPCs.compactMap { URLComponents(string: $0)?.host?.lowercased() }.filter { !$0.isEmpty })
        localPorts = []; rpcCount = allRPCs.count; testChainMetadata = nil
    }

    init(testChain file: URL, extraAllowedHosts: Set<String> = []) throws {
        struct TestChain: Decodable { let chainID: UInt64; let rpc, instance: String; let broadcasterUrl, broadcasterAddress, swapUrl, aiFundUrl, aiEscrow: String? }
        let data: Data
        do { data = try Data(contentsOf: file) }
        catch let e as CocoaError where e.code == .fileReadNoSuchFile { throw ShieldedWalletProblem.noTestChain }
        catch { throw ShieldedWalletProblem.testChainUnreadable }
        guard let c = try? JSONDecoder().decode(TestChain.self, from: data),
              let rpc = URLComponents(string: c.rpc), rpc.scheme == "http", rpc.host == "127.0.0.1",
              let port = rpc.port.flatMap({ UInt16(exactly: $0) }) else { throw ShieldedWalletProblem.testChainUnreadable }
        var ports = [port]
        for u in [c.broadcasterUrl, c.swapUrl, c.aiFundUrl].compactMap({ $0 }) {
            if let comps = URLComponents(string: u), comps.scheme == "http", comps.host == "127.0.0.1",
               let p = comps.port.flatMap({ UInt16(exactly: $0) }), !ports.contains(p) { ports.append(p) }
        }
        json = ShieldedWalletJSON.object([
            ("chainID", try ShieldedWalletJSON.value(c.chainID)), ("rpc", try ShieldedWalletJSON.value(c.rpc)),
            ("testChain", Data(data.map { $0 == 0x0A || $0 == 0x0D ? 0x20 : $0 })),
        ])
        hosts = Set(["raw.githubusercontent.com"]).union(extraAllowedHosts)
        localPorts = ports; rpcCount = 1
        testChainMetadata = ShieldedTestChainMetadata(broadcasterURL: c.broadcasterUrl, broadcasterAddress: c.broadcasterAddress, swapURL: c.swapUrl, aiFundURL: c.aiFundUrl, aiEscrow: c.aiEscrow)
    }

    static func validatedHTTPSRPCs(_ entries: [String]) -> [String] {
        var result: [String] = []
        for raw in entries {
            let t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !t.isEmpty, let c = URLComponents(string: t), c.scheme?.lowercased() == "https",
                  let h = c.host, !h.isEmpty, !result.contains(t) else { continue }
            result.append(t)
        }
        return result
    }
}

@MainActor
@Observable
final class ShieldedWallet {
    private static var _shared: ShieldedWallet?
    static var ifInitialized: ShieldedWallet? { _shared }
    static var shared: ShieldedWallet {
        if let existing = _shared { return existing }
        let created = ShieldedWallet()
        _shared = created
        return created
    }
    enum Phase {
        case closed, noWallet, needsTestChain, opening, locked(String), ready(ShieldedWalletOpened), failed(String)
        var gateKind: ShieldedWalletSessionGate.PhaseKind {
            switch self {
            case .closed: .closed; case .noWallet: .noWallet; case .needsTestChain: .needsTestChain
            case .opening: .opening; case .locked: .locked; case .ready: .ready; case .failed: .failed
            }
        }
    }
    enum TorPosture: Equatable { case offline, bootstrapping, connected, directClearnet, failed(String) }
    enum Place { case sync, testFunds, testChain, recoveryPhrase, forget, artifacts, privacyPools }
    enum PPBusyKind: Equatable { case prewarm, sync, reconcile }
    struct Problem { let place: Place; let message: String }

    private(set) var phase = Phase.closed
    private(set) var snapshot: ShieldedWalletSnapshot?
    private(set) var poolSnapshot: PoolAnonymitySnapshot?
    private(set) var notesSnapshot: ShieldedNotesSnapshot?
    private(set) var activitySnapshot: ShieldedActivitySnapshot?
    private(set) var ephemeralVaults: [EphemeralVaultStatus] = []
    private(set) var latestAudit: PrivacyAuditReport?
    private(set) var stealthAddressInfo: ShieldedStealthAddressInfo?
    private(set) var syncCacheStatus: ShieldedSyncCacheStatus?
    private(set) var bn254Advisory: ShieldedBn254Advisory = .standard
    private(set) var privacyPoolsState: PrivacyPoolsLiveState?
    private(set) var privacyPoolsPoolSnapshot: PoolAnonymitySnapshot?
    private(set) var ppBusyKind: PPBusyKind?
    var ppBusy: Bool { ppBusyKind != nil }
    private(set) var ppRefreshing = false
    private(set) var ppProgress: ShieldedArtifactProgress?
    private(set) var custodyMetadata: HardwareCustodyMetadata?
    @ObservationIgnored let phase3Ledger = ConsumedSwapQuoteLedger()
    private(set) var savedAt: Date?
    private(set) var syncedCheckpointBlock: UInt64 = 0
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
    private(set) var unlocking = false
    private(set) var lockError: String?
    private(set) var visit = 0
    struct PendingShieldDeposit: Equatable, Sendable { let rail: PrivateDepositRailChoice; let network: ShieldedWalletNetwork; let symbol: String; let amount: String }
    var pendingShieldDeposit: PendingShieldDeposit?
    struct PendingPrivateFund: Equatable, Sendable { let network: ShieldedWalletNetwork; let target: String; let createdAt: Date = .now }
    var pendingPrivateFund: PendingPrivateFund?

    @ObservationIgnored private lazy var idleSleepMonitor = PrivateWalletIdleSleepMonitor { [weak self] reason in
        self?.lock(reason: reason)
    }

    @ObservationIgnored private var showing = false
    @ObservationIgnored private var standaloneOpen = false
    @ObservationIgnored private var settingsPaneOpen = false
    @ObservationIgnored private var sessionGeneration = 0
    @ObservationIgnored private var session: Task<ShieldedWalletEngine, any Error>?
    @ObservationIgnored private var live: ShieldedWalletEngine?
    @ObservationIgnored private let torLauncher = SingleFlightTorLauncher()
    @ObservationIgnored private var testChain: Process?
    @ObservationIgnored private var testChainInput: FileHandle?
    @ObservationIgnored private var watcher: (any DispatchSourceFileSystemObject)?
    @ObservationIgnored private var testChainBytes: Data?
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    @ObservationIgnored var isBreakUIFixture = false
    @ObservationIgnored private var fixtureNetwork: ShieldedWalletNetwork?
    #endif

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
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    init(breakUIFixture: Bool) {
        self.isBreakUIFixture = breakUIFixture
    }
    func applyBreakUIFixture(
        network: ShieldedWalletNetwork,
        phase: Phase,
        torPosture: TorPosture = .connected,
        snapshot: ShieldedWalletSnapshot? = nil,
        savedAt: Date? = nil,
        syncedCheckpointBlock: UInt64 = 0,
        syncs: Int = 0,
        syncProgress: ShieldedWalletSyncProgress? = nil,
        prewarming: Bool = false,
        artifactProgress: ShieldedArtifactProgress? = nil,
        artifactStatus: ShieldedArtifactStatus? = nil,
        custodyMetadata: HardwareCustodyMetadata? = nil,
        stealthAddressInfo: ShieldedStealthAddressInfo? = nil,
        syncCacheStatus: ShieldedSyncCacheStatus? = nil,
        bn254Advisory: ShieldedBn254Advisory = .standard,
        privacyPoolsState: PrivacyPoolsLiveState? = nil,
        ephemeralVaults: [EphemeralVaultStatus] = [],
        problem: Problem? = nil,
        lockError: String? = nil
    ) {
        self.fixtureNetwork = network
        self.phase = phase
        self.torPosture = torPosture
        self.snapshot = snapshot
        self.savedAt = savedAt
        self.syncedCheckpointBlock = syncedCheckpointBlock
        self.syncs = syncs
        self.syncProgress = syncProgress
        self.prewarming = prewarming
        self.artifactProgress = artifactProgress
        self.artifactStatus = artifactStatus
        self.custodyMetadata = custodyMetadata
        self.stealthAddressInfo = stealthAddressInfo
        self.syncCacheStatus = syncCacheStatus
        self.bn254Advisory = bn254Advisory
        self.privacyPoolsState = privacyPoolsState
        self.ephemeralVaults = ephemeralVaults
        self.problem = problem
        self.lockError = lockError
    }
    #endif

    private func prefStr(_ key: String, _ kp: KeyPath<ShieldedWallet, String>) -> String { access(keyPath: kp); return UserDefaults.standard.string(forKey: key) ?? "" }
    private func setPref<V>(_ val: V, _ key: String, _ kp: KeyPath<ShieldedWallet, V>) { withMutation(keyPath: kp) { UserDefaults.standard.set(val, forKey: key) } }

    private func setPrefAndReopen<V>(_ val: V, _ key: String, _ kp: KeyPath<ShieldedWallet, V>) {
        setPref(val, key, kp)
        if transportDecision != .torRequired {
            stopTor()
        }
        endSession(reopenIfOpening: false)
        reopen()
    }

    var network: ShieldedWalletNetwork {
        get {
            access(keyPath: \.network)
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            if isBreakUIFixture { return fixtureNetwork ?? .ethereum }
            #endif
            return UserDefaults.standard.string(forKey: Self.networkKey).flatMap { ShieldedWalletNetwork(rawValue: $0) } ?? .ethereum
        }
        set {
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            if isBreakUIFixture { withMutation(keyPath: \.network) { fixtureNetwork = newValue }; return }
            #endif
            guard newValue != network else { return }
            withMutation(keyPath: \.network) { UserDefaults.standard.set(newValue.rawValue, forKey: Self.networkKey) }; reopen()
        }
    }
    var allowDirectWithoutTor: Bool {
        get { access(keyPath: \.allowDirectWithoutTor); return UserDefaults.standard.bool(forKey: Self.directOptInKey) }
        set { setPrefAndReopen(newValue, Self.directOptInKey, \.allowDirectWithoutTor) }
    }
    var requirePrewarmedArtifacts: Bool {
        get { access(keyPath: \.requirePrewarmedArtifacts); return UserDefaults.standard.bool(forKey: Self.requirePrewarmedKey) }
        set { setPrefAndReopen(newValue, Self.requirePrewarmedKey, \.requirePrewarmedArtifacts) }
    }
    var customRPCsText: String {
        get { prefStr(Self.customRPCsPrefix + network.rawValue, \.customRPCsText) }
        set { setPrefAndReopen(newValue, Self.customRPCsPrefix + network.rawValue, \.customRPCsText) }
    }
    var configuredCustomRPCs: [String] {
        ShieldedWalletNetworkConfig.validatedHTTPSRPCs(customRPCsText.components(separatedBy: CharacterSet.newlines.union(CharacterSet(charactersIn: ","))))
    }
    var configuredBroadcasterURL: String {
        get { access(keyPath: \.configuredBroadcasterURL); if network == .testChain, let l = testChainMetadata?.broadcasterURL { return l }; return UserDefaults.standard.string(forKey: Self.broadcasterURLKey) ?? "" }
        set { setPrefAndReopen(newValue, Self.broadcasterURLKey, \.configuredBroadcasterURL) }
    }
    var configuredBroadcasterAddress: String {
        get { access(keyPath: \.configuredBroadcasterAddress); if network == .testChain, let l = testChainMetadata?.broadcasterAddress { return l }; return UserDefaults.standard.string(forKey: Self.broadcasterAddressKey) ?? "" }
        set { setPref(newValue, Self.broadcasterAddressKey, \.configuredBroadcasterAddress) }
    }
    var configuredFallbackBroadcastersText: String {
        get { prefStr(Self.fallbackBroadcastersKey, \.configuredFallbackBroadcastersText) }
        set { setPrefAndReopen(newValue, Self.fallbackBroadcastersKey, \.configuredFallbackBroadcastersText) }
    }
    var configuredFallbackBroadcasters: [ShieldedBroadcasterFallback] {
        configuredFallbackBroadcastersText.components(separatedBy: .newlines).compactMap { raw in
            let line = raw.trimmingCharacters(in: .whitespacesAndNewlines); guard !line.isEmpty else { return nil }
            let p = line.split(separator: "|", maxSplits: 1).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            guard p.count == 2, !p[0].isEmpty, p[1].hasPrefix("0zk"), let c = URLComponents(string: p[0]), let s = c.scheme?.lowercased(),
                  s == "https" || (network == .testChain && s == "http" && c.host == "127.0.0.1") else { return nil }
            return ShieldedBroadcasterFallback(url: p[0], railgunAddress: p[1])
        }
    }
    var configured7702Contract: String {
        get { prefStr(Self.relayAdapt7702ContractKey, \.configured7702Contract) }
        set { setPref(newValue, Self.relayAdapt7702ContractKey, \.configured7702Contract) }
    }
    var configured7702BuilderRPC: String {
        get { prefStr(Self.relayAdapt7702BuilderKey, \.configured7702BuilderRPC) }
        set { setPrefAndReopen(newValue, Self.relayAdapt7702BuilderKey, \.configured7702BuilderRPC) }
    }

    func updatePrivacyNodes(customRPCs: String, broadcasterURL: String?, broadcasterAddress: String?, fallbackBroadcasters: String, contract7702: String, builderRPC: String, requirePrewarmed: Bool? = nil) {
        setPref(customRPCs, Self.customRPCsPrefix + network.rawValue, \.customRPCsText)
        if let broadcasterURL { setPref(broadcasterURL, Self.broadcasterURLKey, \.configuredBroadcasterURL) }
        if let broadcasterAddress { setPref(broadcasterAddress, Self.broadcasterAddressKey, \.configuredBroadcasterAddress) }
        setPref(fallbackBroadcasters, Self.fallbackBroadcastersKey, \.configuredFallbackBroadcastersText)
        setPref(contract7702, Self.relayAdapt7702ContractKey, \.configured7702Contract)
        setPref(builderRPC, Self.relayAdapt7702BuilderKey, \.configured7702BuilderRPC)
        if let requirePrewarmed { setPref(requirePrewarmed, Self.requirePrewarmedKey, \.requirePrewarmedArtifacts) }
        endSession(reopenIfOpening: false)
        reopen()
    }

    static var currentTransportDecision: ShieldedWalletTransportDecision {
        if let existing = _shared { return existing.transportDecision }
        return ShieldedWalletTransportPolicy.decide(
            profile: AppSettings.standard.effectiveSecurityProfile,
            allowDirectWithoutTor: UserDefaults.standard.bool(forKey: directOptInKey)
        )
    }
    var securityProfile: SecurityProfile { AppSettings.standard.effectiveSecurityProfile }
    var transportDecision: ShieldedWalletTransportDecision { ShieldedWalletTransportPolicy.decide(profile: securityProfile, allowDirectWithoutTor: allowDirectWithoutTor) }
    var online: Bool { transportDecision != .offline }
    var isTorLocked: Bool { securityProfile == .anonCloud }
    var torPID: pid_t? { torLauncher.pid }
    func runtimePackTransport(allowTorAutoStart: Bool = true) async throws -> PackDownloadTransport {
        switch transportDecision {
        case .offline: return .offline
        case .directClearnetOptIn: return .direct
        case .torRequired:
            if let sock = Launch.supervisor.torSocket, !sock.isEmpty { return .torUnixSocket(path: sock) }
            guard showing || allowTorAutoStart else {
                return .torRequiredUnavailable("Downloads over Tor so GitHub and your ISP don’t log Private Money opt-in.")
            }
            return .torUnixSocket(path: try await ensureTor(allowWhenHidden: allowTorAutoStart).socketPath)
        }
    }
    func stopTemporaryPackTorIfHidden() {
        guard !showing, !Launch.supervisor.runtimePacks.state(for: .privacyPoolsV2).isBusy else { return }
        stopTor()
    }
    var isTransportOffline: Bool { !online || (transportDecision == .torRequired && torPosture != .connected) }
    var phase2TransportPosture: ShieldedTransportPosture {
        switch transportDecision {
        case .torRequired: torPosture == .connected ? .tor : .init(viaTor: false, label: torPosture == .bootstrapping ? "Tor connecting…" : "Tor offline")
        case .directClearnetOptIn: .directClearnet
        case .offline: .init(viaTor: false, label: "Offline (Local only)")
        }
    }
    var liveDataSource: ShieldedWalletLiveDataSource { ShieldedWalletLiveDataSource(wallet: self) }

    func setPaneVisible(_ isVisible: Bool) {
        settingsPaneOpen = isVisible
        standaloneOpen = false
        syncOpenState()
    }
    private func syncOpenState() { if settingsPaneOpen { open() } else { close() } }
    func securityProfileChanged() {
        if AppSettings.standard.effectiveSecurityProfile == .localOnly {
            forceTeardown(reason: "Locked after security profile change")
            return
        }
        if case .locked = phase {
            if transportDecision != .torRequired { stopTor() }
            return
        }
        endSession(reopenIfOpening: false)
        reopen()
    }
    func open() {
        guard !showing else { return }
        idleSleepMonitor.installSleepObservers()
        showing = true
        touchActivity()
        if case .locked = phase { return }
        reopen()
    }
    func close() {
        showing = false; startingTestChain = false; resetBusyFlags()
        idleSleepMonitor.cancelTimer()
        ShieldedWalletClipboard.shared.clearNowIfOwned()
        stopEngine()
        if !Launch.supervisor.runtimePacks.state(for: .privacyPoolsV2).isBusy { stopTor() }
        stopWatching()
        if case .locked = phase { resetSnapshots(); artifactProgress = nil; visit += 1; return }
        phase = .closed; resetSnapshots(); artifactProgress = nil; visit += 1
    }
    func touchActivity() { idleSleepMonitor.touchActivity() }
    func lock(reason: String) {
        switch phase {
        case .ready, .opening: break
        default: return
        }
        forceTeardown(reason: reason)
    }

    func forceTeardown(reason: String) {
        showing = false
        startingTestChain = false
        resetBusyFlags(clearProgress: true)
        idleSleepMonitor.cancelTimer()
        lockError = nil
        pendingPrivateFund = nil
        pendingShieldDeposit = nil
        ShieldedWalletClipboard.shared.clearNowIfOwned()
        stopEngine()
        stopTor()
        stopWatching()
        switch phase {
        case .ready, .opening, .needsTestChain, .locked:
            phase = .locked(reason)
        case .closed, .noWallet, .failed:
            phase = .closed
        }
        resetSnapshots()
        artifactProgress = nil
        visit += 1
    }
    func unlock() {
        guard !unlocking else { return }
        unlocking = true; lockError = nil
        Task {
            defer { unlocking = false }
            do {
                try await authenticateOwner(reason: "Unlock Cloak Private Funds Wallet")
                if case .locked = phase { phase = .closed }
                if settingsPaneOpen { showing = true }
                touchActivity(); reopen()
            } catch {
                lockError = Self.message(for: error) ?? "Unlock was canceled."
            }
        }
    }
    func reconnectTor() {
        guard online else { return }
        if case .locked = phase { return }
        endSession(reopenIfOpening: false)
        reopen()
    }
    private func resetBusyFlags(clearProgress: Bool = false) {
        sessionGeneration += 1; syncs = 0; faucets = 0; prewarming = false; ppBusyKind = nil; ppRefreshing = false
        if clearProgress { syncProgress = nil; artifactProgress = nil; ppProgress = nil }
    }
    private func resetSnapshots() {
        snapshot = nil; poolSnapshot = nil; notesSnapshot = nil; activitySnapshot = nil; ephemeralVaults = []; latestAudit = nil
        stealthAddressInfo = nil; syncCacheStatus = nil; privacyPoolsState = nil; privacyPoolsPoolSnapshot = nil; ppProgress = nil
        custodyMetadata = ShieldedWalletVault.custodyMetadata(); savedAt = nil; syncedCheckpointBlock = 0; syncProgress = nil; artifactStatus = nil; problem = nil
    }

    func stopForQuit() {
        close()
        stopTor()
        startingTestChain = false
        guard let p = testChain else { return }
        testChain = nil; try? testChainInput?.close(); testChainInput = nil
        if p.isRunning {
            let pid = p.processIdentifier
            p.terminate()
            DispatchQueue.global(qos: .utility).async {
                let deadline = Date.now.addingTimeInterval(2)
                while p.isRunning, Date.now < deadline { Thread.sleep(forTimeInterval: 0.05) }
                if p.isRunning { kill(pid, SIGKILL) }
            }
        }
    }

    func endSession(reopenIfOpening: Bool = true) {
        resetBusyFlags(clearProgress: true)
        ShieldedWalletClipboard.shared.clearNowIfOwned(); stopEngine()
        if transportDecision != .torRequired { stopTor() }
        if ShieldedWalletSessionGate.phaseAfterEndSession(phase.gateKind) == .closed {
            let wasOpening: Bool = if case .opening = phase { true } else { false }
            phase = .closed
            if reopenIfOpening && wasOpening { reopen() }
        }
    }

    private func runStateless<T>(_ work: (ShieldedWalletEngine) async throws -> T) async throws -> T {
        let engine = try await ShieldedWalletEngine.start(network: nil, allowArtifactLoopback: false)
        defer { engine.end() }
        return try await work(engine)
    }

    func newPhrase() async throws -> String {
        try await runStateless { try await $0.phrase() }
    }
    func create(phrase: String) throws {
        var secret = try ShieldedWalletJSON.value(ShieldedWalletSecret.phrase(phrase))
        defer { Places.zeroize(&secret) }
        stopEngine()
        try ShieldedWalletVault.add(secret)
        reopen()
    }
    func add(_ secret: ShieldedWalletSecret) async throws {
        let gen = sessionGeneration
        var data = try ShieldedWalletJSON.value(secret)
        defer { Places.zeroize(&data) }
        if try ShieldedWalletVault.exists() { throw ShieldedWalletProblem.walletSaved }
        let cfg = try activeNetworkConfig()
        let folder = try preparedFolder()
        let e = try await ShieldedWalletEngine.start(network: nil, allowArtifactLoopback: true)
        defer { e.end() }
        _ = try await e.open(secret: data, network: cfg.json, stateDirectory: folder)
        guard sessionGeneration == gen else { throw CancellationError() }
        stopEngine()
        try ShieldedWalletVault.add(data)
        reopen()
    }

    private func runEngineSync(generation gen: Int, reportProgress: Bool) async -> Bool {
        guard syncs == 0 else { return false }
        syncs += 1
        defer {
            if sessionGeneration == gen {
                syncs = max(0, syncs - 1)
                if syncs == 0 {
                    syncProgress = nil
                }
            }
        }
        do {
            let snap = try await engine().sync { p in
                guard reportProgress, self.sessionGeneration == gen else { return }
                self.syncProgress = p
                self.syncedCheckpointBlock = max(self.syncedCheckpointBlock, p.block)
            }
            guard sessionGeneration == gen else { return false }
            apply(snap, justSaved: true)
            return true
        } catch {
            if sessionGeneration == gen {
                show(error, at: .sync)
            }
            return false
        }
    }

    func sync() {
        guard online else {
            show(ShieldedWalletProblem.offline, at: .sync)
            return
        }
        guard syncs == 0 else { return }
        let gen = sessionGeneration
        problem = nil
        Task {
            guard await runEngineSync(generation: gen, reportProgress: true) else { return }
            await refreshPhase2ReadModelsQuietly()
            if sessionGeneration == gen, privacyPoolsState != nil {
                await refreshPrivacyPoolsState()
            }
        }
    }

    func prewarmArtifacts() {
        guard online else { show(ShieldedWalletProblem.offline, at: .artifacts); return }
        guard !prewarming else { return }
        let gen = sessionGeneration; prewarming = true; artifactProgress = nil; problem = nil
        Task {
            defer { if self.sessionGeneration == gen { self.prewarming = false; self.artifactProgress = nil } }
            do {
                let st = try await engine().prewarm { if self.sessionGeneration == gen { self.artifactProgress = $0 } }
                if self.sessionGeneration == gen { artifactStatus = st }
            } catch { if self.sessionGeneration == gen { show(error, at: .artifacts) } }
        }
    }

    func addTestFunds() {
        guard online else { show(ShieldedWalletProblem.offline, at: .testFunds); return }
        let gen = sessionGeneration; faucets += 1; problem = nil
        Task {
            defer { if self.sessionGeneration == gen { self.faucets = max(0, self.faucets - 1) } }
            do { let s = try await engine().faucet(); if self.sessionGeneration == gen { apply(s, justSaved: true) } }
            catch { if self.sessionGeneration == gen { show(error, at: .testFunds) } }
        }
    }

    func quote(_ action: ShieldedWalletAction, broadcast: ShieldedBroadcastOptions = .selfEoa) async throws -> ShieldedQuote {
        guard online else { throw ShieldedWalletProblem.offline }
        let gen = sessionGeneration
        let q = try await engine().quote(action, broadcast: broadcast)
        guard showing, sessionGeneration == gen else { throw CancellationError() }
        return q
    }

    private func runAuthorizedOnlineAction<T>(reason: String, _ work: (Int) async throws -> T) async throws -> T {
        guard Places.isWalletPreview || AppSettings.standard.anonFundsTermsAccepted else {
            throw ShieldedWalletProblem(message: "Review and sign Cloak Private Funds Beta Terms locally first.")
        }
        guard online else { throw ShieldedWalletProblem.offline }
        let gen = sessionGeneration
        let preNetwork = network
        let preProfile = securityProfile
        let preTransport = transportDecision
        try await authenticateOwner(reason: reason)
        guard Places.isWalletPreview || AppSettings.standard.anonFundsTermsAccepted else {
            throw ShieldedWalletProblem(message: "Cloak Private Funds terms are no longer accepted. Review terms and retry.")
        }
        guard online else { throw ShieldedWalletProblem.offline }
        guard showing, sessionGeneration == gen, network == preNetwork,
              securityProfile == preProfile, transportDecision == preTransport
        else { throw CancellationError() }
        return try await work(gen)
    }

    private func loadIfCurrent<T>(_ apply: (T) -> Void, fetch: () async throws -> T) async throws -> T {
        let gen = sessionGeneration; let value = try await fetch()
        if showing, sessionGeneration == gen { apply(value) }
        return value
    }

    private func runPrivacyPoolsTask(_ kind: PPBusyKind, clearProgress: Bool = false, onError: (() async -> Void)? = nil, _ work: (Int) async throws -> PrivacyPoolsLiveState) async {
        guard online else { show(ShieldedWalletProblem.offline, at: .privacyPools); return }
        guard !ppBusy else { return }
        let gen = sessionGeneration; ppBusyKind = kind; if clearProgress { ppProgress = nil }; problem = nil
        defer { if self.sessionGeneration == gen { self.ppBusyKind = nil; if clearProgress { self.ppProgress = nil } } }
        do {
            let pp = try await work(gen)
            guard showing, sessionGeneration == gen else { return }
            privacyPoolsState = pp
            if kind == .sync, let stats = pp.poolStats { privacyPoolsPoolSnapshot = stats }
        } catch {
            if showing, sessionGeneration == gen { show(error, at: .privacyPools); await onError?() }
        }
    }

    func send(_ quote: ShieldedQuote, progress: @escaping (ShieldedWalletSendStep) -> Void) async throws -> [String] {
        let reason: String = switch quote.terms.action.kind {
        case .deposit: "approve this Cloak Private Funds Wallet deposit"
        case .send: "approve this private Cloak Private Funds Wallet send"
        case .withdraw: "approve this Cloak Private Funds Wallet withdrawal"
        }
        return try await runAuthorizedOnlineAction(reason: reason) { gen in
            let sent = try await engine().send(quote, progress: progress)
            if showing, sessionGeneration == gen { apply(sent.snapshot, justSaved: true); await refreshPhase2ReadModelsQuietly() }
            return sent.transactions
        }
    }

    func loadPoolStats() async throws -> PoolAnonymitySnapshot { try await loadIfCurrent({ poolSnapshot = $0 }) { try await engine().poolStats() } }
    func loadNotesAndUTXOs() async throws -> ShieldedNotesSnapshot { try await loadIfCurrent({ notesSnapshot = $0 }) { try await engine().notesAndUTXOs() } }
    func loadActivityHistory() async throws -> ShieldedActivitySnapshot { try await loadIfCurrent({ activitySnapshot = $0 }) { try await engine().activityHistory() } }

    func refreshPhase2ReadModelsQuietly() async {
        let gen = sessionGeneration
        guard showing, case .ready = phase else { return }
        if let s = try? await engine().poolStats(), showing, sessionGeneration == gen { poolSnapshot = s }
        if showing, sessionGeneration == gen, let n = try? await engine().notesAndUTXOs(), showing, sessionGeneration == gen { notesSnapshot = n }
        if showing, sessionGeneration == gen, let a = try? await engine().activityHistory(), showing, sessionGeneration == gen { activitySnapshot = a }
    }

    private func syncAfterMutation(generation gen: Int, reloadVaults: Bool = false) async {
        guard showing, sessionGeneration == gen else { return }
        _ = await runEngineSync(generation: gen, reportProgress: false)
        guard showing, sessionGeneration == gen else { return }
        await refreshPhase2ReadModelsQuietly()
        if reloadVaults, showing, sessionGeneration == gen { _ = try? await loadEphemeralVaults() }
    }

    func loadSupportedChains() async throws -> SupportedChainsResponse { try await engine().supportedChains() }
    func requestPrivateSwapQuote(_ r: PrivateSwapQuoteRequest) async throws -> PrivateSwapQuote { guard online else { throw ShieldedWalletProblem.offline }; return try await engine().privateSwapQuote(r) }
    func executePrivateSwap(_ r: PrivateSwapExecuteRequest) async throws -> PrivateSwapExecuteResponse {
        try await runAuthorizedOnlineAction(reason: "confirm this private swap from Cloak Private Funds Wallet") { gen in
            let res = try await engine().privateSwapExecute(r); await syncAfterMutation(generation: gen); return res
        }
    }
    func requestPrivateAIFundingQuote(_ r: PrivateAIFundingQuoteRequest) async throws -> PrivateAIFundingQuote { guard online else { throw ShieldedWalletProblem.offline }; return try await engine().privateAIFundQuote(r) }
    func executePrivateAIFunding(_ r: PrivateAIFundingExecuteRequest) async throws -> PrivateAIFundingExecuteResponse {
        try await runAuthorizedOnlineAction(reason: "confirm 1-click Private AI funding from Cloak Private Funds Wallet") { gen in
            let res = try await engine().privateAIFundExecute(r); await syncAfterMutation(generation: gen, reloadVaults: true); return res
        }
    }
    func loadEphemeralVaults() async throws -> [EphemeralVaultStatus] {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return ephemeralVaults }
        #endif
        return try await loadIfCurrent({ ephemeralVaults = $0 }) { try await engine().ephemeralVaults().vaults }
    }
    /// Switches the active Private Funds network and awaits the newly opened engine session
    /// (zero fixed sleep timers) before callers inspect or sweep ephemeral vaults.
    func switchNetworkAndAwaitReady(_ next: ShieldedWalletNetwork) async throws {
        if network != next { network = next }
        _ = try await engine()
    }
    func sweepEphemeralVault(addressIndex: UInt32) async throws -> SweepEphemeralResponse {
        try await runAuthorizedOnlineAction(reason: "sweep leftover funds from one-time ephemeral vault #\(addressIndex) back into your shielded pool") { gen in
            let res = try await engine().sweepEphemeral(addressIndex: addressIndex); await syncAfterMutation(generation: gen, reloadVaults: true); return res
        }
    }
    func runPrivacyAudit() async throws -> PrivacyAuditReport { try await loadIfCurrent({ latestAudit = $0 }) { try await engine().privacyAudit() } }
    func loadHardeningMetadataQuietly() async {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        let gen = sessionGeneration
        #if CLOAK_SHIELDED_WALLET_DEV || CLOAK_DEV_PRIVATE_FUNDS
        guard showing, case .ready(let opened) = phase else { return }
        #else
        guard showing, case .ready = phase else { return }
        #endif
        if let adv = try? await engine().bn254Advisory(), showing, sessionGeneration == gen { bn254Advisory = adv }
        if showing, sessionGeneration == gen, let sc = try? await engine().syncCacheStatus(), showing, sessionGeneration == gen { syncCacheStatus = sc }
        if showing, sessionGeneration == gen, let pp = try? await engine().privacyPoolsState(), showing, sessionGeneration == gen { privacyPoolsState = pp }
        #if CLOAK_SHIELDED_WALLET_DEV || CLOAK_DEV_PRIVATE_FUNDS
        if opened.canSend, showing, sessionGeneration == gen, let st = try? await engine().stealthAddress(), showing, sessionGeneration == gen { stealthAddressInfo = st }
        #endif
    }
    func refreshPrivacyPoolsState(clearProblem: Bool = true) async {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        let gen = sessionGeneration; guard showing, !ppRefreshing else { return }
        ppRefreshing = true
        defer { if self.sessionGeneration == gen { self.ppRefreshing = false } }
        do {
            let pp = try await engine().privacyPoolsState()
            guard showing, sessionGeneration == gen else { return }
            privacyPoolsState = pp
            if let stats = pp.poolStats { privacyPoolsPoolSnapshot = stats }
            if clearProblem && problem?.place == .privacyPools { problem = nil }
        } catch {
            if showing, sessionGeneration == gen { show(error, at: .privacyPools) }
        }
    }
    func loadPrivacyPoolsStats() async throws {
        let gen = sessionGeneration; guard showing, online else { return }
        let stats = try await engine().poolStats(protocol: "privacy_pools_v2")
        if showing, sessionGeneration == gen { privacyPoolsPoolSnapshot = stats }
    }
    func prewarmPrivacyPools() async {
        await runPrivacyPoolsTask(
            .prewarm,
            clearProgress: true,
            onError: { await self.refreshPrivacyPoolsState(clearProblem: false) }
        ) { gen in
            try await engine().privacyPoolsPrewarm { if self.sessionGeneration == gen { self.ppProgress = $0 } }
        }
    }
    func syncPrivacyPools(rescanNotes: Bool = false) async {
        await runPrivacyPoolsTask(.sync) { _ in try await engine().privacyPoolsSync(rescanNotes: rescanNotes) }
    }
    func preparePrivacyPools(_ req: PrivacyPoolsPrepareRequest) async throws -> PrivacyPoolsPreparedPlan {
        guard online else { throw ShieldedWalletProblem.offline }
        return try await engine().privacyPoolsPrepare(req)
    }
    func executePrivacyPools(_ plan: PrivacyPoolsPreparedPlan, explicitRagequitAck: Bool = false, progress: @escaping (ShieldedWalletSendStep) -> Void = { _ in }) async throws -> PrivacyPoolsExecutedReply {
        try await runAuthorizedOnlineAction(reason: "authorize Privacy Pools v2 \(plan.kind.title.lowercased()) of \(plan.amountDecimal) \(plan.assetSymbol)") { gen in
            let req = PrivacyPoolsExecuteRequest(opId: plan.opId, planSha256: plan.planSha256, ownerAuthenticated: true, explicitRagequitAck: explicitRagequitAck)
            let reply = try await engine().privacyPoolsExecute(req, progress: progress)
            if showing, sessionGeneration == gen { privacyPoolsState = reply.state }
            return reply
        }
    }
    func reconcilePrivacyPools(opId: String? = nil) async {
        await runPrivacyPoolsTask(.reconcile) { _ in try await engine().privacyPoolsReconcile(opId: opId) }
    }
    func allocateEphemeralRecipient(purpose: String = "withdraw", destinationLabel: String? = nil, chainId: UInt64? = nil) async throws -> AllocatedEphemeralRecipient {
        try await engine().allocateEphemeralRecipient(purpose: purpose, destinationLabel: destinationLabel, chainId: chainId)
    }
    func buildPrivacyPoolsPhase2Plan(_ req: PrivacyPoolsPhase2PlanRequest) async throws -> PrivacyPoolsPhase2PlanReply {
        try await engine().privacyPoolsPhase2Plan(req)
    }
    func knownPersonaAddresses() -> [KnownPersonaAddress] {
        CloakFundedWalletsStore.shared.knownPersonaAddresses()
    }
    func resolveEnsOverTor(name: String) async throws -> ShieldedResolvedEnsRecord {
        guard online else { throw ShieldedWalletProblem.offline }
        return try await engine().resolveEns(name: name)
    }
    func resolveValidatedEnsAddressOverTor(_ name: String) async throws -> String {
        guard name.count <= 253 else {
            throw ShieldedWalletProblem(message: "ENS name exceeds maximum length (253 characters).")
        }
        let rec = try await resolveEnsOverTor(name: name)
        guard let addr = rec.address, case .valid(let cc) = ShieldedEIP55.validate(addr) else {
            throw ShieldedWalletProblem(message: "ENS name \(name) did not resolve to a valid Ethereum address.")
        }
        return cc
    }
    func leanPcsStatus() async throws -> LeanPcsStatusResponse { try await engine().leanPcsStatus() }
    func runLeanPcsWhirClaim(numVariables: UInt8 = 15) async throws -> LeanPcsWhirResponse { try await engine().leanPcsProveWhirClaim(numVariables: numVariables) }
    func runLeanPcsPrototypeMembership() async throws -> LeanPcsProveResponse { try await engine().leanPcsProvePrototypeMembership() }
    func queryHardwareDevices(accountIndex: UInt32 = 0) async throws -> HardwareDevicesResponse {
        try await runStateless { try await $0.hardwareDevices(accountIndex: accountIndex) }
    }

    var hasOpenedSession: Bool {
        if case .ready = phase {
            return true
        }
        return false
    }

    var openedPublicAddress: String? {
        if case .ready(let opened) = phase {
            return opened.publicAddress
        }
        return nil
    }

    var canRunTorAllowanceRPC: Bool {
        !isTransportOffline && (network == .testChain || phase2TransportPosture.viaTor)
    }

    func previewClearSign(_ req: ClearSignPreviewRequest) async throws -> ClearSignPreviewResponse {
        if req.simulate {
            guard online else { throw ShieldedWalletProblem.offline }
            guard canRunTorAllowanceRPC else { throw ShieldedWalletProblem.torUnavailable }
            return try await engine().clearSignPreview(req)
        }
        return try await runStateless { try await $0.clearSignPreview(req) }
    }

    func scanAllowances(
        owner: String? = nil,
        targets: [WalletAllowanceTargetSpec] = []
    ) async throws -> WalletAllowanceScanResponse {
        guard online else { throw ShieldedWalletProblem.offline }
        guard canRunTorAllowanceRPC else { throw ShieldedWalletProblem.torUnavailable }
        let request = WalletAllowanceScanRequest(
            owner: owner,
            targets: targets,
            securityProfile: securityProfile.rawValue
        )
        return try await engine().allowanceScan(request)
    }

    func buildAllowanceRevoke(
        token: String,
        spender: String,
        nonce: UInt64? = nil,
        simulate: Bool = false,
        populateLiveParams: Bool = true
    ) async throws -> WalletAllowanceRevokeBuildResponse {
        let req = WalletAllowanceRevokeBuildRequest(
            chainId: network.chainId,
            token: token,
            spender: spender,
            nonce: nonce,
            simulate: simulate,
            populateLiveParams: populateLiveParams && canRunTorAllowanceRPC,
            securityProfile: securityProfile.rawValue
        )
        if simulate || req.populateLiveParams {
            guard online else { throw ShieldedWalletProblem.offline }
            guard canRunTorAllowanceRPC else { throw ShieldedWalletProblem.torUnavailable }
            return try await engine().allowanceRevokeBuild(req)
        }
        return try await runStateless { try await $0.allowanceRevokeBuild(req) }
    }

    private func refreshedEip1559Request(_ req: Eip1559SignAndBroadcastRequest) -> Eip1559SignAndBroadcastRequest {
        Eip1559SignAndBroadcastRequest(
            tx: req.tx,
            binding: req.binding,
            allowMainnet: req.allowMainnet,
            riskAcknowledged: req.riskAcknowledged,
            hardwareSignatureHex: req.hardwareSignatureHex,
            hardwareSignerAddress: req.hardwareSignerAddress,
            securityProfile: securityProfile.rawValue
        )
    }

    func broadcastAllowanceRevoke(
        _ req: Eip1559SignAndBroadcastRequest
    ) async throws -> Eip1559SignAndBroadcastResponse {
        guard canRunTorAllowanceRPC else { throw ShieldedWalletProblem.torUnavailable }
        return try await runAuthorizedOnlineAction(reason: "sign and broadcast token allowance revoke") { _ in
            guard canRunTorAllowanceRPC else { throw ShieldedWalletProblem.torUnavailable }
            guard req.tx.chainId == network.chainId else { throw CancellationError() }
            return try await engine().allowanceRevokeBroadcast(refreshedEip1559Request(req))
        }
    }

    func signAndBroadcastEip1559(
        _ req: Eip1559SignAndBroadcastRequest
    ) async throws -> Eip1559SignAndBroadcastResponse {
        guard canRunTorAllowanceRPC else { throw ShieldedWalletProblem.torUnavailable }
        return try await runAuthorizedOnlineAction(reason: "sign and broadcast clear-signed transaction") { _ in
            guard canRunTorAllowanceRPC else { throw ShieldedWalletProblem.torUnavailable }
            guard req.tx.chainId == network.chainId else { throw CancellationError() }
            return try await engine().eip1559SignAndBroadcast(refreshedEip1559Request(req))
        }
    }

    func previewSafeTx(_ req: SafeTxPreviewRequest) async throws -> SafeTxPreviewResponse {
        try await runStateless { try await $0.safeTxPreview(req) }
    }

    func fetchSafeState(safeAddress: String) async throws -> SafeStateResponse {
        guard online else { throw ShieldedWalletProblem.offline }
        guard canRunTorAllowanceRPC else { throw ShieldedWalletProblem.torUnavailable }
        return try await engine().safeState(
            SafeStateRequest(safeAddress: safeAddress, securityProfile: securityProfile.rawValue)
        )
    }

    func executeSafeTx(_ req: SafeTxExecuteRequest) async throws -> SafeTxExecuteResponse {
        guard canRunTorAllowanceRPC else { throw ShieldedWalletProblem.torUnavailable }
        return try await runAuthorizedOnlineAction(reason: "sign and execute Gnosis Safe transaction") { _ in
            guard canRunTorAllowanceRPC else { throw ShieldedWalletProblem.torUnavailable }
            guard req.safeTx.chainId == network.chainId else { throw CancellationError() }
            let refreshed = SafeTxExecuteRequest(
                safeTx: req.safeTx,
                binding: req.binding,
                signatures: req.signatures,
                policy: req.policy,
                allowMainnet: req.allowMainnet,
                riskAcknowledged: req.riskAcknowledged,
                securityProfile: securityProfile.rawValue
            )
            return try await engine().safeTxExecute(refreshed)
        }
    }

    func hardwareSignTx(_ req: HardwareSignTxRequest) async throws -> HardwareSignTxResponse {
        try await runStateless { try await $0.hardwareSignTx(req) }
    }

    private static let offlineOpenNetworkJSON =
        Data("{\"chainID\":1,\"rpc\":\"https://ethereum-rpc.publicnode.com\"}".utf8)

    private static func withOfflineVaultEngine<T>(
        _ body: (ShieldedWalletEngine, ShieldedWalletOpened) async throws -> T
    ) async throws -> T {
        guard var secret = try ShieldedWalletVault.read() else { throw ShieldedWalletProblem.noWallet }
        defer { Places.zeroize(&secret) }
        let folder = Places.support.appending(path: "Shielded Wallet")
        try? Places.makeOwnerOnly(folder)
        let eng = try await ShieldedWalletEngine.start(
            network: nil,
            transport: nil,
            allowArtifactLoopback: false
        )
        defer { eng.end() }
        let opened = try await eng.open(
            secret: secret,
            network: offlineOpenNetworkJSON,
            stateDirectory: folder,
            requirePrewarmedArtifacts: false
        )
        return try await body(eng, opened)
    }

    static func offlineVaultPublicAddress() async -> String? {
        if let live = ShieldedWallet.ifInitialized?.openedPublicAddress { return live }
        guard (try? ShieldedWalletVault.exists()) == true else { return nil }
        return try? await withOfflineVaultEngine { _, opened in opened.publicAddress }
    }

    static func offlinePersonalSignMessage(
        message: String,
        expectedAddress: String?,
        purpose: String
    ) async throws -> String {
        try await withOfflineVaultEngine { eng, _ in
            try await eng.personalSignMessage(
                message: message,
                expectedAddress: expectedAddress,
                purpose: purpose
            ).signatureHex
        }
    }

    func readDefiState(_ req: DefiReadStateRequest) async throws -> DefiReadStateResponse {
        guard online else { throw ShieldedWalletProblem.offline }
        guard canRunTorAllowanceRPC else { throw ShieldedWalletProblem.torUnavailable }
        return try await engine().defiReadState(req)
    }

    func buildDefiPlan(_ req: DefiBuildPlanRequest) async throws -> DefiBuildPlanResponse {
        if req.simulate || req.populateLiveParams {
            guard online else { throw ShieldedWalletProblem.offline }
            guard canRunTorAllowanceRPC else { throw ShieldedWalletProblem.torUnavailable }
            return try await engine().defiBuildPlan(req)
        }
        return try await runStateless { try await $0.defiBuildPlan(req) }
    }

    func deriveAndSaveHardwareWallet(_ req: HardwareDeriveWalletRequest) async throws {
        let gen = sessionGeneration
        let d = try await runStateless { try await $0.hardwareDeriveWallet(req) }
        guard sessionGeneration == gen else { throw CancellationError() }
        var secret = try ShieldedWalletJSON.value(ShieldedWalletSecret.phrase(d.phrase)); defer { Places.zeroize(&secret) }
        let meta = HardwareCustodyMetadata(custodyModel: d.custodyModel, vendor: d.vendor, model: d.model, transport: d.transport, firmwareVersion: d.firmwareVersion, appVersion: d.appVersion, accountIndex: d.accountIndex, derivationPath: d.derivationPath, deviceAddress: d.deviceAddress, secureEnclaveWrapped: false)
        stopEngine()
        try ShieldedWalletVault.addHardwareDerived(secret, metadata: meta)
        custodyMetadata = ShieldedWalletVault.custodyMetadata() ?? meta
        reopen()
    }

    func suggestedAIDestinationAddress(for target: PrivateAIFundingTarget) async -> String? {
        if network == .testChain, let escrow = testChainMetadata?.aiEscrow, !escrow.isEmpty { return escrow }
        guard !Places.isWalletPreview else { return nil }
        let cand: String? = switch target { case .boundlessTempoUsdce: try? await WalletKeychain.address(); case .veniceBaseUsdc: try? await VeniceWalletKeychain.address(); case .zkapiEth: nil }
        if let cand, case .valid(let checksummed) = ShieldedEIP55.validate(cand) { return checksummed }
        return nil
    }

    private func readSecretAfterAuth(reason: String, load: () async throws -> String) async -> String? {
        problem = nil
        let gen = sessionGeneration
        let preProfile = securityProfile
        do {
            try await authenticateOwner(reason: reason)
            if case .locked = phase { return nil }
            guard showing, sessionGeneration == gen, securityProfile == preProfile else { return nil }
            return try await load()
        } catch let p as ShieldedWalletProblem where p.message == ShieldedWalletProblem.authenticationCancelled.message {
            return nil
        } catch {
            show(error, at: .recoveryPhrase)
            return nil
        }
    }

    func recoveryPhrase() async -> String? {
        await readSecretAfterAuth(reason: "show the wallet’s recovery phrase") {
            guard var data = try ShieldedWalletVault.read() else { throw ShieldedWalletProblem.noWallet }
            defer { Places.zeroize(&data) }
            guard case .phrase(let phrase) = try JSONDecoder().decode(ShieldedWalletSecret.self, from: data) else {
                throw ShieldedWalletProblem.noPhrase
            }
            return phrase
        }
    }

    func exportViewingKey() async -> String? {
        await readSecretAfterAuth(reason: "export your RAILGUN read-only viewing key") {
            try await engine().exportViewingKey()
        }
    }

    private func authenticateOwner(reason: String) async throws {
        do { try await OwnerAuth.authenticateForSigning(reason: reason, bypassGrace: true) }
        catch .cancelled { throw ShieldedWalletProblem.authenticationCancelled }
    }

    func forget() {
        ShieldedWalletClipboard.shared.clearNowIfOwned()
        stopEngine()
        stopTor()
        problem = nil
        do { try ShieldedWalletVault.delete() } catch { show(error, at: .forget); return }
        Task { await phase3Ledger.reset() }
        do {
            for f in try FileManager.default.contentsOfDirectory(at: preparedFolder(), includingPropertiesForKeys: nil) {
                let name = f.lastPathComponent
                if f.pathExtension == "state" || f.pathExtension == "state2" || name.hasPrefix("pq-key-") || name.hasPrefix("pq-journal-") || name == "privacy-pools-v2" || name == "sync-cache-v2" {
                    try FileManager.default.removeItem(at: f)
                }
            }
        } catch {
            reopen()
            show(ShieldedWalletProblem.cleanup, at: .forget)
            return
        }
        reopen()
    }

    func startTestChain() {
        problem = nil
        do {
            let input = Pipe(), p = Process()
            p.executableURL = Bundle.main.bundleURL.appending(path: "Contents/Helpers/cloak-wallet-testchain")
            p.arguments = ["--file", try preparedFolder().appending(path: "test-chain.json").path]
            p.standardInput = input.fileHandleForReading; p.standardOutput = FileHandle.nullDevice; p.standardError = FileHandle.nullDevice
            p.terminationHandler = { ended in let id = ended.processIdentifier; Task { @MainActor in ShieldedWallet.ifInitialized?.testChainStopped(id) } }
            try p.run(); try input.fileHandleForReading.close()
            testChain = p; testChainInput = input.fileHandleForWriting; startingTestChain = true
        } catch { show(ShieldedWalletProblem.testChainStart, at: .testChain) }
    }

    static func message(for error: any Error) -> String? {
        switch error {
        case is CancellationError: nil
        case let f as ShieldedWalletFailure: f.message
        case let p as ShieldedWalletProblem: p.message
        default: "Cloak couldn’t finish that. Try again."
        }
    }

    func reopen() {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        guard ShieldedWalletSessionGate.allowsReopen(isShowing: showing, phase: phase.gateKind) else { return }
        resetBusyFlags(clearProgress: true)
        stopEngine(); resetSnapshots(); testChainMetadata = nil
        do {
            if network == .testChain {
                try watchFolder()
                guard FileManager.default.fileExists(atPath: testChainFile.path) else { phase = .needsTestChain; return }
            } else { stopWatching() }
            guard try ShieldedWalletVault.exists() else { phase = .noWallet; return }
        } catch { phase = .failed(error.message); return }
        phase = .opening
        let opening = startSession()
        Task {
            do { _ = try await opening.value }
            catch {
                guard session == opening else { return }
                session = nil
                if let msg = Self.message(for: error) {
                    phase = .failed(msg)
                } else if showing, case .opening = phase {
                    phase = .failed("Cloak couldn’t open the wallet session. Try again.")
                }
            }
        }
    }

    private func engine() async throws -> ShieldedWalletEngine {
        guard showing else { throw CancellationError() }
        touchActivity()
        if transportDecision == .torRequired, !torLauncher.isRunning { stopTor(); stopEngine() }
        if let live, !live.isRunning { stopEngine() }
        let cur = session ?? startSession()
        do { return try await cur.value } catch { if session == cur { session = nil }; throw error }
    }
    private func stopEngine() { session?.cancel(); session = nil; live?.end(); live = nil }
    private func stopTor() {
        torLauncher.stop()
        torPosture = !online ? .offline : (transportDecision == .directClearnetOptIn ? .directClearnet : .offline)
    }
    private func ensureTor(allowWhenHidden: Bool = false) async throws -> ShieldedWalletTor {
        try await torLauncher.ensureRunning(
            dataDirectory: torDataDirectory,
            onStart: { torPosture = .bootstrapping },
            stillValid: { (showing || (allowWhenHidden && Launch.supervisor.runtimePacks.state(for: .privacyPoolsV2).isBusy)) && transportDecision == .torRequired },
            onConnected: { torPosture = .connected },
            onError: { if let msg = Self.message(for: $0) { torPosture = .failed(msg) } })
    }
    private func startSession() -> Task<ShieldedWalletEngine, any Error> { let t = Task { try await launch() }; session = t; return t }

    private func extraAllowedHTTPSHosts() -> Set<String> {
        let cands = [configuredBroadcasterURL, configured7702BuilderRPC] + configuredFallbackBroadcasters.map(\.url)
        return Set(cands.compactMap { raw in
            guard let c = URLComponents(string: raw.trimmingCharacters(in: .whitespacesAndNewlines)), c.scheme?.lowercased() == "https",
                  let h = c.host?.lowercased(), !h.isEmpty else { return nil }
            return h
        })
    }
    private func activeNetworkConfig() throws -> ShieldedWalletNetworkConfig {
        try network.config(testChain: testChainFile, customRPCs: configuredCustomRPCs, extraAllowedHosts: extraAllowedHTTPSHosts())
    }

    private func launch() async throws -> ShieldedWalletEngine {
        let cfg = try activeNetworkConfig(); testChainMetadata = cfg.testChainMetadata
        let folder = try preparedFolder()
        guard var secret = try ShieldedWalletVault.read() else { throw ShieldedWalletProblem.noWallet }
        defer { Places.zeroize(&secret) }
        let engineNetwork: ShieldedWalletNetworkConfig?; let engineTransport: ShieldedWalletTransport?
        switch transportDecision {
        case .offline: torPosture = .offline; engineNetwork = nil; engineTransport = nil
        case .directClearnetOptIn: torPosture = .directClearnet; engineNetwork = cfg; engineTransport = .directClearnet
        case .torRequired: let t = try await ensureTor(); engineNetwork = cfg; engineTransport = .tor(socketPath: t.socketPath)
        }
        try Task.checkCancellation()
        let eng = try await ShieldedWalletEngine.start(network: engineNetwork, transport: engineTransport, allowArtifactLoopback: true)
        do {
            let opened = try await withTaskCancellationHandler {
                try await eng.open(secret: secret, network: cfg.json, stateDirectory: folder, requirePrewarmedArtifacts: requirePrewarmedArtifacts)
            } onCancel: {
                Task { @MainActor in eng.end() }
            }
            try Task.checkCancellation(); guard showing else { throw CancellationError() }
            live = eng; artifactStatus = opened.artifacts; phase = .ready(opened); touchActivity()
            apply(opened.snapshot, justSaved: false)
            syncedCheckpointBlock = max(opened.syncedBlock ?? 0, opened.snapshot?.block ?? 0)
            return eng
        } catch { eng.end(); throw error }
    }

    private func apply(_ snapshot: ShieldedWalletSnapshot?, justSaved: Bool) {
        self.snapshot = snapshot
        if let block = snapshot?.block { syncedCheckpointBlock = max(syncedCheckpointBlock, block) }
        savedAt = justSaved ? Date() : (snapshot != nil ? latestStateModificationDate() : nil)
    }

    private func latestStateModificationDate() -> Date? {
        guard let entries = try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: [.contentModificationDateKey]) else { return nil }
        let isTest = network == .testChain
        return entries.filter { f in
            (f.pathExtension == "state2" || f.pathExtension == "state")
                && !(isTest && f.pathExtension == "state2" && !f.lastPathComponent.hasPrefix("tc-"))
                && !(!isTest && f.lastPathComponent.hasPrefix("tc-"))
        }.compactMap { (try? FileManager.default.attributesOfItem(atPath: $0.path)[.modificationDate]) as? Date }.max()
    }

    private func show(_ error: any Error, at place: Place) { if let msg = Self.message(for: error) { problem = Problem(place: place, message: msg) } }
    private func preparedFolder() throws(ShieldedWalletProblem) -> URL { do { try Places.makeOwnerOnly(folder); return folder } catch { throw .folder } }

    private func watchFolder() throws(ShieldedWalletProblem) {
        guard watcher == nil else { return }
        let fd = Darwin.open(try preparedFolder().path, O_EVTONLY); guard fd >= 0 else { throw .folder }
        let src = DispatchSource.makeFileSystemObjectSource(fileDescriptor: fd, eventMask: .write, queue: .main)
        src.setEventHandler { MainActor.assumeIsolated { ShieldedWallet.ifInitialized?.folderChanged() } }
        src.setCancelHandler { _ = Darwin.close(fd) }; src.resume()
        watcher = src; testChainBytes = try? Data(contentsOf: testChainFile)
    }
    private func stopWatching() { watcher?.cancel(); watcher = nil; testChainBytes = nil }
    private func folderChanged() {
        let bytes = try? Data(contentsOf: testChainFile); guard bytes != testChainBytes else { return }
        testChainBytes = bytes; if bytes != nil { startingTestChain = false }; reopen()
    }
    private func testChainStopped(_ id: Int32) {
        guard testChain?.processIdentifier == id else { return }
        testChain = nil; testChainInput = nil; guard startingTestChain else { return }
        startingTestChain = false; show(ShieldedWalletProblem.testChainStopped, at: .testChain)
    }
}

struct ShieldedWalletLiveDataSource: ShieldedWalletPhase2DataSource, ShieldedWalletPhase3DataSource {
    let wallet: ShieldedWallet
    func loadPoolStats(chainId _: UInt64) async throws -> PoolAnonymitySnapshot { try await wallet.loadPoolStats() }
    func loadNotesAndUTXOs(chainId _: UInt64) async throws -> ShieldedNotesSnapshot { try await wallet.loadNotesAndUTXOs() }
    func loadActivityHistory(chainId _: UInt64) async throws -> ShieldedActivitySnapshot { try await wallet.loadActivityHistory() }
    func loadSupportedChains() async throws -> SupportedChainsResponse { try await wallet.loadSupportedChains() }
    func requestPrivateSwapQuote(_ r: PrivateSwapQuoteRequest) async throws -> PrivateSwapQuote { try await wallet.requestPrivateSwapQuote(r) }
    func executePrivateSwap(_ r: PrivateSwapExecuteRequest) async throws -> PrivateSwapExecuteResponse { try await wallet.executePrivateSwap(r) }
    func requestPrivateAIFundingQuote(_ r: PrivateAIFundingQuoteRequest) async throws -> PrivateAIFundingQuote { try await wallet.requestPrivateAIFundingQuote(r) }
    func executePrivateAIFunding(_ r: PrivateAIFundingExecuteRequest) async throws -> PrivateAIFundingExecuteResponse { try await wallet.executePrivateAIFunding(r) }
}
