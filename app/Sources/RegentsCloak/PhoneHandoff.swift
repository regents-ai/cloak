import AppKit
import CloakChat
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakDoor
import CloakFFI
import CloakSupervisor
import CryptoKit
import Foundation
import Observation
import SwiftUI

@MainActor @Observable
final class PhoneHandoff {
    struct Failure: LocalizedError { let message: String; nonisolated init(_ message: String) { self.message = message }; var errorDescription: String? { message } }
    struct State: Decodable, Sendable {
        var name, pending, requestID: String?; var inbox: [PhoneTranscript]?; var outbox = 0
        var inviting, hasGuardianBundle: Bool?; var sharedFolders: [String]?; var approvals: [CloakRemoteApprovalRequest]?
    }
    struct Command: Encodable, Sendable {
        let command: String; var key, id, server, lan, bonjour, fingerprint: String?; var transfer: PhoneTranscript?
        nonisolated init(_ command: String, key: String? = nil, id: String? = nil, transfer: PhoneTranscript? = nil, server: String? = nil, lan: String? = nil, bonjour: String? = nil, fingerprint: String? = nil) {
            self.command = command; self.key = key; self.id = id; self.transfer = transfer; self.server = server; self.lan = lan; self.bonjour = bonjour; self.fingerprint = fingerprint
        }
    }
    private struct Invitation: Decodable { let url: URL; let qrPNG: Data; let lan, server, spkiPin: String? }

    @ObservationIgnored private var host: PhoneScreenshotHost?
    @ObservationIgnored private let bonjour = CloakBonjourAdvertiser()
    @ObservationIgnored private weak var attachedChat: Chat?
    @ObservationIgnored private var companionFingerprint: String?
    @ObservationIgnored private var refreshing = false
    @ObservationIgnored private var resolvedTaskmarketApprovals: Set<UUID> = []
    var state = State(); var invitation: URL?; var qrImage: NSImage?; var detectedLANOrigin: String?; var bonjourActive = false; var problem: String?; var working = false

    static func collections(_ settings: AppSettings) -> [PhoneScreenshotFolder] {
        let scope = (settings.activeProjectProfileID?.uuidString ?? "global") + "/" + settings.securityProfile.rawValue
        return settings.localContextOptions.approvedFolders.compactMap { PhoneScreenshotFolder(path: $0, scope: scope) }
    }

    func configure(folder: URL, key: SymmetricKey, settings: AppSettings) {
        guard host == nil else { return }
        let storage = folder.appending(path: "phone-handoff.sealed")
        let derived = HKDF<SHA256>.deriveKey(inputKeyMaterial: key, info: Data("cloak-phone-handoff-v1".utf8), outputByteCount: 32)
        let fp = CloakCompanionNetworkDetector.companionFingerprint(from: key); companionFingerprint = fp; detectedLANOrigin = CloakCompanionNetworkDetector.lanOrigin()
        let created = PhoneScreenshotHost(helper: Bundle.main.bundleURL.appending(path: "Contents/MacOS/cloak-handoff"), store: storage, key: derived.withUnsafeBytes { Data($0) }) { Self.collections(settings) }
        created.onCompanionWake = { [weak self] in Task { @MainActor [weak self] in await self?.refresh() } }
        host = created; wireCompanionCallbacks()
        let validTS = UserDefaults.standard.string(forKey: "phoneHandoffTailscaleOrigin").flatMap { CloakPairingPayload.isValidTailscaleOrigin($0) ? $0 : nil }
        syncBonjour(settings: settings, fingerprint: fp, tailscaleOrigin: validTS)
        if FileManager.default.fileExists(atPath: storage.path) { Task { await refresh() } }
    }

    func syncBonjour(settings: AppSettings = .standard, fingerprint: String? = nil, tailscaleOrigin: String? = nil) {
        let fp = fingerprint ?? companionFingerprint
        guard settings.securityProfile != .localOnly, let fp else { bonjour.stop(); bonjourActive = false; return }
        let validTS = (tailscaleOrigin ?? UserDefaults.standard.string(forKey: "phoneHandoffTailscaleOrigin")).flatMap { CloakPairingPayload.isValidTailscaleOrigin($0) ? $0 : nil }
        if !bonjour.isAdvertising { bonjour.start(serviceName: settings.effectiveDeviceLabel, port: CloakBonjourConstants.defaultPort, fingerprint: fp, tailscaleOrigin: validTS) }
        bonjourActive = bonjour.isAdvertising
    }

    func stop() { bonjour.stop(); bonjourActive = false; host?.stop() }

    func attachCompanion(chat: Chat) { attachedChat = chat; wireCompanionCallbacks() }

