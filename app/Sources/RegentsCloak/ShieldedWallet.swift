import AppKit
import CloakChat
import CloakControl
import Darwin
import Foundation
import LocalAuthentication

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
            "gateway.pinata.cloud",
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
    static let shared = ShieldedWallet()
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

    private static let idleLockSeconds: TimeInterval = 3_600
    @ObservationIgnored private var lastActivityAt: Date = .now
    @ObservationIgnored private var idleLockTask: Task<Void, Never>?
    @ObservationIgnored private var sleepObserversInstalled = false

    @ObservationIgnored private var showing = false
    @ObservationIgnored private var standaloneOpen = false
    @ObservationIgnored private var settingsPaneOpen = false
    @ObservationIgnored private var sessionGeneration = 0
    @ObservationIgnored private var session: Task<ShieldedWalletEngine, any Error>?
    @ObservationIgnored private var live: ShieldedWalletEngine?
    @ObservationIgnored private var tor: ShieldedWalletTor?
    @ObservationIgnored private var torStartTask: Task<ShieldedWalletTor, any Error>?
    @ObservationIgnored private var testChain: Process?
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

    private func prefStr(_ key: String, _ kp: KeyPath<ShieldedWallet, String>) -> String { access(keyPath: kp); return UserDefaults.standard.string(forKey: key) ?? "" }
    private func setPref<V>(_ val: V, _ key: String, _ kp: KeyPath<ShieldedWallet, V>) { withMutation(keyPath: kp) { UserDefaults.standard.set(val, forKey: key) } }

    var network: ShieldedWalletNetwork {
        get { access(keyPath: \.network); return UserDefaults.standard.string(forKey: Self.networkKey).flatMap { ShieldedWalletNetwork(rawValue: $0) } ?? .ethereum }
        set { withMutation(keyPath: \.network) { UserDefaults.standard.set(newValue.rawValue, forKey: Self.networkKey) }; reopen() }
    }
    var allowDirectWithoutTor: Bool {
        get { access(keyPath: \.allowDirectWithoutTor); return UserDefaults.standard.bool(forKey: Self.directOptInKey) }
        set { setPref(newValue, Self.directOptInKey, \.allowDirectWithoutTor); if transportDecision != .torRequired { stopTor() }; endSession(); reopen() }
    }
    var requirePrewarmedArtifacts: Bool {
        get { access(keyPath: \.requirePrewarmedArtifacts); return UserDefaults.standard.bool(forKey: Self.requirePrewarmedKey) }
        set { setPref(newValue, Self.requirePrewarmedKey, \.requirePrewarmedArtifacts); endSession(); reopen() }
    }
    var customRPCsText: String {
        get { prefStr(Self.customRPCsPrefix + network.rawValue, \.customRPCsText) }
        set { setPref(newValue, Self.customRPCsPrefix + network.rawValue, \.customRPCsText); endSession(); reopen() }
    }
    var configuredCustomRPCs: [String] {
        ShieldedWalletNetworkConfig.validatedHTTPSRPCs(customRPCsText.components(separatedBy: CharacterSet.newlines.union(CharacterSet(charactersIn: ","))))
    }
    var configuredBroadcasterURL: String {
        get { access(keyPath: \.configuredBroadcasterURL); if network == .testChain, let l = testChainMetadata?.broadcasterURL { return l }; return UserDefaults.standard.string(forKey: Self.broadcasterURLKey) ?? "" }
        set { setPref(newValue, Self.broadcasterURLKey, \.configuredBroadcasterURL); endSession(); reopen() }
    }
    var configuredBroadcasterAddress: String {
        get { access(keyPath: \.configuredBroadcasterAddress); if network == .testChain, let l = testChainMetadata?.broadcasterAddress { return l }; return UserDefaults.standard.string(forKey: Self.broadcasterAddressKey) ?? "" }
        set { setPref(newValue, Self.broadcasterAddressKey, \.configuredBroadcasterAddress) }
    }
    var configuredFallbackBroadcastersText: String {
        get { prefStr(Self.fallbackBroadcastersKey, \.configuredFallbackBroadcastersText) }
        set { setPref(newValue, Self.fallbackBroadcastersKey, \.configuredFallbackBroadcastersText); endSession(); reopen() }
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
        set { setPref(newValue, Self.relayAdapt7702BuilderKey, \.configured7702BuilderRPC); endSession(); reopen() }
    }

    func updatePrivacyNodes(customRPCs: String, broadcasterURL: String?, broadcasterAddress: String?, fallbackBroadcasters: String, contract7702: String, builderRPC: String, requirePrewarmed: Bool? = nil) {
        setPref(customRPCs, Self.customRPCsPrefix + network.rawValue, \.customRPCsText)
        if let broadcasterURL { setPref(broadcasterURL, Self.broadcasterURLKey, \.configuredBroadcasterURL) }
        if let broadcasterAddress { setPref(broadcasterAddress, Self.broadcasterAddressKey, \.configuredBroadcasterAddress) }
        setPref(fallbackBroadcasters, Self.fallbackBroadcastersKey, \.configuredFallbackBroadcastersText)
        setPref(contract7702, Self.relayAdapt7702ContractKey, \.configured7702Contract)
        setPref(builderRPC, Self.relayAdapt7702BuilderKey, \.configured7702BuilderRPC)
        if let requirePrewarmed { setPref(requirePrewarmed, Self.requirePrewarmedKey, \.requirePrewarmedArtifacts) }
        endSession(); reopen()
    }

    var securityProfile: SecurityProfile { AppSettings.standard.securityProfile }
    var transportDecision: ShieldedWalletTransportDecision { ShieldedWalletTransportPolicy.decide(profile: securityProfile, allowDirectWithoutTor: allowDirectWithoutTor) }
    var online: Bool { transportDecision != .offline }
    var isTorLocked: Bool { securityProfile == .anonCloud }
    var torPID: pid_t? { tor?.isRunning == true ? tor?.pid : nil }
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
        if case .locked = phase {
            if transportDecision != .torRequired { stopTor() }
            return
        }
        endSession(); reopen()
    }
    func open() {
        guard !showing else { return }
        installSleepObservers(); showing = true; touchActivity()
        if case .locked = phase { return }
        reopen()
    }
    func close() {
        showing = false; sessionGeneration += 1; syncs = 0; faucets = 0; prewarming = false; ppBusyKind = nil; ppRefreshing = false; startingTestChain = false
        idleLockTask?.cancel(); idleLockTask = nil
        ShieldedWalletClipboard.shared.clearNowIfOwned(); stopEngine(); stopTor(); stopWatching()
        if case .locked = phase { resetSnapshots(); artifactProgress = nil; visit += 1; return }
        phase = .closed; resetSnapshots(); artifactProgress = nil; visit += 1
    }
    func touchActivity() { lastActivityAt = .now; armIdleLockTimer() }
    func lock(reason: String) {
        switch phase { case .ready, .opening: break; default: return }
        sessionGeneration += 1; syncs = 0; faucets = 0; prewarming = false; ppBusyKind = nil; ppRefreshing = false
        idleLockTask?.cancel(); idleLockTask = nil; lockError = nil
        ShieldedWalletClipboard.shared.clearNowIfOwned(); stopEngine(); stopTor()
        phase = .locked(reason); resetSnapshots(); artifactProgress = nil; visit += 1
    }
    func unlock() {
        guard !unlocking else { return }
        unlocking = true; lockError = nil
        Task {
            defer { unlocking = false }
            do {
                try await authenticateOwner(reason: "Unlock Cloak Private Funds Wallet")
                if case .locked = phase { phase = .closed }
                touchActivity(); reopen()
            } catch {
                lockError = Self.message(for: error) ?? "Unlock was canceled."
            }
        }
    }
    private func installSleepObservers() {
        guard !sleepObserversInstalled else { return }; sleepObserversInstalled = true
        let nc = NSWorkspace.shared.notificationCenter
        for name in [NSWorkspace.willSleepNotification, NSWorkspace.screensDidSleepNotification] {
            nc.addObserver(forName: name, object: nil, queue: .main) { _ in
                MainActor.assumeIsolated { ShieldedWallet.shared.lock(reason: "Locked when Mac went to sleep") }
            }
        }
    }
    private func armIdleLockTimer() {
        idleLockTask?.cancel()
        idleLockTask = Task { [weak self] in
            var lastTick = Date.now
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(60))
                guard !Task.isCancelled, let self else { break }
                let now = Date.now
                if now.timeIntervalSince(lastTick) >= 120 { self.lock(reason: "Locked when Mac went to sleep"); break }
                lastTick = now
                if now.timeIntervalSince(self.lastActivityAt) >= Self.idleLockSeconds {
                    self.lock(reason: "Locked after 60 minutes of inactivity"); break
                }
            }
        }
    }
    private func resetSnapshots() {
        snapshot = nil; poolSnapshot = nil; notesSnapshot = nil; activitySnapshot = nil; ephemeralVaults = []; latestAudit = nil
        stealthAddressInfo = nil; syncCacheStatus = nil; privacyPoolsState = nil; privacyPoolsPoolSnapshot = nil; ppProgress = nil
        custodyMetadata = ShieldedWalletVault.custodyMetadata(); savedAt = nil; syncedCheckpointBlock = 0; syncProgress = nil; artifactStatus = nil; problem = nil
    }

    func stopForQuit() {
        close(); startingTestChain = false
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

    func endSession() {
        sessionGeneration += 1
        syncs = 0; faucets = 0; prewarming = false; ppBusyKind = nil; ppRefreshing = false
        syncProgress = nil; artifactProgress = nil; ppProgress = nil
        ShieldedWalletClipboard.shared.clearNowIfOwned(); stopEngine()
        if transportDecision != .torRequired { stopTor() }
        if ShieldedWalletSessionGate.phaseAfterEndSession(phase.gateKind) == .closed {
            let wasOpening: Bool = if case .opening = phase { true } else { false }
            phase = .closed
            if wasOpening { reopen() }
        }
    }

    func newPhrase() async throws -> String {
        let e = try await ShieldedWalletEngine.start(network: nil, allowArtifactLoopback: false); defer { e.end() }
        return try await e.phrase()
    }
    func create(phrase: String) throws {
        var secret = try ShieldedWalletJSON.value(ShieldedWalletSecret.phrase(phrase)); defer { Places.zeroize(&secret) }
        try ShieldedWalletVault.add(secret); reopen()
    }
    func add(_ secret: ShieldedWalletSecret) async throws {
        var data = try ShieldedWalletJSON.value(secret); defer { Places.zeroize(&data) }
        if try ShieldedWalletVault.exists() { throw ShieldedWalletProblem.walletSaved }
        let cfg = try activeNetworkConfig(), folder = try preparedFolder()
        let e = try await ShieldedWalletEngine.start(network: nil, allowArtifactLoopback: true); defer { e.end() }
        _ = try await e.open(secret: data, network: cfg.json, stateDirectory: folder)
        try ShieldedWalletVault.add(data); reopen()
    }

    func sync() {
        guard online else { show(ShieldedWalletProblem.offline, at: .sync); return }
        guard syncs == 0 else { return }
        let gen = sessionGeneration
        syncs += 1; problem = nil
        Task {
            defer {
                if self.sessionGeneration == gen {
                    self.syncs = max(0, self.syncs - 1)
                    if self.syncs == 0 { self.syncProgress = nil }
                }
            }
            do {
                let snap = try await engine().sync { p in
                    guard self.sessionGeneration == gen else { return }
                    self.syncProgress = p
                    self.syncedCheckpointBlock = max(self.syncedCheckpointBlock, p.block)
                }
                guard self.sessionGeneration == gen else { return }
                apply(snap, justSaved: true); await refreshPhase2ReadModelsQuietly()
                if self.sessionGeneration == gen, self.privacyPoolsState != nil { await self.refreshPrivacyPoolsState() }
            } catch {
                guard self.sessionGeneration == gen else { return }
                show(error, at: .sync)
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

    func send(_ quote: ShieldedQuote, progress: @escaping (ShieldedWalletSendStep) -> Void) async throws -> [String] {
        guard online else { throw ShieldedWalletProblem.offline }
        let gen = sessionGeneration
        let reason: String = switch quote.terms.action.kind {
        case .deposit: "approve this Cloak Private Funds Wallet deposit"
        case .send: "approve this private Cloak Private Funds Wallet send"
        case .withdraw: "approve this Cloak Private Funds Wallet withdrawal"
        }
        try await authenticateOwner(reason: reason)
        guard showing, sessionGeneration == gen else { throw CancellationError() }
        let sent = try await engine().send(quote, progress: progress)
        if showing, sessionGeneration == gen {
            apply(sent.snapshot, justSaved: true); await refreshPhase2ReadModelsQuietly()
        }
        return sent.transactions
    }

    func loadPoolStats() async throws -> PoolAnonymitySnapshot {
        let gen = sessionGeneration; let s = try await engine().poolStats()
        if showing, sessionGeneration == gen { poolSnapshot = s }; return s
    }
    func loadNotesAndUTXOs() async throws -> ShieldedNotesSnapshot {
        let gen = sessionGeneration; let n = try await engine().notesAndUTXOs()
        if showing, sessionGeneration == gen { notesSnapshot = n }; return n
    }
    func loadActivityHistory() async throws -> ShieldedActivitySnapshot {
        let gen = sessionGeneration; let a = try await engine().activityHistory()
        if showing, sessionGeneration == gen { activitySnapshot = a }; return a
    }

    func refreshPhase2ReadModelsQuietly() async {
        let gen = sessionGeneration
        guard showing, case .ready = phase else { return }
        if let s = try? await engine().poolStats(), showing, sessionGeneration == gen { poolSnapshot = s }
        if showing, sessionGeneration == gen, let n = try? await engine().notesAndUTXOs(), showing, sessionGeneration == gen { notesSnapshot = n }
        if showing, sessionGeneration == gen, let a = try? await engine().activityHistory(), showing, sessionGeneration == gen { activitySnapshot = a }
    }

    private func syncAfterMutation(generation gen: Int, reloadVaults: Bool = false) async {
        guard showing, sessionGeneration == gen else { return }
        if syncs == 0 {
            syncs += 1
            defer {
                if self.sessionGeneration == gen {
                    self.syncs = max(0, self.syncs - 1)
                    if self.syncs == 0 { self.syncProgress = nil }
                }
            }
            do {
                let snap = try await engine().sync(progress: { _ in })
                guard showing, sessionGeneration == gen else { return }
                apply(snap, justSaved: true)
            } catch {
                if showing, sessionGeneration == gen { show(error, at: .sync) }
            }
        }
        guard showing, sessionGeneration == gen else { return }
        await refreshPhase2ReadModelsQuietly()
        if reloadVaults, showing, sessionGeneration == gen { _ = try? await loadEphemeralVaults() }
    }

    func loadSupportedChains() async throws -> SupportedChainsResponse { try await engine().supportedChains() }
    func requestPrivateSwapQuote(_ r: PrivateSwapQuoteRequest) async throws -> PrivateSwapQuote { guard online else { throw ShieldedWalletProblem.offline }; return try await engine().privateSwapQuote(r) }
    func executePrivateSwap(_ r: PrivateSwapExecuteRequest) async throws -> PrivateSwapExecuteResponse {
        guard online else { throw ShieldedWalletProblem.offline }
        let gen = sessionGeneration
        try await authenticateOwner(reason: "confirm this private swap from Cloak Private Funds Wallet")
        guard showing, sessionGeneration == gen else { throw CancellationError() }
        let res = try await engine().privateSwapExecute(r); await syncAfterMutation(generation: gen); return res
    }
    func requestPrivateAIFundingQuote(_ r: PrivateAIFundingQuoteRequest) async throws -> PrivateAIFundingQuote { guard online else { throw ShieldedWalletProblem.offline }; return try await engine().privateAIFundQuote(r) }
    func executePrivateAIFunding(_ r: PrivateAIFundingExecuteRequest) async throws -> PrivateAIFundingExecuteResponse {
        guard online else { throw ShieldedWalletProblem.offline }
        let gen = sessionGeneration
        try await authenticateOwner(reason: "confirm 1-click Private AI funding from Cloak Private Funds Wallet")
        guard showing, sessionGeneration == gen else { throw CancellationError() }
        let res = try await engine().privateAIFundExecute(r); await syncAfterMutation(generation: gen, reloadVaults: true); return res
    }
    func loadEphemeralVaults() async throws -> [EphemeralVaultStatus] {
        let gen = sessionGeneration; let r = try await engine().ephemeralVaults()
        if showing, sessionGeneration == gen { ephemeralVaults = r.vaults }; return r.vaults
    }
    func sweepEphemeralVault(addressIndex: UInt32) async throws -> SweepEphemeralResponse {
        guard online else { throw ShieldedWalletProblem.offline }
        let gen = sessionGeneration
        try await authenticateOwner(reason: "sweep leftover funds from one-time ephemeral vault #\(addressIndex) back into your shielded pool")
        guard showing, sessionGeneration == gen else { throw CancellationError() }
        let res = try await engine().sweepEphemeral(addressIndex: addressIndex); await syncAfterMutation(generation: gen, reloadVaults: true); return res
    }
    func runPrivacyAudit() async throws -> PrivacyAuditReport {
        let gen = sessionGeneration; let r = try await engine().privacyAudit()
        if showing, sessionGeneration == gen { latestAudit = r }; return r
    }
    func loadHardeningMetadataQuietly() async {
        let gen = sessionGeneration
        guard showing, case .ready(let opened) = phase else { return }
        if let adv = try? await engine().bn254Advisory(), showing, sessionGeneration == gen { bn254Advisory = adv }
        if showing, sessionGeneration == gen, let sc = try? await engine().syncCacheStatus(), showing, sessionGeneration == gen { syncCacheStatus = sc }
        if showing, sessionGeneration == gen, let pp = try? await engine().privacyPoolsState(), showing, sessionGeneration == gen { privacyPoolsState = pp }
        if opened.canSend, showing, sessionGeneration == gen, let st = try? await engine().stealthAddress(), showing, sessionGeneration == gen { stealthAddressInfo = st }
    }
    func refreshPrivacyPoolsState() async {
        let gen = sessionGeneration; guard showing, !ppRefreshing else { return }
        ppRefreshing = true
        defer { if self.sessionGeneration == gen { self.ppRefreshing = false } }
        do {
            let pp = try await engine().privacyPoolsState()
            guard showing, sessionGeneration == gen else { return }
            privacyPoolsState = pp
            if let stats = pp.poolStats { privacyPoolsPoolSnapshot = stats }
            if problem?.place == .privacyPools { problem = nil }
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
        guard online else { show(ShieldedWalletProblem.offline, at: .privacyPools); return }
        guard !ppBusy else { return }
        let gen = sessionGeneration; ppBusyKind = .prewarm; ppProgress = nil; problem = nil
        defer { if self.sessionGeneration == gen { self.ppBusyKind = nil; self.ppProgress = nil } }
        do {
            let pp = try await engine().privacyPoolsPrewarm { if self.sessionGeneration == gen { self.ppProgress = $0 } }
            if showing, sessionGeneration == gen { privacyPoolsState = pp }
        } catch {
            if showing, sessionGeneration == gen { show(error, at: .privacyPools); await refreshPrivacyPoolsState() }
        }
    }
    func syncPrivacyPools() async {
        guard online else { show(ShieldedWalletProblem.offline, at: .privacyPools); return }
        guard !ppBusy else { return }
        let gen = sessionGeneration; ppBusyKind = .sync; problem = nil
        defer { if self.sessionGeneration == gen { self.ppBusyKind = nil } }
        do {
            let pp = try await engine().privacyPoolsSync()
            guard showing, sessionGeneration == gen else { return }
            privacyPoolsState = pp
            if let stats = pp.poolStats { privacyPoolsPoolSnapshot = stats }
        } catch { if showing, sessionGeneration == gen { show(error, at: .privacyPools) } }
    }
    func preparePrivacyPools(_ req: PrivacyPoolsPrepareRequest) async throws -> PrivacyPoolsPreparedPlan {
        guard online else { throw ShieldedWalletProblem.offline }
        return try await engine().privacyPoolsPrepare(req)
    }
    func executePrivacyPools(_ plan: PrivacyPoolsPreparedPlan, explicitRagequitAck: Bool = false, progress: @escaping (ShieldedWalletSendStep) -> Void = { _ in }) async throws -> PrivacyPoolsExecutedReply {
        guard online else { throw ShieldedWalletProblem.offline }
        let gen = sessionGeneration
        try await authenticateOwner(reason: "authorize Privacy Pools v2 \(plan.kind.title.lowercased()) of \(plan.amountDecimal) \(plan.assetSymbol)")
        guard showing, sessionGeneration == gen else { throw CancellationError() }
        let req = PrivacyPoolsExecuteRequest(opId: plan.opId, planSha256: plan.planSha256, ownerAuthenticated: true, explicitRagequitAck: explicitRagequitAck)
        let reply = try await engine().privacyPoolsExecute(req, progress: progress)
        if showing, sessionGeneration == gen { privacyPoolsState = reply.state }
        return reply
    }
    func reconcilePrivacyPools(opId: String? = nil) async {
        guard online else { show(ShieldedWalletProblem.offline, at: .privacyPools); return }
        guard !ppBusy else { return }
        let gen = sessionGeneration; ppBusyKind = .reconcile; problem = nil
        defer { if self.sessionGeneration == gen { self.ppBusyKind = nil } }
        do {
            let pp = try await engine().privacyPoolsReconcile(opId: opId)
            if showing, sessionGeneration == gen { privacyPoolsState = pp }
        } catch { if showing, sessionGeneration == gen { show(error, at: .privacyPools) } }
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
    func runLeanPcsWhirClaim(numVariables: UInt8 = 15) async throws -> LeanPcsWhirResponse { try await engine().leanPcsProveWhirClaim(numVariables: numVariables) }
    func queryHardwareDevices(accountIndex: UInt32 = 0) async throws -> HardwareDevicesResponse {
        let e = try await ShieldedWalletEngine.start(network: nil, allowArtifactLoopback: false); defer { e.end() }
        return try await e.hardwareDevices(accountIndex: accountIndex)
    }

    func deriveAndSaveHardwareWallet(_ req: HardwareDeriveWalletRequest) async throws {
        let e = try await ShieldedWalletEngine.start(network: nil, allowArtifactLoopback: false); defer { e.end() }
        let d = try await e.hardwareDeriveWallet(req)
        var secret = try ShieldedWalletJSON.value(ShieldedWalletSecret.phrase(d.phrase)); defer { Places.zeroize(&secret) }
        let meta = HardwareCustodyMetadata(custodyModel: d.custodyModel, vendor: d.vendor, model: d.model, transport: d.transport, firmwareVersion: d.firmwareVersion, appVersion: d.appVersion, accountIndex: d.accountIndex, derivationPath: d.derivationPath, deviceAddress: d.deviceAddress, secureEnclaveWrapped: false)
        try ShieldedWalletVault.addHardwareDerived(secret, metadata: meta)
        custodyMetadata = ShieldedWalletVault.custodyMetadata() ?? meta; reopen()
    }

    func suggestedAIDestinationAddress(for target: PrivateAIFundingTarget) async -> String? {
        if network == .testChain, let escrow = testChainMetadata?.aiEscrow, !escrow.isEmpty { return escrow }
        guard !Places.isWalletPreview else { return nil }
        let cand: String? = switch target { case .boundlessTempoUsdce: try? await WalletKeychain.address(); case .veniceBaseUsdc: try? await VeniceWalletKeychain.address(); case .zkapiEth: nil }
        if let cand, case .valid(let checksummed) = ShieldedEIP55.validate(cand) { return checksummed }
        return nil
    }

    func recoveryPhrase() async -> String? {
        problem = nil
        do {
            try await authenticateOwner(reason: "show the wallet’s recovery phrase")
            guard var data = try ShieldedWalletVault.read() else { throw ShieldedWalletProblem.noWallet }
            defer { Places.zeroize(&data) }
            guard case .phrase(let phrase) = try JSONDecoder().decode(ShieldedWalletSecret.self, from: data) else { throw ShieldedWalletProblem.noPhrase }
            return phrase
        } catch let p as ShieldedWalletProblem where p.message == ShieldedWalletProblem.authenticationCancelled.message { return nil }
        catch { show(error, at: .recoveryPhrase); return nil }
    }

    private func authenticateOwner(reason: String) async throws {
        do { guard try await LAContext().evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason) else { throw ShieldedWalletProblem.authenticationCancelled } }
        catch let e as LAError where [.userCancel, .appCancel, .systemCancel].contains(e.code) { throw ShieldedWalletProblem.authenticationCancelled }
    }

    func forget() {
        ShieldedWalletClipboard.shared.clearNowIfOwned(); stopEngine(); problem = nil
        do { try ShieldedWalletVault.delete() } catch { show(error, at: .forget); return }
        Task { await phase3Ledger.reset() }
        do {
            for f in try FileManager.default.contentsOfDirectory(at: preparedFolder(), includingPropertiesForKeys: nil) where f.pathExtension == "state" || f.pathExtension == "state2" {
                try FileManager.default.removeItem(at: f)
            }
        } catch { show(ShieldedWalletProblem.cleanup, at: .forget); return }
        reopen()
    }

    func startTestChain() {
        problem = nil
        do {
            let input = Pipe(), p = Process()
            p.executableURL = Bundle.main.bundleURL.appending(path: "Contents/Helpers/cloak-wallet-testchain")
            p.arguments = ["--file", try preparedFolder().appending(path: "test-chain.json").path]
            p.standardInput = input.fileHandleForReading; p.standardOutput = FileHandle.nullDevice; p.standardError = FileHandle.nullDevice
            p.terminationHandler = { ended in let id = ended.processIdentifier; Task { @MainActor in ShieldedWallet.shared.testChainStopped(id) } }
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
        guard ShieldedWalletSessionGate.allowsReopen(isShowing: showing, phase: phase.gateKind) else { return }
        sessionGeneration += 1; syncs = 0; faucets = 0; prewarming = false; ppBusyKind = nil; ppRefreshing = false; artifactProgress = nil; ppProgress = nil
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
        if transportDecision == .torRequired, tor?.isRunning != true { stopTor(); stopEngine() }
        if let live, !live.isRunning { stopEngine() }
        let cur = session ?? startSession()
        do { return try await cur.value } catch { if session == cur { session = nil }; throw error }
    }
    private func stopEngine() { session?.cancel(); session = nil; live?.end(); live = nil }
    private func stopTor() {
        torStartTask?.cancel(); torStartTask = nil; tor?.stop(); tor = nil
        torPosture = !online ? .offline : (transportDecision == .directClearnetOptIn ? .directClearnet : .offline)
    }
    private func ensureTor() async throws -> ShieldedWalletTor {
        if let existing = tor, existing.isRunning { torPosture = .connected; return existing }
        if let inFlight = torStartTask { return try await inFlight.value }
        torPosture = .bootstrapping
        let dir = torDataDirectory, exe = ShieldedWalletTor.bundledExecutable
        let task = Task { try await ShieldedWalletTor.start(executable: exe, dataDirectory: dir) }
        torStartTask = task
        do {
            let started = try await task.value
            guard torStartTask == task, showing, transportDecision == .torRequired else { started.stop(); throw CancellationError() }
            torStartTask = nil; tor = started; torPosture = .connected; return started
        } catch {
            guard torStartTask == task else { throw CancellationError() }
            torStartTask = nil; if let msg = Self.message(for: error) { torPosture = .failed(msg) }; throw error
        }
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
        src.setEventHandler { MainActor.assumeIsolated { ShieldedWallet.shared.folderChanged() } }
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
