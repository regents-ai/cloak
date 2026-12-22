import AppKit
import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import Foundation
import Observation
import UniformTypeIdentifiers

private struct SealExecParams<A: Encodable & Sendable>: Encodable, Sendable {
    let action: A
    let binaryPath: String
    let expectedBinarySha256: String
    let workDir: String
    let securityProfile: String
    let offlineSessionEnforced: Bool
    let torSocksProxy: String?
    let rpcUrl: String
    let signerKeyHex: String
    let recoveryWords: String?
    let backupDestPath: String?
    let touchIdConfirmed: Bool
    let hostRamBytes: UInt64
    let activeGovernorBytes: UInt64
    let timeoutSecs: UInt64
}

@MainActor
@Observable
final class SealSession {
    private static var _shared: SealSession?
    static var ifInitialized: SealSession? { _shared }
    static var shared: SealSession {
        if let existing = _shared { return existing }
        let created = SealSession()
        _shared = created
        return created
    }

    private enum DefaultsKey {
        static let binaryPath = "cloak.seal.verifiedBinaryPath"
        static let binarySha = "cloak.seal.verifiedBinarySha256"
        static let backupKind = "cloak.seal.backupKind"
        static let backupReason = "cloak.seal.backupReason"
        static let backupShaPrefix = "cloak.seal.backupShaPrefix"
        static let backupTimestamp = "cloak.seal.backupTimestamp"
    }

    private static let proverLeaseBytes: UInt64 = 786_432_000
    private static let defaultDeploymentId = "sepolia-0x94dcf8e3daf36cc4521f87cc1e2667c343990b93"
    private static let defaultSepoliaPool = "0x94dCF8e3daf36Cc4521f87Cc1E2667c343990b93"
    private static let defaultSepoliaRpcUrl = "https://ethereum-sepolia.publicnode.com"

    private var activeDeploymentId: String {
        registry?.deploymentId ?? Self.defaultDeploymentId
    }

    var registry: SealRegistryDTO?
    var balanceSnapshot: SealBalanceSnapshotDTO?
    var verifiedBinary: SealPinnedBinary?
    var signerAddress: String?
    var ownPaymentAddress: String?
    var oneTimeRecoveryWords: String?
    var importWordsInput = ""
    var backupState: SealBackupState = .requiredBeforeDeposits

    var sendKind: SealPaymentKind = .reclaimable7Day
    var sendRecipient = ""
    var sendAddressCheck: SealAddressSummaryDTO?
    var sendAddressError: String?
    var sendPositionSpec = "0x94a9D9AC8a22534E3FaCa9F4e7F2E2cf85d5E4C8:aave"
    var sendAmountInput = ""

    var depositPositionSpec = "0x94a9D9AC8a22534E3FaCa9F4e7F2E2cf85d5E4C8:aave"
    var depositAmountInput = ""
    var depositIntent: SealDepositBridgeIntent?
    var pendingDepositQuote: SealBoundQuote?

    var convertSourceSpec = "0x94a9D9AC8a22534E3FaCa9F4e7F2E2cf85d5E4C8:idle"
    var convertAmountInput = ""
    var pendingConvertQuote: SealBoundQuote?

    var withdrawPositionSpec = "0x94a9D9AC8a22534E3FaCa9F4e7F2E2cf85d5E4C8:aave"
    var withdrawAmountInput = ""
    var withdrawRecipient = ""
    var pendingWithdrawQuote: SealBoundQuote?

    var rfqBuyPositionSpec = "0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0:aave"
    var lastRfqPrecommitment: String?
    var lastPaymentFilePath: String?
    var verifiedBinarySource: String?
    var lastInvocation: SealCliInvocationDTO?
    var statusMessage: String?
    var errorMessage: String?
    var workerPhase: SealWorkerPhase = .idle
    var torBootstrapping = false
    private(set) var dedicatedTorSocket: String?
    var isBusy: Bool { workerPhase != .idle }
    @ObservationIgnored private let torLauncher = SingleFlightTorLauncher()
    @ObservationIgnored private var teardownEpoch: UInt64 = 0

    var workDirectory: URL {
        Launch.layout.support.appending(path: "seal-sepolia-dev", directoryHint: .isDirectory)
    }

    private func position(for spec: String) -> SealPositionDTO? {
        registry?.positions.first { $0.cliSpec == spec }
    }

    var selectedDepositPosition: SealPositionDTO? { position(for: depositPositionSpec) }
    var selectedSendPosition: SealPositionDTO? { position(for: sendPositionSpec) }
    var selectedConvertPosition: SealPositionDTO? { position(for: convertSourceSpec) }
    var selectedWithdrawPosition: SealPositionDTO? { position(for: withdrawPositionSpec) }

    var convertiblePositions: [SealPositionDTO] {
        let all = registry?.positions ?? []
        return all.filter { $0.counterpartSpec(in: all) != nil }
    }

    var activeTorSocket: String? {
        if let sock = Launch.supervisor.torSocket, !sock.isEmpty { return sock }
        if let sock = dedicatedTorSocket, torLauncher.isRunning { return sock }
        return nil
    }

