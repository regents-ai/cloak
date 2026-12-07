import AppKit
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
import CoreGraphics
import IOKit.ps
#endif
import CloakDoor
import CloakSupervisor
import os
import SwiftUI

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    /// The app's one delegate, for its AppleScript commands: SwiftUI puts
    /// its own in `NSApp.delegate`.
    static var current: AppDelegate!

    let supervisor = Launch.supervisor
    /// One for each model that answers Local chats, smallest first.
    let downloads: [ModelDownload] = Launch.manifest.answerModels.map { model in
        let item = ModelDownload(model: model, manifest: Launch.manifest, layout: Launch.layout)
        if model.engine == .vmlx {
            item.onWillStart = {
                Launch.supervisor.runtimePacks.startDownload(.vmlx)
            }
        }
        return item
    }
    /// Optional 44 MB uncensored LoRA adapter downloads, keyed by adapter name.
    let adapterDownloads: [String: ModelDownload] = {
        var map: [String: ModelDownload] = [:]
        for model in Launch.manifest.answerModels {
            if let adapter = model.unfilteredLora, map[adapter.name] == nil {
                map[adapter.name] = ModelDownload(adapter: adapter, manifest: Launch.manifest, layout: Launch.layout)
            }
        }
        return map
    }()
    /// The download of the model that rewords, which every Start needs: the
    /// one the menu and Details show.
    var download: ModelDownload { downloads.first(where: \.rewords)! }
    /// NEAR mode's helper, pinned in the manifest; it starts at the first
    /// check or message.
    let near: Near = {
        let near = Launch.layout.near(Launch.manifest)
        return Near(helper: near.helper, sha256: near.sha256)
    }()
    /// Made at the first show of Chat or Settings, or the quick prompt's
    /// first Return.
    lazy var nearMode = NearMode(near: near, supervisor: supervisor, settings: .standard)
    let menuBarIndicator = MenuBarIndicator()
    /// Made at its window's first show or the quick prompt's first Return.
    var madeChat: Chat?
    /// In-memory cloud request receipts recorded by Chat during this session (used by Trust & Proofs).
    var chatSentCloudReceipts: [SentCloudReceipt] {
        madeChat.map { Array($0.sentCloudReceipts.values) } ?? []
    }
    var conversations: Chat {
        if let madeChat { return madeChat }
        let chat = Chat(
            supervisor: supervisor, settings: .standard, folder: Launch.layout.conversations, wallet: Launch.layout.wallet,
            queue: Launch.payQueue, door: door, nearMode: nearMode, downloads: downloads, adapterDownloads: adapterDownloads)
        chat.onAnswerArrived = { [weak self] conversation in
            guard let self, !self.chat.isVisibleAndKey else { return }
            self.menuBarIndicator.hasUnreadAnswer = true
            if AppSettings.standard.notifyWhenReady {
                Notifier.shared.post(id: "sh.regents.cloak.ready.answer", title: "Your answer is ready.", chat: conversation)
            }
        }
        madeChat = chat
        return chat
    }
    lazy var chat: AppWindow = {
        let window = AppWindow { [unowned self] in
            ChatView.window(
                conversations, prompt: prompt, showDetails: { self.showDetails() }, showAgents: { self.showAgents() },
                showNearSettings: { self.showPrivateCloudSettings(.near) }, showLlamaSettings: { self.showLocalModelsSettings(.models) },
                showLocalAccessSettings: { self.showLocalModelsSettings(.localAccess) })
        }
        window.onBecomeKey = { [weak self] in
            self?.menuBarIndicator.hasUnreadAnswer = false
        }
        window.onWillClose = { [weak self] in
            self?.madeChat?.voice.stopAll()
        }
        return window
    }()
    let folderRAGWatcher = LocalFolderRAGWatcher()
    #if DARKBLOOM
    /// Made at its window's first show (or at launch when Darkbloom is installed);
    /// UI SSE follows Darkbloom only while Inference Serving Settings is open, while
    /// `darkbloomQoSMonitor` keeps OS power/thermal/quiet-hours guardrails active in the background.
    var madeDarkbloomMode: DarkbloomMode?
    let darkbloomQoSMonitor = DarkbloomQoSMonitor()
    var darkbloomMode: DarkbloomMode {
        if let madeDarkbloomMode { return madeDarkbloomMode }
        let manifest = Launch.manifest
        let settings = AppSettings.standard
        let mode = DarkbloomMode(parts: DarkbloomMode.Parts(
            cloakMemory: {
                let chosen = manifest.answerModels.first { $0.name == settings.answerModel && $0.name != manifest.model }
                return manifest.cloakMemory + (chosen?.memory ?? 0)
            },
            openURL: { url in
                NSWorkspace.shared.open(url)
            },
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
            let sources = IOPSCopyPowerSourcesList(info)?.takeRetainedValue() as? [CFTypeRef]
        {
            for source in sources {
                if let desc = IOPSGetPowerSourceDescription(info, source)?.takeUnretainedValue() as? [String: Any],
                    let state = desc[kIOPSPowerSourceStateKey as String] as? String,
                    state == (kIOPSBatteryPowerValue as String)
                {
                    onBattery = true
                    break
                }
            }
        }
        let lowPowerMode = ProcessInfo.processInfo.isLowPowerModeEnabled
        let thermal = ServingHostCondition.ThermalLevel(ProcessInfo.processInfo.thermalState)
        let hour = Calendar.current.component(.hour, from: .now)
        let idleSeconds: Double? = CGEventType(rawValue: ~0).map { anyEvent in
            CGEventSource.secondsSinceLastEventType(.combinedSessionState, eventType: anyEvent)
        }
        return ServingHostCondition(
            onBattery: onBattery,
            lowPowerMode: lowPowerMode,
            thermal: thermal,
            hour: hour,
            idleSeconds: idleSeconds)
    }

    func showDarkbloom() {
        showGeneralSettings(.darkbloom)
        publishWidgetSnapshot()
    }
    #endif
    let settingsSelection = SettingsView.Selection()
    lazy var settings: AppWindow = {
        let window = AppWindow { [unowned self, supervisor, prompt, door, updates, nearMode, download, downloads, adapterDownloads, settingsSelection] in
            let chat = self.conversations
            #if DARKBLOOM
            return SettingsView.window(
                .standard, prompt: prompt, supervisor: supervisor, door: door, updates: updates, near: nearMode,
                wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, arcMode: chat.arcMode, payer: chat.payer,
                download: download, downloads: downloads, adapterDownloads: adapterDownloads,
                darkbloom: { @MainActor [unowned self] in self.darkbloomMode },
                openDoor: { self.turnDoor() }, showChat: { self.showChat() }, showFunds: { self.showCloudAndFunds() }, showLibrary: { self.showLocalWorkspace() }, showTour: { self.showTour() },
                selection: settingsSelection)
            #else
            return SettingsView.window(
                .standard, prompt: prompt, supervisor: supervisor, door: door, updates: updates, near: nearMode,
                wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, arcMode: chat.arcMode, payer: chat.payer,
                download: download, downloads: downloads, adapterDownloads: adapterDownloads,
                openDoor: { self.turnDoor() }, showChat: { self.showChat() }, showFunds: { self.showCloudAndFunds() }, showLibrary: { self.showLocalWorkspace() }, showTour: { self.showTour() },
                selection: settingsSelection)
            #endif
        }
        #if DARKBLOOM
        window.onWillClose = { [weak self] in
            self?.madeDarkbloomMode?.close()
        }
        window.onBecomeKey = { [weak self] in
            guard let self, self.settingsSelection.pane == .general, self.settingsSelection.generalTab == .darkbloom else { return }
            self.madeDarkbloomMode?.open()
        }
        #endif
        return window
    }()
    lazy var credits = AppWindow { CreditsView.window() }
    lazy var trustProofsWindow: AppWindow = {
        var closing: (() -> Void)?
        let appWindow = AppWindow { [unowned self] in
            let chat = self.conversations
            let window = ClosingWindow(
                contentRect: NSRect(x: 0, y: 0, width: 720, height: 640),
                styleMask: [.titled, .closable, .miniaturizable, .resizable],
                backing: .buffered,
                defer: false
            )
            window.title = "Trust & Proofs"
            window.setFrameAutosaveName("sh.regents.cloak.window.trustProofs.v1")
            let sheet = TrustProofsSheet(
                supervisor: self.supervisor,
                near: self.nearMode,
                door: self.door,
                payer: chat.payer,
                settings: .standard,
                chatReceipts: { [weak self] in self?.chatSentCloudReceipts ?? [] },
                onClose: { [weak window] in window?.close() }
            )
            window.contentViewController = NSHostingController(rootView: sheet)
            window.contentMinSize = NSSize(width: 640, height: 480)
            window.setContentSize(NSSize(width: 720, height: 640))
            return window
        }
        _ = closing
        return appWindow
    }()
    let localWorkspaceSelection = LocalWorkspaceView.Selection()
    lazy var localWorkspace = AppWindow { [unowned self] in
        let view = LocalWorkspaceView(
            chat: self.conversations,
            supervisor: self.supervisor,
            downloads: self.downloads,
            door: self.door,
            showChat: self.showChat,
            selection: self.localWorkspaceSelection)
        let window = ClosingWindow(
            contentRect: NSRect(x: 0, y: 0, width: 940, height: 680),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.title = "Library"
        let content = NSHostingController(rootView: view)
        content.sizingOptions = []
        window.contentViewController = content
        window.contentMinSize = NSSize(width: 820, height: 520)
        window.setContentSize(NSSize(width: 940, height: 680))
        window.setFrameAutosaveName("Local AI and Data")
        return window
    }
    lazy var shieldedWallet: AppWindow = {
        let controller = AppWindow {
            let window = ClosingWindow(
                contentRect: NSRect(x: 0, y: 0, width: 660, height: 680),
                styleMask: [.titled, .closable, .miniaturizable, .resizable],
                backing: .buffered, defer: false
            )
            window.title = "Shielded Wallet"
            window.setFrameAutosaveName("Shielded Wallet")
            window.contentViewController = NSHostingController(rootView: ShieldedWalletView())
            return window
        }
        #if CLOAK_SHIELDED_WALLET_DEV
        controller.onWillClose = { ShieldedWallet.shared.close() }
        #endif
        return controller
    }()

    lazy var prompt: QuickPrompt = makeQuickPrompt()
    lazy var commandWheel: CommandWheelController = makeCommandWheel()
    lazy var servicesProvider = CloakServicesProvider { [unowned self] attachedText, autoPrompt in
        self.prompt.present(withAttachedContext: attachedText, autoPrompt: autoPrompt)
    }

    var menu: StatusMenu?
    /// Made at launch, with the menu.
    lazy var updates = Updates()
    lazy var door: Door = {
        let supervisor = Launch.supervisor, conversations = Launch.layout.conversations, manifest = Launch.manifest, near = self.near, nearMode = self.nearMode
        let instance = Door(
            file: Launch.layout.agents, wallet: Launch.layout.wallet,
            parts: Door.Parts(
                reword: { texts throws(RewriteStop) in try await supervisor.rewrite(texts) },
                queue: Launch.payQueue,
                exchange: { request, keep in try await supervisor.exchange(request: request, keep: keep) },
                wallet: { try await WalletKeychain.address() },
                key: { try WalletKeychain.key() },
                sealing: {
                    try await ConversationStore.key(
                        for: conversations,
                        alsoSealed: [Launch.layout.wallet.appending(path: "deposit"), Launch.layout.agents],
                        find: Keychain.find, make: Keychain.make)
                },
                macPayment: { AppSettings.doorPayment(in: .standard).payment },
                macRoute: { AppSettings.doorPayment(in: .standard).macRoute },
                routeAllowed: { route in AppSettings.doorRouteRefusal(for: route, in: .standard) },
                localModels: {
                    if let ext = AppSettings.externalLocalSelection(in: .standard) {
                        let payload: [String: Any] = [
                            "object": "list",
                            "data": [["id": ext.modelID, "object": "model", "owned_by": ext.serverName]],
                        ]
                        return try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
                    }
                    var items: [[String: Any]] = []
                    #if DARKBLOOM
                    let darkbloomIDs: [String] = await MainActor.run {
                        guard AppSettings.standard.darkbloomLocalHandoff,
                              let dm = AppDelegate.current?.madeDarkbloomMode,
                              dm.isOn,
                              dm.localEndpointURL != nil
                        else { return [] }
                        return dm.activeServingModelIDs
                    }
                    for id in darkbloomIDs {
                        items.append(["id": id, "object": "model", "owned_by": "darkbloom-local"])
                    }
                    #endif
                    let chatModels = manifest.answerModels.filter { $0.name != manifest.model }
                    let chosenName = UserDefaults.standard.string(forKey: AppSettings.Key.answerModel.rawValue)
                    let ordered: [Manifest.Model] = {
                        if let chosenName, let match = chatModels.first(where: { $0.name == chosenName }) {
                            return [match] + chatModels.filter { $0.name != chosenName }
                        }
                        let accelerated = chatModels.filter { $0.engine == .vmlx || $0.engine == .nano }
                        let rest = chatModels.filter { $0.engine != .vmlx && $0.engine != .nano }
                        return accelerated.reversed() + rest.reversed()
                    }()
                    for model in ordered {
                        items.append(["id": model.name, "object": "model", "owned_by": "cloak-local"])
                    }
                    let payload: [String: Any] = ["object": "list", "data": items]
                    return try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
                },
                localComplete: { body in
                    if let ext = AppSettings.externalLocalSelection(in: .standard) {
                        return try await LocalServerDiscovery.complete(baseURL: ext.baseURL, modelID: ext.modelID, body: body)
                    }
                    let requestedModel = (try? JSONSerialization.jsonObject(with: body) as? [String: Any])?["model"] as? String
                    let chatModels = manifest.answerModels.filter { $0.name != manifest.model }
                    let chosenName = UserDefaults.standard.string(forKey: AppSettings.Key.answerModel.rawValue)
                    let resolvedBuiltInModel = (requestedModel.flatMap { id in chatModels.first(where: { $0.name == id }) })
                        ?? (chosenName.flatMap { id in chatModels.first(where: { $0.name == id }) })
                        ?? chatModels.last(where: { $0.engine == .vmlx || $0.engine == .nano })
                        ?? chatModels.last

                    #if DARKBLOOM
                    let builtInMemGB = Double(resolvedBuiltInModel?.memory ?? 0) / 1_073_741_824.0
                    let totalMacGB = Double(ProcessInfo.processInfo.physicalMemory) / 1_073_741_824.0
                    let handoffDecision: DarkbloomLocalHandoff.Decision = await MainActor.run {
                        guard let dm = AppDelegate.current?.madeDarkbloomMode else { return .useBuiltIn }
                        let endpoint = dm.localEndpointURL ?? LocalServerDiscovery.readDarkbloomLocalBaseURL()
                        return DarkbloomLocalHandoff.decide(
                            DarkbloomLocalHandoff.Input(
                                enabled: AppSettings.standard.darkbloomLocalHandoff,
                                hasExplicitExternalServer: false,
                                darkbloomRunning: dm.isOn,
                                darkbloomEndpoint: endpoint,
                                darkbloomServingModelIDs: dm.activeServingModelIDs,
                                requestedModelID: requestedModel,
                                builtInWorkerMemoryGB: builtInMemGB,
                                darkbloomMemoryGB: dm.selectedModelMemoryGB ?? 0,
                                totalMacMemoryGB: totalMacGB
                            )
                        )
                    }
                    switch handoffDecision {
                    case .routeViaDarkbloom(let endpoint, let darkbloomModelID):
                        let token: String? = await { @MainActor in
                            await AppDelegate.current?.madeDarkbloomMode?.key()
                        }()
                        let response = try await LocalServerDiscovery.complete(
                            baseURL: endpoint,
                            modelID: darkbloomModelID,
                            body: body,
                            bearerToken: token
                        )
                        await MainActor.run {
                            AppDelegate.current?.madeDarkbloomMode?.recordLocalHandoff(
                                "Routed local app via Darkbloom --me-first (\(darkbloomModelID))"
                            )
                        }
                        return response
                    case .yieldDarkbloomForBuiltIn(let reason):
                        await MainActor.run {
                            AppDelegate.current?.madeDarkbloomMode?.beginLocalPriorityBurst(reason: reason)
                        }
                    case .useBuiltIn:
                        break
                    }
                    defer {
                        if case .yieldDarkbloomForBuiltIn = handoffDecision {
                            Task { @MainActor in
                                AppDelegate.current?.madeDarkbloomMode?.endLocalPriorityBurst()
                            }
                        }
                    }
                    #endif

                    guard let model = resolvedBuiltInModel else {
                        throw LocalServerDiscovery.DiscoveryError.unreachable("No local model is configured in Settings → Local Models.")
                    }
                    let supportsVision = LocalModelCatalog.builtInRecord(for: model.name)?.capabilities.images ?? false
                    let supportsTools = model.engine == .vmlx || model.engine == .nano
                    let (_, messages, toolsJSON) = LocalOpenAIRequest.parse(
                        from: body,
                        supportsVision: supportsVision,
                        supportsTools: supportsTools
                    )
                    let useUnfiltered = UserDefaults.standard.bool(forKey: AppSettings.Key.unfilteredLocal.rawValue)
                    let lora = useUnfiltered ? model.unfilteredLora : nil
                    let effort = AppSettings.localReasoningEffort(in: .standard)
                    let reply = try await supervisor.answer(
                        messages,
                        with: model,
                        lora: lora,
                        reasoningEffort: effort,
                        toolsJSON: toolsJSON
                    )
                    var responseMessage: [String: Any] = ["role": "assistant", "content": reply.text]
                    if let thinking = reply.thinking, !thinking.isEmpty {
                        responseMessage["reasoning_content"] = thinking
                    }
                    if !reply.toolCalls.isEmpty {
                        responseMessage["tool_calls"] = reply.toolCalls.map { call -> [String: Any] in
                            [
                                "id": call.id,
                                "type": "function",
                                "function": [
                                    "name": call.name,
                                    "arguments": call.argumentsJSON,
                                ],
                            ]
                        }
                    }
                    let payload: [String: Any] = [
                        "id": "chatcmpl-\(UUID().uuidString.prefix(12).lowercased())",
                        "object": "chat.completion",
                        "created": Int(Date.now.timeIntervalSince1970),
                        "model": model.name,
                        "choices": [[
                            "index": 0,
                            "message": responseMessage,
                            "finish_reason": reply.finishReason,
                        ]],
                    ]
                    return try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
                },
                nearModels: {
                    let (route, preferredID, cachedModels): (NearRoute?, String, [NearModel]) = await MainActor.run {
                        let settings = AppSettings.standard
                        let resolved: NearRoute?
                        if settings.nearTor {
                            resolved = supervisor.torSocket.map {
                                .tor(socket: $0, near: Chat.newIdentity(), intel: Chat.newIdentity())
                            }
                        } else {
                            resolved = .direct
                        }
                        return (resolved, settings.nearModel, nearMode.models)
                    }
                    let list: [NearModel]
                    if let route, let live = try? await near.models(route: route), !live.isEmpty {
                        list = live
                    } else {
                        list = cachedModels.isEmpty ? NearModel.defaultCatalog : cachedModels
                    }
                    let ordered: [NearModel]
                    if let preferred = list.first(where: { $0.id == preferredID }) {
                        ordered = [preferred] + list.filter { $0.id != preferredID }
                    } else {
                        ordered = list
                    }
                    return try NearModel.openAIModelsJSON(for: ordered)
                },
                nearComplete: { body in
                    let (route, proofAge, defaultModel, allowedModels, requireSignature): (NearRoute?, ProofFreshness, String, Set<String>, Bool) = await MainActor.run {
                        let settings = AppSettings.standard
                        let resolved: NearRoute?
                        if settings.nearTor {
                            resolved = supervisor.torSocket.map {
                                .tor(socket: $0, near: Chat.newIdentity(), intel: Chat.newIdentity())
                            }
                        } else {
                            resolved = .direct
                        }
                        return (
                            resolved,
                            settings.proofFreshness,
                            settings.nearModel,
                            nearMode.allowedModelIDs,
                            settings.nearRequireSignature
                        )
                    }
                    guard let route else {
                        throw LocalServerDiscovery.DiscoveryError.unreachable("Start Cloak to route NEAR AI through Tor, or turn off Tor for NEAR in Settings.")
                    }
                    do throws(NearStop) {
                        let data = try await near.complete(
                            defaultModel: defaultModel,
                            allowedModels: allowedModels,
                            route: route,
                            proofAge: proofAge,
                            key: { try NearKeychain.key() },
                            body: body,
                            requireSignature: requireSignature
                        )
                        await MainActor.run { nearMode.noteKeyVerified() }
                        return data
                    } catch {
                        if error.kind == .key {
                            await MainActor.run { nearMode.noteKeyRejected() }
                        }
                        throw error
                    }
                },
                veniceModels: {
                    let (useTor, allTiers, identity) = await MainActor.run {
                        (AppSettings.standard.tokenTor, AppSettings.standard.veniceAllTiers, Chat.newIdentity())
                    }
                    let transport = Remote.veniceTransport(identity: identity) {
                        if useTor {
                            try await supervisor.venice($0)
                        } else {
                            try await supervisor.veniceDirect($0)
                        }
                    }
                    let models = try await Venice.models(transport: transport)
                        .filter { !$0.remapped && !$0.offline && ($0.tier.isVenicePrivate || allTiers) }
                    let items: [[String: Any]] = models.map { model in
                        [
                            "id": model.id,
                            "object": "model",
                            "owned_by": "venice-ai",
                            "pricing": ["input": model.input, "output": model.output],
                        ]
                    }
                    let payload: [String: Any] = ["object": "list", "data": items]
                    return try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
                },
                veniceComplete: { body, identity in
                    let (useTor, pays) = await MainActor.run {
                        (AppSettings.standard.tokenTor, AppSettings.standard.venicePays)
                    }
                    let exchange: Exchange = { request, keep in
                        if useTor {
                            try await supervisor.exchange(request: request, keep: keep)
                        } else {
                            try await supervisor.exchangeDirect(request: request, keep: keep)
                        }
                    }
                    let transport = Remote.veniceTransport(identity: identity) {
                        if useTor {
                            try await supervisor.venice($0)
                        } else {
                            try await supervisor.veniceDirect($0)
                        }
                    }
                    let auth: VeniceAuth
                    switch pays {
                    case .key:
                        auth = .key(try ProviderKeychain.venice.key())
                    case .wallet:
                        guard let address = try await VeniceWalletKeychain.address() else {
                            throw LocalServerDiscovery.DiscoveryError.unreachable("Create and fund your Venice Base USDC wallet in Funds first.")
                        }
                        auth = .wallet(Remote.veniceSigner(address: address, key: { try VeniceWalletKeychain.key() }, exchange: exchange))
                    }
                    return try await Venice(auth: auth, transport: transport).complete(body: body)
                },
                venicePays: {
                    UserDefaults.standard
                        .string(forKey: AppSettings.Key.venicePays.rawValue)
                        .flatMap(VeniceChat.Pays.init) ?? .wallet
                },
                preferredVeniceModel: {
                    guard let data = UserDefaults.standard.data(forKey: AppSettings.Key.veniceModel.rawValue),
                        let choice = try? JSONDecoder().decode(VeniceChoice.self, from: data)
                    else { return nil }
                    return choice.id
                },
                surplusModels: {
                    let (useTor, identity) = await MainActor.run {
                        (AppSettings.standard.tokenTor, Chat.newIdentity())
                    }
                    let transport = Remote.surplusTransport(identity: identity) {
                        if useTor {
                            try await supervisor.surplus($0)
                        } else {
                            try await supervisor.surplusDirect($0)
                        }
                    }
                    let models = try await Surplus.models(transport: transport)
                    let items: [[String: Any]] = models.map { model in
                        [
                            "id": model.id,
                            "object": "model",
                            "owned_by": "surplus-intelligence",
                            "pricing": ["input": model.inputPerMillion, "output": model.outputPerMillion],
                        ]
                    }
                    let payload: [String: Any] = ["object": "list", "data": items]
                    return try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
                },
                surplusComplete: { body, identity in
                    if let mode = await MainActor.run(body: { self.madeChat?.surplusMode }) {
                        return try await mode.completeForDoor(body: body, identity: identity)
                    }
                    // Fallback when Chat has not been constructed yet: still enforce
                    // SurplusPaymentGuard + SpendPolicy.perCallLimit strictly fail-closed.
                    let (useTor, pays, privacyLevel, requireZDR, trustedOnly, objective, capMicro, preferExactUsage, existingGuard) = await MainActor.run {
                        let s = AppSettings.standard
                        let policy = AppSettings.spendPolicy(in: .standard)
                        let effectiveCap = policy.enabled
                            ? min(s.surplusMaxTurnMicroUSD, policy.perCallLimitMicroUSD)
                            : s.surplusMaxTurnMicroUSD
                        return (
                            s.tokenTor,
                            s.surplusPays,
                            s.surplusPrivacyLevel,
                            s.surplusRequireZDR,
                            s.surplusTrustedOnly,
                            s.surplusRouteObjective,
                            effectiveCap,
                            s.surplusPreferExactUsage,
                            s.surplusUncertainPayment
                        )
                    }
                    let exchange: Exchange = { request, keep in
                        if useTor {
                            try await supervisor.exchange(request: request, keep: keep)
                        } else {
                            try await supervisor.exchangeDirect(request: request, keep: keep)
                        }
                    }
                    let transport = Remote.surplusTransport(identity: identity) {
                        if useTor {
                            try await supervisor.surplus($0)
                        } else {
                            try await supervisor.surplusDirect($0)
                        }
                    }
                    let auth: SurplusAuth
                    var allowanceMicro: UInt64 = 0
                    var walletAddress: String?
                    var beforeFunds: Amount?
                    switch pays {
                    case .key:
                        guard let key = try? ProviderKeychain.surplus.key(), !key.isEmpty else {
                            throw SurplusStop(.badKey, sent: false, "Surplus API key not saved in Keychain")
                        }
                        auth = .key(key)
                    case .wallet:
                        if let existingGuard, existingGuard.expiresAt > .now {
                            throw SurplusStop(.uncertainPaymentPending, sent: false, "earlier signed x402 authorization still pending")
                        }
                        guard let address = try await SurplusWalletKeychain.address() else {
                            throw SurplusStop(.noFunds, sent: false, "Create and fund your Surplus Base USDC wallet in Settings → Cloud → Surplus first.")
                        }
                        walletAddress = address
                        if let status = try? await Remote.surplusPermit2Status(address: address, exchange: exchange) {
                            allowanceMicro = status.permit2Allowance.units
                            beforeFunds = status.usdcBalance
                        }
                        auth = .wallet(
                            Remote.veniceSigner(address: address, key: { try SurplusWalletKeychain.key() }, exchange: exchange),
                            permit2Typed: { typed in
                                try await Remote.surplusPermit2Typed(typed, key: { try SurplusWalletKeychain.key() }, exchange: exchange)
                            }
                        )
                    }
                    let catalog = try? await Surplus.providers(transport: transport)
                    let chatConfig = SurplusChat(
                        model: Surplus.defaultModelID,
                        pays: pays,
                        privacyLevel: privacyLevel,
                        requireZDR: requireZDR,
                        trustedOnly: trustedOnly,
                        routeObjective: objective
                    )
                    let signedFlag = OSAllocatedUnfairLock(initialState: false)
                    do {
                        let result = try await Surplus(auth: auth, transport: transport).complete(
                            body: body,
                            chat: chatConfig,
                            providers: catalog,
                            maxTurnCapMicroUSD: capMicro,
                            preferPermit2Upto: preferExactUsage && allowanceMicro > 0,
                            permit2AllowanceMicroUSD: allowanceMicro,
                            onSigning: { terms in
                                signedFlag.withLock { $0 = true }
                                await MainActor.run {
                                    AppSettings.standard.surplusUncertainPayment = SurplusPaymentGuard(
                                        address: walletAddress,
                                        amount: terms.amount,
                                        beforeUsdc: beforeFunds,
                                        submittedAt: .now,
                                        timeoutSeconds: terms.maxTimeoutSeconds,
                                        scheme: terms.scheme,
                                        nonce: terms.signedNonce
                                    )
                                }
                            }
                        )
                        if signedFlag.withLock({ $0 }) {
                            await MainActor.run { AppSettings.standard.surplusUncertainPayment = nil }
                        }
                        return result.data
                    } catch let stop as SurplusStop {
                        if signedFlag.withLock({ $0 }) {
                            switch stop.kind {
                            case .badKey, .noFunds, .zdrUnavailable, .privacyLevelUnavailable, .modelGone, .notUSDC, .exceedsTurnSpendCap, .permit2AllowanceRequired:
                                await MainActor.run { AppSettings.standard.surplusUncertainPayment = nil }
                            default:
                                break
                            }
                        }
                        throw stop
                    }
                },
                preferredSurplusModel: {
                    guard let data = UserDefaults.standard.data(forKey: AppSettings.Key.surplusModel.rawValue),
                        let choice = try? JSONDecoder().decode(SurplusChoice.self, from: data)
                    else { return Surplus.defaultModelID }
                    return choice.id
                },
                preferredModel: { payment in
                    switch payment {
                    case .zkapi:
                        return AppSettings.vModel(in: .standard)
                    case .tempo:
                        return UserDefaults.standard.string(forKey: Wallet.modelKey) ?? Wallet.defaultModel
                    case .venice:
                        guard let data = UserDefaults.standard.data(forKey: AppSettings.Key.veniceModel.rawValue),
                            let choice = try? JSONDecoder().decode(VeniceChoice.self, from: data)
                        else { return nil }
                        return choice.id
                    }
                },
                forcedModel: { AppSettings.doorModel(in: .standard) },
                spendLedger: SpendLedger(file: Launch.layout.wallet.appending(path: "spend-receipts.json")),
                spendPolicy: { AppSettings.spendPolicy(in: .standard) },
                privacyPolicy: { AppSettings.doorPrivacyPolicy(in: .standard) },
                privacyPolicyForProject: { projectID in
                    AppSettings.doorPrivacyPolicy(forProjectID: projectID, in: .standard)
                },
                routeTransportDescription: { route in
                    let defaults = UserDefaults.standard
                    let nearTor = defaults.bool(forKey: AppSettings.Key.nearTor.rawValue)
                    let tokenTor = defaults.object(forKey: AppSettings.Key.tokenTor.rawValue) as? Bool ?? AppSettings.defaultTokenTor
                    switch route {
                    case .local:
                        if let ext = AppSettings.externalLocalSelection(in: defaults) {
                            return "Another app on this Mac · \(ext.serverName)"
                        }
                        return "On this Mac"
                    case .near:
                        return nearTor
                            ? "Tor · hardware-attested NEAR enclave · \(Near.encryptionLabel)"
                            : "Direct HTTPS · hardware-attested NEAR enclave · \(Near.encryptionLabel)"
                    case .venice:
                        return tokenTor ? "Tor · Venice AI" : "Direct HTTPS · Venice AI"
                    case .surplus:
                        return tokenTor ? "Tor · Surplus Intelligence" : "Direct HTTPS · Surplus Intelligence"
                    case .tempo:
                        let base = tokenTor ? "Tor · Boundless (Tempo USDC.e)" : "Direct HTTPS · Boundless (Tempo USDC.e)"
                        return AppSettings.boundlessAttribution(in: defaults) ? "\(base) · User-Agent: Cloak" : base
                    case .zkapi:
                        return "Tor · fresh circuit · unlinkable zkAPI"
                    }
                },
                boundlessAttribution: { AppSettings.boundlessAttribution(in: .standard) },
                neuralDetector: NeuralPIIManager.shared.detector,
                autoFailoverRoutes: { primary in
                    guard AppSettings.smartAutoFailover(in: .standard), primary.isCloud else { return [] }
                    let profile = AppSettings.securityProfile(in: .standard)
                    let preset = UserDefaults.standard.string(forKey: AppSettings.Key.smartPrivatePreset.rawValue)
                        .flatMap(SmartPrivatePreset.init(rawValue:)) ?? .coding
                    let availability = PrivateCloudAvailability(
                        nearReady: true, veniceReady: true, surplusReady: true, boundlessReady: true, zkapiReady: true)
                    let plan = SmartPrivateRouter.plan(
                        preset: preset,
                        availability: availability,
                        profile: profile,
                        health: SmartRouterHealthTracker.shared.snapshot())
                    return plan.orderedRails.compactMap { rail -> Door.MacRoute? in
                        let mapped: Door.MacRoute = switch rail {
                        case .near: .near
                        case .venice: .venice
                        case .surplus: .surplus
                        case .boundless: .tempo
                        case .zkapi: .zkapi
                        }
                        return mapped == primary ? nil : mapped
                    }
                },
                onRailOutcome: { route, succeeded, errorCode in
                    let rail: PrivateCloudRail? = switch route {
                    case .near: .near
                    case .venice: .venice
                    case .surplus: .surplus
                    case .tempo: .boundless
                    case .zkapi: .zkapi
                    case .local: nil
                    }
                    guard let rail else { return }
                    if succeeded {
                        SmartRouterHealthTracker.shared.recordSuccess(for: rail)
                    } else if let errorCode, let kind = SmartRouterFailureKind.classify(errorCode: errorCode) {
                        SmartRouterHealthTracker.shared.recordFailure(for: rail, kind: kind)
                    }
                },
                contextProvider: { appProjectID in
                    let defaults = UserDefaults.standard
                    let allProjects = AppSettings.projectProfiles(in: defaults)
                    let scopedProject: ProjectProfile? = if let appProjectID {
                        allProjects.first { $0.id == appProjectID }
                    } else {
                        AppSettings.activeProjectProfile(in: defaults)
                    }
                    let folders = ProjectProfileResolver.effectiveApprovedFolders(
                        active: scopedProject,
                        globalFolders: AppSettings.localApprovedFolders(in: defaults)
                    )
                    let memoryEnabled = AppSettings.localUseMemory(in: defaults)
                    let syncHermes = AppSettings.localSyncHermesMemory(in: defaults)
                    let memory = memoryEnabled
                        ? LocalMemoryStore().load(syncHermes: syncHermes)
                        : LocalMemoryStore.Contents()
                    return LocalContextSnapshot(
                        approvedFolders: folders,
                        profile: PortableAIProfileStore.shared.load(),
                        sharedProfileCategories: AppSettings.localSharedProfileCategories(in: defaults),
                        memoryEnabled: memoryEnabled,
                        memory: memory,
                        scopedProject: scopedProject,
                        ragIndex: .shared
                    )
                }),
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
    }()
    /// The door's latest open or close, which the next one waits for, so
    /// the two never cross: the app's own as Cloak starts and stops, and
    /// Agents' Try Again.
    var doorTurn: Task<Void, Never>?
    var server: ControlServer?
    let logger = Logger(subsystem: "sh.regents.cloak.app", category: "app")

    /// Immediately releases any local LLM weights currently held in Apple Silicon unified memory.
    func unloadLocalModels() {
        supervisor.unloadLocalModels()
    }
}
