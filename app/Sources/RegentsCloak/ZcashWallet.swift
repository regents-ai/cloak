import CloakChat
import CloakControl
import CloakSupervisor
import Foundation
import LocalAuthentication
@MainActor @Observable
final class ZcashWallet {
    static let shared = ZcashWallet()
    enum State: Equatable {
        case locked, offline, synchronizing(height: UInt64, tip: UInt64), ready, pendingIncoming, pendingOutgoing, migrationRequired(String), networkDisagreement(String), outcomeUnknown(txids: [String])
        var label: String {
            switch self {
            case .locked: "Locked"; case .offline: "Offline"
            case .synchronizing(let h, let t): t > 0 ? "Syncing \(h.formatted()) / \(t.formatted())" : "Synchronizing…"
            case .ready: "Ready"; case .pendingIncoming: "Pending incoming"; case .pendingOutgoing: "Pending outgoing"
            case .migrationRequired: "Migration required"; case .networkDisagreement: "Network disagreement"; case .outcomeUnknown: "Outcome unknown — reconcile"
            }
        }
    }
    private(set) var state: State = .locked; private(set) var hasWallet = false; private(set) var network: ZcashNetwork = .testnet
    private(set) var opened: ZcashWalletOpened?; private(set) var balances: ZcashBalances?; private(set) var syncState: ZcashSyncState?
    private(set) var receiveAddress: ZcashReceiveAddress?; private(set) var history: [ZcashHistoryItem] = []; private(set) var pendingReview: ZcashPreparedPayment?; private(set) var pendingTxids: [String] = []
    private(set) var proving = false; private(set) var busy = false; private(set) var torBootstrapping = false; var lastError: String?; private(set) var lastBroadcastNotice: String?
    @ObservationIgnored private let vault = ZcashWalletVault()
    @ObservationIgnored private var engine: ZcashWalletEngine?; @ObservationIgnored private var tor: ShieldedWalletTor?; @ObservationIgnored private var torStartTask: Task<ShieldedWalletTor, any Error>?
    @ObservationIgnored private var sessionGen: UInt64 = 0; @ObservationIgnored private var routeEpoch = UUID().uuidString
    @ObservationIgnored private var reviewSessionGen: UInt64 = 0; @ObservationIgnored private var reviewRouteEpoch = ""
    @ObservationIgnored private var activeTask: Task<Void, Never>?; @ObservationIgnored private var activeTaskID: UUID?
    @ObservationIgnored private var activeSendCancel: (() -> Void)?
    private static let directOptInKey = "zcashWalletAllowDirectWithoutTor", customEndpointPrefix = "zcashWalletCustomEndpoint."
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    @ObservationIgnored private var breakUITransportOverride: ShieldedWalletTransportDecision?; @ObservationIgnored private var breakUIEndpointOverride: ShieldedWalletEndpoint?; @ObservationIgnored private var breakUIHasHelperOverride: Bool?
    init(breakUIFixture: Bool) { _ = breakUIFixture }
    func applyBreakUIFixture(hasWallet: Bool, state: State, opened: ZcashWalletOpened?, balances: ZcashBalances?, syncState: ZcashSyncState?, receiveAddress: ZcashReceiveAddress?, history: [ZcashHistoryItem], pendingTxids: [String] = [], transport: ShieldedWalletTransportDecision = .torRequired, endpoint: ShieldedWalletEndpoint? = nil, torBootstrapping: Bool = false, proving: Bool = false, hasHelper: Bool = true, lastError: String? = nil, lastBroadcastNotice: String? = nil) {
        self.hasWallet = hasWallet; self.state = state; self.opened = opened; self.balances = balances; self.syncState = syncState; self.receiveAddress = receiveAddress; self.history = history; self.pendingTxids = pendingTxids
        breakUITransportOverride = transport; breakUIEndpointOverride = endpoint; self.torBootstrapping = torBootstrapping; self.proving = proving; breakUIHasHelperOverride = hasHelper; self.lastError = lastError; self.lastBroadcastNotice = lastBroadcastNotice
    }
    #endif
    private init() { refreshLocalPresence() }
    var securityProfile: SecurityProfile { AppSettings.standard.securityProfile }
    var isTorLocked: Bool { securityProfile == .anonCloud }
    var allowDirectWithoutTor: Bool {
        get { access(keyPath: \.allowDirectWithoutTor); return UserDefaults.standard.bool(forKey: Self.directOptInKey) }
        set { withMutation(keyPath: \.allowDirectWithoutTor) { UserDefaults.standard.set(newValue, forKey: Self.directOptInKey) }; invalidateRouteAndLock() }
    }
    var transportDecision: ShieldedWalletTransportDecision {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if let ov = breakUITransportOverride { return ov }
        #endif
        return ShieldedWalletTransportPolicy.decide(profile: securityProfile, allowDirectWithoutTor: allowDirectWithoutTor)
    }
    var online: Bool { transportDecision != .offline }
    var customEndpointText: String {
        get { access(keyPath: \.customEndpointText); return UserDefaults.standard.string(forKey: Self.customEndpointPrefix + network.rawValue) ?? "" }
        set { withMutation(keyPath: \.customEndpointText) { UserDefaults.standard.set(newValue.trimmingCharacters(in: .whitespacesAndNewlines), forKey: Self.customEndpointPrefix + network.rawValue) }; invalidateRouteAndLock() }
    }
    var activeEndpoint: ShieldedWalletEndpoint? {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if let ov = breakUIEndpointOverride { return ov }
        #endif
        let c = customEndpointText.trimmingCharacters(in: .whitespacesAndNewlines); return c.isEmpty ? network.defaultEndpoint : Self.parseEndpoint(c)
    }
    static func parseEndpoint(_ raw: String) -> ShieldedWalletEndpoint? {
        let s = raw.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "https://", with: "").replacingOccurrences(of: "http://", with: "")
        guard let idx = s.lastIndex(of: ":") else { return nil }
        let host = String(s[..<idx]).lowercased()
        guard let port = UInt16(s[s.index(after: idx)...]), !host.isEmpty, !host.contains("/"), !host.contains(where: \.isWhitespace), ShieldedWalletEndpoint.validatedTLSPort(port) else { return nil }
        return ShieldedWalletEndpoint(host: host, port: port)
    }
    var dataDirectory: URL { Places.support.appending(path: "Zcash Wallet/\(network.rawValue)") }
    var torDirectory: URL { Places.support.appending(path: "Zcash Wallet/tor") }
    var torPID: pid_t? { tor?.isRunning == true ? tor?.pid : nil }
    func refreshLocalPresence() {
        hasWallet = (try? vault.exists(network: network)) ?? false
        if !hasWallet { state = .locked; opened = nil; balances = nil; history = []; receiveAddress = nil; pendingReview = nil } else if !online && engine == nil { state = .offline }
    }
    func selectNetwork(_ next: ZcashNetwork) {
        if next == .mainnet && !ZcashNetwork.isMainnetEnabled { lastError = ZcashWalletError.mainnetDisabled.localizedDescription; return }
        guard next != network else { return }; lock(); network = next; refreshLocalPresence()
    }
    func securityProfileChanged() { invalidateRouteAndLock() }
    func stopForQuit() { lock(); stopTor() }
    private func invalidateRouteAndLock() { routeEpoch = UUID().uuidString; pendingReview = nil; lock(); if !online { state = .offline } }
    private func stopTor() { torStartTask?.cancel(); torStartTask = nil; torBootstrapping = false; tor?.stop(); tor = nil }
    func lock() {
        sessionGen += 1
        activeTask?.cancel(); activeTask = nil; activeTaskID = nil
        activeSendCancel?(); activeSendCancel = nil
        proving = false; busy = false; pendingReview = nil; opened = nil; receiveAddress = nil
        ShieldedWalletClipboard.shared.clearNowIfOwned()
        if let eng = engine { engine = nil; Task { await eng.stop() } }
        stopTor()
        state = online ? .locked : .offline
    }
    func runtimePackTransport() async throws -> PackDownloadTransport {
        switch transportDecision { case .offline: .offline; case .directClearnetOptIn: .direct; case .torRequired: .torUnixSocket(path: try await ensureTor().socketPath) }
    }
    func installRuntimePack() async { lastError = nil; busy = true; defer { busy = false }; do { try await Launch.supervisor.runtimePacks.ensureInstalled(.zcash, transport: try await runtimePackTransport()) } catch { lastError = error.localizedDescription } }
    var hasLocalHelperBinary: Bool {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if let ov = breakUIHasHelperOverride { return ov }
        #endif
        if Launch.supervisor.manifest.pack(.zcash) != nil, !Launch.supervisor.runtimePacks.state(for: .zcash).isReady { return false }
        return (try? resolvedHelperBinary()) != nil
    }
    func clearBroadcastNotice() { lastBroadcastNotice = nil }
    func generateFreshReceiveAddress() async {
        guard let eng = engine else { return }; lastError = nil
        do { let addr = try await eng.newReceiveAddress(); if addr.shieldedOnly { receiveAddress = addr } }
        catch { lastError = error.localizedDescription }
    }
    private func resolvedHelperBinary() throws -> (url: URL, sha256: String) {
        if let pin = Launch.supervisor.manifest.pin(for: .zcashWallet) { let url = Launch.layout.url(pin); if FileManager.default.isReadableFile(atPath: url.path) { return (url, pin.sha256) } }
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        let env = ProcessInfo.processInfo.environment
        if let raw = env["CLOAK_ZCASH_WALLET_BIN"]?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty {
            let url = URL(filePath: raw); guard FileManager.default.isReadableFile(atPath: url.path) else { throw ZcashWalletError.packNotInstalled }
            let pin = env["CLOAK_ZCASH_WALLET_SHA256"]?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            guard !pin.isEmpty else { throw ZcashWalletError.pinVerificationFailed("CLOAK_ZCASH_WALLET_SHA256 is required with CLOAK_ZCASH_WALLET_BIN") }
            return (url, pin)
        }
        #endif
        throw ZcashWalletError.packNotInstalled
    }
    private func ensureTor() async throws -> ShieldedWalletTor {
        guard transportDecision == .torRequired else { throw ZcashWalletError.offline }
        if let existing = tor, existing.isRunning { return existing }
        if let inFlight = torStartTask { return try await inFlight.value }
        let startGen = sessionGen
        torBootstrapping = true
        let dir = torDirectory, exe = ShieldedWalletTor.bundledExecutable
        let task = Task { try await ShieldedWalletTor.start(executable: exe, dataDirectory: dir) }
        torStartTask = task
        do {
            let started = try await task.value
            guard torStartTask == task, transportDecision == .torRequired, sessionGen == startGen else {
                started.stop()
                if torStartTask == task { torStartTask = nil; torBootstrapping = false }
                throw CancellationError()
            }
            torStartTask = nil; torBootstrapping = false; tor = started; return started
        } catch {
            if torStartTask == task { torStartTask = nil; torBootstrapping = false }
            throw error
        }
    }
    private func startEngine(online onlineSession: Bool) async throws -> ZcashWalletEngine {
        if let existing = engine, await existing.isRunning { return existing }
        guard let ep = activeEndpoint else { throw ZcashWalletError.invalidEndpoint }
        let (binURL, sha256) = try resolvedHelperBinary(); try Places.makeOwnerOnly(dataDirectory)
        let startGen = sessionGen
        let tunnel: ShieldedWalletTunnel?
        if onlineSession {
            switch transportDecision {
            case .offline: throw ZcashWalletError.offline
            case .directClearnetOptIn: tunnel = try await ShieldedWalletTunnel.start(allowingEndpoints: [ep], transport: .directClearnet)
            case .torRequired: tunnel = try await ShieldedWalletTunnel.start(allowingEndpoints: [ep], transport: .tor(socketPath: try await ensureTor().socketPath))
            }
        } else { tunnel = nil }
        guard sessionGen == startGen, !Task.isCancelled else { tunnel?.stop(); throw CancellationError() }
        do {
            let transport = try SandboxedZcashTransport(binaryURL: binURL, expectedSHA256: sha256, tunnel: tunnel, dataDirectory: dataDirectory); sessionGen += 1
            let eng = ZcashWalletEngine(transport: transport, network: network, sessionGeneration: sessionGen) { await MainActor.run { if Launch.supervisor.loadedLocalModel != nil { Launch.supervisor.unloadLocalModels() } } }
            engine = eng; return eng
        } catch { tunnel?.stop(); throw error }
    }
    private func authenticateOwner(reason: String) async throws {
        do { guard try await LAContext().evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason) else { throw ZcashWalletError.authenticationCancelled } }
        catch let e as LAError where [.userCancel, .appCancel, .systemCancel].contains(e.code) { throw ZcashWalletError.authenticationCancelled }
    }
    func generateNewSeedForBackup() async throws -> ZcashCreatedWallet {
        if network == .mainnet && !ZcashNetwork.isMainnetEnabled { throw ZcashWalletError.mainnetDisabled }
        guard hasLocalHelperBinary else { throw ZcashWalletError.packNotInstalled }
        let (binURL, sha256) = try resolvedHelperBinary(), scratch = FileManager.default.temporaryDirectory.appending(path: "cloak-zcash-preview-\(UUID().uuidString)")
        try Places.makeOwnerOnly(scratch); defer { try? FileManager.default.removeItem(at: scratch) }
        let previewEngine = ZcashWalletEngine(transport: try SandboxedZcashTransport(binaryURL: binURL, expectedSHA256: sha256, tunnel: nil, dataDirectory: scratch), network: network, sessionGeneration: 0)
        var tmp = [UInt8](repeating: 0, count: 32); guard SecRandomCopyBytes(kSecRandomDefault, 32, &tmp) == errSecSuccess else { await previewEngine.stop(); throw ZcashWalletError.keychain }
        let hexKey = tmp.map { String(format: "%02x", $0) }.joined(); Places.zeroize(&tmp)
        do { let created = try await previewEngine.createWallet(dbKeyHex: hexKey, endpoint: nil); await previewEngine.stop(); return created } catch { await previewEngine.stop(); throw error }
    }
    func saveVerifiedNewWallet(mnemonic24: String, birthdayHeight: UInt64, useQsk: Bool = true) async throws {
        if network == .mainnet && !ZcashNetwork.isMainnetEnabled { throw ZcashWalletError.mainnetDisabled }
        guard hasLocalHelperBinary else { throw ZcashWalletError.packNotInstalled }
        let record = try ZcashSeedRecord.normalized(phrase: mnemonic24, metadata: ZcashRecoveryMetadata(network: network, useQsk: useQsk, birthdayHeight: birthdayHeight))
        try vault.saveNewWallet(record: record, network: network); hasWallet = true; ShieldedWalletClipboard.shared.clearNowIfOwned()
        do {
            guard let dbKey = try vault.readDBKeyHex(network: network) else { throw ZcashWalletError.keychain }
            let eng = try await startEngine(online: online)
            let res = try await eng.restoreWallet(mnemonic24: record.mnemonic24, dbKeyHex: dbKey, birthdayHeight: birthdayHeight, useQsk: useQsk, endpoint: online ? activeEndpoint.map { "https://\($0.host):\($0.port)" } : nil)
            await eng.setWalletId(res.walletId); opened = res; applyPostOpenState(res); await refreshBalancesAndHistory()
        } catch { try? vault.delete(network: network); try? FileManager.default.removeItem(at: dataDirectory); hasWallet = false; lock(); throw error }
    }
    func restoreWallet(mnemonic24: String, birthdayHeight: UInt64?, passphrase: String? = nil) async throws {
        guard hasLocalHelperBinary else { throw ZcashWalletError.packNotInstalled }
        if network == .mainnet && !ZcashNetwork.isMainnetEnabled { throw ZcashWalletError.mainnetDisabled }
        let record = try ZcashSeedRecord.normalized(phrase: mnemonic24, metadata: ZcashRecoveryMetadata(network: network, useQsk: true, birthdayHeight: birthdayHeight ?? 0), passphrase: passphrase)
        try vault.saveNewWallet(record: record, network: network); hasWallet = true
        do {
            guard let dbKey = try vault.readDBKeyHex(network: network) else { throw ZcashWalletError.keychain }
            let eng = try await startEngine(online: online)
            let res = try await eng.restoreWallet(mnemonic24: record.mnemonic24, dbKeyHex: dbKey, birthdayHeight: birthdayHeight, useQsk: nil, endpoint: online ? activeEndpoint.map { "https://\($0.host):\($0.port)" } : nil)
            await eng.setWalletId(res.walletId); opened = res; applyPostOpenState(res); await refreshBalancesAndHistory()
        } catch { try? vault.delete(network: network); hasWallet = false; lock(); throw error }
    }
    func unlock() async throws {
        lastError = nil; busy = true; defer { busy = false }
        guard try vault.exists(network: network), let dbKey = try vault.readDBKeyHex(network: network) else { throw ZcashWalletError.noWallet }
        let eng = try await startEngine(online: online), res = try await eng.openWallet(dbKeyHex: dbKey, endpoint: online ? activeEndpoint.map { "https://\($0.host):\($0.port)" } : nil)
        await eng.setWalletId(res.walletId); opened = res; applyPostOpenState(res); await refreshBalancesAndHistory()
    }
    private func applyPostOpenState(_ res: ZcashWalletOpened) { pendingTxids = res.pendingTxids ?? []; state = !pendingTxids.isEmpty ? .outcomeUnknown(txids: pendingTxids) : (!online ? .offline : .ready) }
    func startSync() async {
        guard online else { lastError = ZcashWalletError.offline.localizedDescription; state = .offline; return }
        guard state != .locked else { return }
        activeTask?.cancel()
        let taskID = UUID()
        let task = Task { [weak self] in
            guard let self else { return }
            defer { if self.activeTaskID == taskID { self.activeTask = nil; self.activeTaskID = nil } }
            self.lastError = nil
            self.state = .synchronizing(height: self.syncState?.syncedHeight ?? 0, tip: self.syncState?.chainTipHeight ?? 0)
            do {
                let eng = try await self.startEngine(online: true)
                let gen = self.sessionGen
                try Task.checkCancellation()
                let st = try await eng.startSync()
                guard ZcashSessionStateReducer.shouldApplySyncResult(startedGen: gen, currentGen: self.sessionGen, isLocked: self.state == .locked) else { return }
                self.syncState = st
                if let diag = st.networkDisagreement, !diag.isEmpty { self.state = .networkDisagreement(diag); return }
                await self.refreshBalancesAndHistory()
                guard ZcashSessionStateReducer.shouldApplySyncResult(startedGen: gen, currentGen: self.sessionGen, isLocked: self.state == .locked) else { return }
                self.state = !self.pendingTxids.isEmpty ? .outcomeUnknown(txids: self.pendingTxids) : ((self.balances?.pendingZatoshis ?? 0) > 0 ? .pendingIncoming : .ready)
            } catch is CancellationError {
                guard self.state != .locked else { return }
                self.state = !self.pendingTxids.isEmpty ? .outcomeUnknown(txids: self.pendingTxids) : (self.online ? .ready : .offline)
            } catch {
                guard self.state != .locked else { return }
                self.lastError = error.localizedDescription
                self.state = !self.pendingTxids.isEmpty ? .outcomeUnknown(txids: self.pendingTxids) : (self.online ? .ready : .offline)
            }
        }
        activeTaskID = taskID
        activeTask = task
        await task.value
    }
    func pauseSync() async { guard let eng = engine else { return }; do { syncState = try await eng.pauseSync(); state = online ? .ready : .offline } catch { lastError = error.localizedDescription } }
    func refreshBalancesAndHistory() async {
        guard let eng = engine else { return }
        if let b = try? await eng.getBalances() { balances = b }; if let a = try? await eng.newReceiveAddress(), a.shieldedOnly { receiveAddress = a }
        if let h = try? await eng.getHistory(limit: 50) { history = h.items }; if let s = try? await eng.getSyncState() { syncState = s }
    }
    func prepareSend(recipient: String, amountText: String, memo: String?) async throws -> ZcashPreparedPayment {
        guard online else { throw ZcashWalletError.offline }; guard let zats = ZcashZatoshis.parse(amountText), zats > 0 else { throw ZcashWalletError.invalidAmount }
        let cleanMemo = memo?.trimmingCharacters(in: .whitespacesAndNewlines)
        let p = try await startEngine(online: true).preparePayment(recipient: recipient.trimmingCharacters(in: .whitespacesAndNewlines), amountZatoshis: zats, memo: cleanMemo?.isEmpty == true ? nil : cleanMemo, routeEpoch: routeEpoch)
        guard ZcashZatoshis.exactTotal(amount: p.amountZatoshis, fee: p.feeZatoshis) == p.totalZatoshis else { throw ZcashWalletError.unreadable }
        pendingReview = p; reviewSessionGen = sessionGen; reviewRouteEpoch = routeEpoch; return p
    }
    func authorizeAndSend(reviewId: String) async throws -> ZcashBroadcastResult {
        guard online else { throw ZcashWalletError.offline }
        guard let r = pendingReview, r.reviewId == reviewId, reviewSessionGen == sessionGen, reviewRouteEpoch == routeEpoch else { pendingReview = nil; throw ZcashWalletError.staleReview }
        try await authenticateOwner(reason: "authorize Zcash shielded send of \(ZcashZatoshis.format(r.amountZatoshis)) (fee \(ZcashZatoshis.format(r.feeZatoshis)))")
        guard pendingReview?.reviewId == reviewId, reviewSessionGen == sessionGen, reviewRouteEpoch == routeEpoch else { throw ZcashWalletError.staleReview }
        let eng = try await startEngine(online: true)
        let gen = sessionGen
        pendingReview = nil; proving = true; state = .pendingOutgoing; lastError = nil
        let sendTask = Task<ZcashBroadcastResult, any Error> {
            var persistedTxids: [String] = []
            do {
                guard try await eng.authorizePayment(reviewId: reviewId, approvalToken: "macos-lacontext-\(reviewId)").authorized else { throw ZcashWalletError.authenticationCancelled }
                try Task.checkCancellation()
                let signed = try await eng.signAndPersist(reviewId: reviewId)
                guard signed.durablyPersisted, !signed.transactionIds.isEmpty else {
                    throw ZcashWalletError.worker(code: "persist-failed", message: "Pre-broadcast durable journal commit failed; broadcast aborted (0 bytes sent).")
                }
                persistedTxids = signed.transactionIds
                try Task.checkCancellation()
                let res = try await eng.broadcast(transactionIds: signed.transactionIds)
                await MainActor.run {
                    self.pendingTxids = ZcashSessionStateReducer.mergePendingTxids(existing: self.pendingTxids, adding: res.outcomeUnknown)
                    if self.sessionGen == gen, self.state != .locked {
                        self.state = self.pendingTxids.isEmpty ? .pendingOutgoing : .outcomeUnknown(txids: self.pendingTxids)
                    }
                    self.lastBroadcastNotice = res.outcomeUnknown.isEmpty ? "Broadcast submitted (\(res.submitted.count) tx). Awaiting shielded confirmations." : "Transaction persisted locally, but broadcast confirmation is unknown. Reconcile before retrying."
                }
                await self.refreshBalancesAndHistory()
                return res
            } catch {
                await MainActor.run {
                    let outcome = ZcashSessionStateReducer.outcomeAfterSendError(existingPending: self.pendingTxids, newlyPersisted: persistedTxids, online: self.online)
                    switch outcome {
                    case .outcomeUnknown(let txids):
                        self.pendingTxids = txids
                        if !persistedTxids.isEmpty {
                            self.lastBroadcastNotice = "Transaction persisted locally, but broadcast confirmation is unknown. Reconcile before retrying."
                        }
                        if self.state != .locked { self.state = .outcomeUnknown(txids: txids) }
                    case .ready:
                        if self.sessionGen == gen, self.state != .locked { self.state = .ready }
                    case .offline:
                        if self.sessionGen == gen, self.state != .locked { self.state = .offline }
                    }
                }
                throw error
            }
        }
        activeSendCancel = { sendTask.cancel() }
        defer { proving = false; activeSendCancel = nil }
        return try await sendTask.value
    }
    func cancelPreparedOrProving() {
        pendingReview = nil
        activeTask?.cancel(); activeTask = nil; activeTaskID = nil
        activeSendCancel?(); activeSendCancel = nil
        if proving { proving = false; lock() }
    }
    func reconcilePending() async {
        guard online, !pendingTxids.isEmpty else { return }; lastError = nil; busy = true; defer { busy = false }
        do {
            let res = try await startEngine(online: true).reconcile(transactionIds: pendingTxids); pendingTxids = res.outcomeUnknown
            state = !res.outcomeUnknown.isEmpty ? .outcomeUnknown(txids: res.outcomeUnknown) : (!res.pending.isEmpty ? .pendingOutgoing : .ready)
            if res.outcomeUnknown.isEmpty && res.pending.isEmpty { lastBroadcastNotice = "Reconciliation complete (\(res.confirmed.count) confirmed, \(res.expired.count) expired)." }
            await refreshBalancesAndHistory()
        } catch { lastError = error.localizedDescription }
    }
    func revealRecoveryPhrase() async throws -> ZcashSeedRecord {
        try await authenticateOwner(reason: "reveal your isolated 24-word Zcash recovery phrase")
        guard let record = try vault.readSeed(network: network) else { throw ZcashWalletError.noWallet }; return record
    }
    func exportRecovery(passphrase: String) async throws -> ZcashRecoveryExport {
        guard passphrase.trimmingCharacters(in: .whitespacesAndNewlines).count >= 12 else { throw ZcashWalletError.worker(code: "weak-passphrase", message: "Use a recovery passphrase of at least 12 non-whitespace characters.") }
        try await authenticateOwner(reason: "export an encrypted Zcash recovery backup"); return try await startEngine(online: false).exportRecovery(passphrase: passphrase)
    }
    func forgetWallet() {
        lock(); lastError = nil
        do { try vault.delete(network: network); try? FileManager.default.removeItem(at: dataDirectory); hasWallet = false; balances = nil; history = []; pendingTxids = []; lastBroadcastNotice = nil }
        catch { lastError = error.localizedDescription }
    }
}