    var networkPosture: SealNetworkPosture {
        let settings = AppSettings.standard
        return SealNetworkPosture.evaluate(
            isLocalOnly: settings.effectiveSecurityProfile == .localOnly,
            offlineEnforced: settings.offlineSessionEnforced,
            torEnabled: true,
            torProxy: activeTorSocket
        )
    }

    private init() {
        backupState = Self.restoreBackupState(deploymentId: Self.defaultDeploymentId)
    }

    private static func scopedBackupKey(_ base: String, deploymentId: String) -> String {
        "\(base).\(deploymentId)"
    }

    private static func restoreBackupState(deploymentId: String) -> SealBackupState {
        let d = UserDefaults.standard
        switch d.string(forKey: scopedBackupKey(DefaultsKey.backupKind, deploymentId: deploymentId)) {
        case "verified":
            let prefix = d.string(forKey: scopedBackupKey(DefaultsKey.backupShaPrefix, deploymentId: deploymentId)) ?? ""
            let ts = d.double(forKey: scopedBackupKey(DefaultsKey.backupTimestamp, deploymentId: deploymentId))
            if !prefix.isEmpty, ts > 0 {
                return .verified(path: "", sha256Prefix: prefix, exportedAt: Date(timeIntervalSince1970: ts))
            }
        case "stale":
            let reason = d.string(forKey: scopedBackupKey(DefaultsKey.backupReason, deploymentId: deploymentId))
                ?? "activity since last backup"
            return .staleAfterActivity(reason: reason)
        default:
            break
        }
        return .requiredBeforeDeposits
    }

    private func setBackupState(_ next: SealBackupState) {
        backupState = next
        let d = UserDefaults.standard
        let dep = activeDeploymentId
        let kindKey = Self.scopedBackupKey(DefaultsKey.backupKind, deploymentId: dep)
        let reasonKey = Self.scopedBackupKey(DefaultsKey.backupReason, deploymentId: dep)
        let shaKey = Self.scopedBackupKey(DefaultsKey.backupShaPrefix, deploymentId: dep)
        let tsKey = Self.scopedBackupKey(DefaultsKey.backupTimestamp, deploymentId: dep)
        switch next {
        case .requiredBeforeDeposits:
            d.set("required", forKey: kindKey)
            d.removeObject(forKey: reasonKey)
            d.removeObject(forKey: shaKey)
            d.removeObject(forKey: tsKey)
        case .verified(_, let shaPrefix, let exportedAt):
            d.set("verified", forKey: kindKey)
            d.set(shaPrefix, forKey: shaKey)
            d.set(exportedAt.timeIntervalSince1970, forKey: tsKey)
            d.removeObject(forKey: reasonKey)
        case .staleAfterActivity(let reason):
            d.set("stale", forKey: kindKey)
            d.set(reason, forKey: reasonKey)
        }
    }

    private func clearAccountVolatileState() {
        ownPaymentAddress = nil
        oneTimeRecoveryWords = nil
        depositIntent = nil
        pendingDepositQuote = nil
        pendingConvertQuote = nil
        pendingWithdrawQuote = nil
        lastRfqPrecommitment = nil
        lastPaymentFilePath = nil
    }

    private func currentGovernorReservedBytes() -> UInt64 {
        struct Snap: Decodable { let totalEstimatedBytes: UInt64 }
        guard let gov = Launch.supervisor.memoryGovernor,
              let snap: Snap = try? gov.call("snapshot")
        else {
            return 0
        }
        return snap.totalEstimatedBytes
    }

    func resolveAtomic(humanInput: String, position: SealPositionDTO?) -> String? {
        guard let pos = position else { return nil }
        return SealAmountFormatter.parseDecimalToAtomic(humanInput, decimals: pos.decimals)
    }

    func cancelActiveWorker() {
        guard workerPhase != .idle else { return }
        teardownEpoch &+= 1
        workerPhase = .cancelling
        statusMessage = "Stopping active SEAL worker…"
        Task.detached(priority: .userInitiated) {
            struct CancelParams: Encodable, Sendable { let networkOnly = false }
            struct CancelRes: Decodable, Sendable { let cancelled: Int }
            let _: CancelRes? = try? await CloakFFI.invokeDetached("seal.cancel", params: CancelParams())
        }
    }

    private func stopTor() {
        torLauncher.stop()
        dedicatedTorSocket = nil
        torBootstrapping = false
    }

    func stopTemporaryPackTorIfIdle() {
        guard workerPhase == .idle, !Launch.supervisor.runtimePacks.state(for: .seal).isBusy else { return }
        stopTor()
    }

