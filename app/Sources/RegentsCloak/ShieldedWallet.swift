#if CLOAK_SHIELDED_WALLET_DEV
import CloakControl
import Darwin
import Foundation
import LocalAuthentication

enum ShieldedWalletNetwork: String, CaseIterable, Identifiable {
    case ethereum, sepolia, testChain

    var id: Self { self }

    var title: String {
        switch self {
        case .ethereum: "Ethereum"
        case .sepolia: "Sepolia"
        case .testChain: "Test chain"
        }
    }

    /// What `open` takes for this network, with the only hosts the tunnel
    /// lets through: the contract's list, fixed here so the engine never
    /// chooses them.
    func config(testChain file: URL) throws -> ShieldedWalletNetworkConfig {
        let services: Set = ["rail-squid.squids.live", "ppoi.fdi.network", "raw.githubusercontent.com"]
        switch self {
        case .ethereum:
            return try .init(chainID: 1, rpcHost: "ethereum-rpc.publicnode.com", services: services)
        case .sepolia:
            return try .init(chainID: 11_155_111, rpcHost: "ethereum-sepolia-rpc.publicnode.com", services: services)
        case .testChain:
            return try .init(testChain: file)
        }
    }
}

struct ShieldedWalletNetworkConfig {
    /// The `network` value of `open`.
    let json: Data
    let hosts: Set<String>
    /// The test chain's port on this Mac, reached without the tunnel.
    let testChainPort: UInt16?
    /// Ends this network's state file name after the wallet's ID, as the
    /// contract names it.
    let stateSuffix: String

    init(chainID: UInt64, rpcHost: String, services: Set<String>) throws {
        json = ShieldedWalletJSON.object([
            ("chainID", try ShieldedWalletJSON.value(chainID)),
            ("rpc", try ShieldedWalletJSON.value("https://\(rpcHost)")),
        ])
        hosts = services.union([rpcHost])
        testChainPort = nil
        stateSuffix = "-\(chainID)"
    }

    /// Reads the file the test chain writes once it is ready. Its own bytes
    /// go to the engine as `testChain`, on one line.
    init(testChain file: URL) throws {
        struct TestChain: Decodable {
            let chainID: UInt64
            let rpc: String
            let instance: String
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
        json = ShieldedWalletJSON.object([
            ("chainID", try ShieldedWalletJSON.value(chain.chainID)),
            ("rpc", try ShieldedWalletJSON.value(chain.rpc)),
            ("testChain", Data(data.map { $0 == 0x0A || $0 == 0x0D ? 0x20 : $0 })),
        ])
        hosts = ["raw.githubusercontent.com"]
        testChainPort = port
        stateSuffix = "-\(chain.chainID)-\(chain.instance)"
    }
}

/// The Shielded Wallet: its Keychain secret, its engine, and what the window
/// shows. Opening the window opens the saved wallet and shows its last saved
/// snapshot without the network; nothing syncs until the person asks, except
/// that a confirmed deposit, send or withdrawal brings a fresh snapshot.
/// Closing the window ends the engine.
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

    /// The control a problem shows beside.
    enum Place {
        case sync, testFunds, testChain, recoveryPhrase, forget
    }

    struct Problem {
        let place: Place
        let message: String
    }

    private(set) var phase = Phase.closed
    private(set) var snapshot: ShieldedWalletSnapshot?
    /// When this wallet's state on this network was last saved; none before
    /// its first sync here.
    private(set) var savedAt: Date?
    private(set) var syncs = 0
    private(set) var syncProgress: ShieldedWalletSyncProgress?
    private(set) var faucets = 0
    private(set) var problem: Problem?
    private(set) var startingTestChain = false
    /// Counts the window's closings, so each opening starts with fresh screens.
    private(set) var visit = 0

    @ObservationIgnored private var showing = false
    @ObservationIgnored private var session: Task<ShieldedWalletEngine, any Error>?
    @ObservationIgnored private var live: ShieldedWalletEngine?
    @ObservationIgnored private var stateFile: URL?
    @ObservationIgnored private var testChain: Process?
    /// Kept for Cloak's life: the test chain stops when this closes.
    @ObservationIgnored private var testChainInput: FileHandle?
    @ObservationIgnored private var watcher: (any DispatchSourceFileSystemObject)?
    @ObservationIgnored private var testChainBytes: Data?

    private let folder = Places.support.appending(path: "Shielded Wallet")
    private var testChainFile: URL { folder.appending(path: "test-chain.json") }
    private static let networkKey = "shieldedWalletNetwork"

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