    private func wireCompanionCallbacks() {
        guard let host else { return }
        host.walletSummaryProvider = { [weak self] in self?.buildLocalWalletsSummary() }
        host.remoteChatTurnHandler = { [weak self] req, folders in
            guard AppSettings.standard.effectiveRemoteControlEnabled else { throw Failure("Remote Control is disabled in Cloak Settings → General.") }
            guard let chat = self?.attachedChat else { throw Failure("Open Cloak Desktop to answer local chats.") }
            return try await chat.answerRemotePhoneTurn(req, authorizedFolders: folders)
        }
        host.remoteChatStreamHandler = { [weak self] req, folders, onDelta in
            guard AppSettings.standard.effectiveRemoteControlEnabled else { throw Failure("Remote Control is disabled in Cloak Settings → General.") }
            guard let chat = self?.attachedChat else { throw Failure("Open Cloak Desktop to answer local chats.") }
            return try await chat.answerRemotePhoneTurn(req, authorizedFolders: folders, onPartial: onDelta)
        }
        host.meshModelsProvider = { [weak self] in self?.buildMeshModelsJSON() }
        host.meshEmbeddingsHandler = { body in
            let servers = await LocalServerDiscovery.discover(includeAuxiliary: true)
            guard let target = servers.first(where: \.supportsEmbeddings) ?? servers.first else { throw Failure("No local embedding server available.") }
            return try await LocalServerDiscovery.embeddings(baseURL: target.baseURL, modelID: target.modelID, body: body)
        }
        host.meshDecisionsHandler = { body, isSystemOne in
            let localURL = (await LocalServerDiscovery.discover(includeAuxiliary: true)).first(where: \.supportsDecisions)?.baseURL.absoluteString
            return try Door.evaluateDecisionJSON(body: body, systemOne: isSystemOne, localURL: localURL)
        }
        host.onMeshDarkbloomYield = { active in
            #if DARKBLOOM
            guard let dm = AppDelegate.current?.madeDarkbloomMode else { return }
            if active { if dm.isOn { dm.beginLocalPriorityBurst(reason: "Cloak Mesh personal turn") } } else { dm.endLocalPriorityBurst(resumeAfterSeconds: 30) }
            #endif
        }
        host.controlStatusProvider = { [weak self] in self?.buildControlStatus() }
        host.controlAppsHandler = { [weak self] paused in self?.handleControlApps(paused: paused) }
        host.controlEarnHandler = { [weak self] req in guard let self else { return .failure(.init(code: 503, error: "unavailable", message: "Cloak Desktop is unavailable.")) }; return await self.handleControlEarn(req) }
        host.controlTaskmarketHandler = { [weak self] req in guard let self else { return .failure(.init(code: 503, error: "unavailable", message: "Cloak Desktop is unavailable.")) }; return self.handleControlTaskmarket(req) }
        host.controlTaskmarketTaskActionHandler = { [weak self] req in guard let self else { return .failure(.init(code: 503, error: "unavailable", message: "Cloak Desktop is unavailable.")) }; return await self.handleControlTaskmarketTaskAction(req) }
        host.controlTaskmarketTasksHandler = { [weak self] req in guard let self else { return .failure(.init(code: 503, error: "unavailable", message: "Cloak Desktop is unavailable.")) }; return self.handleControlTaskmarketTasks(req) }
        host.controlSecurityProfileHandler = { [weak self] profile in self?.handleEmergencySecurityProfile(profile) }
    }

    private func buildMeshModelsJSON() -> Data? {
        guard let chat = attachedChat else { return nil }
        let pinned = Set(chat.settings.pinnedLocalModels), loadedName = AppDelegate.current?.supervisor.loadedLocalModel?.name
        var items: [[String: Any]] = chat.downloads.filter { !$0.rewords && $0.state == .installed }.map { dl in
            let dir = Launch.layout.model(dl.model); var caps = ["chat"]
            if let gguf = dl.model.files.first(where: { $0.path.lowercased().hasSuffix(".gguf") && !$0.path.lowercased().contains("mmproj") }),
               let meta = try? CloakFFI.inspectGGUF(at: dir.appending(path: gguf.path).path) { for c in meta.capabilities where !caps.contains(c) { caps.append(c) } }
            if LocalModelCatalog.builtInRecord(for: dl.model.name)?.capabilities.images == true, !caps.contains("vision") { caps.append("vision") }
            return ["id": dl.model.name, "name": dl.model.label, "family": dl.model.engine.rawValue, "sizeBytes": dl.total, "loaded": dl.model.name == loadedName,
                    "pinned": pinned.contains(dl.model.name), "capabilities": caps, "quant": dl.model.files.first?.path.split(separator: ".").dropLast().last.map(String.init) ?? ""]
        }
        // Bridge verified Studio GGUF & Apple Silicon MLX pinned models into the paired Regents mobile companion.
        let existingIDs = Set(items.compactMap { $0["id"] as? String })
        if let studioPins = try? CloakFFI.mobileCompanionPinnedModels(dataDir: Launch.layout.support.path) {
            for pm in studioPins where !existingIDs.contains(pm.id) {
                var entry: [String: Any] = [
                    "id": pm.id, "name": pm.name, "family": pm.family, "sizeBytes": pm.sizeBytes,
                    "loaded": pm.id == loadedName, "pinned": true, "capabilities": pm.capabilities,
                    "contextWindow": pm.contextWindow, "verifiedChecks": pm.verifiedChecks,
                    "quant": pm.appleSiliconMlx ? "MLX" : "GGUF"
                ]
                if let sha = pm.commitSha { entry["commitSha"] = sha }
                if let tps = pm.measuredTokPerSec { entry["measuredTokPerSec"] = tps }
                items.append(entry)
            }
        }
        return try? JSONSerialization.data(withJSONObject: ["models": items], options: [.withoutEscapingSlashes])
    }

    private func requireHost() throws -> PhoneScreenshotHost { guard let host else { throw Failure("Open saved chats first.") }; return host }
    func share(_ folder: PhoneScreenshotFolder, with pair: String, enabled: Bool) async throws { try await requireHost().share(folder: folder.id, with: pair, enabled: enabled); await refresh() }

    func refresh() async {
        guard !refreshing else { return }; refreshing = true; defer { refreshing = false }
        detectedLANOrigin = CloakCompanionNetworkDetector.lanOrigin(); syncBonjour()
        do {
            state = try JSONDecoder().decode(State.self, from: try await requireHost().command(Command("status")))
            problem = nil
            if state.inviting != true { invitation = nil; qrImage = nil }
            if state.name != nil, let summary = buildLocalWalletsSummary() { try? await host?.publishWalletSummary(summary) }
            reconcileDecidedTaskmarketApprovals(state.approvals ?? [])
        } catch { problem = error.localizedDescription }
    }