    func teardownVolatileState() {
        teardownEpoch &+= 1
        stopTor()
        if workerPhase != .idle {
            workerPhase = .cancelling
            Task.detached(priority: .userInitiated) {
                struct CancelParams: Encodable, Sendable { let networkOnly = false }
                struct CancelRes: Decodable, Sendable { let cancelled: Int }
                let _: CancelRes? = try? await CloakFFI.invokeDetached("seal.cancel", params: CancelParams())
            }
        }
        balanceSnapshot = nil
        oneTimeRecoveryWords = nil
        importWordsInput = ""
        sendRecipient = ""
        sendAddressCheck = nil
        sendAddressError = nil
        sendAmountInput = ""
        depositAmountInput = ""
        depositIntent = nil
        pendingDepositQuote = nil
        convertAmountInput = ""
        pendingConvertQuote = nil
        withdrawAmountInput = ""
        withdrawRecipient = ""
        pendingWithdrawQuote = nil
        lastRfqPrecommitment = nil
        lastPaymentFilePath = nil
        lastInvocation = nil
        statusMessage = nil
        errorMessage = nil
    }

    private func ensureDedicatedTorSocket() async throws -> String {
        if let sock = activeTorSocket { return sock }
        let epoch = teardownEpoch
        let tor = try await torLauncher.ensureRunning(
            dataDirectory: Launch.layout.support.appending(path: "SEAL Wallet/tor"),
            onStart: { [weak self] in self?.torBootstrapping = true },
            stillValid: { [weak self] in
                guard let self else { return false }
                let s = AppSettings.standard
                return s.effectiveSecurityProfile != .localOnly
                    && !s.offlineSessionEnforced
                    && self.teardownEpoch == epoch
            },
            onConnected: { [weak self] in self?.torBootstrapping = false },
            onError: { [weak self] _ in self?.torBootstrapping = false }
        )
        dedicatedTorSocket = tor.socketPath
        return tor.socketPath
    }