    /// The engine reaches the network only while the security profile allows the cloud.
    var online: Bool { AppSettings.standard.securityProfile == .privateCloud }

    /// The window opened.
    func open() {
        guard !showing else { return }
        showing = true
        reopen()
    }

    /// The window closed.
    func close() {
        showing = false
        stopEngine()
        stopWatching()
        phase = .closed
        snapshot = nil
        savedAt = nil
        problem = nil
        visit += 1
    }

    /// Stops the window session and any local test chain before the app quits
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
        stopEngine()
        if case .opening = phase { reopen() }
    }

    /// A new recovery phrase from an engine that opens no wallet.
    func newPhrase() async throws -> String {
        let engine = try await ShieldedWalletEngine.start(network: nil)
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
        let config = try network.config(testChain: testChainFile)
        let folder = try preparedFolder()
        let engine = try await ShieldedWalletEngine.start(network: nil)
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
                apply(try await engine().sync { self.syncProgress = $0 })
            } catch {
                show(error, at: .sync)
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
                apply(try await engine().faucet())
            } catch {
                show(error, at: .testFunds)
            }
        }
    }

    func quote(_ action: ShieldedWalletAction) async throws -> ShieldedQuote {
        guard online else { throw ShieldedWalletProblem.offline }
        return try await engine().quote(action)
    }

    /// Sends a quote the person reviewed, and returns its transaction hashes.
    func send(_ quote: ShieldedQuote, progress: @escaping (ShieldedWalletSendStep) -> Void) async throws -> [String] {
        guard online else { throw ShieldedWalletProblem.offline }
        let sent = try await engine().send(quote, progress: progress)
        apply(sent.snapshot)
        return sent.transactions
    }

    /// The recovery phrase, after the Mac's own owner check; none when the
    /// person cancels the check, or with a problem beside the button.
    func recoveryPhrase() async -> String? {
        problem = nil
        let context = LAContext()
        do {
            guard try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: "show the wallet’s recovery phrase")
            else { return nil }
            guard var data = try ShieldedWalletVault.read() else { throw ShieldedWalletProblem.noWallet }
            defer { Places.zeroize(&data) }
            guard case .phrase(let phrase) = try JSONDecoder().decode(ShieldedWalletSecret.self, from: data) else {
                throw ShieldedWalletProblem.noPhrase
            }
            return phrase
        } catch let error as LAError where [.userCancel, .appCancel, .systemCancel].contains(error.code) {
            return nil
        } catch {
            show(error, at: .recoveryPhrase)
            return nil
        }
    }

    /// Deletes this wallet's saved state, then its secret. Saved state is
    /// only a record of the chain a sync rebuilds, so it goes first.
    func forget() {
        stopEngine()
        problem = nil
        do {
            for file in try FileManager.default.contentsOfDirectory(at: preparedFolder(), includingPropertiesForKeys: nil)
            where file.pathExtension == "state" {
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
        savedAt = nil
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

    private func startSession() -> Task<ShieldedWalletEngine, any Error> {
        let task = Task { try await launch() }
        session = task
        return task
    }

    private func launch() async throws -> ShieldedWalletEngine {
        let config = try network.config(testChain: testChainFile)
        let folder = try preparedFolder()
        guard var secret = try ShieldedWalletVault.read() else { throw ShieldedWalletProblem.noWallet }
        defer { Places.zeroize(&secret) }
        let engine = try await ShieldedWalletEngine.start(network: online ? config : nil)
        do {
            let opened = try await engine.open(secret: secret, network: config.json, stateDirectory: folder)
            try Task.checkCancellation()
            live = engine
            stateFile = folder.appending(path: "\(opened.walletID)\(config.stateSuffix).state")
            phase = .ready(opened)
            apply(opened.snapshot)
            return engine
        } catch {
            engine.end()
            throw error
        }
    }

    private func apply(_ snapshot: ShieldedWalletSnapshot?) {
        self.snapshot = snapshot
        // Read attributes via FileManager rather than URL.resourceValues, which
        // caches contentModificationDate across saves on the same URL.
        savedAt = stateFile.flatMap { (try? FileManager.default.attributesOfItem(atPath: $0.path)[.modificationDate]) as? Date }
    }

    private func show(_ error: any Error, at place: Place) {
        guard let message = Self.message(for: error) else { return }
        problem = Problem(place: place, message: message)
    }

    /// The wallet's owner-only folder: the engine's saved state and the
    /// test chain's file.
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
#endif