    func invite(at tailscaleAddress: String = "") async throws {
        let t = tailscaleAddress.trimmingCharacters(in: .whitespacesAndNewlines), validTS: String? = t.isEmpty ? nil : t
        if let validTS, !CloakPairingPayload.isValidTailscaleOrigin(validTS) { throw Failure("Tailscale address must be an HTTPS *.ts.net URL (or leave blank for LAN-only pairing).") }
        detectedLANOrigin = CloakCompanionNetworkDetector.lanOrigin()
        guard detectedLANOrigin != nil || validTS != nil else { throw Failure("Connect to Wi-Fi or enter your Mac’s HTTPS Tailscale address.") }
        let serviceName = bonjour.publishedServiceName ?? AppSettings.standard.effectiveDeviceLabel
        if AppSettings.standard.securityProfile != .localOnly, let fp = companionFingerprint { bonjour.updateTailscaleOrigin(validTS, deviceName: serviceName, fingerprint: fp) }
        let issued = try JSONDecoder().decode(Invitation.self, from: try await requireHost().command(Command("invite", server: validTS, lan: detectedLANOrigin, bonjour: serviceName, fingerprint: companionFingerprint)))
        invitation = issued.url; qrImage = NSImage(data: issued.qrPNG)
    }

    func requestRemoteApproval(_ input: CloakRemoteApprovalCreateInput) async throws -> CloakRemoteApprovalRequest { let c = try await requireHost().createApproval(input); await refresh(); return c }
    func cancelRemoteApproval(id: UUID) async throws { try await requireHost().cancelApproval(id: id); await refresh() }
    func stageGuardianVault(encryptedVaultData: Data, walletAddresses: [WalletRecoveryVault.WalletKind: String]) async throws {
        try await requireHost().stageGuardianBundle(try CloakGuardianBuilder.build(fromEncryptedVaultData: encryptedVaultData, walletAddresses: walletAddresses, deviceName: AppSettings.standard.effectiveDeviceLabel)); await refresh()
    }
    func clearGuardianVault() async throws { try await requireHost().clearGuardianBundle(); await refresh() }
    func perform(_ request: Command) async throws { _ = try await requireHost().command(request); if request.command == "revoke" { invitation = nil }; await refresh() }

    private func walletStatus(presence: WalletPresence, total: UInt64) -> CloakCompanionWalletsSummary.WalletStatus {
        switch presence { case .held: total < 1_000_000 ? .low : .ready; case .absent: .notCreated; case .creating, .looking: .checking; case .unreadable: .error }
    }

    func buildLocalWalletsSummary() -> CloakCompanionWalletsSummary? {
        guard let chat = attachedChat else { return nil }
        let settings = chat.settings, profile = settings.securityProfile, cloud = profile == .privateCloud
        let iso = Date.now.ISO8601Format()
        let unified = UnifiedBalanceBuilder.snapshot(settings: settings, wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, arcMode: chat.arcMode, payer: chat.payer, nearMode: chat.nearMode)

        let boundless: CloakCompanionWalletsSummary.Boundless = {
            guard cloud else { return .init(status: .disabled, depositAddress: nil, walletBalanceMicroUSD: 0, activeDepositMicroUSD: 0, totalMicroUSD: 0, canRefill: false) }
            let dep = (chat.wallet.look?.deposit?.gone != true ? chat.wallet.look?.deposit?.left.units : nil) ?? 0, bal = chat.wallet.look?.balance.units ?? 0, tot = dep &+ bal, addr = sanitizedAddress(chat.wallet.presence.address)
            return .init(status: (chat.wallet.readStop != nil && chat.wallet.look == nil) ? .error : walletStatus(presence: chat.wallet.presence, total: tot), depositAddress: addr, walletBalanceMicroUSD: bal, activeDepositMicroUSD: dep, totalMicroUSD: tot, canRefill: addr != nil)
        }()
        let surplus: CloakCompanionWalletsSummary.Surplus = {
            guard cloud else { return .init(status: .disabled, billingMode: .wallet, depositAddress: nil, walletBalanceMicroUSD: 0, apiCreditMicroUSD: 0, totalMicroUSD: 0, canRefill: false) }
            let mode: CloakCompanionWalletsSummary.BillingMode = settings.surplusPays == .key ? .apiKey : .wallet
            let bal = chat.surplusMode.funds?.units ?? 0, api = mode == .apiKey ? UnifiedBalanceSummary.microUSD(fromDecimal: chat.surplusMode.keyAccount?.usd) : 0, tot = bal &+ api, addr = sanitizedAddress(chat.surplusMode.presence.address)
            return .init(status: mode == .apiKey ? (chat.surplusMode.hasKey == true ? .ready : .notCreated) : walletStatus(presence: chat.surplusMode.presence, total: tot), billingMode: mode, depositAddress: addr, walletBalanceMicroUSD: bal, apiCreditMicroUSD: api, totalMicroUSD: tot, canRefill: addr != nil)
        }()
        let venice: CloakCompanionWalletsSummary.Venice = {
            guard cloud else { return .init(status: .disabled, billingMode: .wallet, depositAddress: nil, walletBalanceMicroUSD: 0, usdCreditMicroUSD: 0, diemCreditMicroUSD: 0, totalMicroUSD: 0, canRefill: false) }
            let mode: CloakCompanionWalletsSummary.BillingMode = settings.venicePays == .key ? .apiKey : .wallet
            let bal = chat.veniceMode.funds?.units ?? 0, usd = mode == .apiKey ? UnifiedBalanceSummary.microUSD(fromDecimal: chat.veniceMode.keyAccount?.usd) : UnifiedBalanceSummary.microUSD(fromDecimal: chat.veniceMode.credit?.usd)
            let diem = mode == .apiKey ? UnifiedBalanceSummary.microUSD(fromDecimal: chat.veniceMode.keyAccount?.diem) : 0, tot = bal &+ usd &+ diem, addr = sanitizedAddress(chat.veniceMode.presence.address)
            let keyStatus: CloakCompanionWalletsSummary.WalletStatus = switch chat.veniceMode.accountReadiness() { case .ready: .ready; case .zeroCredit: .low; case .noKey: .notCreated; case .uncheckedSaved: .checking; case .expired, .accessDenied, .checkFailed, .keychainUnreadable: .error }
            let st: CloakCompanionWalletsSummary.WalletStatus = mode == .apiKey ? keyStatus : walletStatus(presence: chat.veniceMode.presence, total: tot)
            return .init(status: st, billingMode: mode, depositAddress: addr, walletBalanceMicroUSD: bal, usdCreditMicroUSD: usd, diemCreditMicroUSD: diem, totalMicroUSD: tot, canRefill: addr != nil)
        }()
        let arc: CloakCompanionWalletsSummary.Arc = {
            guard cloud else { return .init(status: .disabled, depositAddress: nil, erc20BalanceMicroUSD: 0, gatewayBalanceMicroUSD: 0, totalMicroUSD: 0, pendingCCTPBurns: 0, bridgeAvailable: false, canRefill: false) }
            let erc20 = chat.arcMode.status?.erc20Units.units ?? 0, gw = (chat.arcMode.status?.gatewayArcUnits?.units ?? 0) &+ (chat.arcMode.status?.gatewayBaseUnits?.units ?? 0) &+ (chat.arcMode.status?.gatewayEthUnits?.units ?? 0)
            let addr = sanitizedAddress(chat.arcMode.presence.address), burns = chat.arcMode.queuedCCTPBurns.count
            let st: CloakCompanionWalletsSummary.ArcStatus = if case .absent = chat.arcMode.presence { .notCreated } else if chat.arcMode.activeAction != nil { .bridging } else if burns > 0 { .pendingAttestation } else { .idle }
            return .init(status: st, depositAddress: addr, erc20BalanceMicroUSD: erc20, gatewayBalanceMicroUSD: gw, totalMicroUSD: erc20 &+ gw, pendingCCTPBurns: burns, bridgeAvailable: addr != nil, canRefill: addr != nil)
        }()
        let sw = ShieldedWallet.shared
        let tor: CloakCompanionWalletsSummary.TorPosture = switch sw.torPosture { case .offline, .failed: .offline; case .bootstrapping: .bootstrapping; case .connected: .connected; case .directClearnet: .direct }
        let (shStatus, shAvail): (CloakCompanionWalletsSummary.ShieldedStatus, Bool) = switch sw.phase { case .ready: (.ready, true); case .closed, .opening, .needsTestChain, .locked: (.locked, false); case .noWallet, .failed: (.notConfigured, false) }
        let shielded = CloakCompanionWalletsSummary.Shielded(status: shStatus, network: sw.network.title, chainID: sw.network.chainId, torPosture: tor, noteCount: sw.notesSnapshot?.notes.count ?? 0, shieldedBalanceText: sw.snapshot?.privateTokens.first.map { "\($0.symbol) shielded" }, isAvailable: shAvail)

        return CloakCompanionWalletsSummary(generatedAt: iso, deviceName: AppSettings.standard.effectiveDeviceLabel, securityProfile: profile, totalSpendableMicroUSD: unified.totalSpendableMicroUSD, formattedTotalUSD: unified.formattedTotalUSD, isLowBalance: unified.isLowBalance, boundless: boundless, surplus: surplus, venice: venice, arc: arc, shielded: shielded)
    }