    func enableTorAndStart() {
        let settings = AppSettings.standard
        guard settings.effectiveSecurityProfile != .localOnly,
              !settings.offlineSessionEnforced
        else {
            errorMessage = "Turn off Local Only or Strict Offline Session in Settings before starting Tor."
            return
        }
        if activeTorSocket != nil {
            errorMessage = nil
            statusMessage = "Isolated Tor is already connected."
            return
        }
        errorMessage = nil
        statusMessage = "Starting Cloak's isolated SEAL Tor connection…"
        let epoch = teardownEpoch
        Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                _ = try await self.ensureDedicatedTorSocket()
                guard self.teardownEpoch == epoch else { return }
                self.statusMessage = "Isolated Tor connected for SEAL."
            } catch is CancellationError {
                self.torBootstrapping = false
            } catch {
                guard self.teardownEpoch == epoch else { return }
                self.errorMessage = error.localizedDescription
            }
        }
    }

    func runtimePackTransport(allowTorAutoStart: Bool = true) async throws -> PackDownloadTransport {
        let settings = AppSettings.standard
        guard settings.effectiveSecurityProfile != .localOnly, !settings.offlineSessionEnforced else {
            return .offline
        }
        if let sock = activeTorSocket { return .torUnixSocket(path: sock) }
        guard allowTorAutoStart else {
            return .torRequiredUnavailable("Downloads over Tor so GitHub and your ISP don’t log Private Money opt-in.")
        }
        return .torUnixSocket(path: try await ensureDedicatedTorSocket())
    }

    func installRuntimePack() async {
        await performBusy {
            let route = try await runtimePackTransport(allowTorAutoStart: true)
            try await Launch.supervisor.runtimePacks.ensureInstalled(.seal, transport: route)
            await loadRegistry()
            if verifiedBinary != nil {
                statusMessage = "Installed and verified signed anon_funds_seal worker over Tor."
            }
        }
    }

    func loadRegistry() async {
        let epoch = teardownEpoch
        struct Params: Encodable, Sendable { let hostRamBytes: UInt64; let activeGovernorBytes: UInt64 }
        if let loaded: SealRegistryDTO = try? await CloakFFI.invokeDetached(
            "seal.registry",
            params: Params(
                hostRamBytes: ProcessInfo.processInfo.physicalMemory,
                activeGovernorBytes: currentGovernorReservedBytes()
            )
        ), teardownEpoch == epoch {
            registry = loaded
            backupState = Self.restoreBackupState(deploymentId: loaded.deploymentId)
        }
        if let addr = try? await SealWalletKeychain.address(), teardownEpoch == epoch {
            signerAddress = addr
        }
        await CloakFundedWalletsStore.shared.ensureLocalPersonaAddressesLoaded()
        if teardownEpoch == epoch,
           Launch.supervisor.runtimePacks.state(for: .seal).isReady,
           let pin = Launch.supervisor.manifest.pin(for: .sealCli)
        {
            let packURL = Launch.layout.installedRuntimeURL(pin)
            if let verified = try? await SealPinnedBinary.verifyDetached(
                at: packURL,
                expectedSha256Hex: pin.sha256
            ), teardownEpoch == epoch {
                verifiedBinary = verified
                verifiedBinarySource = "Signed anon_funds_seal pack"
                return
            }
        }
        if teardownEpoch == epoch,
           verifiedBinary == nil,
           let savedPath = UserDefaults.standard.string(forKey: DefaultsKey.binaryPath),
           let savedSha = UserDefaults.standard.string(forKey: DefaultsKey.binarySha),
           !savedPath.isEmpty,
           !savedSha.isEmpty
        {
            let verified = try? await SealPinnedBinary.verifyDetached(
                at: URL(filePath: savedPath),
                expectedSha256Hex: savedSha
            )
            if teardownEpoch == epoch {
                verifiedBinary = verified
                verifiedBinarySource = verified != nil ? "Pinned local seal binary" : nil
            }
        }
    }

    func createSignerWallet() async {
        await performBusy {
            let epoch = teardownEpoch
            try await OwnerAuth.authenticateForSigning(
                reason: "create Cloak Sepolia signer wallet for SEAL",
                bypassGrace: true
            )
            guard teardownEpoch == epoch else { throw CancellationError() }
            let addr = try await SealWalletKeychain.provision(.create)
            guard teardownEpoch == epoch else { throw CancellationError() }
            signerAddress = addr
            statusMessage = "Created Sepolia signer wallet (\(ShieldedWalletAddress.short(addr)))."
        }
    }

    func validateRecipientAddress() async {
        let epoch = teardownEpoch
        let trimmed = sendRecipient.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            sendAddressCheck = nil
            sendAddressError = nil
            return
        }
        struct Params: Encodable, Sendable { let address: String }
        do {
            let checked: SealAddressSummaryDTO = try await CloakFFI.invokeDetached(
                "seal.validate_address",
                params: Params(address: trimmed)
            )
            guard teardownEpoch == epoch,
                  sendRecipient.trimmingCharacters(in: .whitespacesAndNewlines) == trimmed
            else {
                return
            }
            sendAddressCheck = checked
            sendAddressError = nil
        } catch {
            guard teardownEpoch == epoch,
                  sendRecipient.trimmingCharacters(in: .whitespacesAndNewlines) == trimmed
            else {
                return
            }
            sendAddressCheck = nil
            sendAddressError = error.localizedDescription
        }
    }

    private func sealError(_ message: String) -> NSError {
        NSError(domain: "SealSession", code: 1, userInfo: [NSLocalizedDescriptionKey: message])
    }

    private func chooseFile(prompt: String, jsonOnly: Bool = false) async -> URL? {
        await CloakFilePanel.pickAsync(CloakFilePanel.open(prompt: prompt, types: jsonOnly ? [.json] : []))
    }

    func stagePinnedBinary(expectedSha256: String) async {
        await performBusy {
            let epoch = teardownEpoch
            guard let url = await chooseFile(prompt: "Verify Binary") else { return }
            do {
                let verified = try await SealPinnedBinary.verifyDetached(
                    at: url,
                    expectedSha256Hex: expectedSha256
                )
                guard teardownEpoch == epoch else { throw CancellationError() }
                verifiedBinary = verified
                verifiedBinarySource = "Pinned local seal binary"
                UserDefaults.standard.set(verified.executablePath, forKey: DefaultsKey.binaryPath)
                UserDefaults.standard.set(verified.sha256Hex, forKey: DefaultsKey.binarySha)
                statusMessage = "Verified SEAL binary (\(verified.sha256Hex.prefix(12))…)."
            } catch {
                if teardownEpoch == epoch {
                    verifiedBinary = nil
                }
                throw error
            }
        }
    }

    func prepareDepositBridge() {
        guard let pos = selectedDepositPosition else {
            errorMessage = "Choose a Sepolia asset first."
            return
        }
        guard let funding = signerAddress ?? CloakFundedWalletsStore.shared.knownPersonaAddresses().first?.address else {
            errorMessage = "Create a Cloak Sepolia signer wallet under Account, Signer & Worker Details first."
            return
        }
        guard let amountAtomic = resolveAtomic(humanInput: depositAmountInput, position: pos) else {
            errorMessage = "Enter a valid positive \(pos.symbol) amount (up to \(pos.decimals) decimals)."
            return
        }
        let pool = registry?.pool ?? Self.defaultSepoliaPool
        guard let intent = SealDepositBridgeIntent.build(
            position: pos,
            amountAtomic: amountAtomic,
            fundingAddress: funding,
            poolAddress: pool
        ) else {
            errorMessage = "Enter a positive \(pos.symbol) amount to shield on Sepolia."
            return
        }
        depositIntent = intent
        pendingDepositQuote = nil
        errorMessage = nil
        statusMessage = "Prepared Sepolia deposit preview from \(ShieldedWalletAddress.short(funding))."
    }

    private func loadSignerKeyHex() throws -> String {
        var data = try SealWalletKeychain.key()
        defer { Places.zeroize(&data) }
        return "0x" + data.cloakHexString
    }

    private func runConfined<Action: Encodable & Sendable>(
        action: Action,
        offlineAllowed: Bool = false,
        touchIdReason: String? = nil,
        alreadyAuthenticated: Bool = false,
        unloadModels: Bool = false,
        recoveryWords: String? = nil,
        backupDestPath: String? = nil,
        timeoutSecs: UInt64 = 120
    ) async throws -> SealExecuteResultDTO {
        let epoch = teardownEpoch
        if !offlineAllowed {
            guard case .ready = networkPosture else {
                throw sealError(networkPosture.label)
            }
        }
        guard let binary = verifiedBinary else {
            throw sealError("Verify a pinned seal binary under Account, Signer & Worker Details first.")
        }
        if let reason = touchIdReason {
            try await OwnerAuth.authenticateForSigning(reason: reason, bypassGrace: true)
            guard teardownEpoch == epoch else { throw CancellationError() }
        }
        // Re-evaluate live network posture AFTER Touch ID so mid-prompt Tor/Offline switches block.
        var torProxy: String?
        if !offlineAllowed {
            guard case .ready(let sock) = networkPosture else {
                throw sealError(networkPosture.label)
            }
            torProxy = sock
        }
        var acquiredLeaseId: UInt64?
        if unloadModels {
            switch await Launch.supervisor.acquireWorkLease(
                .prover,
                estimatedBytes: Self.proverLeaseBytes,
                priority: "explicitCompute",
                preemptibility: "nonPreemptible"
            ) {
            case .acquired(let leaseId, _):
                acquiredLeaseId = leaseId
            case .denied(let reason):
                throw sealError("Memory coordinator paused SEAL proof: \(reason)")
            case .unavailable:
                if Launch.supervisor.loadedLocalModel != nil {
                    Launch.supervisor.unloadLocalModels()
                }
            }
            guard teardownEpoch == epoch else {
                if let leaseId = acquiredLeaseId, leaseId > 0 {
                    _ = Launch.supervisor.releaseWorkLease(.prover, leaseId: leaseId)
                }
                throw CancellationError()
            }
        }
        defer {
            if let leaseId = acquiredLeaseId, leaseId > 0 {
                _ = Launch.supervisor.releaseWorkLease(.prover, leaseId: leaseId)
            }
        }
        let rawReserved = currentGovernorReservedBytes()
        let activeGovBytes: UInt64 = if acquiredLeaseId != nil {
            rawReserved > Self.proverLeaseBytes ? rawReserved - Self.proverLeaseBytes : 0
        } else {
            rawReserved
        }
        let signerHex = try loadSignerKeyHex()
        let settings = AppSettings.standard
        do {
            let result: SealExecuteResultDTO = try await CloakFFI.invokeDetached(
                "seal.execute",
                params: SealExecParams(
                    action: action,
                    binaryPath: binary.executablePath,
                    expectedBinarySha256: binary.sha256Hex,
                    workDir: workDirectory.path,
                    securityProfile: settings.effectiveSecurityProfile.rawValue,
                    offlineSessionEnforced: settings.offlineSessionEnforced,
                    torSocksProxy: torProxy,
                    rpcUrl: registry?.defaultRpcUrl ?? Self.defaultSepoliaRpcUrl,
                    signerKeyHex: signerHex,
                    recoveryWords: recoveryWords,
                    backupDestPath: backupDestPath,
                    touchIdConfirmed: touchIdReason != nil || alreadyAuthenticated,
                    hostRamBytes: ProcessInfo.processInfo.physicalMemory,
                    activeGovernorBytes: activeGovBytes,
                    timeoutSecs: timeoutSecs
                )
            )
            if result.broadcastAttempted == true {
                setBackupState(.staleAfterActivity(reason: "Sepolia tx broadcast"))
            }
            guard teardownEpoch == epoch else { throw CancellationError() }
            return result
        } catch let err as CloakFFIError where err.code == "seal_post_broadcast_error" {
            setBackupState(.staleAfterActivity(reason: "Sepolia tx broadcast — sync & export backup"))
            throw err
        }
    }

    private func performBusy(_ work: () async throws -> Void) async {
        guard workerPhase == .idle else { return }
        let epoch = teardownEpoch
        workerPhase = .running(epoch: epoch)
        defer {
            workerPhase = .idle
        }
        do {
            try await work()
            if teardownEpoch == epoch { errorMessage = nil }
        } catch is CancellationError where teardownEpoch != epoch {
            return
        } catch {
            if teardownEpoch == epoch {
                errorMessage = error.localizedDescription
            }
        }
    }

    func createSealAccount() async {
        struct Act: Encodable, Sendable { let kind = "account_new"; let words_out = "" }
        await performBusy {
            let res = try await runConfined(
                action: Act(),
                touchIdReason: "create a new SEAL Sepolia account"
            )
            clearAccountVolatileState()
            ownPaymentAddress = res.data.paymentAddress
            oneTimeRecoveryWords = res.recoveryWords
            setBackupState(.requiredBeforeDeposits)
            statusMessage = "SEAL account created. Save your 24 recovery words now and export an encrypted backup."
        }
    }

    func importFromRecoveryWords() async {
        let words = importWordsInput.trimmingCharacters(in: .whitespacesAndNewlines)
        struct Act: Encodable, Sendable { let kind = "account_import_words"; let words_file = "" }
        await performBusy {
            let res = try await runConfined(
                action: Act(),
                touchIdReason: "restore SEAL Sepolia account from 24 recovery words",
                recoveryWords: words
            )
            clearAccountVolatileState()
            importWordsInput = ""
            ownPaymentAddress = res.data.paymentAddress
            balanceSnapshot = res.balances
            setBackupState(.staleAfterActivity(reason: "restored from 24 words — export backup"))
            statusMessage = "Restored SEAL account from 24 words. Import your encrypted backup to restore memos and RFQ legs."
        }
    }

    func refreshBalances() async {
        struct SyncAct: Encodable, Sendable { let kind = "sync" }
        struct AddrAct: Encodable, Sendable { let kind = "account_address" }
        await performBusy {
            let res = try await runConfined(action: SyncAct(), timeoutSecs: 90)
            balanceSnapshot = res.balances
            if ownPaymentAddress == nil,
               let addrRes = try? await runConfined(action: AddrAct(), timeoutSecs: 30)
            {
                ownPaymentAddress = addrRes.data.paymentAddress
            }
            statusMessage = "Synced Sepolia balances through block \(res.balances?.block ?? "latest")."
        }
    }

    private func runQuotedAction<Action: Encodable & Sendable>(
        execute: Bool,
        quoteKey: String,
        quote: ReferenceWritableKeyPath<SealSession, SealBoundQuote?>,
        minimumKey: KeyPath<SealReviewDetailDTO, String?>,
        expiredHint: String,
        touchIdReason: String,
        staleReason: String,
        quoteLabel: String,
        minLabel: String,
        confirmedMessage: @escaping (SealExecuteResultDTO) -> String,
        onExecuted: (() -> Void)? = nil,
        makeAction: (String?) -> Action
    ) async {
        var minimum: String?
        if execute {
            guard let bound = self[keyPath: quote],
                  bound.isValid(for: quoteKey),
                  let minVal = bound.review[keyPath: minimumKey]
            else {
                self[keyPath: quote] = nil
                errorMessage = "Quote expired or inputs changed. Run \(expiredHint) again."
                return
            }
            minimum = minVal
        }
        let action = makeAction(minimum)
        await performBusy {
            let res = try await runConfined(
                action: action,
                touchIdReason: execute ? touchIdReason : nil,
                unloadModels: execute
            )
            if execute {
                self[keyPath: quote] = nil
                onExecuted?()
                setBackupState(.staleAfterActivity(reason: staleReason))
                statusMessage = confirmedMessage(res)
            } else if let review = res.data.review {
                self[keyPath: quote] = SealBoundQuote(review: review, key: quoteKey)
                statusMessage = "\(quoteLabel) quote ready (\(minLabel): \(review[keyPath: minimumKey] ?? "—"))."
            }
        }
    }

    func runDeposit(execute: Bool) async {
        guard let pos = selectedDepositPosition,
              let amount = resolveAtomic(humanInput: depositAmountInput, position: pos)
        else {
            errorMessage = "Enter a valid positive amount for the selected deposit asset."
            return
        }
        struct Act: Encodable, Sendable {
            let kind = "deposit"
            let position, amount_atomic: String
            let min_shares: String?
            let execute: Bool
        }
        await runQuotedAction(
            execute: execute,
            quoteKey: "\(depositPositionSpec)|\(amount)",
            quote: \.pendingDepositQuote,
            minimumKey: \.minShares,
            expiredHint: "Preview Deposit",
            touchIdReason: "execute public Sepolia deposit into SEAL pool",
            staleReason: "Sepolia deposit executed",
            quoteLabel: "Deposit",
            minLabel: "min shares",
            confirmedMessage: { "Sepolia deposit confirmed (\($0.data.txHash ?? "mined"))." },
            onExecuted: { self.depositIntent = nil }
        ) { minShares in
            Act(position: depositPositionSpec, amount_atomic: amount, min_shares: minShares, execute: execute)
        }
    }

    func runConvert(execute: Bool) async {
        guard let pos = selectedConvertPosition,
              let dest = pos.counterpartSpec(in: registry?.positions ?? []),
              let shares = resolveAtomic(humanInput: convertAmountInput, position: pos)
        else {
            errorMessage = "Choose a convertible position (ETH, USDC, USDT, wstETH, or EURC) and enter a positive amount."
            return
        }
        struct Act: Encodable, Sendable {
            let kind = "convert"
            let source, destination, shares: String
            let min_shares: String?
            let execute: Bool
        }
        await runQuotedAction(
            execute: execute,
            quoteKey: "\(pos.cliSpec)|\(dest)|\(shares)",
            quote: \.pendingConvertQuote,
            minimumKey: \.minShares,
            expiredHint: "Quote Convert",
            touchIdReason: "convert SEAL shares between Private Cash and Aave V3 Earn",
            staleReason: "Aave V3 conversion executed",
            quoteLabel: "Conversion",
            minLabel: "min shares",
            confirmedMessage: { "Converted \(pos.symbol) position (\($0.data.txHash ?? "mined"))." }
        ) { minShares in
            Act(source: pos.cliSpec, destination: dest, shares: shares, min_shares: minShares, execute: execute)
        }
    }

    func runWithdraw(execute: Bool) async {
        guard let pos = selectedWithdrawPosition,
              let shares = resolveAtomic(humanInput: withdrawAmountInput, position: pos)
        else {
            errorMessage = "Enter a valid positive amount for the selected withdrawal asset."
            return
        }
        let rec = withdrawRecipient.trimmingCharacters(in: .whitespacesAndNewlines)
        struct Act: Encodable, Sendable {
            let kind = "withdraw"
            let position, shares: String
            let recipient_evm, min_assets: String?
            let execute: Bool
        }
        await runQuotedAction(
            execute: execute,
            quoteKey: "\(withdrawPositionSpec)|\(shares)|\(rec.lowercased())",
            quote: \.pendingWithdrawQuote,
            minimumKey: \.minAssets,
            expiredHint: "Quote Withdraw",
            touchIdReason: "withdraw private SEAL shares publicly on Sepolia",
            staleReason: "public Sepolia withdrawal",
            quoteLabel: "Withdrawal",
            minLabel: "min assets",
            confirmedMessage: { "Withdrawal confirmed (\($0.data.txHash ?? "mined"))." }
        ) { minAssets in
            Act(
                position: withdrawPositionSpec,
                shares: shares,
                recipient_evm: rec.isEmpty ? nil : rec,
                min_assets: minAssets,
                execute: execute
            )
        }
    }

    func planPrivateSend(execute: Bool) async {
        guard let pos = selectedSendPosition,
              let shares = resolveAtomic(humanInput: sendAmountInput, position: pos)
        else {
            errorMessage = "Enter a valid positive amount for the selected payment asset."
            return
        }
        struct SendAct: Encodable, Sendable {
            let kind = "payment_send"
            let position: String
            let shares: String
            let recipient_seal: String
            let output_path: String
            let direct_final: Bool
            let execute: Bool
        }
        let act = SendAct(
            position: sendPositionSpec,
            shares: shares,
            recipient_seal: sendRecipient.trimmingCharacters(in: .whitespacesAndNewlines),
            output_path: workDirectory.appending(path: "state/payment-dryrun.json").path,
            direct_final: sendKind.isDirectFinal,
            execute: execute
        )
        await performBusy {
            if !execute {
                guard case .ready(let torSock) = networkPosture else {
                    throw sealError(networkPosture.label)
                }
                struct PlanParams: Encodable, Sendable {
                    let action: SendAct
                    let securityProfile: String
                    let offlineSessionEnforced: Bool
                    let torSocksProxy: String
                    let rpcUrl: String
                    let configPath: String
                    let dbPath: String
                    let keyFile: String
                    let workDir: String
                    let touchIdConfirmed: Bool
                    let hostRamBytes: UInt64
                }
                let epoch = teardownEpoch
                let s = AppSettings.standard
                let dir = workDirectory
                let planned: SealCliInvocationDTO = try await CloakFFI.invokeDetached(
                    "seal.plan_command",
                    params: PlanParams(
                        action: act,
                        securityProfile: s.effectiveSecurityProfile.rawValue,
                        offlineSessionEnforced: s.offlineSessionEnforced,
                        torSocksProxy: torSock,
                        rpcUrl: registry?.defaultRpcUrl ?? Self.defaultSepoliaRpcUrl,
                        configPath: dir.appending(path: "testnet-config.json").path,
                        dbPath: dir.appending(path: "state/seal-wallet-\(activeDeploymentId).json").path,
                        keyFile: dir.appending(path: "signer.key").path,
                        workDir: dir.path,
                        touchIdConfirmed: false,
                        hostRamBytes: ProcessInfo.processInfo.physicalMemory
                    )
                )
                guard teardownEpoch == epoch else { throw CancellationError() }
                lastInvocation = planned
                statusMessage = "Dry-run plan checked locally (no transaction sent, no binary executed)."
                return
            }
            let res = try await runConfined(
                action: act,
                touchIdReason: "send private SEAL payment on Sepolia",
                unloadModels: true
            )
            lastPaymentFilePath = res.paymentFilePath
            setBackupState(.staleAfterActivity(reason: "private payment sent"))
            statusMessage = "Private payment sent (\(res.data.txHash ?? "mined")). Export an updated backup."
        }
    }

    func importPaymentFile() async {
        struct Act: Encodable, Sendable { let kind = "payment_import"; let input_path: String }
        await performBusy {
            let epoch = teardownEpoch
            guard let src = await chooseFile(prompt: "Import Payment File", jsonOnly: true) else { return }
            guard teardownEpoch == epoch else { throw CancellationError() }
            let res = try await runConfined(
                action: Act(input_path: src.path),
                touchIdReason: "verify and import a private SEAL payment file"
            )
            balanceSnapshot = res.balances
            setBackupState(.staleAfterActivity(reason: "payment file imported"))
            statusMessage = "Verified memo and imported private payment file. Export an updated backup."
        }
    }

    func consolidateSelectedPosition() async {
        struct Act: Encodable, Sendable { let kind = "consolidate"; let position: String; let execute = true }
        let target = depositPositionSpec
        await performBusy {
            let res = try await runConfined(
                action: Act(position: target),
                touchIdReason: "consolidate fragmented private SEAL notes",
                unloadModels: true
            )
            setBackupState(.staleAfterActivity(reason: "notes consolidated"))
            statusMessage = "Consolidated notes (\(res.data.txHash ?? "mined"))."
        }
    }

    func settlePendingPayment(_ payment: SealPendingPaymentDTO, reclaim: Bool) async {
        struct Act: Encodable, Sendable {
            let kind: String
            let commitment: String
            let execute = true
        }
        await performBusy {
            let res = try await runConfined(
                action: Act(kind: reclaim ? "payment_reclaim" : "payment_claim", commitment: payment.commitment),
                touchIdReason: reclaim ? "reclaim unclaimed 7-day SEAL payment" : "claim incoming SEAL payment",
                unloadModels: true
            )
            setBackupState(.staleAfterActivity(reason: reclaim ? "payment reclaimed" : "payment claimed"))
            statusMessage = "\(reclaim ? "Reclaimed" : "Claimed") payment (\(res.data.txHash ?? "mined"))."
        }
    }

    func createRfqPrecommitment() async {
        struct Act: Encodable, Sendable { let kind = "rfq_precommitment"; let position: String }
        await performBusy {
            let res = try await runConfined(
                action: Act(position: rfqBuyPositionSpec),
                touchIdReason: "create SEAL RFQ receiving precommitment"
            )
            lastRfqPrecommitment = res.data.precommitmentHex
            setBackupState(.staleAfterActivity(reason: "RFQ precommitment issued"))
            statusMessage = "Created RFQ precommitment. Export an encrypted backup after swaps."
        }
    }

    func exportEncryptedBackup() async {
        struct Act: Encodable, Sendable { let kind = "account_export"; let output_path = "" }
        await performBusy {
            let epoch = teardownEpoch
            guard verifiedBinary != nil else {
                throw sealError("Verify a pinned seal binary under Account, Signer & Worker Details before exporting.")
            }
            guard let dest = await CloakFilePanel.pickAsync(
                CloakFilePanel.save(name: "seal-sepolia-backup.json", types: [.json])
            ) else { return }
            guard teardownEpoch == epoch else { throw CancellationError() }
            let res = try await runConfined(
                action: Act(),
                offlineAllowed: true,
                touchIdReason: "export encrypted SEAL account backup (0600)",
                backupDestPath: dest.path,
                timeoutSecs: 30
            )
            guard let receipt = res.backupReceipt else {
                throw sealError("Export returned no backup receipt.")
            }
            markBackupVerified(receipt)
            statusMessage = "Encrypted backup saved offline (\(receipt.bytes) B, mode 0600)."
        }
    }

    private func markBackupVerified(_ receipt: SealBackupReceiptDTO) {
        setBackupState(.verified(
            path: receipt.path,
            sha256Prefix: String(receipt.sha256Hex.prefix(12)),
            exportedAt: .now
        ))
    }

    func verifyBackupFile() async {
        await performBusy {
            let epoch = teardownEpoch
            guard let src = await chooseFile(prompt: "Verify Backup", jsonOnly: true) else { return }
            struct Params: Encodable, Sendable { let backupPath: String }
            let receipt: SealBackupReceiptDTO = try await CloakFFI.invokeDetached(
                "seal.verify_backup",
                params: Params(backupPath: src.path)
            )
            guard teardownEpoch == epoch else { throw CancellationError() }
            guard let mode = UInt32(receipt.modeOctal, radix: 8), (mode & 0o077) == 0 else {
                throw sealError("Refused backup (mode \(receipt.modeOctal)): owner-only 0600 permissions required.")
            }
            markBackupVerified(receipt)
            statusMessage = "Verified encrypted seal-account backup (\(receipt.bytes) B, mode \(receipt.modeOctal))."
        }
    }

    func importEncryptedBackup() async {
        struct Act: Encodable, Sendable { let kind = "account_import_backup"; let input_path: String }
        await performBusy {
            let epoch = teardownEpoch
            guard let src = await chooseFile(prompt: "Import Backup", jsonOnly: true) else { return }
            guard teardownEpoch == epoch else { throw CancellationError() }
            let res = try await runConfined(
                action: Act(input_path: src.path),
                touchIdReason: "import encrypted SEAL account backup"
            )
            clearAccountVolatileState()
            balanceSnapshot = res.balances
            if res.data.imported == false {
                statusMessage = "Backup opened, but held no records for this Sepolia deployment (imported: false)."
                return
            }
            setBackupState(.requiredBeforeDeposits)
            statusMessage = "Imported encrypted SEAL backup and synced balances."
        }
    }
}
