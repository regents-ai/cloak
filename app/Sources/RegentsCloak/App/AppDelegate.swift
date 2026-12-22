import AppKit
import CloakAntseed
import CloakChat
import CloakControl
import CloakDarkbloom
import CloakDoor
import CloakFFI
import CloakSupervisor
import CoreGraphics
import IOKit.ps
import Network
import os
import SwiftUI

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    static var current: AppDelegate!

    let supervisor = Launch.supervisor
    let downloads: [ModelDownload] = Launch.manifest.answerModels.map { model in
        let item = ModelDownload(model: model, manifest: Launch.manifest, layout: Launch.layout)
        item.policyProvider = { (AppSettings.standard.securityProfile.rawValue, AppSettings.standard.offlineSessionEnforced) }
        if model.engine == .vmlx {
            item.onTransferStarted = {
                let effective = AppSettings.standard.effectiveSecurityProfile
                if effective == .privateCloud || (effective == .anonCloud && Launch.supervisor.torSocket != nil) {
                    Launch.supervisor.runtimePacks.startDownload(.vmlx)
                }
            }
        }
        return item
    }
    let adapterDownloads: [String: ModelDownload] = {
        var map: [String: ModelDownload] = [:]
        for model in Launch.manifest.answerModels {
            if let adapter = model.unfilteredLora, map[adapter.name] == nil {
                let dl = ModelDownload(adapter: adapter, manifest: Launch.manifest, layout: Launch.layout)
                dl.policyProvider = { (AppSettings.standard.securityProfile.rawValue, AppSettings.standard.offlineSessionEnforced) }
                map[adapter.name] = dl
            }
        }
        return map
    }()
    var download: ModelDownload { downloads.first(where: \.rewords)! }
    let near: Near = {
        let near = Launch.layout.near(Launch.manifest)
        return Near(helper: near.helper, sha256: near.sha256)
    }()
    lazy var nearMode = NearMode(near: near, supervisor: supervisor, settings: .standard)
    lazy var phalaMode = PhalaMode(near: near, supervisor: supervisor, settings: .standard)
    let menuBarIndicator = MenuBarIndicator()
    var madeChat: Chat?
    var pendingDraftTask: Task<Void, Never>?
    var chatSentCloudReceipts: [SentCloudReceipt] { madeChat.map { Array($0.sentCloudReceipts.values) } ?? [] }

    var conversations: Chat {
        if let madeChat { return madeChat }
        let chat = Chat(
            supervisor: supervisor, settings: .standard, folder: Launch.layout.conversations, wallet: Launch.layout.wallet,
            queue: Launch.payQueue, door: door, nearMode: nearMode, phalaMode: phalaMode, surplusMode: surplusMode,
            downloads: downloads, adapterDownloads: adapterDownloads)
        chat.onAnswerArrived = { [weak self] conversation in
            guard let self, !self.isChatWindowVisibleAndKey else { return }
            self.menuBarIndicator.hasUnreadAnswer = true
            if AppSettings.standard.shouldNotify(.chat) {
                Notifier.shared.post(id: "sh.regents.cloak.ready.answer", title: "Your answer is ready.", chat: conversation, category: .chat)
            }
        }
        madeChat = chat
        return chat
    }

    var isChatWindowVisibleAndKey: Bool {
        popoutChat.isVisibleAndKey || (mainWindow.isVisibleAndKey && mainSelection.sphere == .chat)
    }

    let mainSelection = MainWindowSelection()
    let localWorkspaceSelection = LocalWorkspaceView.Selection()
    let settingsSelection = SettingsView.Selection()

    lazy var mainWindow: AppWindow = {
        let window = AppWindow { [unowned self] in
            #if DARKBLOOM
            return MainWorkspaceView.window(
                settings: .standard, prompt: prompt, supervisor: supervisor, door: door, near: nearMode,
                chat: conversations, download: download, downloads: downloads, adapterDownloads: adapterDownloads,
                indicator: menuBarIndicator,
                openDoor: { self.turnDoor() }, showSettings: { self.showSettings() }, showDetails: { self.showDetails() },
                showAdvancedSettings: { self.showAdvancedPortSettings() }, showTour: { self.showTour() },
                darkbloom: { @MainActor [unowned self] in self.darkbloomMode },
                selection: mainSelection, localSelection: localWorkspaceSelection, settingsSelection: settingsSelection
            )
            #else
            return MainWorkspaceView.window(
                settings: .standard, prompt: prompt, supervisor: supervisor, door: door, near: nearMode,
                chat: conversations, download: download, downloads: downloads, adapterDownloads: adapterDownloads,
                indicator: menuBarIndicator,
                openDoor: { self.turnDoor() }, showSettings: { self.showSettings() }, showDetails: { self.showDetails() },
                showAdvancedSettings: { self.showAdvancedPortSettings() }, showTour: { self.showTour() },
                selection: mainSelection, localSelection: localWorkspaceSelection, settingsSelection: settingsSelection
            )
            #endif
        }
        window.onBecomeKey = { [weak self] in
            guard let self else { return }
            if self.mainSelection.sphere == .chat { self.menuBarIndicator.hasUnreadAnswer = false }
            if self.mainSelection.sphere == .privateFunds {
                PrivateFundsLifecycle.shared.handleSphereChange(
                    sphere: .privateFunds,
                    activeRail: self.mainSelection.privateRail,
                    termsAccepted: AppSettings.standard.anonFundsTermsAccepted
                )
            }
            #if DARKBLOOM
            if self.mainSelection.sphere == .localWork && self.mainSelection.localWorkTab == .darkbloom {
                self.madeDarkbloomMode?.open()
            }
            #endif
        }
        window.onMiniaturize = { [weak self] in
            PrivateFundsLifecycle.shared.deactivateAll(reason: .windowMiniaturized) {
                self?.mainSelection.privateRail = .defaultRail
            }
        }
        window.onWillClose = { [weak self] in
            guard let self else { return }
            if !self.popoutChat.isVisible { self.madeChat?.voice.stopAll() }
            PrivateFundsLifecycle.shared.deactivateAll(reason: .windowClosed) {
                self.mainSelection.privateRail = .defaultRail
            }
            #if DARKBLOOM
            self.madeDarkbloomMode?.close()
            #endif
        }
        return window
    }()

    lazy var popoutChat: AppWindow = {
        let window = AppWindow { [unowned self] in
            ChatView.popoutWindow(
                conversations, selection: mainSelection, prompt: prompt,
                showDetails: { self.showDetails() }, showAgents: { self.showAgents() },
                showNearSettings: { self.showPrivateCloudSettings(.near) },
                showLlamaSettings: { self.openLocalModels(returnTo: CloakReturnLink(sphere: .chat, label: "Chat")) },
                showLocalAccessSettings: { self.showLocalWorkspace(page: .localAccess) }
            )
        }
        window.onBecomeKey = { [weak self] in
            guard let self else { return }
            self.menuBarIndicator.hasUnreadAnswer = false
            if let id = self.mainSelection.poppedOutConversationID, self.madeChat?.selection != id {
                self.conversations.show(id)
            }
        }
        window.onWillClose = { [weak self] in
            guard let self else { return }
            self.madeChat?.voice.stopAll()
            self.madeChat?.keepDraft()
            self.mainSelection.poppedOutConversationID = nil
        }
        return window
    }()
    let folderRAGWatcher = LocalFolderRAGWatcher()

    var madeAntseedMode: AntseedMode?
    var antseedMode: AntseedMode {
        if let madeAntseedMode { return madeAntseedMode }
        let key = "antseed.processes"
        let mode = AntseedMode(parts: .live(
            searchDirectories: LocalToolDetector.defaultSearchDirectories(),
            authorize: { reason in do { try await OwnerAuth.authenticateForSigning(reason: reason, bypassGrace: true); return true } catch { return false } },
            allowsCloud: { AppSettings.standard.effectiveSecurityProfile.allowsCloudIntegrations },
            allowsServing: { AppSettings.standard.effectiveSecurityProfile.allowsNetworkServing },
            requireTor: { AppSettings.standard.tokenTor },
            torSocket: { Launch.supervisor.torSocket },
            localModels: {
                var discovered = await LocalServerDiscovery.discover().filter { $0.server != .darkbloomLocal }.map {
                    AntseedLocalModel(server: $0.server.rawValue, baseURL: $0.baseURL.absoluteString, model: $0.modelID)
                }
                if let managed = await MainActor.run(body: { Launch.supervisor.activeManagedMlxEndpoint }) {
                    let cloakModel = AntseedLocalModel(
                        server: "mlx-serve (Cloak)",
                        baseURL: managed.baseURL.absoluteString,
                        model: managed.modelID,
                        managedByCloak: true
                    )
                    if !discovered.contains(where: { $0.id == cloakModel.id }) {
                        discovered.insert(cloakModel, at: 0)
                    }
                }
                return discovered
            },
            openURL: { NSWorkspace.shared.open($0) },
            loadProcesses: { UserDefaults.standard.data(forKey: key).flatMap { try? JSONDecoder().decode([String: AntseedProcess].self, from: $0) } ?? [:] },
            saveProcesses: {
                if $0.isEmpty { UserDefaults.standard.removeObject(forKey: key) }
                else { UserDefaults.standard.set(try? JSONEncoder().encode($0), forKey: key) }
            },
            acquireWorkLease: { bytes in
                switch await Launch.supervisor.acquireWorkLease(.antseed, estimatedBytes: bytes) {
                case .acquired(let leaseId, _): .success(leaseId)
                case .denied(let reason): .failure(WorkLeaseFailure("Insufficient memory: \(reason)"))
                case .unavailable(let reason): .failure(WorkLeaseFailure("Memory coordinator unavailable: \(reason)"))
                }
            },
            releaseWorkLease: { leaseId in
                _ = Launch.supervisor.releaseWorkLease(.antseed, leaseId: leaseId)
            },
            policySnapshot: {
                let s = AppSettings.standard
                let dims = PolicyDimensions(
                    securityProfile: s.effectiveSecurityProfile.rawValue,
                    offlineSessionEnforced: s.offlineSessionEnforced,
                    torRunning: Launch.supervisor.torSocket != nil,
                    appsPaused: s.doorPaused,
                    servingEnabled: s.effectiveSecurityProfile.allowsNetworkServing,
                    requireTorForWork: s.tokenTor
                )
                let dir = Launch.layout.support.path
                if let snap = try? await PersonalAgentHomeClient.observePolicy(dataDir: dir, dimensions: dims),
                   let auth = try? snap.requireAuthoritativeHash() {
                    return (epoch: snap.policyEpoch, postureHash: auth.rawValue)
                }
                let hash = (try? dims.localPreviewDigest().rawValue) ?? "preview-sha256:unavailable"
                return (epoch: 0, postureHash: hash)
            },
            agentRuntimeDirectory: Launch.layout.support,
            downloadedModels: { [weak self] in
                guard let self, Launch.supervisor.runtimePacks.state(for: .mlxServe).isReady else { return [] }
                return self.downloads
                    .filter { $0.state == .installed && $0.fits && $0.model.engine == .vmlx }
                    .map {
                        AntseedDownloadedModel(
                            id: $0.model.name,
                            name: $0.model.label,
                            sizeBytes: UInt64(max(0, $0.total)),
                            memoryBytes: $0.model.memory
                        )
                    }
            },
            startDownloadedModel: { modelID in
                let started = try await Launch.supervisor.startManagedMlxForWork(modelID: modelID)
                return AntseedLocalModel(
                    server: "mlx-serve (Cloak)",
                    baseURL: started.baseURL.absoluteString,
                    model: started.modelID,
                    managedByCloak: true
                )
            }
        ), colonyDefaults: .standard)
        Launch.supervisor.registerWorkLeasePreemptionHandler(for: .antseed) { [weak mode] leaseId in
            guard let mode else { return false }
            async let colonyStopped = mode.colony.stopAndConfirm(
                reason: "Paused Antseed Colony to free unified memory for local AI.",
                expectedLeaseId: leaseId
            )
            async let sellerStopped = mode.stopSellerAndConfirm(expectedLeaseId: leaseId)
            let (c, s) = await (colonyStopped, sellerStopped)
            return c && s
        }
        madeAntseedMode = mode
        return mode
    }

    var madeMalibuStore: MalibuStore?
    var malibuStore: MalibuStore {
        if let madeMalibuStore { return madeMalibuStore }
        let store = MalibuStore(
            acquireWorkLease: { bytes in
                // Malibu CLI currently lacks an automated pause/stop command, so declare its lease
                // non-preemptible: MemoryGovernor enforces single-GPU mutual exclusion & accounts for
                // its RAM honestly without falsely claiming foreground AI paused the Malibu process.
                switch await Launch.supervisor.acquireWorkLease(.malibu, estimatedBytes: bytes, preemptibility: "nonPreemptible") {
                case .acquired(let leaseId, _): .success(leaseId)
                case .denied(let reason): .failure(WorkLeaseFailure("Insufficient memory: \(reason)"))
                case .unavailable(let reason): .failure(WorkLeaseFailure("Memory coordinator unavailable: \(reason)"))
                }
            },
            releaseWorkLease: { leaseId in
                _ = Launch.supervisor.releaseWorkLease(.malibu, leaseId: leaseId)
            }
        )
        Launch.supervisor.registerWorkLeasePreemptionHandler(for: .malibu) { [weak store] _ in
            store?.handleWorkLeasePreempted()
            return false
        }
        madeMalibuStore = store
        return store
    }

    var madeTaskmarketStore: TaskmarketStore?
    var taskmarketStore: TaskmarketStore {
        if let madeTaskmarketStore { return madeTaskmarketStore }
        let store = TaskmarketStore(settings: .standard, supervisor: supervisor)
        madeTaskmarketStore = store
        return store
    }

    #if DARKBLOOM
    var madeDarkbloomMode: DarkbloomMode?
    let darkbloomQoSMonitor = DarkbloomQoSMonitor()
    var darkbloomMode: DarkbloomMode {
        if let madeDarkbloomMode { return madeDarkbloomMode }
        let manifest = Launch.manifest, settings = AppSettings.standard
        let mode = DarkbloomMode(parts: DarkbloomMode.Parts(
            cloakMemory: {
                let chosen = manifest.answerModels.first { $0.name == settings.answerModel && $0.name != manifest.model }
                return manifest.cloakMemory + (chosen?.memory ?? 0)
            },
            fetchPricing: {
                guard await MainActor.run(body: { AppSettings.standard.effectiveSecurityProfile.allowsNetworkServing }) else { return nil }
                return await Darkbloom.fetchPricing()
            },
            openURL: { NSWorkspace.shared.open($0) },
            qosPolicy: { AppSettings.servingQoSPolicy(in: .standard) },
            hostCondition: { AppDelegate.liveServingHostCondition() },
            acquireWorkLease: { bytes in
                switch await Launch.supervisor.acquireWorkLease(.darkbloom, estimatedBytes: bytes) {
                case .acquired(let leaseId, _): .success(leaseId)
                case .denied(let reason): .failure(WorkLeaseFailure("Insufficient memory: \(reason)"))
                case .unavailable(let reason): .failure(WorkLeaseFailure("Memory coordinator unavailable: \(reason)"))
                }
            },
            releaseWorkLease: { leaseId in _ = Launch.supervisor.releaseWorkLease(.darkbloom, leaseId: leaseId) }
        ), initialNetworkServingAllowed: settings.effectiveSecurityProfile.allowsNetworkServing)
        Launch.supervisor.registerWorkLeasePreemptionHandler(for: .darkbloom) { [weak mode] leaseId in
            guard let mode else { return false }
            return await mode.stopAndConfirm(expectedLeaseId: leaseId)
        }
        madeDarkbloomMode = mode
        darkbloomQoSMonitor.start(mode: mode, settings: settings)
        return mode
    }

    func showDarkbloom() {
        mainSelection.localWorkTab = .darkbloom
        showMain(sphere: .localWork)
        darkbloomMode.open()
        publishWidgetSnapshot()
    }
    #endif

    nonisolated static func resolveExternalBearerToken(
        for kind: DiscoveredLocalModel.ServerKind?,
        baseURL: URL
    ) async -> String? {
        #if DARKBLOOM
        guard kind == .darkbloomLocal else { return nil }
        if let live = await { @MainActor in
            await AppDelegate.current?.madeDarkbloomMode?.verifiedEndpointAndKey()
        }() {
            return LocalServerDiscovery.boundBearerToken(
                for: baseURL,
                verifiedEndpoint: live.endpoint,
                key: live.key
            )
        }
        guard let control = try? DarkbloomControl.discover(),
              let state = try? await control.state(),
              let verifiedEndpoint = DarkbloomMode.normalizeEndpointURL(state.endpoint?.baseUrl)
        else {
            return nil
        }
        let key = try? await control.endpointKey()
        return LocalServerDiscovery.boundBearerToken(
            for: baseURL,
            verifiedEndpoint: verifiedEndpoint,
            key: key
        )
        #else
        return nil
        #endif
    }

    nonisolated static func liveServingHostCondition() -> ServingHostCondition {
        var onBattery = false
        if let info = IOPSCopyPowerSourcesInfo()?.takeRetainedValue(),
           let sources = IOPSCopyPowerSourcesList(info)?.takeRetainedValue() as? [CFTypeRef] {
            onBattery = sources.contains { src in
                (IOPSGetPowerSourceDescription(info, src)?.takeUnretainedValue() as? [String: Any])?[kIOPSPowerSourceStateKey as String] as? String == (kIOPSBatteryPowerValue as String)
            }
        }
        let idleSeconds = CGEventType(rawValue: ~0).map { CGEventSource.secondsSinceLastEventType(.combinedSessionState, eventType: $0) }
        return ServingHostCondition(
            onBattery: onBattery, lowPowerMode: ProcessInfo.processInfo.isLowPowerModeEnabled,
            thermal: ServingHostCondition.ThermalLevel(ProcessInfo.processInfo.thermalState),
            hour: Calendar.current.component(.hour, from: .now), idleSeconds: idleSeconds)
    }

    lazy var settings: AppWindow = {
        AppWindow { [unowned self, supervisor, prompt, door, updates, nearMode, download, settingsSelection] in
            SettingsView.window(
                .standard, prompt: prompt, supervisor: supervisor, door: door, updates: updates,
                near: nearMode, payer: self.conversations.payer, download: download,
                showTour: { self.showTour() }, openFirewall: { self.showFirewallRules() },
                selection: settingsSelection)
        }
    }()

    lazy var prompt: QuickPrompt = makeQuickPrompt()
    lazy var commandWheel: CommandWheelController = makeCommandWheel()
    lazy var servicesProvider = CloakServicesProvider { [unowned self] attachedText, autoPrompt in
        self.prompt.present(withAttachedContext: attachedText, autoPrompt: autoPrompt)
    }

    var menu: StatusMenu?
    var madeOrbioMode: OrbioMode?
    var orbioMode: OrbioMode {
        if let madeOrbioMode { return madeOrbioMode }
        let mode = OrbioMode()
        madeOrbioMode = mode
        return mode
    }
    lazy var updates = Updates()
    var madeOpenGradientMode: OpenGradientMode?
    var openGradientMode: OpenGradientMode {
        if let madeOpenGradientMode { return madeOpenGradientMode }
        let mode = OpenGradientMode()
        madeOpenGradientMode = mode
        return mode
    }
    private lazy var surplusMode = SurplusMode(supervisor: supervisor, settings: .standard)
    lazy var boundless = BoundlessMode(supervisor: supervisor, settings: .standard, ledger: spendLedger, folder: Launch.layout.wallet)
    let spendLedger = SpendLedger(file: Launch.layout.wallet.appending(path: "spend-receipts.json"))
    lazy var door: Door = makeDoor()
    var doorTurn: Task<Void, Never>?
    var server: ControlServer?
    let logger = Logger(subsystem: "sh.regents.cloak.app", category: "app")

    static func makeVeniceClient(identity: String, supervisor: Supervisor) async throws -> Venice {
        let (useTor, pays, termsOK, spendPolicy, pendingTopUp) = await MainActor.run {
            let s = AppSettings.standard
            return (s.tokenTor, s.venicePays, s.walletTermsAccepted, AppSettings.spendPolicy(in: .standard), s.veniceUncertainTopUp)
        }
        let transport = Remote.veniceTransport(identity: identity) {
            useTor ? try await supervisor.venice($0) : try await supervisor.veniceDirect($0)
        }
        let auth: VeniceAuth
        switch pays {
        case .key:
            auth = .key(try ProviderKeychain.venice.key())
        case .wallet:
            guard termsOK else {
                let msg = "Accept Beta Wallet Terms in Settings → Cloud before using Venice Base USDC."
                throw CloakDoor.Failure(403, "wallet_terms_required", msg)
            }
            if spendPolicy.enabled && !spendPolicy.allowedNetworks.contains(.base) {
                let msg = "Blocked by Cloak Spend Guardrails: Base is disabled in Allowed networks."
                throw CloakDoor.Failure(403, "network_not_allowed", msg)
            }
            if let pendingTopUp,
               pendingTopUp.expiresAt > .now || (pendingTopUp.beforeUsdc == nil && pendingTopUp.beforeCredit == nil) {
                let msg = "An earlier Venice Base USDC top-up is still pending confirmation."
                throw CloakDoor.Failure(402, "venice_topup_pending", msg)
            }
            guard let address = try await VeniceWalletKeychain.address() else {
                let msg = "Create and fund your Venice Base USDC wallet in Settings → Cloud → Venice first."
                throw CloakDoor.Failure(402, "no_wallet", msg)
            }
            let exchange = supervisor.tokenExchange(useTor: useTor)
            auth = .wallet(Remote.veniceSigner(address: address, key: { try VeniceWalletKeychain.key() }, exchange: exchange))
        }
        return Venice(auth: auth, transport: transport)
    }

    func unloadLocalModels() { supervisor.unloadLocalModels() }

    private func makeDoor() -> Door {
        let supervisor = Launch.supervisor, conversations = Launch.layout.conversations, manifest = Launch.manifest, near = self.near, nearMode = self.nearMode
        let makeVeniceTransport: @Sendable (Bool, String) -> VeniceTransport = { useTor, id in
            Remote.veniceTransport(identity: id) { useTor ? try await supervisor.venice($0) : try await supervisor.veniceDirect($0) }
        }
        let makeSurplusTransport: @Sendable (Bool, String) -> SurplusTransport = { useTor, id in
            Remote.surplusTransport(identity: id) { useTor ? try await supervisor.surplus($0) : try await supervisor.surplusDirect($0) }
        }
        let resolveNearRoute: @MainActor () -> NearRoute? = {
            AppSettings.standard.nearTor ? supervisor.torSocket.map { .tor(socket: $0, service: Chat.newIdentity(), intel: Chat.newIdentity()) } : .direct
        }
        let resolvePhalaRoute: @MainActor () -> NearRoute? = {
            AppSettings.standard.tokenTor ? supervisor.torSocket.map { .tor(socket: $0, service: Chat.newIdentity(), intel: Chat.newIdentity()) } : .direct
        }
        let mapRail: @Sendable (Door.MacRoute) -> PrivateCloudRail? = {
            switch $0 { case .near: .near; case .venice: .venice; case .surplus: .surplus; case .tempo: .boundless; case .zkapi: .zkapi; default: nil }
        }

        let runLocalCompletion: @Sendable (Data, (@Sendable (String) -> Void)?) async throws -> Data = { body, onPartial in
            if let ext = AppSettings.externalLocalSelection(in: .standard) {
                let kind = DiscoveredLocalModel.ServerKind(rawValue: ext.serverName)
                let token = await Self.resolveExternalBearerToken(for: kind, baseURL: ext.baseURL)
                return try await LocalServerDiscovery.complete(
                    baseURL: ext.baseURL,
                    modelID: ext.modelID,
                    body: body,
                    bearerToken: token,
                    textOnly: false,
                    serverKind: kind,
                    onPartial: onPartial
                )
            }
            let requestJSON = try? JSONSerialization.jsonObject(with: body) as? [String: Any]
            let requestedModel = requestJSON?["model"] as? String
            let chatModels: [Manifest.Model] = manifest.answerModels.filter { $0.name != manifest.model }
            let installedModels: [Manifest.Model] = chatModels.filter { supervisor.isModelInstalled($0) }
            let chosenName = UserDefaults.standard.string(forKey: AppSettings.Key.answerModel.rawValue)
            let requestedMatch = requestedModel.flatMap { id in
                installedModels.first { $0.name == id } ?? chatModels.first { $0.name == id }
            }
            let chosenInstalled = chosenName.flatMap { id in installedModels.first { $0.name == id } }
            let chosenMatch = chosenName.flatMap { id in chatModels.first { $0.name == id } }
            let installedAccelerated = installedModels.last { $0.engine == .vmlx || $0.engine == .nano }
            let acceleratedMatch = chatModels.last { $0.engine == .vmlx || $0.engine == .nano }
            let resolvedModel = requestedMatch
                ?? chosenInstalled
                ?? installedAccelerated
                ?? installedModels.last
                ?? chosenMatch
                ?? acceleratedMatch
                ?? chatModels.last

            #if DARKBLOOM
            let builtInMemGB = Double(resolvedModel?.memory ?? 0) / 1_073_741_824.0
            let totalMacGB = Double(ProcessInfo.processInfo.physicalMemory) / 1_073_741_824.0
            let handoffDecision: DarkbloomLocalHandoff.Decision = await MainActor.run {
                guard let dm = AppDelegate.current?.madeDarkbloomMode else { return .useBuiltIn }
                return DarkbloomLocalHandoff.decide(.init(
                    enabled: AppSettings.standard.darkbloomLocalHandoff, hasExplicitExternalServer: false,
                    darkbloomRunning: dm.isOn, darkbloomEndpoint: dm.localEndpointURL ?? LocalServerDiscovery.readDarkbloomLocalBaseURL(),
                    darkbloomServingModelIDs: dm.activeServingModelIDs, requestedModelID: requestedModel,
                    builtInWorkerMemoryGB: builtInMemGB, darkbloomMemoryGB: dm.selectedModelMemoryGB ?? 0, totalMacMemoryGB: totalMacGB))
            }
            switch handoffDecision {
            case .routeViaDarkbloom(let endpoint, let darkbloomModelID):
                let token = await Self.resolveExternalBearerToken(
                    for: .darkbloomLocal,
                    baseURL: endpoint
                )
                let response = try await LocalServerDiscovery.complete(
                    baseURL: endpoint,
                    modelID: darkbloomModelID,
                    body: body,
                    bearerToken: token,
                    textOnly: false,
                    onPartial: onPartial
                )
                await MainActor.run { AppDelegate.current?.madeDarkbloomMode?.recordLocalHandoff("Routed local app via Darkbloom --me-first (\(darkbloomModelID))") }
                return response
            case .yieldDarkbloomForBuiltIn(let reason):
                await MainActor.run { AppDelegate.current?.madeDarkbloomMode?.beginLocalPriorityBurst(reason: reason) }
            case .useBuiltIn: break
            }
            defer {
                if case .yieldDarkbloomForBuiltIn = handoffDecision {
                    Task { @MainActor in AppDelegate.current?.madeDarkbloomMode?.endLocalPriorityBurst() }
                }
            }
            #endif

            guard let model = resolvedModel else {
                throw LocalServerDiscovery.DiscoveryError.unreachable("No local model is configured in Settings → Local Models.")
            }
            let supportsVision = LocalModelCatalog.builtInRecord(for: model.name)?.capabilities.images ?? false
            let (_, messages, toolsJSON) = LocalOpenAIRequest.parse(
                from: body,
                supportsVision: supportsVision,
                supportsTools: true
            )
            let rawEffort = (requestJSON?["reasoning_effort"] as? String)
                ?? ((requestJSON?["reasoning"] as? [String: Any])?["effort"] as? String)
            let requestedEffort: LocalReasoningEffort? = switch rawEffort?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "minimal", "low", "fast": .fast
            case "medium", "balanced": .balanced
            case "high", "xhigh", "deep": .deep
            default: nil
            }
            let lora = UserDefaults.standard.bool(forKey: AppSettings.Key.unfilteredLocal.rawValue) ? model.unfilteredLora : nil
            let reply = try await supervisor.answer(
                messages,
                with: model,
                lora: lora,
                reasoningEffort: requestedEffort ?? AppSettings.localReasoningEffort(in: .standard),
                toolsJSON: toolsJSON,
                onPartial: onPartial
            )
            var responseMessage: [String: Any] = ["role": "assistant", "content": reply.text]
            if let thinking = reply.thinking, !thinking.isEmpty { responseMessage["reasoning_content"] = thinking }
            if !reply.toolCalls.isEmpty {
                responseMessage["tool_calls"] = reply.toolCalls.map { ["id": $0.id, "type": "function", "function": ["name": $0.name, "arguments": $0.argumentsJSON]] as [String: Any] }
            }
            let promptChars = messages.reduce(0) { $0 + $1.content.count }
            let completionChars = reply.text.count + (reply.thinking?.count ?? 0)
                + reply.toolCalls.reduce(0) { $0 + $1.name.count + $1.argumentsJSON.count }
            let promptTokens = max(1, (promptChars + 3) / 4)
            let completionTokens = max(1, (completionChars + 3) / 4)
            let payload: [String: Any] = [
                "id": "chatcmpl-\(UUID().uuidString.prefix(12).lowercased())", "object": "chat.completion",
                "created": Int(Date.now.timeIntervalSince1970), "model": model.name,
                "choices": [["index": 0, "message": responseMessage, "finish_reason": reply.finishReason]],
                "usage": [
                    "prompt_tokens": promptTokens,
                    "completion_tokens": completionTokens,
                    "total_tokens": promptTokens + completionTokens,
                ],
            ]
            return try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
        }
        let localComplete: @Sendable (Data) async throws -> Data = { body in
            try await runLocalCompletion(body, nil)
        }

        let localModels: @Sendable () async throws -> Data = {
            if let ext = AppSettings.externalLocalSelection(in: .standard) {
                let payload: [String: Any] = ["object": "list", "data": [["id": ext.modelID, "object": "model", "owned_by": ext.serverName]]]
                return try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
            }
            var items: [[String: Any]] = []
            #if DARKBLOOM
            let darkbloomIDs: [String] = await MainActor.run {
                guard AppSettings.standard.darkbloomLocalHandoff, let dm = AppDelegate.current?.madeDarkbloomMode, dm.isOn, dm.localEndpointURL != nil else { return [] }
                return dm.activeServingModelIDs
            }
            for id in darkbloomIDs { items.append(["id": id, "object": "model", "owned_by": "darkbloom-local"]) }
            #endif
            let chatModels = manifest.answerModels.filter { $0.name != manifest.model && supervisor.isModelInstalled($0) }
            let chosenName = UserDefaults.standard.string(forKey: AppSettings.Key.answerModel.rawValue)
            let ordered: [Manifest.Model] = if let chosenName, let match = chatModels.first(where: { $0.name == chosenName }) {
                [match] + chatModels.filter { $0.name != chosenName }
            } else {
                chatModels.filter { $0.engine == .vmlx || $0.engine == .nano }.reversed() + chatModels.filter { $0.engine != .vmlx && $0.engine != .nano }.reversed()
            }
            for model in ordered { items.append(["id": model.name, "object": "model", "owned_by": "cloak-local"]) }
            let payload: [String: Any] = ["object": "list", "data": items]
            return try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
        }

        let supportPath = Launch.layout.support.path
        let instance = Door(
            file: Launch.layout.agents, wallet: Launch.layout.wallet,
            parts: Door.Parts(
                reword: { texts throws(RewriteStop) in try await supervisor.rewrite(texts) },
                queue: Launch.payQueue,
                exchange: { try await supervisor.exchange(request: $0, keep: $1) },
                wallet: { try await WalletKeychain.address() },
                key: { try WalletKeychain.key() },
                sealing: {
                    try await ConversationStore.key(
                        for: conversations,
                        alsoSealed: [
                            Launch.layout.wallet.appending(path: "deposit"),
                            Launch.layout.wallet.appending(path: "boundless-payments.sealed"), Launch.layout.agents,
                        ],
                        find: Keychain.find, make: Keychain.make)
                },
                macPayment: { AppSettings.doorPayment(in: .standard).payment },
                macRoute: { AppSettings.activeDefaultMacRoute(in: .standard) },
                routeAllowed: { AppSettings.doorRouteRefusal(for: $0, in: .standard) },
                localModels: localModels,
                localComplete: localComplete,
                localStream: runLocalCompletion,
                localEmbeddings: { body in
                    if let ext = AppSettings.externalLocalSelection(in: .standard) {
                        return try await LocalServerDiscovery.embeddings(baseURL: ext.baseURL, modelID: ext.modelID, body: body)
                    }
                    let servers = await LocalServerDiscovery.discover(includeAuxiliary: true)
                    guard let target = servers.first(where: \.supportsEmbeddings) ?? servers.first else {
                        throw LocalServerDiscovery.DiscoveryError.unreachable("No local embedding server found on 127.0.0.1.")
                    }
                    return try await LocalServerDiscovery.embeddings(baseURL: target.baseURL, modelID: target.modelID, body: body)
                },
                decisionServerURL: { nil },
                nearModels: {
                    let (route, preferredID, cached) = await MainActor.run { (resolveNearRoute(), AppSettings.standard.nearModel, nearMode.models) }
                    let live: [NearModel]? = if let route { try? await near.models(route: route) } else { nil }
                    let list = (live?.isEmpty == false ? live! : (cached.isEmpty ? NearModel.defaultCatalog : cached))
                    let ordered = list.first(where: { $0.id == preferredID }).map { [$0] + list.filter { $0.id != preferredID } } ?? list
                    return try NearModel.openAIModelsJSON(for: ordered)
                },
                nearCompleteVerified: { body in
                    let cfg = await MainActor.run {
                        let s = AppSettings.standard
                        return (
                            route: resolveNearRoute(), proofAge: s.proofFreshness, defaultModel: s.nearModel,
                            allowedModels: nearMode.allowedModelIDs, requireSignature: s.nearRequireSignature,
                            gen: nearMode.currentCheckGeneration
                        )
                    }
                    guard let route = cfg.route else {
                        throw LocalServerDiscovery.DiscoveryError.unreachable(
                            "Start Cloak to route NEAR AI through Tor, or turn off Tor for NEAR in Settings."
                        )
                    }
                    do throws(NearStop) {
                        let res = try await near.completeWithEvidence(
                            defaultModel: cfg.defaultModel, allowedModels: cfg.allowedModels, route: route,
                            proofAge: cfg.proofAge, key: { try NearKeychain.key() }, body: body,
                            requireSignature: cfg.requireSignature
                        )
                        let model = ((try? JSONSerialization.jsonObject(with: body) as? [String: Any])?["model"] as? String)
                            ?? cfg.defaultModel
                        await MainActor.run {
                            nearMode.recordVerifiedProof(res.proof, model: model, route: route, generation: cfg.gen)
                        }
                        return res
                    } catch {
                        if error.kind == .key || (error.kind == .status && [401, 403].contains(error.code)) {
                            await MainActor.run { nearMode.noteKeyRejected(generation: cfg.gen) }
                        }
                        throw error
                    }
                },
                nearStream: { body, onChunk in
                    let cfg = await MainActor.run {
                        let s = AppSettings.standard
                        return (
                            route: resolveNearRoute(), proofAge: s.proofFreshness, defaultModel: s.nearModel,
                            allowedModels: nearMode.allowedModelIDs, requireSignature: s.nearRequireSignature,
                            gen: nearMode.currentCheckGeneration
                        )
                    }
                    guard let route = cfg.route else {
                        throw LocalServerDiscovery.DiscoveryError.unreachable(
                            "Start Cloak to route NEAR AI through Tor, or turn off Tor for NEAR in Settings."
                        )
                    }
                    do {
                        let res = try await near.completeStream(
                            defaultModel: cfg.defaultModel, allowedModels: cfg.allowedModels, route: route,
                            proofAge: cfg.proofAge, key: { try NearKeychain.key() }, body: body,
                            requireSignature: cfg.requireSignature, onChunk: onChunk
                        )
                        let model = ((try? JSONSerialization.jsonObject(with: body) as? [String: Any])?["model"] as? String)
                            ?? cfg.defaultModel
                        await MainActor.run {
                            nearMode.recordVerifiedProof(res.proof, model: model, route: route, generation: cfg.gen)
                        }
                        return res
                    } catch let error as NearStop {
                        if error.kind == .key || (error.kind == .status && [401, 403].contains(error.code)) {
                            await MainActor.run { nearMode.noteKeyRejected(generation: cfg.gen) }
                        }
                        throw error
                    }
                },
                veniceModels: {
                    let (useTor, allTiers, id) = await MainActor.run {
                        (AppSettings.standard.tokenTor, AppSettings.standard.veniceAllTiers, Chat.newIdentity())
                    }
                    let models = try await Venice.models(transport: makeVeniceTransport(useTor, id)).filter {
                        !$0.remapped && !$0.offline && ($0.tier.isVenicePrivate || allTiers)
                    }
                    let items: [[String: Any]] = models.map {
                        [
                            "id": $0.id, "object": "model", "owned_by": "venice-ai", "tier": $0.tier.rawValue,
                            "pricing": ["input": $0.input, "output": $0.output],
                            "capabilities": [
                                "tee": $0.tier == .tee, "tools": $0.capabilities.functionCalling,
                                "reasoning": $0.capabilities.reasoning, "vision": $0.capabilities.vision, "code": $0.capabilities.code,
                            ],
                        ]
                    }
                    let payload: [String: Any] = ["object": "list", "data": items]
                    return try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
                },
                veniceComplete: { body, identity in
                    try await Self.makeVeniceClient(identity: identity, supervisor: supervisor).complete(body: body)
                },
                veniceStream: { body, identity, onHeaders, onChunk in
                    try await Self.makeVeniceClient(identity: identity, supervisor: supervisor).stream(
                        body: body, onHeaders: onHeaders, onChunk: onChunk
                    )
                },
                venicePays: { UserDefaults.standard.string(forKey: AppSettings.Key.venicePays.rawValue).flatMap(VeniceChat.Pays.init) ?? .wallet },
                preferredVeniceModel: {
                    UserDefaults.standard.data(forKey: AppSettings.Key.veniceModel.rawValue).flatMap { try? JSONDecoder().decode(VeniceChoice.self, from: $0) }?.id
                },
                surplusModels: {
                    let (useTor, id) = await MainActor.run { (AppSettings.standard.tokenTor, Chat.newIdentity()) }
                    let models = try await Surplus.models(transport: makeSurplusTransport(useTor, id))
                    let items: [[String: Any]] = models.map { ["id": $0.id, "object": "model", "owned_by": "surplus-intelligence", "pricing": ["input": $0.inputPerMillion, "output": $0.outputPerMillion]] }
                    let payload: [String: Any] = ["object": "list", "data": items]
                    return try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
                },
                surplusComplete: { [weak self] body, identity, reserved in
                    guard let mode = await MainActor.run(body: { self?.surplusMode }) else {
                        throw CloakDoor.Failure(503, "surplus_unavailable", "Surplus Intelligence is unavailable.")
                    }
                    return try await mode.completeForDoor(body: body, identity: identity, reserved: reserved)
                },
                surplusStream: { [weak self] body, identity, reserved, onHeaders, onChunk, onEOF in
                    guard let mode = await MainActor.run(body: { self?.surplusMode }) else {
                        throw CloakDoor.Failure(503, "surplus_unavailable", "Surplus Intelligence is unavailable.")
                    }
                    return try await mode.streamForDoor(
                        body: body, identity: identity, reserved: reserved, onHeaders: onHeaders, onChunk: onChunk, onEOF: onEOF)
                },
                preferredSurplusModel: {
                    UserDefaults.standard.data(forKey: AppSettings.Key.surplusModel.rawValue).flatMap { try? JSONDecoder().decode(SurplusChoice.self, from: $0) }?.id ?? Surplus.defaultModelID
                },
                boundlessModels: { [weak self] network in
                    guard let self else { throw CloakDoor.Failure(503, "boundless_offline", "Open Cloak to connect.") }
                    return try await self.boundless.modelsForDoor(network: network)
                },
                boundlessRequest: { [weak self] request, sink in
                    guard let self else { throw CloakDoor.Failure(503, "boundless_offline", "Open Cloak to connect.") }
                    return try await self.boundless.sendForDoor(request, sink: sink)
                },
                compatModels: { route in try await Self.compatDoorHTTP(route: route, suffix: "/models", method: "GET", body: nil, fromDoor: true) },
                compatComplete: { route, body, _ in try await Self.compatDoorHTTP(route: route, suffix: "/chat/completions", method: "POST", body: body, fromDoor: true) },
                phalaModels: {
                    let (route, preferredID) = await MainActor.run { (resolvePhalaRoute(), AppSettings.standard.compatModel(for: .phala)) }
                    guard let route else { throw CloakDoor.Failure(503, "phala_unavailable", "Start Tor to use Phala, or turn off Tor for cloud providers in Settings.") }
                    let list = try await near.phalaModels(route: route)
                    return try PhalaModel.openAIModelsJSON(for: list.first { $0.id == preferredID }.map { [$0] + list.filter { $0.id != preferredID } } ?? list)
                },
                phalaComplete: { body in
                    let (route, proofAge) = await MainActor.run { (resolvePhalaRoute(), AppSettings.standard.proofFreshness) }
                    guard let route else { throw CloakDoor.Failure(503, "phala_unavailable", "Start Tor to use Phala, or turn off Tor for cloud providers in Settings.") }
                    let ans = try await near.phalaAsk(route: route, proofAge: proofAge, key: { try ProviderKeychain.phala.key() }, body: body)
                    return (ans.reply, PhalaEvidence(proof: ans.proof, receipt: ans.receipt))
                },
                preferredModel: { payment in
                    switch payment {
                    case .zkapi: AppSettings.vModel(in: .standard)
                    case .tempo: UserDefaults.standard.string(forKey: Wallet.modelKey) ?? Wallet.defaultModel
                    case .venice: UserDefaults.standard.data(forKey: AppSettings.Key.veniceModel.rawValue).flatMap { try? JSONDecoder().decode(VeniceChoice.self, from: $0) }?.id
                    }
                },
                forcedModel: { AppSettings.doorModel(in: .standard) },
                spendLedger: spendLedger,
                spendPolicy: { AppSettings.spendPolicy(in: .standard) },
                privacyPolicy: { AppSettings.doorPrivacyPolicy(in: .standard) },
                privacyPolicyForProject: { AppSettings.doorPrivacyPolicy(forProjectID: $0, in: .standard) },
                routeTransportDescription: { route in
                    let d = UserDefaults.standard
                    let nearTor = d.bool(forKey: AppSettings.Key.nearTor.rawValue)
                    let tokenTor = d.object(forKey: AppSettings.Key.tokenTor.rawValue) as? Bool ?? AppSettings.defaultTokenTor
                    let orbioTor = d.bool(forKey: AppSettings.Key.orbioTor.rawValue)
                    let primeTor = d.bool(forKey: AppSettings.Key.primeTor.rawValue)
                    let pearlTor = d.bool(forKey: AppSettings.Key.pearlTor.rawValue)
                    let grayTor = d.bool(forKey: AppSettings.Key.grayViaTor.rawValue)
                    let btLocal = d.string(forKey: AppSettings.Key.blackthornConnectionMode.rawValue) == "localBridge"
                    let btTor = d.bool(forKey: AppSettings.Key.blackthornTor.rawValue)
                    let pearlRes = PearlResidency(rawValue: d.string(forKey: AppSettings.Key.pearlResidency.rawValue) ?? "") ?? .global
                    return switch route {
                    case .local: AppSettings.externalLocalSelection(in: d).map { "Another app on this Mac · \($0.serverName)" } ?? "On this Mac"
                    case .near: "\(nearTor ? "Tor" : "Direct HTTPS") · hardware-attested NEAR enclave · \(Near.encryptionLabel)"
                    case .venice: "\(tokenTor ? "Tor" : "Direct HTTPS") · Venice AI"
                    case .surplus: "\(tokenTor ? "Tor" : "Direct HTTPS") · Surplus Intelligence"
                    case .phala: "\(tokenTor ? "Tor" : "Direct HTTPS") · hardware-checked Phala gateway"
                    case .pearl: "\(pearlTor ? "Tor" : "Direct HTTPS") · Pearl Inference (\(pearlRes.shortBadge))"
                    case .gray:
                        "\(grayTor ? "Tor" : "Direct HTTPS") · MegaETH Gray.ai (Intel TDX gateway)"
                    case .boundlessKey:
                        "\(tokenTor ? "Tor" : "Direct HTTPS") · Boundless API key"
                    case .boundlessX402:
                        "\(tokenTor ? "Tor" : "Direct HTTPS") · Boundless x402 · \(BoundlessRail.selected(in: d).label)"
                    case .tempo: "Tor · Boundless (Tempo USDC.e)\(AppSettings.boundlessAttribution(in: d) ? " · User-Agent: Cloak" : "")"
                    case .zkapi: "Tor · fresh circuit · unlinkable zkAPI"
                    case .orbioIncognito:
                        "\(orbioTor ? "Tor" : "Direct HTTPS") (brokered zero-network worker) · Orbio Incognito attested private text"
                    case .orbioGateway:
                        "\(orbioTor ? "Tor" : "Direct HTTPS") · Orbio Standard Gateway (not Incognito attested)"
                    case .openGradientPrivate:
                        "\(tokenTor ? "Tor" : "Direct HTTPS") · Confidential OHTTP (OpenGradient TEE, local RSA-PSS verified)"
                    case .openGradientVerified:
                        "\(tokenTor ? "Tor" : "Direct HTTPS") · Pinned TLS + Base $OPG x402 (OpenGradient TEE)"
                    case .primeInference:
                        "\(primeTor ? "Tor" : "Direct HTTPS") · \(route.providerName)"
                    case .openRouter, .engy, .deepInfra, .akashMl, .malibu, .chutes:
                        "Direct HTTPS · \(route.providerName)"
                    case .antseed:
                        "Local P2P Buyer (127.0.0.1:8377) · Antseed (Base USDC; serving peer sees plaintext)"
                    case .blackthorn:
                        btLocal
                            ? "Local GPU-CC sealing bridge · Arcium Blackthorn (NVIDIA CC + 3-party MPC, no CPU TEE)"
                            : "\(btTor ? "Tor" : "Direct HTTPS") · Arcium Blackthorn CVM (Intel TDX + Blackwell B300)"
                    }
                },
                boundlessAttribution: { AppSettings.boundlessAttribution(in: .standard) },
                neuralDetector: NeuralPIIManager.shared.detector,
                autoFailoverRoutes: { primary in
                    guard primary.isCloud,
                          !primary.requiresStrictPrivacyBoundary,
                          primary != .pearl,
                          primary != .antseed,
                          primary != .blackthorn,
                          !(primary == .chutes && UserDefaults.standard.bool(forKey: AppSettings.Key.chutesE2EEEnabled.rawValue)) else {
                        return []
                    }
                    var seen: Set<Door.MacRoute> = [primary]
                    var ordered: [Door.MacRoute] = []
                    for route in AppSettings.cloudWaterfallRoutes(in: .standard)
                        where route.isCloud && primary.allowsBackup(route) && seen.insert(route).inserted
                    {
                        ordered.append(route)
                    }
                    if AppSettings.smartAutoFailover(in: .standard) {
                        let preset = UserDefaults.standard.string(forKey: AppSettings.Key.smartPrivatePreset.rawValue)
                            .flatMap { SmartPrivatePreset(rawValue: $0) } ?? .coding
                        let plan = SmartPrivateRouter.plan(
                            preset: preset,
                            availability: .init(
                                nearReady: true,
                                veniceReady: true,
                                surplusReady: true,
                                boundlessReady: true,
                                zkapiReady: true
                            ),
                            profile: AppSettings.effectiveSecurityProfile(in: .standard),
                            health: SmartRouterHealthTracker.shared.snapshot()
                        )
                        for rail in plan.orderedRails {
                            let mapped: Door.MacRoute = switch rail {
                            case .near: .near
                            case .venice: .venice
                            case .surplus: .surplus
                            case .boundless: .tempo
                            case .zkapi: .zkapi
                            }
                            if primary.allowsBackup(mapped) && seen.insert(mapped).inserted {
                                ordered.append(mapped)
                            }
                        }
                    }
                    return ordered
                },
                waterfallPolicy: { AppSettings.waterfallPolicy(in: .standard) },
                onRailOutcome: { route, modelID, succeeded, errorCode, acceptedPaidWork in
                    guard let rail = mapRail(route) else { return }
                    if succeeded { SmartRouterHealthTracker.shared.recordSuccess(for: rail, modelID: modelID) }
                    else if let errorCode {
                        let outcome = SmartPrivateRouter.classifyOutcome(rail: rail, errorCode: errorCode, acceptedPaidWork: acceptedPaidWork)
                        SmartRouterHealthTracker.shared.recordOutcome(for: rail, modelID: modelID, outcome: outcome)
                    }
                },
                contextProvider: { [weak self, tmDataDir = Launch.layout.support.path] appProjectID in
                    let d = UserDefaults.standard
                    let scoped = appProjectID.flatMap { id in AppSettings.projectProfiles(in: d).first { $0.id == id } } ?? AppSettings.activeProjectProfile(in: d)
                    let memoryOn = AppSettings.localUseMemory(in: d)
                    let liveProfile = AppSettings.effectiveSecurityProfile(in: d).rawValue
                    let tokenTor = d.object(forKey: AppSettings.Key.tokenTor.rawValue) as? Bool
                        ?? AppSettings.defaultTokenTor
                    let pearlKeySaved = ProviderKeychain.pearl.hasSync()
                    let mergedTermsRaw = ProjectProfileResolver.mergedPrivateTermsRaw(
                        active: scoped,
                        globalTermsRaw: d.string(forKey: AppSettings.Key.doorPrivateTerms.rawValue) ?? ""
                    )
                    let mergedTerms = PrivacyShieldPolicy.parsePrivateTerms(mergedTermsRaw)
                    return LocalContextSnapshot(
                        approvedFolders: ProjectProfileResolver.effectiveApprovedFolders(active: scoped, globalFolders: AppSettings.localApprovedFolders(in: d)),
                        profile: PortableAIProfileStore.shared.load(), sharedProfileCategories: AppSettings.localSharedProfileCategories(in: d),
                        memoryEnabled: memoryOn, memory: memoryOn ? LocalMemoryStore().load(syncHermes: AppSettings.localSyncHermesMemory(in: d)) : .init(),
                        scopedProject: scoped, ragIndex: .shared,
                        taskmarketDataDir: tmDataDir,
                        taskmarketSecurityProfile: liveProfile,
                        offlineSessionEnforced: d.bool(forKey: AppSettings.Key.offlineSessionEnforced.rawValue),
                        tokenTor: tokenTor,
                        privateTerms: mergedTerms,
                        securityProfile: liveProfile,
                        pearlHasAPIKey: pearlKeySaved,
                        pearlDataDir: tmDataDir,
                        blackthornHasAPIKey: ProviderKeychain.blackthorn.hasSync(),
                        taskmarketTorSocketProvider: { [weak self] in self?.supervisor.torSocket },
                        onTaskmarketProposal: { [weak self] op in
                            guard let opID = op["opId"] as? String else { return }
                            let title = (op["approvalSummary"] as? String) ?? "Taskmarket Approval Needed"
                            let by = (op["proposedBy"] as? String).map { "\($0): " } ?? ""
                            let effect = (op["exactEffect"] as? String) ?? "Review and approve with Touch ID in Cloak."
                            Notifier.shared.post(id: "tm-approval-\(opID)", title: "Taskmarket: \(title)", body: "\(by)\(effect)", taskmarketOpID: opID)
                            NotificationCenter.default.post(name: .cloakTaskmarketProposalQueued, object: opID)
                            Task { @MainActor [weak self] in
                                await self?.madeChat?.phone.pushTaskmarketApproval(opID: opID)
                                await UnifiedAgentProposalsStore.shared.refresh(settings: AppSettings.standard)
                            }
                        },
                        onDomainProposal: { toolName in
                            if toolName.hasPrefix("cloak_bio_")
                                || toolName.hasPrefix("cloak_mol_")
                                || toolName.hasPrefix("cloak_science_")
                                || toolName.hasPrefix("cloak_notebook_") {
                                NotificationCenter.default.post(
                                    name: .cloakScienceDomainUpdated,
                                    object: toolName
                                )
                            }
                            Task { @MainActor in
                                await UnifiedAgentProposalsStore.shared.refresh(settings: AppSettings.standard)
                            }
                        },
                        aztecStatusProvider: { url, asset, amount in
                            AztecWallet.readOnlyAgentActionGraphJSON(
                                inspectUrl: url,
                                fundingAsset: asset,
                                fundingAmountDecimal: amount
                            )
                        })
                },
                remoteMCPPolicy: {
                    let d = UserDefaults.standard
                    return (
                        dataDir: supportPath,
                        securityProfile: AppSettings.effectiveSecurityProfile(in: d).rawValue,
                        offlineEnforced: d.bool(forKey: AppSettings.Key.offlineSessionEnforced.rawValue)
                    )
                },
                taskmarketDataDir: { supportPath },
                paranoidPolicy: { [weak self] in
                    let s = AppSettings.standard
                    let sup = self?.supervisor
                    let torRunning = sup?.phase == .running
                    let localReady = s.externalLocalSelection != nil
                        || (self?.madeChat.map { $0.llamaBlock == nil } ?? (self?.download.state == .installed))
                    let installedLabel: String? = s.externalLocalSelection?.serverName
                        ?? (self?.download.state == .installed ? s.answerModel : nil)
                    return Door.ParanoidDoorPolicy(
                        enabled: s.paranoidModeEnabled,
                        offlineSessionEnforced: s.offlineSessionEnforced,
                        securityProfile: s.effectiveSecurityProfile.rawValue,
                        localModelReady: localReady,
                        installedModelLabel: installedLabel,
                        torReady: torRunning,
                        coverRequired: s.paranoidModeEnabled || s.effectiveSecurityProfile.enforcesTorAndCover || s.cover,
                        coverState: sup?.coverSessionState.rawValue ?? "off",
                        zkapiReady: torRunning,
                        rewriterReady: torRunning,
                        hostRamGb: max(1, UInt64(ProcessInfo.processInfo.physicalMemory / 1_073_741_824))
                    )
                }),
            port: { AppSettings.standard.doorPort })
        instance.onSecretTripwire = { prompt in
            guard AppSettings.standard.doorTripwireHUD,
                  NSApp.activationPolicy() != .prohibited,
                  !NSScreen.screens.isEmpty else { return .block }
            return await PrivacyTripwireHUDController.shared.decide(for: prompt)
        }
        instance.permissionCenter.onRequestPermission = { prompt in
            guard AppSettings.standard.contextAPIPromptOnAccess,
                  NSApp.activationPolicy() != .prohibited,
                  !NSScreen.screens.isEmpty else { return .deny }
            return await PermissionPromptHUDController.shared.decide(for: prompt)
        }
        instance.endBoundlessSession = { [weak self] app in
            if app == nil || app == self?.boundless.taskSession?.scope.appID { self?.boundless.endTask() }
        }
        return instance
    }

    private nonisolated static func mapOrbioFFIError(_ err: CloakFFIError) -> CloakDoor.Failure {
        switch err.code {
        case "capability_unsupported": return CloakDoor.Failure(422, "capability_unsupported", err.message)
        case "orbio_profile_blocked": return CloakDoor.Failure(403, "orbio_profile_blocked", err.message)
        case "orbio_not_connected", "orbio_scope_required", "orbio_refresh_uncertain": return CloakDoor.Failure(401, err.code, err.message)
        case "orbio_budget_rejected": return CloakDoor.Failure(402, "orbio_budget_rejected", err.message)
        case "orbio_tor_not_qualified", "orbio_worker_unavailable", "orbio_trust_policy_outdated", "orbio_broker_blocked":
            return CloakDoor.Failure(503, err.code, err.message)
        default: return CloakDoor.Failure(502, err.code, err.message)
        }
    }

    private nonisolated static func mapOpenGradientFFIError(_ err: CloakFFIError) -> CloakDoor.Failure {
        switch err.code {
        case "security_profile_blocked", "opengradient_disallowed_url": return CloakDoor.Failure(403, err.code, err.message)
        case "opengradient_not_configured", "opengradient_refresh_uncertain": return CloakDoor.Failure(401, err.code, err.message)
        case "budget_limit_exceeded", "opengradient_wallet_missing", "opengradient_payment_error":
            return CloakDoor.Failure(402, err.code, err.message)
        case "opengradient_payment_uncertain": return CloakDoor.Failure(409, err.code, err.message)
        case "opengradient_unsupported_request": return CloakDoor.Failure(422, err.code, err.message)
        case "opengradient_tor_not_qualified", "opengradient_registry_error": return CloakDoor.Failure(503, err.code, err.message)
        default: return CloakDoor.Failure(502, err.code, err.message)
        }
    }

    nonisolated static func compatDoorHTTP(route: Door.MacRoute, suffix: String, method: String, body: Data?, fromDoor: Bool = false) async throws -> Data {
        try await compatDoorHTTPWithEvidence(route: route, suffix: suffix, method: method, body: body, fromDoor: fromDoor).data
    }

    nonisolated static func compatDoorHTTPWithEvidence(
        route: Door.MacRoute,
        suffix: String,
        method: String,
        body: Data?,
        fromDoor: Bool = false,
        onBeforeNetworkSend: (@Sendable () -> Void)? = nil
    ) async throws -> (data: Data, evidenceNote: String?) {
        struct PreflightState: Sendable {
            let dataDir: String
            let securityProfile: SecurityProfile
            let offline: Bool
            let walletTerms: Bool
            let orbioTor: Bool
            let tokenTor: Bool
            let orbioTorProxy: String?
            let tokenTorProxy: String?
            let spendPolicy: SpendPolicy
            let ogSettlement: String
            let ogPaymentPending: Bool
            var profile: String { securityProfile.rawValue }
        }
        let pre = await MainActor.run {
            let s = AppSettings.standard
            let og = (route == .openGradientPrivate || route == .openGradientVerified)
                ? AppDelegate.current?.openGradientMode.status
                : AppDelegate.current?.madeOpenGradientMode?.status
            return PreflightState(
                dataDir: Launch.layout.support.path,
                securityProfile: s.securityProfile,
                offline: s.offlineSessionEnforced,
                walletTerms: s.walletTermsAccepted,
                orbioTor: s.orbioTor,
                tokenTor: s.tokenTor,
                orbioTorProxy: Launch.supervisor.torProxyURL(enabled: s.orbioTor),
                tokenTorProxy: Launch.supervisor.torProxyURL(enabled: s.tokenTor),
                spendPolicy: AppSettings.spendPolicy(in: .standard),
                ogSettlement: og?.settlementMode ?? "private",
                ogPaymentPending: og?.paymentUncertainPending == true
            )
        }
        guard !pre.offline else {
            throw CloakDoor.Failure(403, "offline_session_enforced", "Cloud routes are disabled while Offline Session is enabled.")
        }
        guard pre.securityProfile == .privateCloud else {
            throw CloakDoor.Failure(403, "security_profile_blocked", pre.securityProfile.refusalMessage(for: route.providerName))
        }
        let ffiPolicy = TMFFISpendPolicy(from: pre.spendPolicy)
        if route == .orbioIncognito {
            do {
                if method == "GET" && suffix == "/models" {
                    struct Req: Encodable, Sendable { let dataDir, profile: String; let viaTor: Bool; let torSocksProxy: String? }
                    let models: [OrbioPrivateModelDTO] = try await CloakFFI.invokeDetached("orbio.list_private_models", params: Req(dataDir: pre.dataDir, profile: pre.profile, viaTor: pre.orbioTor, torSocksProxy: pre.orbioTorProxy))
                    let list: [String: Any] = ["object": "list", "data": models.map { m -> [String: Any] in
                        let qualified = m.id.lowercased().hasPrefix("\(m.provider)/") ? m.id : "\(m.provider)/\(m.id)"
                        var item: [String: Any] = ["id": qualified, "name": m.name, "object": "model", "owned_by": "orbio-incognito:\(m.provider)"]
                        if let ctx = m.contextLength { item["context_length"] = ctx }
                        if let inp = m.inputUsdPerMtok, let out = m.outputUsdPerMtok { item["pricing_per_million"] = ["input": inp, "output": out] }
                        return item
                    }]
                    return (try JSONSerialization.data(withJSONObject: list), nil)
                }
                guard let body, let jsonObj = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
                    throw CloakDoor.Failure(400, "invalid_request", "Orbio Incognito requires a valid JSON body.")
                }
                struct ValBodyReq: Encodable, Sendable { let body: AnyCodableValue }
                struct ValBodyRes: Decodable, Sendable { let valid: Bool; let prompt: String; let maxTokens: UInt32? }
                let decodedBody = try JSONDecoder().decode(AnyCodableValue.self, from: body)
                let checked: ValBodyRes = try await CloakFFI.invokeDetached("orbio.validate_incognito_request", params: ValBodyReq(body: decodedBody))
                let rawModel = (jsonObj["model"] as? String) ?? "phala/deepseek/deepseek-v3.2"
                let parts = rawModel.split(separator: "/", maxSplits: 1).map(String.init)
                let (prov, modelID): (String, String) = {
                    if parts.count == 2 && ["phala", "near", "orbio-private"].contains(parts[0]) {
                        return parts[1].contains("/") ? (parts[0], parts[1]) : (parts[0], rawModel)
                    }
                    if rawModel.lowercased().hasPrefix("orbio/") { return ("orbio-private", rawModel) }
                    return ("phala", rawModel)
                }()
                struct InnerReq: Encodable, Sendable { let provider, model, prompt: String; let maxTokens: UInt32?; let viaTor: Bool }
                struct RunReq: Encodable, Sendable { let dataDir, profile: String; let request: InnerReq; let torSocksProxy: String?; let skipInnerSpendLedger: Bool; let spendPolicy: TMFFISpendPolicy }
                let runReq = RunReq(dataDir: pre.dataDir, profile: pre.profile, request: InnerReq(provider: prov, model: modelID, prompt: checked.prompt, maxTokens: checked.maxTokens, viaTor: pre.orbioTor), torSocksProxy: pre.orbioTorProxy, skipInnerSpendLedger: fromDoor, spendPolicy: ffiPolicy)
                let res: OrbioPrivateTextResultDTO = try await CloakFFI.invokeDetached("orbio.run_private_text", params: runReq)
                let qualifiedResModel = res.model.lowercased().hasPrefix("\(res.provider)/") ? res.model : "\(res.provider)/\(res.model)"
                let reply: [String: Any] = [
                    "id": "orbio-incognito-\(res.operationId)", "object": "chat.completion", "created": Int(Date().timeIntervalSince1970),
                    "model": qualifiedResModel,
                    "choices": [["index": 0, "message": ["role": "assistant", "content": res.text], "finish_reason": "stop"]],
                    "usage": ["prompt_tokens": res.receipt.promptTokens ?? 0, "completion_tokens": res.receipt.completionTokens ?? 0, "total_tokens": (res.receipt.promptTokens ?? 0) + (res.receipt.completionTokens ?? 0)],
                ]
                return (try JSONSerialization.data(withJSONObject: reply), nil)
            } catch let ffiErr as CloakFFIError {
                throw Self.mapOrbioFFIError(ffiErr)
            }
        }
        if route == .orbioGateway {
            do {
                struct Req: Encodable, Sendable { let dataDir, profile, method, suffix: String; let bodyBase64: String?; let viaTor: Bool; let torSocksProxy: String? }
                struct Res: Decodable, Sendable { let bodyBase64: String }
                let res: Res = try await CloakFFI.invokeDetached(
                    "orbio.gateway_http",
                    params: Req(dataDir: pre.dataDir, profile: pre.profile, method: method, suffix: suffix, bodyBase64: body?.base64EncodedString(), viaTor: pre.orbioTor, torSocksProxy: pre.orbioTorProxy)
                )
                guard let decoded = Data(base64Encoded: res.bodyBase64) else {
                    throw CloakDoor.Failure(502, "orbio_gateway_invalid_encoding", "Orbio Gateway returned invalid response encoding.")
                }
                return (decoded, nil)
            } catch let ffiErr as CloakFFIError {
                throw Self.mapOrbioFFIError(ffiErr)
            }
        }
        if route == .openGradientPrivate || route == .openGradientVerified {
            do {
                if suffix == "/models" {
                    struct Req: Encodable, Sendable { let dataDir: String }
                    let models: [OpenGradientModelInfoDTO] = try await CloakFFI.invokeDetached("opengradient.list_models", params: Req(dataDir: pre.dataDir))
                    let list: [String: Any] = ["object": "list", "data": models.map { m -> [String: Any] in
                        ["id": m.id, "name": m.name, "object": "model", "owned_by": "opengradient:\(m.upstreamProvider)", "context_length": m.contextLength, "supports_tools": m.supportsTools]
                    }]
                    return (try JSONSerialization.data(withJSONObject: list), nil)
                }
                guard let body, let decoded = try? JSONSerialization.jsonObject(with: body) else {
                    throw CloakDoor.Failure(400, "invalid_request", "OpenGradient request body must be JSON.")
                }
                let policyObj = try JSONSerialization.jsonObject(with: JSONEncoder().encode(ffiPolicy))
                var payload: [String: Any] = [
                    "dataDir": pre.dataDir,
                    "profile": pre.profile,
                    "viaTor": pre.tokenTor,
                    "skipInnerSpendLedger": fromDoor,
                    "spendPolicy": policyObj,
                    "body": decoded,
                ]
                if let torProxy = pre.tokenTorProxy { payload["torSocksProxy"] = torProxy }
                let op: String
                if route == .openGradientVerified {
                    guard pre.walletTerms else { throw CloakDoor.Failure(403, "wallet_terms_required", "Accept Beta Wallet Terms in Settings → Cloud before spending Base $OPG via x402.") }
                    if pre.spendPolicy.enabled && !pre.spendPolicy.allowedNetworks.contains(.base) {
                        throw CloakDoor.Failure(403, "network_not_allowed", "Blocked by Cloak Spend Guardrails: Base is disabled in Allowed networks.")
                    }
                    if pre.ogPaymentPending { throw CloakDoor.Failure(402, "opengradient_payment_pending", "An earlier OpenGradient Base $OPG payment is still pending confirmation.") }
                    guard let addr = try await OpenGradientWalletKeychain.address(), var keyBytes = try? OpenGradientWalletKeychain.key() else {
                        throw CloakDoor.Failure(402, "opengradient_wallet_missing", "Create an isolated OpenGradient Base wallet in Cloud AI → OpenGradient first.")
                    }
                    defer { Places.zeroize(&keyBytes) }
                    payload["walletAddress"] = addr
                    payload["privateKeyHex"] = keyBytes.cloakHexString
                    payload["settlementMode"] = pre.ogSettlement
                    op = "opengradient.run_verified_chat"
                } else {
                    op = "opengradient.run_private_chat"
                }
                let rawParams = String(decoding: try JSONSerialization.data(withJSONObject: payload), as: UTF8.self)
                let resData = try await Task.detached(priority: .userInitiated) {
                    try CloakFFI.invokeRawJSONData(op, rawParamsJSON: rawParams)
                }.value
                if let root = try? JSONSerialization.jsonObject(with: resData) as? [String: Any], let inner = root["body"] {
                    return (try JSONSerialization.data(withJSONObject: inner), nil)
                }
                return (resData, nil)
            } catch let ffiErr as CloakFFIError {
                throw Self.mapOpenGradientFFIError(ffiErr)
            }
        }
        let prepared = try await Self.prepareCompatURLRequest(
            route: route,
            suffix: suffix,
            method: method,
            body: body,
            accept: "application/json",
            securityProfileRaw: pre.profile
        )
        defer { if prepared.ownsSession { prepared.session.finishTasksAndInvalidate() } }
        onBeforeNetworkSend?()
        let (data, resp): (Data, URLResponse)
        do {
            (data, resp) = try await prepared.session.data(for: prepared.request)
        } catch let err as URLError {
            if err.code == .cancelled { throw CancellationError() }
            throw Self.mapCompatURLError(err, route: route)
        }
        let code = (resp as? HTTPURLResponse)?.statusCode ?? 502
        if (300...399).contains(code) {
            throw CloakDoor.Failure(
                502,
                route == .pearl ? "pearl_redirect_refused" : "redirect_refused",
                "\(route.providerName) returned an HTTP \(code) redirect, which Cloak blocks automatically."
            )
        }
        return try await Self.postprocessCompatResponse(
            prepared: prepared,
            status: code,
            isModels: suffix == "/models",
            data: data,
            headers: Self.lowercaseHeaders(from: resp)
        )
    }

    /// Streams an OpenAI-compatible SSE response over the exact same SecurityProfile, Offline Session,
    /// Residency allowlist, Tor fail-closed proxy, Keychain auth, and no-redirect enforcement as `compatDoorHTTP`.
    nonisolated static func compatDoorStream(
        route: Door.MacRoute,
        suffix: String,
        body: Data,
        onBeforeNetworkSend: (@Sendable () -> Void)? = nil,
        onLine: @Sendable (String) async -> Void
    ) async throws {
        let pre = await MainActor.run {
            let s = AppSettings.standard
            return (profile: s.securityProfile, offline: s.offlineSessionEnforced)
        }
        guard !pre.offline else {
            throw CompatStreamFailure(failure: CloakDoor.Failure(403, "offline_session_enforced", "Cloud routes are disabled while Offline Session is enabled."), retryAfterSecs: nil)
        }
        guard pre.profile == .privateCloud else {
            throw CompatStreamFailure(failure: CloakDoor.Failure(403, "security_profile_blocked", pre.profile.refusalMessage(for: route.providerName)), retryAfterSecs: nil)
        }
        let prepared: PreparedCompatURLRequest
        do {
            prepared = try await Self.prepareCompatURLRequest(
                route: route,
                suffix: suffix,
                method: "POST",
                body: body,
                accept: "text/event-stream",
                securityProfileRaw: pre.profile.rawValue
            )
        } catch let f as CloakDoor.Failure {
            throw CompatStreamFailure(failure: f, retryAfterSecs: nil)
        }
        defer { if prepared.ownsSession { prepared.session.invalidateAndCancel() } }
        onBeforeNetworkSend?()
        let (bytes, resp): (URLSession.AsyncBytes, URLResponse)
        do {
            (bytes, resp) = try await prepared.session.bytes(for: prepared.request)
        } catch let err as URLError {
            if err.code == .cancelled { throw CancellationError() }
            throw CompatStreamFailure(failure: Self.mapCompatURLError(err, route: route), retryAfterSecs: nil)
        }
        let code = (resp as? HTTPURLResponse)?.statusCode ?? 502
        if (300...399).contains(code) {
            throw CompatStreamFailure(
                failure: CloakDoor.Failure(
                    502,
                    route == .pearl ? "pearl_redirect_refused" : "redirect_refused",
                    "\(route.providerName) returned an HTTP \(code) redirect, which Cloak blocks automatically."
                ),
                retryAfterSecs: nil
            )
        }
        let respHeaders = Self.lowercaseHeaders(from: resp)
        if !(200...299).contains(code) {
            var errBytes = Data()
            errBytes.reserveCapacity(1024)
            for try await b in bytes {
                errBytes.append(b)
                if errBytes.count >= 65_536 { break }
            }
            let retryAfter = PearlRetryPolicy.parseRetryAfterSeconds(respHeaders["retry-after"])
            do {
                _ = try await Self.postprocessCompatResponse(
                    prepared: prepared,
                    status: code,
                    isModels: false,
                    data: errBytes,
                    headers: respHeaders
                )
                throw CompatStreamFailure(failure: CloakDoor.Failure(code, route == .pearl ? "pearl_upstream_error" : "provider_upstream_error", "\(route.providerName) returned HTTP \(code)."), retryAfterSecs: retryAfter)
            } catch let f as CloakDoor.Failure {
                throw CompatStreamFailure(failure: f, retryAfterSecs: retryAfter)
            }
        }
        let maxLineBytes = 4 * 1024 * 1024
        if respHeaders["content-type"]?.lowercased().contains("application/json") == true {
            var jsonBytes = Data()
            for try await b in bytes {
                try Task.checkCancellation()
                jsonBytes.append(b)
                if jsonBytes.count > maxLineBytes {
                    throw CompatStreamFailure(failure: CloakDoor.Failure(502, route == .pearl ? "pearl_stream_line_too_large" : "compat_stream_line_too_large", "\(route.providerName) JSON response exceeded 4 MiB limit."), retryAfterSecs: nil)
                }
            }
            if !jsonBytes.isEmpty {
                await onLine(String(decoding: jsonBytes, as: UTF8.self))
            }
            return
        }
        var lineBuf = Data()
        lineBuf.reserveCapacity(1024)
        for try await b in bytes {
            if b == 0x0A {
                try Task.checkCancellation()
                if !lineBuf.isEmpty {
                    await onLine(String(decoding: lineBuf, as: UTF8.self))
                    lineBuf.removeAll(keepingCapacity: true)
                }
                continue
            }
            lineBuf.append(b)
            if lineBuf.count > maxLineBytes {
                throw CompatStreamFailure(failure: CloakDoor.Failure(502, route == .pearl ? "pearl_stream_line_too_large" : "compat_stream_line_too_large", "\(route.providerName) SSE frame exceeded 4 MiB line limit."), retryAfterSecs: nil)
            }
            if (lineBuf.count & 0x0FFF) == 0 { try Task.checkCancellation() }
        }
        try Task.checkCancellation()
        if !lineBuf.isEmpty {
            await onLine(String(decoding: lineBuf, as: UTF8.self))
        }
    }

    private nonisolated static func prepareCompatURLRequest(
        route: Door.MacRoute,
        suffix: String,
        method: String,
        body: Data?,
        accept: String,
        securityProfileRaw: String
    ) async throws -> PreparedCompatURLRequest {
        let spec: (doorRoute: String, kc: ProviderKeychain?)? = switch route {
        case .pearl: ("pearl", .pearl)
        case .blackthorn: ("blackthorn", .blackthorn)
        case .gray: ("gray", .gray)
        case .antseed: ("antseed", nil)
        case .primeInference: ("primeInference", .prime); case .openRouter: ("openRouter", .openrouter); case .engy: ("engy", .engy)
        case .boundlessKey: ("boundlessKey", .boundless)
        case .deepInfra: ("deepInfra", .deepinfra); case .akashMl: ("akashMl", .akashml); case .malibu: ("malibu", .malibu); case .chutes: ("chutes", .chutes); default: nil
        }
        guard let spec else { throw CloakDoor.Failure(400, "unsupported_route", "Unsupported compat route \(route.rawValue).") }
        let effectiveProfile = await MainActor.run { AppSettings.standard.effectiveSecurityProfile }
        guard effectiveProfile.allowsTokenInference else {
            throw CloakDoor.Failure(403, route == .pearl ? "pearl_profile_blocked" : "profile_blocked", effectiveProfile.refusalMessage(for: route.providerName))
        }
        struct CompatCfg: Sendable {
            let primeTeamId: String?
            let pearlResidency: String?
            let pearlCustomBaseUrl: String?
            let tokenTor: Bool
            let primeTor: Bool
            let primeShowGatewayModels: Bool
            let openrouterRequireZdr: Bool
            let openrouterAttribution: Bool
            let malibuAttribution: Bool
            let engyRequireZdr: Bool
            let engyRequestToploc: Bool
            let chutesE2eeEnabled: Bool
            let pearlTor: Bool
            let blackthornConnectionMode: String
            let blackthornPort: Int
            let blackthornTor: Bool
            let grayRoutingMode: String
            let grayTrustedHosts: Bool
            let grayExcludeRelayChanges: Bool
            let grayViaTor: Bool
            let grayPinRef: String?
            let openrouterAllowedHosts: [String]
            let engyAllowedRegions: [String]
            let torSocket: String?
            var dict: [String: Any] {
                [
                    "primeTeamId": primeTeamId ?? NSNull(),
                    "primeShowGatewayModels": primeShowGatewayModels,
                    "openrouterRequireZdr": openrouterRequireZdr,
                    "openrouterAllowedHosts": openrouterAllowedHosts,
                    "openrouterAttribution": openrouterAttribution,
                    "malibuAttribution": malibuAttribution,
                    "engyRequireZdr": engyRequireZdr,
                    "engyAllowedRegions": engyAllowedRegions,
                    "engyRequestToploc": engyRequestToploc,
                    "chutesE2eeEnabled": chutesE2eeEnabled,
                    "pearlResidency": pearlResidency ?? PearlResidency.global.rawValue,
                    "pearlCustomBaseUrl": pearlCustomBaseUrl ?? NSNull(),
                    "pearlTor": pearlTor,
                    "blackthornConnectionMode": blackthornConnectionMode,
                    "blackthornPort": blackthornPort,
                    "blackthornTor": blackthornTor,
                    "grayRoutingMode": grayRoutingMode,
                    "grayTrustedHosts": grayTrustedHosts,
                    "grayExcludeRelayChanges": grayExcludeRelayChanges,
                    "grayViaTor": grayViaTor,
                    "grayPinRef": grayPinRef ?? NSNull(),
                ]
            }
        }
        let compatState = await MainActor.run {
            let s = AppSettings.standard
            let team = s.primeTeamID.trimmingCharacters(in: .whitespacesAndNewlines)
            let customPearl = s.pearlCustomBaseURL.trimmingCharacters(in: .whitespacesAndNewlines)
            return CompatCfg(
                primeTeamId: team.isEmpty ? nil : team,
                pearlResidency: s.pearlResidency,
                pearlCustomBaseUrl: customPearl.isEmpty ? nil : customPearl,
                tokenTor: s.tokenTor,
                primeTor: s.primeTor, primeShowGatewayModels: s.primeShowGatewayModels,
                openrouterRequireZdr: s.openrouterRequireZDR, openrouterAttribution: s.openrouterAttribution,
                malibuAttribution: s.malibuAttribution,
                engyRequireZdr: s.engyRequireZDR, engyRequestToploc: s.engyRequestTOPLOC,
                chutesE2eeEnabled: s.chutesE2EEEnabled,
                pearlTor: s.pearlTor,
                blackthornConnectionMode: s.blackthornConnectionMode,
                blackthornPort: s.blackthornPort,
                blackthornTor: s.blackthornTor,
                grayRoutingMode: s.grayRoutingMode,
                grayTrustedHosts: s.grayTrustedHosts,
                grayExcludeRelayChanges: s.grayExcludeRelayChanges,
                grayViaTor: s.grayViaTor,
                grayPinRef: s.grayPinRef.isEmpty ? nil : s.grayPinRef,
                openrouterAllowedHosts: s.openrouterAllowedHosts,
                engyAllowedRegions: s.engyAllowedRegions,
                torSocket: Launch.supervisor.torSocket
            )
        }
        let cfg = compatState.dict
        let blackthornDirectCvm = route == .blackthorn && compatState.blackthornConnectionMode != "localBridge"
        let useTor = (route == .boundlessKey && compatState.tokenTor)
            || (route == .primeInference && compatState.primeTor)
            || (route == .pearl && compatState.pearlTor)
            || (route == .gray && compatState.grayViaTor)
            || (blackthornDirectCvm && compatState.blackthornTor)
        let session: URLSession
        if useTor {
            guard let sock = compatState.torSocket, !sock.isEmpty else {
                let code = route == .pearl ? "pearl_tor_required" : "tor_required"
                throw CloakDoor.Failure(503, code, "\(route.providerName) Tor routing is enabled, but Tor is not running. Start Tor or disable Tor routing.")
            }
            let config = URLSessionConfiguration.ephemeral
            config.timeoutIntervalForRequest = 60
            config.timeoutIntervalForResource = 180
            var proxy = ProxyConfiguration(socksv5Proxy: .unix(path: sock))
            proxy.allowFailover = false
            proxy.applyCredential(username: UUID().uuidString, password: "cloak")
            config.proxyConfigurations = [proxy]
            session = URLSession(configuration: config, delegate: CloakNoRedirectDelegate.shared, delegateQueue: nil)
        } else {
            session = Self.directCompatSession
        }
        var prepParams = cfg
        prepParams["route"] = spec.doorRoute
        prepParams["suffix"] = suffix
        prepParams["method"] = method
        prepParams["securityProfile"] = securityProfileRaw
        if let body, let parsed = try? JSONSerialization.jsonObject(with: body) { prepParams["body"] = parsed }
        let prepJSON = String(decoding: try JSONSerialization.data(withJSONObject: prepParams), as: UTF8.self)
        let prepRes: [String: Any]
        do {
            let out = try await Task.detached(priority: .userInitiated) {
                try CloakFFI.invokeRawJSONData("providers.compat_prepare_request", rawParamsJSON: prepJSON)
            }.value
            guard let obj = try JSONSerialization.jsonObject(with: out) as? [String: Any] else {
                if useTor { session.invalidateAndCancel() }
                throw CloakDoor.Failure(502, "invalid_prepared_request", "Invalid prepared compat request.")
            }
            prepRes = obj
        } catch let err as CloakFFIError {
            if useTor { session.invalidateAndCancel() }
            let status: Int = switch err.code {
            case "chutes_e2ee_not_configured": 501
            case "disallowed_url", "pearl_residency_mismatch", "pearl_profile_blocked": 403
            default: 400
            }
            throw CloakDoor.Failure(status, err.code, err.message)
        }
        guard let urlStr = prepRes["url"] as? String, let url = URL(string: urlStr) else {
            if useTor { session.invalidateAndCancel() }
            throw CloakDoor.Failure(403, route == .pearl ? "pearl_residency_mismatch" : "disallowed_url", "Origin not in compiled allowlist.")
        }
        let preparedBody: Data? = (prepRes["body"].flatMap { $0 is NSNull ? nil : try? JSONSerialization.data(withJSONObject: $0) }) ?? body
        var req = URLRequest(url: url); req.httpMethod = method; req.httpBody = preparedBody; req.setValue(accept, forHTTPHeaderField: "Accept")
        if preparedBody != nil { req.setValue("application/json", forHTTPHeaderField: "Content-Type") }
        for (k, v) in (prepRes["headers"] as? [String: String]) ?? [:] { req.setValue(v, forHTTPHeaderField: k) }
        let requiresKey = route != .antseed
            && (route != .blackthorn || blackthornDirectCvm)
            && (method == "POST" || route == .pearl || route == .boundlessKey)
        if let kc = spec.kc {
            do {
                let key = try kc.key().trimmingCharacters(in: .whitespacesAndNewlines)
                if !key.isEmpty {
                    req.setValue("Bearer \(key)", forHTTPHeaderField: "Authorization")
                } else if requiresKey {
                    if useTor { session.invalidateAndCancel() }
                    throw CloakDoor.Failure(401, route == .pearl ? "pearl_not_configured" : "provider_not_configured", "Save a \(route.providerName) API key in Settings → Cloud first.")
                }
            } catch let err as Keychain.Failure {
                if err.status == errSecItemNotFound {
                    if requiresKey {
                        if useTor { session.invalidateAndCancel() }
                        let code = route == .pearl ? "pearl_not_configured" : "provider_not_configured"
                        throw CloakDoor.Failure(401, code, "Save a \(route.providerName) API key in Settings → Cloud first.")
                    }
                } else {
                    if useTor { session.invalidateAndCancel() }
                    let msg = "Could not read \(route.providerName) API key from macOS Keychain (\(err.description))."
                    throw CloakDoor.Failure(401, "keychain_error", msg)
                }
            }
        }
        return PreparedCompatURLRequest(
            session: session,
            ownsSession: useTor,
            request: req,
            doorRoute: spec.doorRoute,
            cfg: cfg,
            securityProfileRaw: securityProfileRaw
        )
    }

    private nonisolated static func mapCompatURLError(_ err: URLError, route: Door.MacRoute) -> CloakDoor.Failure {
        let connectErr = [.notConnectedToInternet, .cannotFindHost, .cannotConnectToHost, .dnsLookupFailed].contains(err.code)
        return CloakDoor.Failure(
            connectErr ? 503 : 504,
            connectErr ? (route == .antseed ? "antseed_buyer_unavailable" : "provider_connect_failed") : "provider_timed_out",
            connectErr
                ? (route == .antseed
                    ? "Couldn't reach the local Antseed buyer (127.0.0.1:8377). Start the buyer in Work → Antseed → Use first."
                    : "Couldn't reach \(route.providerName). Check your connection and try again.")
                : "\(route.providerName) timed out or dropped the connection before answering."
        )
    }

    private nonisolated static func lowercaseHeaders(from resp: URLResponse?) -> [String: String] {
        ((resp as? HTTPURLResponse)?.allHeaderFields ?? [:]).reduce(into: [:]) { acc, kv in
            acc[String(describing: kv.key).lowercased()] = String(describing: kv.value)
        }
    }

    private nonisolated static func postprocessCompatResponse(
        prepared: PreparedCompatURLRequest,
        status: Int,
        isModels: Bool,
        data: Data,
        headers: [String: String]
    ) async throws -> (data: Data, evidenceNote: String?) {
        var postParams = prepared.cfg
        postParams["route"] = prepared.doorRoute
        postParams["status"] = status
        postParams["isModels"] = isModels
        postParams["bodyBase64"] = data.base64EncodedString()
        postParams["headers"] = headers
        postParams["securityProfile"] = prepared.securityProfileRaw
        let postJSON = String(decoding: try JSONSerialization.data(withJSONObject: postParams), as: UTF8.self)
        do {
            struct PostRes: Decodable, Sendable { let bodyBase64: String }
            let out = try await Task.detached(priority: .userInitiated) {
                try CloakFFI.invokeRawJSONData("providers.compat_postprocess", rawParamsJSON: postJSON)
            }.value
            let decoded = try JSONDecoder().decode(PostRes.self, from: out)
            let evidenceNote = CloudRequestInspector.parseCompatEvidenceNote(from: out)
            return (Data(base64Encoded: decoded.bodyBase64) ?? data, evidenceNote)
        } catch let err as CloakFFIError {
            throw CloakDoor.Failure(status, err.code, err.message)
        }
    }

    private nonisolated static let directCompatSession: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.httpCookieStorage = nil
        config.httpShouldSetCookies = false
        config.timeoutIntervalForRequest = 60
        config.timeoutIntervalForResource = 180
        return URLSession(configuration: config, delegate: CloakNoRedirectDelegate.shared, delegateQueue: nil)
    }()

    nonisolated static func cancelDirectCompatTasks() {
        directCompatSession.getAllTasks { tasks in
            for task in tasks {
                task.cancel()
            }
        }
    }
}

extension Notification.Name {
    static let cloakEmergencyLockdown = Notification.Name("sh.regents.cloak.emergencyLockdown")
}

struct CompatStreamFailure: Error, Sendable {
    let failure: CloakDoor.Failure
    let retryAfterSecs: Int?
}

fileprivate struct PreparedCompatURLRequest: @unchecked Sendable {
    let session: URLSession
    let ownsSession: Bool
    let request: URLRequest
    let doorRoute: String
    let cfg: [String: Any]
    let securityProfileRaw: String
}