    private func sanitizedAddress(_ raw: String?) -> String? { raw.flatMap { CloakCompanionRedactor.isValidEVMAddress($0) ? $0 : nil } }

    func buildControlStatus() -> CloakCompanionControlStatus {
        let settings = AppSettings.standard; var providers: [CloakEarnProviderStatus] = []
        #if DARKBLOOM
        if let dm = AppDelegate.current?.madeDarkbloomMode {
            let (wire, detail, canToggle): (String, String, Bool) = switch dm.state {
            case .serving: ("serving", "Serving idle compute (0% Regents cut)", true)
            case .loading, .connecting, .looking: ("starting", "Starting Darkbloom runtime", true)
            case .downloading: ("starting", "Downloading Darkbloom model", false)
            case .stopping: ("stopping", "Draining active requests", false)
            case .stopped: (dm.pausedByQoS ? "paused_qos" : "stopped", dm.pausedByQoS ? "Paused by battery, thermal, or Quiet Hours QoS" : "Ready to serve when idle", settings.securityProfile.allowsNetworkServing)
            case .notSetUp, .noModel, .needsUpdate, .notConnected, .installing: ("not_set_up", "Finish Darkbloom setup in Cloak Desktop", false)
            case .unsupported: ("unavailable", "Requires macOS 27+ Apple silicon", false)
            case .failed(let f): ("error", CloakCompanionRedactor.containsForbiddenLeak(f.words) ? "Darkbloom needs attention" : f.words, settings.securityProfile.allowsNetworkServing)
            }
            let earnedMicro = dm.snapshot?.activity?.earningsMicroUsd
            providers.append(CloakEarnProviderStatus(id: "darkbloom", name: "Darkbloom", status: wire, canControl: canToggle, activeModel: dm.recommended?.displayName, pausedByQoS: dm.pausedByQoS, requestsServed: dm.snapshot?.liveMetrics?.resolvedRequests ?? 0, earnedMicroUSD: earnedMicro, formattedEarnedUSD: earnedMicro.map(UnifiedBalanceSummary.formatUSD), settlement: "0% Regents cut · EigenLayer", detail: detail))
        } else {
            let fits = Darkbloom.systemFits
            providers.append(CloakEarnProviderStatus(id: "darkbloom", name: "Darkbloom", status: fits ? "stopped" : "unavailable", canControl: fits && settings.securityProfile.allowsNetworkServing, settlement: "0% Regents cut · EigenLayer", detail: fits ? (settings.securityProfile.allowsNetworkServing ? "Ready to serve when idle" : "Switch to All modes to serve") : "Requires macOS 27+ Apple silicon"))
        }
        #else
        providers.append(CloakEarnProviderStatus(id: "darkbloom", name: "Darkbloom", status: "unavailable", canControl: false, settlement: "0% Regents cut · EigenLayer", detail: "Darkbloom module not included in this build"))
        #endif
        providers.append(CloakEarnProviderStatus(id: "antseed", name: "Antseed", status: "coming_soon", canControl: false, settlement: "P2P USDC on Base", detail: "Run it from Work in Cloak on your Mac"))
        return CloakCompanionControlStatus(version: 1, platform: .macos, deviceName: settings.effectiveDeviceLabel, securityProfile: settings.securityProfile, appsPaused: settings.doorPaused, connectedAppCount: AppDelegate.current?.door.apps.count ?? 0, earn: CloakEarnStatus(providers: providers), taskmarket: buildTaskmarketCompanionStatus(), updatedAt: Date.now.ISO8601Format())
    }

