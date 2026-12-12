import AppKit
import CloakAntseed
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakDoor
import CloakFFI
import CloakSupervisor
import CoreGraphics
import IOKit.ps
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
                if AppSettings.standard.securityProfile != .localOnly { Launch.supervisor.runtimePacks.startDownload(.vmlx) }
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
    var chatSentCloudReceipts: [SentCloudReceipt] { madeChat.map { Array($0.sentCloudReceipts.values) } ?? [] }

    var conversations: Chat {
        if let madeChat { return madeChat }
        let chat = Chat(
            supervisor: supervisor, settings: .standard, folder: Launch.layout.conversations, wallet: Launch.layout.wallet,
            queue: Launch.payQueue, door: door, nearMode: nearMode, phalaMode: phalaMode, downloads: downloads, adapterDownloads: adapterDownloads)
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
            if self.mainSelection.sphere == .privateFunds && AppSettings.standard.anonFundsTermsAccepted {
                ShieldedWallet.shared.setPaneVisible(true)
            }
            #if DARKBLOOM
            if self.mainSelection.sphere == .localWork && self.mainSelection.localWorkTab == .darkbloom {
                self.madeDarkbloomMode?.open()
            }
            #endif
        }
        window.onWillClose = { [weak self] in
            guard let self else { return }
            if !self.popoutChat.isVisible { self.madeChat?.voice.stopAll() }
            ShieldedWallet.shared.setPaneVisible(false)
            ZcashWallet.shared.lock()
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
            allowsCloud: { AppSettings.standard.securityProfile.allowsCloudIntegrations },
            allowsServing: { AppSettings.standard.securityProfile.allowsNetworkServing },
            localModels: {
                await LocalServerDiscovery.discover().filter { $0.server != .darkbloomLocal }.map {
                    AntseedLocalModel(server: $0.server.rawValue, baseURL: $0.baseURL.absoluteString, model: $0.modelID)
                }
            },
            openURL: { NSWorkspace.shared.open($0) },
            loadProcesses: { UserDefaults.standard.data(forKey: key).flatMap { try? JSONDecoder().decode([String: AntseedProcess].self, from: $0) } ?? [:] },
            saveProcesses: { UserDefaults.standard.set(try? JSONEncoder().encode($0), forKey: key) }
        ), colonyDefaults: .standard)
        madeAntseedMode = mode
        return mode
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
                guard await MainActor.run(body: { AppSettings.standard.securityProfile.allowsNetworkServing }) else { return nil }
                return await Darkbloom.fetchPricing()
            },
            openURL: { NSWorkspace.shared.open($0) },
            qosPolicy: { AppSettings.servingQoSPolicy(in: .standard) },
            hostCondition: { AppDelegate.liveServingHostCondition() }
        ))
        madeDarkbloomMode = mode
        darkbloomQoSMonitor.start(mode: mode, settings: settings)
        return mode
    }

    private nonisolated static func liveServingHostCondition() -> ServingHostCondition {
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

    func showDarkbloom() {
        mainSelection.localWorkTab = .darkbloom
        showMain(sphere: .localWork)
        darkbloomMode.open()
        publishWidgetSnapshot()
    }
    #endif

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
    lazy var orbioMode = OrbioMode()
    lazy var updates = Updates()
    lazy var openGradientMode = OpenGradientMode()
    let spendLedger = SpendLedger(file: Launch.layout.wallet.appending(path: "spend-receipts.json"))
    lazy var door: Door = makeDoor()
    var doorTurn: Task<Void, Never>?
    var server: ControlServer?
    let logger = Logger(subsystem: "sh.regents.cloak.app", category: "app")

    func unloadLocalModels() { supervisor.unloadLocalModels() }

    private func makeDoor() -> Door {
        let supervisor = Launch.supervisor, conversations = Launch.layout.conversations, manifest = Launch.manifest, near = self.near, nearMode = self.nearMode
        let makeExchange: @Sendable (Bool) -> Exchange = { useTor in
            { req, keep in useTor ? try await supervisor.exchange(request: req, keep: keep) : try await supervisor.exchangeDirect(request: req, keep: keep) }
        }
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

        let localComplete: @Sendable (Data) async throws -> Data = { body in
            if let ext = AppSettings.externalLocalSelection(in: .standard) {
                return try await LocalServerDiscovery.complete(baseURL: ext.baseURL, modelID: ext.modelID, body: body)
            }
            let requestedModel = (try? JSONSerialization.jsonObject(with: body) as? [String: Any])?["model"] as? String
            let chatModels: [Manifest.Model] = manifest.answerModels.filter { $0.name != manifest.model }
            let chosenName = UserDefaults.standard.string(forKey: AppSettings.Key.answerModel.rawValue)
            let requestedMatch = requestedModel.flatMap { id in chatModels.first { $0.name == id } }
            let chosenMatch = chosenName.flatMap { id in chatModels.first { $0.name == id } }
            let acceleratedMatch = chatModels.last { $0.engine == .vmlx || $0.engine == .nano }
            let resolvedModel = requestedMatch ?? chosenMatch ?? acceleratedMatch ?? chatModels.last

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
                let token = await { @MainActor in await AppDelegate.current?.madeDarkbloomMode?.key() }()
                let response = try await LocalServerDiscovery.complete(baseURL: endpoint, modelID: darkbloomModelID, body: body, bearerToken: token)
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
            let (_, messages, toolsJSON) = LocalOpenAIRequest.parse(from: body, supportsVision: supportsVision, supportsTools: model.engine == .vmlx || model.engine == .nano)
            let lora = UserDefaults.standard.bool(forKey: AppSettings.Key.unfilteredLocal.rawValue) ? model.unfilteredLora : nil
            let reply = try await supervisor.answer(messages, with: model, lora: lora, reasoningEffort: AppSettings.localReasoningEffort(in: .standard), toolsJSON: toolsJSON)
            var responseMessage: [String: Any] = ["role": "assistant", "content": reply.text]
            if let thinking = reply.thinking, !thinking.isEmpty { responseMessage["reasoning_content"] = thinking }
            if !reply.toolCalls.isEmpty {
                responseMessage["tool_calls"] = reply.toolCalls.map { ["id": $0.id, "type": "function", "function": ["name": $0.name, "arguments": $0.argumentsJSON]] as [String: Any] }
            }
            let payload: [String: Any] = [
                "id": "chatcmpl-\(UUID().uuidString.prefix(12).lowercased())", "object": "chat.completion",
                "created": Int(Date.now.timeIntervalSince1970), "model": model.name,
                "choices": [["index": 0, "message": responseMessage, "finish_reason": reply.finishReason]],
            ]
            return try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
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
            let chatModels = manifest.answerModels.filter { $0.name != manifest.model }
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
                        for: conversations, alsoSealed: [Launch.layout.wallet.appending(path: "deposit"), Launch.layout.agents],
                        find: Keychain.find, make: Keychain.make)
                },
                macPayment: { AppSettings.doorPayment(in: .standard).payment },
                macRoute: { AppSettings.doorPayment(in: .standard).macRoute },
                routeAllowed: { AppSettings.doorRouteRefusal(for: $0, in: .standard) },
                localModels: localModels,
                localComplete: localComplete,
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
                nearComplete: { body in
                    let (route, proofAge, defaultModel, allowedModels, requireSignature) = await MainActor.run {
                        let s = AppSettings.standard
                        return (resolveNearRoute(), s.proofFreshness, s.nearModel, nearMode.allowedModelIDs, s.nearRequireSignature)
                    }
                    guard let route else {
                        throw LocalServerDiscovery.DiscoveryError.unreachable("Start Cloak to route NEAR AI through Tor, or turn off Tor for NEAR in Settings.")
                    }
                    do throws(NearStop) {
                        let data = try await near.complete(defaultModel: defaultModel, allowedModels: allowedModels, route: route, proofAge: proofAge, key: { try NearKeychain.key() }, body: body, requireSignature: requireSignature)
                        await MainActor.run { nearMode.noteKeyVerified() }
                        return data
                    } catch {
                        if error.kind == .key { await MainActor.run { nearMode.noteKeyRejected() } }
                        throw error
                    }
                },
                veniceModels: {
                    let (useTor, allTiers, id) = await MainActor.run { (AppSettings.standard.tokenTor, AppSettings.standard.veniceAllTiers, Chat.newIdentity()) }
                    let models = try await Venice.models(transport: makeVeniceTransport(useTor, id)).filter { !$0.remapped && !$0.offline && ($0.tier.isVenicePrivate || allTiers) }
                    let items: [[String: Any]] = models.map { ["id": $0.id, "object": "model", "owned_by": "venice-ai", "pricing": ["input": $0.input, "output": $0.output]] }
                    let payload: [String: Any] = ["object": "list", "data": items]
                    return try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
                },
                veniceComplete: { body, identity in
                    let (useTor, pays) = await MainActor.run { (AppSettings.standard.tokenTor, AppSettings.standard.venicePays) }
                    let auth: VeniceAuth
                    switch pays {
                    case .key: auth = .key(try ProviderKeychain.venice.key())
                    case .wallet:
                        guard let address = try await VeniceWalletKeychain.address() else {
                            throw LocalServerDiscovery.DiscoveryError.unreachable("Create and fund your Venice Base USDC wallet in Funds first.")
                        }
                        auth = .wallet(Remote.veniceSigner(address: address, key: { try VeniceWalletKeychain.key() }, exchange: makeExchange(useTor)))
                    }
                    return try await Venice(auth: auth, transport: makeVeniceTransport(useTor, identity)).complete(body: body)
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
                surplusComplete: { body, identity in
                    if let mode = await MainActor.run(body: { self.madeChat?.surplusMode }) {
                        return try await mode.completeForDoor(body: body, identity: identity)
                    }
                    let (useTor, pays, privacyLevel, requireZDR, trustedOnly, objective, capMicro, spendPolicy, preferExactUsage, existingGuard) = await MainActor.run {
                        let s = AppSettings.standard, policy = AppSettings.spendPolicy(in: .standard)
                        let cap = SurplusMode.effectiveTurnCapMicroUSD(surplusMaxTurnMicroUSD: s.surplusMaxTurnMicroUSD, spendPolicy: policy)
                        return (s.tokenTor, s.surplusPays, s.surplusPrivacyLevel, s.surplusRequireZDR, s.surplusTrustedOnly, s.surplusRouteObjective, cap, policy, s.surplusPreferExactUsage, s.surplusUncertainPayment)
                    }
                    let exchange = makeExchange(useTor), transport = makeSurplusTransport(useTor, identity)
                    let auth: SurplusAuth; var allowanceMicro: UInt64 = 0; var walletAddress: String?; var beforeFunds: Amount?
                    switch pays {
                    case .key:
                        guard let key = try? ProviderKeychain.surplus.key(), !key.isEmpty else { throw SurplusStop(.badKey, sent: false, "Surplus API key not saved in Keychain") }
                        auth = .key(key)
                    case .wallet:
                        if let existingGuard, existingGuard.expiresAt > .now { throw SurplusStop(.uncertainPaymentPending, sent: false, "earlier signed x402 authorization still pending") }
                        guard let address = try await SurplusWalletKeychain.address() else {
                            throw SurplusStop(.noFunds, sent: false, "Create and fund your Surplus Base USDC wallet in Settings → Cloud → Surplus first.")
                        }
                        walletAddress = address
                        if let status = try? await Remote.surplusPermit2Status(address: address, exchange: exchange) { allowanceMicro = status.permit2Allowance.units; beforeFunds = status.usdcBalance }
                        auth = .wallet(Remote.veniceSigner(address: address, key: { try SurplusWalletKeychain.key() }, exchange: exchange),
                                       permit2Typed: { try await Remote.surplusPermit2Typed($0, key: { try SurplusWalletKeychain.key() }, exchange: exchange) })
                    }
                    let catalog = try? await Surplus.providers(transport: transport)
                    let chatConfig = SurplusChat(model: Surplus.defaultModelID, pays: pays, privacyLevel: privacyLevel, requireZDR: requireZDR, trustedOnly: trustedOnly, routeObjective: objective)
                    let signedFlag = OSAllocatedUnfairLock(initialState: false)
                    do {
                        let result = try await Surplus(auth: auth, transport: transport).complete(
                            body: body, chat: chatConfig, providers: catalog, maxTurnCapMicroUSD: capMicro,
                            spendPolicy: spendPolicy, preferPermit2Upto: preferExactUsage && allowanceMicro > 0, permit2AllowanceMicroUSD: allowanceMicro,
                            onSigning: { terms in
                                signedFlag.withLock { $0 = true }
                                await MainActor.run {
                                    AppSettings.standard.surplusUncertainPayment = SurplusPaymentGuard(
                                        address: walletAddress, amount: terms.amount, beforeUsdc: beforeFunds, submittedAt: .now,
                                        timeoutSeconds: terms.maxTimeoutSeconds, scheme: terms.scheme, nonce: terms.signedNonce)
                                }
                            })
                        if signedFlag.withLock({ $0 }) { await MainActor.run { AppSettings.standard.surplusUncertainPayment = nil } }
                        return result.data
                    } catch let stop as SurplusStop {
                        if signedFlag.withLock({ $0 }) {
                            switch stop.kind {
                            case .badKey, .noFunds, .zdrUnavailable, .privacyLevelUnavailable, .modelGone, .notUSDC, .exceedsTurnSpendCap, .networkNotAllowed, .permit2AllowanceRequired:
                                await MainActor.run { AppSettings.standard.surplusUncertainPayment = nil }
                            default: break
                            }
                        }
                        throw stop
                    }
                },
                preferredSurplusModel: {
                    UserDefaults.standard.data(forKey: AppSettings.Key.surplusModel.rawValue).flatMap { try? JSONDecoder().decode(SurplusChoice.self, from: $0) }?.id ?? Surplus.defaultModelID
                },
                compatModels: { route in try await Self.compatDoorHTTP(route: route, suffix: "/models", method: "GET", body: nil) },
                compatComplete: { route, body, _ in try await Self.compatDoorHTTP(route: route, suffix: "/chat/completions", method: "POST", body: body) },
                phalaModels: {
                    let (route, preferredID) = await MainActor.run { (resolvePhalaRoute(), AppSettings.standard.compatModel(for: .phala)) }
                    guard let route else { throw CloakDoor.Failure(503, "phala_unavailable", "Start Tor to use Phala, or turn off Tor for cloud providers in Settings.") }
                    let list = try await near.phalaModels(route: route)
                    return try PhalaModel.openAIModelsJSON(for: list.first { $0.id == preferredID }.map { [$0] + list.filter { $0.id != preferredID } } ?? list)
                },
                phalaComplete: { body in
                    let (route, proofAge) = await MainActor.run { (resolvePhalaRoute(), AppSettings.standard.proofFreshness) }
                    guard let route else { throw CloakDoor.Failure(503, "phala_unavailable", "Start Tor to use Phala, or turn off Tor for cloud providers in Settings.") }
                    return try await near.phalaAsk(route: route, proofAge: proofAge, key: { try ProviderKeychain.phala.key() }, body: body).reply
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
                    return switch route {
                    case .local: AppSettings.externalLocalSelection(in: d).map { "Another app on this Mac · \($0.serverName)" } ?? "On this Mac"
                    case .near: "\(nearTor ? "Tor" : "Direct HTTPS") · hardware-attested NEAR enclave · \(Near.encryptionLabel)"
                    case .venice: "\(tokenTor ? "Tor" : "Direct HTTPS") · Venice AI"
                    case .surplus: "\(tokenTor ? "Tor" : "Direct HTTPS") · Surplus Intelligence"
                    case .phala: "\(tokenTor ? "Tor" : "Direct HTTPS") · hardware-checked Phala gateway"
                    case .tempo: "\(tokenTor ? "Tor" : "Direct HTTPS") · Boundless (Tempo USDC.e)\(AppSettings.boundlessAttribution(in: d) ? " · User-Agent: Cloak" : "")"
                    case .zkapi: "Tor · fresh circuit · unlinkable zkAPI"
                    case .orbioIncognito:
                        "\(tokenTor ? "Tor" : "Direct HTTPS") (brokered zero-network worker) · Orbio Incognito attested private text"
                    case .orbioGateway:
                        "\(tokenTor ? "Tor" : "Direct HTTPS") · Orbio Standard Gateway (not Incognito attested)"
                    case .openGradientPrivate:
                        "\(tokenTor ? "Tor" : "Direct HTTPS") · Confidential OHTTP (OpenGradient TEE, local RSA-PSS verified)"
                    case .openGradientVerified:
                        "\(tokenTor ? "Tor" : "Direct HTTPS") · Pinned TLS + Base $OPG x402 (OpenGradient TEE)"
                    case .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .chutes:
                        "Direct HTTPS · \(route.providerName)"
                    }
                },
                boundlessAttribution: { AppSettings.boundlessAttribution(in: .standard) },
                neuralDetector: NeuralPIIManager.shared.detector,
                autoFailoverRoutes: { primary in
                    guard AppSettings.smartAutoFailover(in: .standard), primary.isCloud, primary != .orbioIncognito else { return [] }
                    let preset = UserDefaults.standard.string(forKey: AppSettings.Key.smartPrivatePreset.rawValue).flatMap { SmartPrivatePreset(rawValue: $0) } ?? .coding
                    let plan = SmartPrivateRouter.plan(preset: preset, availability: .init(nearReady: true, veniceReady: true, surplusReady: true, boundlessReady: true, zkapiReady: true), profile: AppSettings.securityProfile(in: .standard), health: SmartRouterHealthTracker.shared.snapshot())
                    return plan.orderedRails.compactMap { rail -> Door.MacRoute? in
                        let mapped: Door.MacRoute = switch rail { case .near: .near; case .venice: .venice; case .surplus: .surplus; case .boundless: .tempo; case .zkapi: .zkapi }
                        return mapped == primary ? nil : mapped
                    }
                },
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
                    return LocalContextSnapshot(
                        approvedFolders: ProjectProfileResolver.effectiveApprovedFolders(active: scoped, globalFolders: AppSettings.localApprovedFolders(in: d)),
                        profile: PortableAIProfileStore.shared.load(), sharedProfileCategories: AppSettings.localSharedProfileCategories(in: d),
                        memoryEnabled: memoryOn, memory: memoryOn ? LocalMemoryStore().load(syncHermes: AppSettings.localSyncHermesMemory(in: d)) : .init(),
                        scopedProject: scoped, ragIndex: .shared,
                        taskmarketDataDir: tmDataDir,
                        taskmarketSecurityProfile: AppSettings.securityProfile(in: d).rawValue,
                        taskmarketTorSocketProvider: { [weak self] in self?.supervisor.torSocket },
                        onTaskmarketProposal: { [weak self] op in
                            guard let opID = op["opId"] as? String else { return }
                            let title = (op["approvalSummary"] as? String) ?? "Taskmarket Approval Needed"
                            let by = (op["proposedBy"] as? String).map { "\($0): " } ?? ""
                            let effect = (op["exactEffect"] as? String) ?? "Review and approve with Touch ID in Cloak."
                            Notifier.shared.post(id: "tm-approval-\(opID)", title: "Taskmarket: \(title)", body: "\(by)\(effect)", taskmarketOpID: opID)
                            NotificationCenter.default.post(name: .cloakTaskmarketProposalQueued, object: opID)
                            Task { @MainActor [weak self] in await self?.madeChat?.phone.pushTaskmarketApproval(opID: opID) }
                        })
                },
                remoteMCPPolicy: {
                    let d = UserDefaults.standard
                    return (
                        dataDir: supportPath,
                        securityProfile: AppSettings.securityProfile(in: d).rawValue,
                        offlineEnforced: d.bool(forKey: AppSettings.Key.offlineSessionEnforced.rawValue)
                    )
                },
                taskmarketDataDir: { supportPath }),
            port: { AppSettings.standard.doorPort })
        instance.onSecretTripwire = { prompt in
            guard AppSettings.standard.doorTripwireHUD else { return .block }
            return await PrivacyTripwireHUDController.shared.decide(for: prompt)
        }
        instance.permissionCenter.onRequestPermission = { prompt in
            guard AppSettings.standard.contextAPIPromptOnAccess else { return .deny }
            return await PermissionPromptHUDController.shared.decide(for: prompt)
        }
        return instance
    }

    private final class NoRedirectDelegate: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest) async -> URLRequest? { nil }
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
        case "opengradient_profile_blocked": return CloakDoor.Failure(403, err.code, err.message)
        case "opengradient_not_configured", "opengradient_refresh_uncertain": return CloakDoor.Failure(401, err.code, err.message)
        case "opengradient_budget_rejected", "opengradient_payment_pending", "opengradient_wallet_missing":
            return CloakDoor.Failure(402, err.code, err.message)
        case "opengradient_unsupported": return CloakDoor.Failure(422, err.code, err.message)
        case "opengradient_tor_not_qualified", "opengradient_disallowed_url": return CloakDoor.Failure(503, err.code, err.message)
        default: return CloakDoor.Failure(502, err.code, err.message)
        }
    }

    nonisolated static func compatDoorHTTP(route: Door.MacRoute, suffix: String, method: String, body: Data?) async throws -> Data {
        if route == .orbioIncognito {
            let (dataDir, profile, viaTor, torProxy): (String, String, Bool, String?) = await MainActor.run {
                let wantTor = AppSettings.standard.orbioTor
                let proxy = wantTor ? Launch.supervisor.torSocket.map { ($0.hasPrefix("/") || $0.hasPrefix("socks") || $0.hasPrefix("unix://")) ? $0 : "socks5h://\($0)" } : nil
                return (Launch.layout.support.path, AppSettings.standard.securityProfile.rawValue, wantTor, proxy)
            }
            do {
                if method == "GET" && suffix == "/models" {
                    struct Req: Encodable { let dataDir, profile: String; let viaTor: Bool; let torSocksProxy: String? }
                    let models: [OrbioPrivateModelDTO] = try CloakFFI.invoke("orbio.list_private_models", params: Req(dataDir: dataDir, profile: profile, viaTor: viaTor, torSocksProxy: torProxy))
                    let list: [String: Any] = ["object": "list", "data": models.map { m -> [String: Any] in
                        let qualified = m.id.lowercased().hasPrefix("\(m.provider)/") ? m.id : "\(m.provider)/\(m.id)"
                        var item: [String: Any] = ["id": qualified, "name": m.name, "object": "model", "owned_by": "orbio-incognito:\(m.provider)"]
                        if let ctx = m.contextLength { item["context_length"] = ctx }
                        if let inp = m.inputUsdPerMtok, let out = m.outputUsdPerMtok { item["pricing_per_million"] = ["input": inp, "output": out] }
                        return item
                    }]
                    return try JSONSerialization.data(withJSONObject: list)
                }
                guard let body, let jsonObj = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
                    throw CloakDoor.Failure(400, "invalid_request", "Orbio Incognito requires a valid JSON body.")
                }
                struct ValBodyReq: Encodable { let body: AnyCodableValue }
                struct ValBodyRes: Decodable { let valid: Bool; let prompt: String; let maxTokens: UInt32? }
                let decodedBody = try JSONDecoder().decode(AnyCodableValue.self, from: body)
                let checked: ValBodyRes = try CloakFFI.invoke("orbio.validate_incognito_request", params: ValBodyReq(body: decodedBody))
                let rawModel = (jsonObj["model"] as? String) ?? "phala/deepseek/deepseek-v3.2"
                let parts = rawModel.split(separator: "/", maxSplits: 1).map(String.init)
                let (prov, modelID): (String, String) = {
                    if parts.count == 2 && ["phala", "near", "orbio-private"].contains(parts[0]) {
                        return parts[1].contains("/") ? (parts[0], parts[1]) : (parts[0], rawModel)
                    }
                    if rawModel.lowercased().hasPrefix("orbio/") { return ("orbio-private", rawModel) }
                    return ("phala", rawModel)
                }()
                struct InnerReq: Encodable { let provider, model, prompt: String; let maxTokens: UInt32?; let viaTor: Bool }
                struct RunReq: Encodable { let dataDir, profile: String; let request: InnerReq; let torSocksProxy: String?; let skipInnerSpendLedger: Bool }
                let res: OrbioPrivateTextResultDTO = try CloakFFI.invoke("orbio.run_private_text", params: RunReq(dataDir: dataDir, profile: profile, request: InnerReq(provider: prov, model: modelID, prompt: checked.prompt, maxTokens: checked.maxTokens, viaTor: viaTor), torSocksProxy: torProxy, skipInnerSpendLedger: true))
                let qualifiedResModel = res.model.lowercased().hasPrefix("\(res.provider)/") ? res.model : "\(res.provider)/\(res.model)"
                let reply: [String: Any] = [
                    "id": "orbio-incognito-\(res.operationId)", "object": "chat.completion", "created": Int(Date().timeIntervalSince1970),
                    "model": qualifiedResModel,
                    "choices": [["index": 0, "message": ["role": "assistant", "content": res.text], "finish_reason": "stop"]],
                    "usage": ["prompt_tokens": res.receipt.promptTokens ?? 0, "completion_tokens": res.receipt.completionTokens ?? 0, "total_tokens": (res.receipt.promptTokens ?? 0) + (res.receipt.completionTokens ?? 0)],
                ]
                return try JSONSerialization.data(withJSONObject: reply)
            } catch let ffiErr as CloakFFIError {
                throw Self.mapOrbioFFIError(ffiErr)
            }
        }
        if route == .orbioGateway {
            let (dataDir, profile, viaTor, torProxy): (String, String, Bool, String?) = await MainActor.run {
                let wantTor = AppSettings.standard.orbioTor
                let proxy = wantTor ? Launch.supervisor.torSocket.map { ($0.hasPrefix("/") || $0.hasPrefix("socks") || $0.hasPrefix("unix://")) ? $0 : "socks5h://\($0)" } : nil
                return (Launch.layout.support.path, AppSettings.standard.securityProfile.rawValue, wantTor, proxy)
            }
            do {
                struct Req: Encodable { let dataDir, profile, method, suffix: String; let bodyBase64: String?; let viaTor: Bool; let torSocksProxy: String? }
                struct Res: Decodable { let bodyBase64: String }
                let res: Res = try CloakFFI.invoke(
                    "orbio.gateway_http",
                    params: Req(dataDir: dataDir, profile: profile, method: method, suffix: suffix, bodyBase64: body?.base64EncodedString(), viaTor: viaTor, torSocksProxy: torProxy)
                )
                guard let decoded = Data(base64Encoded: res.bodyBase64) else {
                    throw CloakDoor.Failure(502, "orbio_gateway_invalid_encoding", "Orbio Gateway returned invalid response encoding.")
                }
                return decoded
            } catch let ffiErr as CloakFFIError {
                throw Self.mapOrbioFFIError(ffiErr)
            }
        }
        if route == .openGradientPrivate || route == .openGradientVerified {
            let (dataDir, profile, viaTor, torProxy): (String, String, Bool, String?) = await MainActor.run {
                let wantTor = AppSettings.standard.tokenTor
                let proxy = wantTor ? Launch.supervisor.torSocket.map { ($0.hasPrefix("/") || $0.hasPrefix("socks") || $0.hasPrefix("unix://")) ? $0 : "socks5h://\($0)" } : nil
                return (Launch.layout.support.path, AppSettings.standard.securityProfile.rawValue, wantTor, proxy)
            }
            do {
                if suffix == "/models" {
                    struct Req: Encodable { let dataDir: String }
                    let models: [OpenGradientModelInfoDTO] = try CloakFFI.invoke("opengradient.list_models", params: Req(dataDir: dataDir))
                    let list: [String: Any] = ["object": "list", "data": models.map { m -> [String: Any] in
                        ["id": m.id, "name": m.name, "object": "model", "owned_by": "opengradient:\(m.upstreamProvider)", "context_length": m.contextLength, "supports_tools": m.supportsTools]
                    }]
                    return try JSONSerialization.data(withJSONObject: list)
                }
                guard let body, let decoded = try? JSONSerialization.jsonObject(with: body) else {
                    throw CloakDoor.Failure(400, "invalid_request", "OpenGradient request body must be JSON.")
                }
                // Door.swift already holds the authoritative SpendLedger reservation; skip duplicate inner booking.
                var payload: [String: Any] = [
                    "dataDir": dataDir,
                    "profile": profile,
                    "viaTor": viaTor,
                    "skipInnerSpendLedger": true,
                    "body": decoded,
                ]
                if let torProxy { payload["torSocksProxy"] = torProxy }
                let op: String
                if route == .openGradientVerified {
                    guard let addr = try await OpenGradientWalletKeychain.address(), let key = try? OpenGradientWalletKeychain.key() else {
                        throw CloakDoor.Failure(402, "opengradient_wallet_missing", "Create an isolated OpenGradient Base wallet in Cloud AI → OpenGradient first.")
                    }
                    payload["walletAddress"] = addr
                    payload["privateKeyHex"] = key.map { String(format: "%02x", $0) }.joined()
                    op = "opengradient.run_verified_chat"
                } else {
                    op = "opengradient.run_private_chat"
                }
                let rawParams = String(decoding: try JSONSerialization.data(withJSONObject: payload), as: UTF8.self)
                let resData = try CloakFFI.invokeRawJSONData(op, rawParamsJSON: rawParams)
                if let root = try? JSONSerialization.jsonObject(with: resData) as? [String: Any], let inner = root["body"] {
                    return try JSONSerialization.data(withJSONObject: inner)
                }
                return resData
            } catch let ffiErr as CloakFFIError {
                throw Self.mapOpenGradientFFIError(ffiErr)
            }
        }
        let spec: (doorRoute: String, kc: ProviderKeychain)? = switch route {
        case .primeInference: ("primeInference", .prime); case .openRouter: ("openRouter", .openrouter); case .engy: ("engy", .engy)
        case .deepInfra: ("deepInfra", .deepinfra); case .akashMl: ("akashMl", .akashml); case .chutes: ("chutes", .chutes); default: nil
        }
        guard let spec else { throw LocalServerDiscovery.DiscoveryError.unreachable("Unsupported compat route \(route.rawValue)") }
        struct CompatCfg: Sendable {
            let primeTeamId: String?; let primeShowGatewayModels, openrouterRequireZdr, openrouterAttribution, engyRequireZdr, engyRequestToploc, chutesE2eeEnabled: Bool
            let openrouterAllowedHosts, engyAllowedRegions: [String]
            var dict: [String: Any] { ["primeTeamId": primeTeamId ?? NSNull(), "primeShowGatewayModels": primeShowGatewayModels, "openrouterRequireZdr": openrouterRequireZdr, "openrouterAllowedHosts": openrouterAllowedHosts, "openrouterAttribution": openrouterAttribution, "engyRequireZdr": engyRequireZdr, "engyAllowedRegions": engyAllowedRegions, "engyRequestToploc": engyRequestToploc, "chutesE2eeEnabled": chutesE2eeEnabled] }
        }
        let cfg = await MainActor.run { let s = AppSettings.standard; return CompatCfg(primeTeamId: s.primeTeamID.isEmpty ? nil : s.primeTeamID, primeShowGatewayModels: s.primeShowGatewayModels, openrouterRequireZdr: s.openrouterRequireZDR, openrouterAttribution: s.openrouterAttribution, engyRequireZdr: s.engyRequireZDR, engyRequestToploc: s.engyRequestTOPLOC, chutesE2eeEnabled: s.chutesE2EEEnabled, openrouterAllowedHosts: s.openrouterAllowedHosts, engyAllowedRegions: s.engyAllowedRegions) }.dict
        var prepParams = cfg; prepParams["route"] = spec.doorRoute; prepParams["suffix"] = suffix; prepParams["method"] = method
        if let body, let parsed = try? JSONSerialization.jsonObject(with: body) { prepParams["body"] = parsed }
        let prepRes: [String: Any]
        do {
            let out = try CloakFFI.invokeRawJSONData("providers.compat_prepare_request", rawParamsJSON: String(decoding: try JSONSerialization.data(withJSONObject: prepParams), as: UTF8.self))
            guard let obj = try JSONSerialization.jsonObject(with: out) as? [String: Any] else { throw LocalServerDiscovery.DiscoveryError.unreachable("Invalid prepared compat request.") }
            prepRes = obj
        } catch let err as CloakFFIError { throw CloakDoor.Failure(err.code == "chutes_e2ee_not_configured" ? 501 : (err.code == "disallowed_url" ? 403 : 400), err.code, err.message) }
        guard let urlStr = prepRes["url"] as? String, let url = URL(string: urlStr) else { throw LocalServerDiscovery.DiscoveryError.unreachable("Origin not in compiled allowlist.") }
        let preparedBody: Data? = (prepRes["body"].flatMap { $0 is NSNull ? nil : try? JSONSerialization.data(withJSONObject: $0) }) ?? body
        var req = URLRequest(url: url); req.httpMethod = method; req.httpBody = preparedBody; req.setValue("application/json", forHTTPHeaderField: "Accept")
        if preparedBody != nil { req.setValue("application/json", forHTTPHeaderField: "Content-Type") }
        for (k, v) in (prepRes["headers"] as? [String: String]) ?? [:] { req.setValue(v, forHTTPHeaderField: k) }
        if let key = try? spec.kc.key(), !key.isEmpty { req.setValue("Bearer \(key)", forHTTPHeaderField: "Authorization") }
        else if method == "POST" { throw LocalServerDiscovery.DiscoveryError.unreachable("Save a \(route.providerName) API key in Settings → Cloud first.") }
        let session = URLSession(configuration: .ephemeral, delegate: NoRedirectDelegate(), delegateQueue: nil); defer { session.finishTasksAndInvalidate() }
        let (data, resp) = try await session.data(for: req); let code = (resp as? HTTPURLResponse)?.statusCode ?? 502
        var postParams = cfg; postParams["route"] = spec.doorRoute; postParams["status"] = code; postParams["isModels"] = (suffix == "/models"); postParams["bodyBase64"] = data.base64EncodedString()
        do {
            struct PostRes: Decodable { let bodyBase64: String }
            let out = try CloakFFI.invokeRawJSONData("providers.compat_postprocess", rawParamsJSON: String(decoding: try JSONSerialization.data(withJSONObject: postParams), as: UTF8.self))
            return Data(base64Encoded: try JSONDecoder().decode(PostRes.self, from: out).bodyBase64) ?? data
        } catch let err as CloakFFIError { throw CloakDoor.Failure(code, err.code, err.message) }
    }
}