    private var activeCompanionModelLabel: String? {
        (AppDelegate.current?.supervisor.loadedLocalModel?.label ?? AppSettings.standard.answerModel)
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .flatMap { (!$0.isEmpty && !CloakCompanionRedactor.containsForbiddenLeak($0)) ? String($0.prefix(120)) : nil }
    }
    private var darkbloomPausedByQoS: Bool {
        #if DARKBLOOM
        AppDelegate.current?.madeDarkbloomMode?.pausedByQoS ?? false
        #else
        false
        #endif
    }
    private struct TMCompanionOutcome: Decodable { let statusCode: Int; let error, message: String?; let taskmarket: CloakTaskmarketStatus?; let enqueueApproval: CloakRemoteApprovalCreateInput?; let cancelApprovalId: String? }
    private func buildTaskmarketCompanionStatus() -> CloakTaskmarketStatus? {
        struct P: Encodable { let dataDir, securityProfile: String; let torSocksUnixPath, activeModel: String?; let pausedByQos: Bool }
        return try? CloakFFI.invoke("taskmarket.companion_status", params: P(dataDir: Launch.layout.support.path, securityProfile: AppSettings.standard.securityProfile.rawValue, torSocksUnixPath: AppDelegate.current?.supervisor.torSocket, activeModel: activeCompanionModelLabel, pausedByQos: darkbloomPausedByQoS))
    }
    private func handleControlTaskmarket(_ request: CloakControlTaskmarketRequest) -> Result<CloakCompanionControlStatus, CloakControlRejection> {
        guard AppSettings.standard.effectiveRemoteControlEnabled else { return .failure(.init(code: 403, error: "remote_control_disabled", message: "Remote Control is disabled in Cloak Settings → General.")) }
        struct P: Encodable { let dataDir, securityProfile: String; let torSocksUnixPath, action, activeModel: String?; let autoAccept: Bool?; let pausedByQos: Bool }
        guard let out: TMCompanionOutcome = try? CloakFFI.invoke("taskmarket.companion_control", params: P(dataDir: Launch.layout.support.path, securityProfile: AppSettings.standard.securityProfile.rawValue, torSocksUnixPath: AppDelegate.current?.supervisor.torSocket, action: request.action, activeModel: activeCompanionModelLabel, autoAccept: request.autoAccept, pausedByQos: darkbloomPausedByQoS)) else { return .failure(.init(code: 500, error: "taskmarket_error", message: "Could not update Taskmarket state.")) }
        return out.statusCode == 200 ? .success(buildControlStatus()) : .failure(.init(code: out.statusCode, error: out.error ?? "taskmarket_error", message: out.message ?? "Taskmarket control rejected."))
    }
    private func handleControlTaskmarketTaskAction(_ request: CloakControlTaskmarketTaskActionRequest) async -> Result<CloakCompanionControlStatus, CloakControlRejection> {
        guard AppSettings.standard.effectiveRemoteControlEnabled else { return .failure(.init(code: 403, error: "remote_control_disabled", message: "Remote Control is disabled in Cloak Settings → General.")) }
        struct P: Encodable { let dataDir, securityProfile, taskId, action: String; let torSocksUnixPath, activeModel: String?; let pausedByQos: Bool }
        guard let out: TMCompanionOutcome = try? CloakFFI.invoke("taskmarket.companion_task_action", params: P(dataDir: Launch.layout.support.path, securityProfile: AppSettings.standard.securityProfile.rawValue, taskId: request.taskId, action: request.action, torSocksUnixPath: AppDelegate.current?.supervisor.torSocket, activeModel: activeCompanionModelLabel, pausedByQos: darkbloomPausedByQoS)) else { return .failure(.init(code: 500, error: "taskmarket_error", message: "Could not process Taskmarket task action.")) }
        guard out.statusCode == 200 else { return .failure(.init(code: out.statusCode, error: out.error ?? "taskmarket_error", message: out.message ?? "Taskmarket action rejected.")) }
        if let draft = out.enqueueApproval { _ = try? await host?.createApproval(draft) }
        if let cancelRaw = out.cancelApprovalId, let cid = UUID(uuidString: cancelRaw) { try? await host?.cancelApproval(id: cid) }
        return .success(buildControlStatus())
    }
    private func handleControlTaskmarketTasks(_ request: CloakControlTaskmarketTasksRequest) -> Result<CloakTaskmarketTasksPage, CloakControlRejection> {
        struct P: Encodable { let dataDir: String; let limit: Int; let cursor: String? }
        return (try? CloakFFI.invoke("taskmarket.companion_tasks", params: P(dataDir: Launch.layout.support.path, limit: request.limit, cursor: request.cursor))).map(Result.success) ?? .failure(.init(code: 500, error: "taskmarket_error", message: "Could not load Taskmarket tasks."))
    }
    func pushTaskmarketApproval(opID: String) async {
        guard let host, state.name != nil else { return }
        let dir = Launch.layout.support.path
        let draftData = await Task.detached(priority: .utility) {
            try? CloakFFI.prepareTaskmarketCompanionApprovalData(dataDir: dir, opID: opID)
        }.value
        guard let draftData, let draft = try? JSONDecoder().decode(CloakRemoteApprovalCreateInput.self, from: draftData) else { return }
        _ = try? await host.createApproval(draft)
    }
    private func reconcileDecidedTaskmarketApprovals(_ approvals: [CloakRemoteApprovalRequest]) {
        for req in approvals where req.kind == .taskmarketAction && req.status != .pending && resolvedTaskmarketApprovals.insert(req.id).inserted {
            let (dir, aid, dec, bio, pol) = (Launch.layout.support.path, req.id.uuidString.lowercased(), req.status.rawValue, req.biometricVerified == true, TMFFISpendPolicy(from: AppSettings.spendPolicy(in: .standard)))
            Task.detached(priority: .userInitiated) { struct P: Encodable { let dataDir, approvalId, decision: String; let biometricVerified: Bool; let spendPolicy: TMFFISpendPolicy }; struct R: Decodable { let resolved: Bool }; _ = try? CloakFFI.invoke("taskmarket.companion_resolve_approval", params: P(dataDir: dir, approvalId: aid, decision: dec, biometricVerified: bio, spendPolicy: pol)) as R }
        }
    }

    private func handleControlApps(paused: Bool) -> CloakCompanionControlStatus {
        guard AppSettings.standard.effectiveRemoteControlEnabled else { return buildControlStatus() }
        AppSettings.standard.doorPaused = paused; AppDelegate.current?.door.setPaused(paused); AppDelegate.current?.publishWidgetSnapshot(); return buildControlStatus()
    }

    private func handleControlEarn(_ request: CloakControlEarnRequest) async -> Result<CloakCompanionControlStatus, CloakControlRejection> {
        guard AppSettings.standard.effectiveRemoteControlEnabled else { return .failure(.init(code: 403, error: "remote_control_disabled", message: "Remote Control is disabled in Cloak Settings → General.")) }
        if request.provider == "taskmarket" { return handleControlTaskmarket(.init(action: request.action, autoAccept: nil)) }
        guard request.provider == "darkbloom" else { return .failure(.init(code: 501, error: "provider_not_enabled", message: "Antseed runs from Work in Cloak on your Mac. Phone control is not available yet.")) }
        if request.action == "start", !AppSettings.standard.securityProfile.allowsNetworkServing {
            return .failure(.init(code: 403, error: "security_profile_blocked", message: "Switch Cloak Desktop to All modes before starting idle compute earning."))
        }
        #if DARKBLOOM
        guard let delegate = AppDelegate.current else { return .failure(.init(code: 503, error: "unavailable", message: "Cloak Desktop is unavailable.")) }
        let dm = delegate.darkbloomMode
        if request.action == "stop" { dm.setServingMode(.off); delegate.publishWidgetSnapshot(); return .success(buildControlStatus()) }
        switch dm.state {
        case .unsupported: return .failure(.init(code: 409, error: "darkbloom_unsupported", message: "Darkbloom requires macOS 27+ on Apple silicon."))
        case .notSetUp, .noModel, .needsUpdate, .notConnected, .installing, .looking, .failed:
            return .failure(.init(code: 409, error: "darkbloom_not_ready", message: "Darkbloom is not ready on Cloak Desktop. Finish setup or reconnect Darkbloom before starting remotely."))
        case .connecting, .downloading, .loading, .serving, .stopping, .stopped:
            dm.setServingMode(.network); delegate.publishWidgetSnapshot(); return .success(buildControlStatus())
        }
        #else
        return .failure(.init(code: 501, error: "provider_not_enabled", message: "Darkbloom is not included in this build."))
        #endif
    }

    private func handleEmergencySecurityProfile(_ profile: SecurityProfile) -> CloakCompanionControlStatus {
        guard profile == .localOnly else { return buildControlStatus() }
        AppSettings.standard.securityProfile = .localOnly; AppSettings.standard.doorPaused = true
        AppDelegate.current?.door.setPaused(true); AppDelegate.current?.supervisor.shredEncryptedKVCache(force: true)
        bonjour.stop(); bonjourActive = false
        #if DARKBLOOM
        if let dm = AppDelegate.current?.madeDarkbloomMode, dm.isOn { dm.setServingMode(.off) }
        #endif
        _ = handleControlTaskmarket(.init(action: "pause", autoAccept: nil))
        AppDelegate.current?.publishWidgetSnapshot(); return buildControlStatus()
    }
}

struct PhoneHandoffView: View {
    @Bindable var chat: Chat
    @Environment(\.dismiss) private var dismiss
    @AppStorage("phoneHandoffTailscaleOrigin") private var origin = ""
    @State private var outgoing: PhoneTranscript?
    @State private var destinationID: String?
    @State private var selectedIncoming: PhoneTranscript?
    @State private var confirmDisconnect = false
    @State private var showingGuardianBackup = false
    @State private var note: String?
    @State private var copiedPairingLink = false
    @State private var approvalsLimit = 50
    private var phone: PhoneHandoff { chat.phone }
    private var peerDisplayName: String {
        let trimmed = phone.state.name?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? "iPhone" : trimmed
    }

    var body: some View {
        ActionSheetChrome(title: "iPhone companion", symbol: "iphone", width: 540, minWidth: 320, minHeight: 360, height: 500, onDismissRequest: { if !phone.working { dismiss() } }) {
            if phone.working { ProgressView().controlSize(.small) }
        } content: {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 12) {
                    if let snap = outgoing {
                        Text("Send to \(peerDisplayName)").font(.headline).fixedSize(horizontal: false, vertical: true)
                        transcript(snap)
                        TMFlowLayout(spacing: 8) {
                            Button("Back") { outgoing = nil }.fixedSize()
                            Button("Send reviewed chat") { action { try await phone.perform(.init("send", id: destinationID, transfer: snap)); outgoing = nil; note = "Waiting for your iPhone to receive this chat." } }
                                .buttonStyle(.cloakProminent)
                                .disabled(destinationID != phone.state.requestID || phone.state.name == nil)
                                .fixedSize()
                        }
                    } else if let snap = selectedIncoming {
                        Text("From \(peerDisplayName)").font(.headline).fixedSize(horizontal: false, vertical: true)
                        transcript(snap)
                        TMFlowLayout(spacing: 8) {
                            Button("Back") { selectedIncoming = nil }.fixedSize()
                            Button(snap.messages.last?.role == "user" ? "Answer on this Mac" : "Continue on this Mac") {
                                action {
                                    guard destinationID == phone.state.requestID, phone.state.inbox?.contains(snap) == true else { throw PhoneHandoff.Failure("This chat is no longer waiting.") }
                                    try chat.continueOnMac(snap, answer: snap.messages.last?.role == "user"); try await phone.perform(.init("ack", id: snap.id.uuidString)); selectedIncoming = nil; dismiss()
                                }
                            }.buttonStyle(.cloakProminent).fixedSize()
                        }
                    } else if let device = phone.state.name {
                        HStack(alignment: .top, spacing: 8) {
                            Label { Text(device).lineLimit(1).truncationMode(.tail).help(device) } icon: { Image(systemName: "iphone") }
                            Spacer(minLength: 8)
                            if phone.bonjourActive { Label("LAN Bonjour active", systemImage: "wifi").font(.caption).foregroundStyle(.secondary).fixedSize() }
                        }
                        companionSecuritySection
                        if let pair = phone.state.requestID {
                            Text("Share folders with iPhone").font(.headline)
                            let folders = PhoneHandoff.collections(chat.settings)
                            let allFolderPaths = folders.map(\.url.path)
                            if folders.isEmpty { Text("Choose a folder in Library first.").foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                            ForEach(folders) { folder in
                                let label = CloakByteFormat.folderLabel(for: folder.url.path, among: allFolderPaths)
                                Toggle(isOn: Binding(get: { phone.state.sharedFolders?.contains(folder.id) == true }, set: { en in action { try await phone.share(folder, with: pair, enabled: en) } })) {
                                    Text(label).lineLimit(1).truncationMode(.middle)
                                }.help(folder.url.path)
                            }
                        }
                        if let selected = chat.selected, selected.isLlama, let complete = PhoneTranscript(reviewing: selected, compareLast: false) {
                            Button("Review chat to send") { destinationID = phone.state.requestID; outgoing = complete }
                            if let q = PhoneTranscript(reviewing: selected, compareLast: true) { Button("Compare last question on iPhone") { destinationID = phone.state.requestID; outgoing = q } }
                        }
                        if phone.state.outbox > 0 { Text("Waiting for iPhone · \(phone.state.outbox.formatted())").font(.caption.monospacedDigit()) }
                        ForEach(phone.state.inbox ?? []) { snap in
                            let cleanTitle = snap.title.trimmingCharacters(in: .whitespacesAndNewlines)
                            let label = cleanTitle.isEmpty ? "Review received chat" : "Review received chat · \(cleanTitle)"
                            Button { destinationID = phone.state.requestID; selectedIncoming = snap } label: {
                                Text(label).lineLimit(1).truncationMode(.tail)
                            }.help(label)
                        }
                        comparisons
                        Button("Disconnect iPhone", role: .destructive) { confirmDisconnect = true }.fixedSize()
                    } else if let pending = phone.state.pending, let id = phone.state.requestID {
                        Text("Allow \(pending) to connect as your Cloak companion?").fixedSize(horizontal: false, vertical: true)
                        TMFlowLayout(spacing: 8) {
                            Button("Decline") { action { try await phone.perform(.init("revoke")) } }.fixedSize()
                            Button("Allow iPhone") { action { try await phone.perform(.init("approve", id: id)) } }.buttonStyle(.cloakProminent).fixedSize()
                        }
                    } else {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("Connect Mac + iPhone + regents.sh").font(.headline).fixedSize(horizontal: false, vertical: true)
                            Text("1. Open Regents Mobile on your iPhone on the same Wi-Fi (or add your Mac’s Tailscale HTTPS address below for away-from-home access).").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            Text("2. Click Create five-minute pairing QR below.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            Text("3. Tap Scan QR in Regents Mobile, then click Allow iPhone here.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        if let lan = phone.detectedLANOrigin {
                            Label { Text("LAN Bonjour ready · \(lan)").lineLimit(1).truncationMode(.middle).help(lan) } icon: { Image(systemName: "wifi") }
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        TextField("Tailscale HTTPS address", text: $origin, prompt: Text("Optional Tailscale HTTPS address (https://mac.tailnet.ts.net:8443)"))
                            .labelsHidden().textFieldStyle(.roundedBorder)
                        Button("Create five-minute pairing QR") { action { try await phone.invite(at: origin) } }.buttonStyle(.cloakProminent).fixedSize()
                        if let url = phone.invitation {
                            if let image = phone.qrImage {
                                Image(nsImage: image).interpolation(.none).resizable().scaledToFit()
                                    .frame(width: 208, height: 208).accessibilityLabel("Scan this pairing code with Regents Mobile")
                            }
                            Button {
                                Clipboard.copy(url.absoluteString)
                                copiedPairingLink = true
                                note = "Copied pairing link — paste in Regents Mobile."
                                Task { try? await Task.sleep(for: .seconds(1.5)); copiedPairingLink = false }
                            } label: { Label(copiedPairingLink ? "Copied Link" : "Copy pairing link", systemImage: copiedPairingLink ? "checkmark" : "doc.on.doc") }.fixedSize()
                        }
                        Divider().padding(.top, 4)
                        HStack(alignment: .top, spacing: 8) {
                            Label("Also link regents.sh Web (optional)", systemImage: "globe").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            Spacer(minLength: 8)
                            Button("Regents Account…") { dismiss(); AppDelegate.current?.showSettings(on: .general) }.controlSize(.small).fixedSize()
                        }
                    }
                    if let problem = phone.problem { InlineNoticeBanner(problem, tone: .blocked) }
                    if let note { Text(note).font(.callout).fixedSize(horizontal: false, vertical: true) }
                }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
            .disabled(phone.working)
        } footer: {
            Spacer(minLength: 0)
            Button("Done") { dismiss() }.keyboardShortcut(.cancelAction).disabled(phone.working).fixedSize()
        }
        .modalEditingGuard(phone.working)
        .confirmationDialog("Disconnect this iPhone and remove waiting transfers?", isPresented: $confirmDisconnect) { Button("Disconnect", role: .destructive) { action { try await phone.perform(.init("revoke")) } } }
        .sheet(isPresented: $showingGuardianBackup) {
            WalletRecoverySheet(wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, arcMode: chat.arcMode) { sealedData, addresses in
                try await phone.stageGuardianVault(encryptedVaultData: sealedData, walletAddresses: addresses)
                note = "Encrypted .cloakvault recovery envelope synced to iPhone Guardian."
            }
        }
        .task { while !Task.isCancelled { await phone.refresh(); do { try await Task.sleep(for: .seconds(2)) } catch { return } } }
    }

    @ViewBuilder private var companionSecuritySection: some View {
        let synced = phone.state.hasGuardianBundle == true
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 8) {
                Label(synced ? "iPhone Guardian backup synced" : "iPhone Guardian backup not synced", systemImage: synced ? "lock.shield.fill" : "lock.shield")
                    .font(.callout).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                Button(synced ? "Update Guardian…" : "Sync .cloakvault…") { showingGuardianBackup = true }.controlSize(.small).fixedSize()
            }
            let pending = (phone.state.approvals ?? []).filter { $0.status == .pending }
            if !pending.isEmpty {
                Text("Waiting for Face ID on iPhone").font(.headline)
                LazyVStack(alignment: .leading, spacing: 8) {
                    ForEach(pending.prefix(approvalsLimit)) { req in
                        let meta = [req.formattedAmount, req.reason].map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.joined(separator: " · ")
                        HStack(alignment: .top, spacing: 8) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(req.title).font(.callout.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                                if !meta.isEmpty { Text(meta).font(.caption.monospacedDigit()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                            }
                            Spacer(minLength: 8)
                            Button("Cancel") { action { try await phone.cancelRemoteApproval(id: req.id) } }.controlSize(.small).fixedSize()
                        }
                    }
                    if pending.count > approvalsLimit {
                        let rem = pending.count - approvalsLimit
                        Button("Show \(min(50, rem).formatted()) more (\(rem.formatted()) remaining)") { approvalsLimit += 50 }.controlSize(.small).fixedSize()
                    }
                }
            }
        }
    }

    @ViewBuilder private var comparisons: some View {
        if let current = chat.selected {
            let thread = current.handoffThreadID ?? current.id, group = [current] + chat.conversations.filter { ($0.handoffThreadID ?? $0.id) == thread && $0.id != current.id }
            if let match = current.turns.reversed().first(where: { distinctAnswers(for: $0, in: group).count > 1 }) {
                Text("Compare answers").font(.headline)
                Text(match.original).fixedSize(horizontal: false, vertical: true)
                ScrollView(.horizontal) {
                    HStack(alignment: .top, spacing: 18) {
                        ForEach(distinctAnswers(for: match, in: group)) { c in
                            if let t = c.turns.first(where: { $0.id == match.id }), let answer = t.answer {
                                VStack(alignment: .leading, spacing: 6) {
                                    Text(t.handoffSourceDevice.map { "Via " + $0 } ?? "This Mac").font(.caption.bold()).lineLimit(1).truncationMode(.tail)
                                    if let model = t.handoffModel, !model.isEmpty { Text(model).font(.caption).lineLimit(1).truncationMode(.middle).help(model) }
                                    Text(answer).lineLimit(12).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                                    Button("Continue with this answer") {
                                        guard chat.draft.isEmpty, chat.localAttachments.isEmpty, !chat.voice.isListening else { phone.problem = "Finish your draft before switching branches."; return }
                                        chat.selection = c.id; dismiss()
                                    }.fixedSize()
                                }.frame(minWidth: 218, maxWidth: 300, alignment: .leading)
                            }
                        }
                    }
                }
            }
        }
    }

    private func distinctAnswers(for question: Turn, in conversations: [Conversation]) -> [Conversation] {
        var seen = Set<UUID>()
        return conversations.filter { c in guard let t = c.turns.first(where: { $0.id == question.id }), let a = t.answer else { return false }; return seen.insert(PhoneTranscript.answerID(for: t, answer: a)).inserted }
    }
    @ViewBuilder private func transcript(_ snap: PhoneTranscript) -> some View {
        if !snap.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            Text(snap.title).font(.headline).fixedSize(horizontal: false, vertical: true)
        }
        LazyVStack(alignment: .leading, spacing: 8) {
            ForEach(snap.messages) { msg in
                VStack(alignment: .leading, spacing: 3) {
                    Text(msg.role == "user" ? "You" : msg.model ?? "Assistant").font(.caption.bold())
                    Text(msg.text).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                }
            }
        }
    }
    private func action(_ operation: @escaping @MainActor () async throws -> Void) {
        guard !phone.working else { return }; phone.working = true; phone.problem = nil; note = nil
        Task { defer { phone.working = false }; do { try await operation() } catch { phone.problem = error.localizedDescription } }
    }
}
