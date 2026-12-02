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
import WidgetKit

/// The menu-bar app: one supervisor, each model's download, its menu, its
/// Chat, Agents, Details and Settings windows, the quick prompt,
/// Chat's Modes page on the first launch, NEAR mode's helper, the one way to
/// V's payer, the door other apps and the agent in the guest send through
/// while Cloak is Running, its AppleScript
/// commands (`StartCommand` and the others), the control channel `cloak`
/// uses to drive the same supervisor, and its updater (`Updates`).
@main
struct RegentsCloakApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var app

    // The menu is AppKit's (`StatusMenu`), and the Settings window is the
    // app's own (`SettingsView`); this scene shows nothing. Command-comma
    // opens Settings while one of the app's windows is in front, and these
    // menu commands are indexed by macOS 26/27 Spotlight search.
    var body: some Scene {
        Settings { EmptyView() }
            .commands {
                CommandGroup(after: .appInfo) {
                    Button("Credits & Open Source…") { app.showCredits() }
                }
                CommandGroup(replacing: .appSettings) {
                    Button("Settings…") { app.showSettings() }
                        .keyboardShortcut(",")
                }
                CommandGroup(replacing: .newItem) {
                    Button("New Private Chat") { app.openNewChat(mode: nil) }
                        .keyboardShortcut("n")
                    Divider()
                    Button("Local Mode") { app.openNewChat(mode: .llama) }
                        .keyboardShortcut("1")
                    Button("NEAR AI Gateway") { app.openNewChat(mode: .near) }
                        .keyboardShortcut("2")
                        .disabled(!AppSettings.standard.securityProfile.allowsNear)
                    Button("Token Inference") { app.openNewChat(mode: .token) }
                        .keyboardShortcut("3")
                        .disabled(!AppSettings.standard.securityProfile.allowsTokenInference)
                    Button("zkAPI Anon Inference") { app.openNewChat(mode: .v) }
                        .keyboardShortcut("4")
                        .disabled(!AppSettings.standard.securityProfile.allowsZkAPI)
                }
                CommandMenu("Cloak") {
                    Button(app.supervisor.phase == .running ? "Pause Cloak" : "Start Cloak") {
                        app.handleWidgetCommand(app.supervisor.phase == .running ? .pause : .start)
                    }
                    .keyboardShortcut("s")
                    .disabled(!AppSettings.standard.securityProfile.allowsAnyCloud && app.supervisor.phase != .running)
                    Button("Toggle Cover Traffic") { app.handleWidgetCommand(.toggleCover) }
                        .disabled(!AppSettings.standard.securityProfile.allowsAnyCloud || AppSettings.standard.securityProfile.enforcesTorAndCover)
                    Divider()
                    Button("Floating Quick Bar") { app.toggleQuickBar() }
                    Button("Funds…") { app.showFunds() }
                        .disabled(!AppSettings.standard.securityProfile.allowsAnyCloud)
                    Button("Take a Tour…") { app.showTour() }
                        .keyboardShortcut("/")
                }
            }
    }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    /// The app's one delegate, for its AppleScript commands: SwiftUI puts
    /// its own in `NSApp.delegate`.
    private(set) static var current: AppDelegate!

    let supervisor = Launch.supervisor
    /// One for each model that answers Local Llama chats, smallest first.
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
    private lazy var nearMode = NearMode(near: near, supervisor: supervisor, settings: .standard)
    private let menuBarIndicator = MenuBarIndicator()
    /// Made at its window's first show or the quick prompt's first Return.
    private var madeChat: Chat?
    /// In-memory cloud request receipts recorded by Chat during this session (used by Trust & Proofs).
    var chatSentCloudReceipts: [SentCloudReceipt] {
        madeChat.map { Array($0.sentCloudReceipts.values) } ?? []
    }
    private var conversations: Chat {
        if let madeChat { return madeChat }
        let chat = Chat(
            supervisor: supervisor, settings: .standard, folder: Launch.layout.conversations, wallet: Launch.layout.wallet,
            queue: Launch.payQueue, door: door, nearMode: nearMode, downloads: downloads, adapterDownloads: adapterDownloads)
        chat.onAnswerArrived = { [weak self] _ in
            guard let self else { return }
            if !self.chat.isVisibleAndKey {
                self.menuBarIndicator.hasUnreadAnswer = true
            }
        }
        madeChat = chat
        return chat
    }
    /// Something a restart would cut is under way, the one answer to it: a
    /// request at the door; in Chat, a message being reworded, sent or
    /// answered on this Mac, or an agent's task; with V's wallet or Token
    /// Inference's, a press, a read or money on its way. Before Chat is made
    /// there is none of Chat's.
    private var underWay: Bool {
        door.underWay
            || madeChat.map { chat in
                chat.autoStarting != nil || chat.rewording != nil || !chat.sending.isEmpty || !chat.answering.isEmpty || !chat.agent.runs.isEmpty
                    || chat.payer.working > 0 || chat.payer.reading || chat.payer.moving
                    || chat.wallet.working > 0 || chat.wallet.presence == .creating
                    || chat.veniceMode.working > 0 || !chat.veniceMode.partial.isEmpty
                    || chat.arcMode.working
            } == true
    }
    private lazy var chat: AppWindow = {
        let window = AppWindow { [unowned self] in
            #if DARKBLOOM
            let showServing: (() -> Void)? = { self.showDarkbloom() }
            #else
            let showServing: (() -> Void)? = nil
            #endif
            return ChatView.window(
                conversations, showDetails: { self.showDetails() }, showAgents: { self.showAgents() },
                showNearSettings: { self.showPrivateCloudSettings(.near) }, showLlamaSettings: { self.showLocalModelsSettings(.models) },
                showLocalAccessSettings: { self.showLocalModelsSettings(.localAccess) },
                showAdvancedSettings: { self.showGeneralSettings(.advanced) },
                showServingSettings: showServing)
        }
        window.onBecomeKey = { [weak self] in
            self?.menuBarIndicator.hasUnreadAnswer = false
        }
        window.onWillClose = { [weak self] in
            self?.madeChat?.voice.stopAll()
        }
        return window
    }()
    private let folderRAGWatcher = LocalFolderRAGWatcher()
    #if DARKBLOOM
    /// Made at its window's first show (or at launch when Darkbloom is installed);
    /// UI SSE follows Darkbloom only while Inference Serving Settings is open, while
    /// `darkbloomQoSMonitor` keeps OS power/thermal/quiet-hours guardrails active in the background.
    private var madeDarkbloomMode: DarkbloomMode?
    private let darkbloomQoSMonitor = DarkbloomQoSMonitor()
    private var darkbloomMode: DarkbloomMode {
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
        showSettings(on: .serving)
        publishWidgetSnapshot()
    }
    #endif
    private let settingsSelection = SettingsView.Selection()
    private lazy var settings: AppWindow = {
        let window = AppWindow { [unowned self, supervisor, prompt, door, updates, nearMode, download, downloads, adapterDownloads, settingsSelection] in
            let chat = self.conversations
            #if DARKBLOOM
            return SettingsView.window(
                .standard, prompt: prompt, supervisor: supervisor, door: door, updates: updates, near: nearMode,
                wallet: chat.wallet, veniceMode: chat.veniceMode, arcMode: chat.arcMode, payer: chat.payer,
                download: download, downloads: downloads, adapterDownloads: adapterDownloads,
                darkbloom: self.darkbloomMode,
                openDoor: { self.turnDoor() }, showChat: { self.showChat() }, showFunds: { self.showFunds() }, showTour: { self.showTour() },
                selection: settingsSelection)
            #else
            return SettingsView.window(
                .standard, prompt: prompt, supervisor: supervisor, door: door, updates: updates, near: nearMode,
                wallet: chat.wallet, veniceMode: chat.veniceMode, arcMode: chat.arcMode, payer: chat.payer,
                download: download, downloads: downloads, adapterDownloads: adapterDownloads,
                openDoor: { self.turnDoor() }, showChat: { self.showChat() }, showFunds: { self.showFunds() }, showTour: { self.showTour() },
                selection: settingsSelection)
            #endif
        }
        #if DARKBLOOM
        window.onWillClose = { [weak self] in
            self?.madeDarkbloomMode?.close()
        }
        window.onBecomeKey = { [weak self] in
            guard let self, self.settingsSelection.pane == .serving else { return }
            self.madeDarkbloomMode?.open()
        }
        #endif
        return window
    }()
    private lazy var credits = AppWindow { CreditsView.window() }
    private var recommendedChatDownload: ModelDownload? {
        let chatDownloads = downloads.filter { !$0.rewords }
        return chatDownloads.first(where: { $0.fits && $0.model.engine == .vmlx })
            ?? chatDownloads.first(where: \.fits)
            ?? chatDownloads.first
    }

    private func readyQuickBarCloudProvider() -> String? {
        let settings = AppSettings.standard
        guard settings.securityProfile.allowsAnyCloud else { return nil }
        let nearReady = settings.securityProfile.allowsNear && nearMode.sendBlock == nil
        let veniceReady: Bool = {
            guard settings.securityProfile.allowsTokenInference else { return false }
            guard !settings.tokenTor || supervisor.phase == .running else { return false }
            guard let vm = madeChat?.veniceMode else { return false }
            switch settings.venicePays {
            case .key: return vm.hasKey == true
            case .wallet: return vm.presence.address != nil
            }
        }()
        if settings.doorPayment == .near {
            if nearReady { return "NEAR AI" }
            if veniceReady { return "Venice" }
        } else {
            if veniceReady { return "Venice" }
            if nearReady { return "NEAR AI" }
        }
        return nil
    }

    private static func extractOpenAIReply(from data: Data) -> String? {
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let choices = root["choices"] as? [[String: Any]],
              let first = choices.first,
              let message = first["message"] as? [String: Any]
        else { return nil }
        if let content = message["content"] as? String {
            return content.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        if let parts = message["content"] as? [[String: Any]] {
            let joined = parts.compactMap { $0["text"] as? String }.joined()
            return joined.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return nil
    }

    private lazy var prompt: QuickPrompt = makeQuickPrompt()
    private lazy var servicesProvider = CloakServicesProvider { [unowned self] attachedText, autoPrompt in
        self.prompt.present(withAttachedContext: attachedText, autoPrompt: autoPrompt)
    }

    private func makeQuickPrompt() -> QuickPrompt {
        QuickPrompt(
            settings: .standard,
            capabilities: { [unowned self] in
                let chatDownloads = self.downloads.filter { !$0.rewords }
                let hasLocal = chatDownloads.contains { $0.state == .installed }
                    || AppSettings.externalLocalSelection(in: .standard) != nil
                let isDownloading = chatDownloads.contains { $0.isUnderWay }
                let recTitle = self.recommendedChatDownload.map {
                    LocalModelCatalog.builtInRecord(for: $0.model.name)?.name ?? $0.model.name
                } ?? "Inkling 2 Mini"
                if AppSettings.standard.securityProfile.allowsNear && self.nearMode.hasKey == nil {
                    Task { try? await self.nearMode.find() }
                }
                return QuickBarCapabilities(
                    hasLocalModel: hasLocal,
                    isDownloadingLocalModel: isDownloading,
                    recommendedLocalModelTitle: recTitle,
                    privateCloudProvider: self.readyQuickBarCloudProvider()
                )
            },
            startRecommendedDownload: { [unowned self] in
                self.recommendedChatDownload?.start()
            },
            openLocalModels: { [unowned self] in
                self.showLocalModelsSettings(.models)
            },
            instantAnswer: { [unowned self] text, route, onStage, onPartial in
                switch route {
                case .local:
                    let installed = self.downloads.filter { !$0.rewords && $0.state == .installed }
                    let preferredName = AppSettings.standard.answerModel
                    let chosen = installed.first { $0.model.name == preferredName }?.model ?? installed.first?.model
                    guard let model = chosen else { return nil }
                    let answer = try await self.supervisor.answer(
                        [.user(text)],
                        with: model,
                        reasoningEffort: .fast,
                        onStage: onStage,
                        onPartial: onPartial
                    )
                    return QuickBarAnswer(text: answer.text, route: .local, providerLabel: nil, scrubbedSecretCount: 0)

                case .privateCloud:
                    let settings = AppSettings.standard
                    guard settings.securityProfile.allowsAnyCloud,
                          let provider = self.readyQuickBarCloudProvider()
                    else {
                        throw LocalServerDiscovery.DiscoveryError.unreachable(
                            "Private Cloud is unavailable with the '\(settings.securityProfile.title)' security profile."
                        )
                    }
                    let payload: [String: Any] = [
                        "messages": [["role": "user", "content": text]],
                        "stream": false,
                    ]
                    let body = try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
                    let responseData: Data
                    if provider == "NEAR AI" {
                        let nearRoute: NearRoute
                        if settings.nearTor {
                            guard let socket = self.supervisor.torSocket else {
                                throw LocalServerDiscovery.DiscoveryError.unreachable("Start Cloak to route NEAR AI through Tor.")
                            }
                            nearRoute = .tor(socket: socket, near: Chat.newIdentity(), intel: Chat.newIdentity())
                        } else {
                            nearRoute = .direct
                        }
                        let near = self.near
                        let defaultModel = settings.nearModel
                        let allowedModels = self.nearMode.allowedModelIDs
                        let proofAge = settings.proofFreshness
                        let requireSignature = settings.nearRequireSignature
                        responseData = try await near.complete(
                            defaultModel: defaultModel,
                            allowedModels: allowedModels,
                            route: nearRoute,
                            proofAge: proofAge,
                            key: { try NearKeychain.key() },
                            body: body,
                            requireSignature: requireSignature
                        )
                    } else {
                        let useTor = settings.tokenTor
                        let identity = Chat.newIdentity()
                        let exchange: Exchange = { request, keep in
                            if useTor {
                                try await self.supervisor.exchange(request: request, keep: keep)
                            } else {
                                try await self.supervisor.exchangeDirect(request: request, keep: keep)
                            }
                        }
                        let transport = Remote.veniceTransport(identity: identity) {
                            if useTor {
                                try await self.supervisor.venice($0)
                            } else {
                                try await self.supervisor.veniceDirect($0)
                            }
                        }
                        let auth: VeniceAuth
                        switch settings.venicePays {
                        case .key:
                            auth = .key(try ProviderKeychain.venice.key())
                        case .wallet:
                            guard let address = try await VeniceWalletKeychain.address() else {
                                throw LocalServerDiscovery.DiscoveryError.unreachable("Create and fund your Venice Base USDC wallet in Funds first.")
                            }
                            auth = .wallet(Remote.veniceSigner(address: address, key: { try VeniceWalletKeychain.key() }, exchange: exchange))
                        }
                        var veniceBody = payload
                        if let preferred = settings.veniceModel?.id.trimmingCharacters(in: .whitespacesAndNewlines),
                           !preferred.isEmpty {
                            veniceBody["model"] = preferred
                        }
                        let veniceData = try JSONSerialization.data(withJSONObject: veniceBody, options: [.withoutEscapingSlashes])
                        responseData = try await Venice(auth: auth, transport: transport).complete(body: veniceData)
                    }
                    guard let reply = Self.extractOpenAIReply(from: responseData), !reply.isEmpty else {
                        throw LocalServerDiscovery.DiscoveryError.unreachable("\(provider) returned an empty reply.")
                    }
                    return QuickBarAnswer(text: reply, route: .privateCloud, providerLabel: provider, scrubbedSecretCount: 0)
                }
            },
            hand: { [unowned self] text in
                conversations.compose(text)
                showChat()
            }
        )
    }
    private var menu: StatusMenu?
    /// Made at launch, with the menu.
    private lazy var updates = Updates()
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
                    let (_, messages, toolsJSON) = AppDelegate.parseOpenAILocalMessages(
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
                        throw LocalServerDiscovery.DiscoveryError.unreachable("Start Cloak to route NEAR AI Gateway through Tor, or turn off Tor for NEAR in Settings.")
                    }
                    return try await near.complete(
                        defaultModel: defaultModel,
                        allowedModels: allowedModels,
                        route: route,
                        proofAge: proofAge,
                        key: { try NearKeychain.key() },
                        body: body,
                        requireSignature: requireSignature
                    )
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
                preferredVeniceModel: {
                    guard let data = UserDefaults.standard.data(forKey: AppSettings.Key.veniceModel.rawValue),
                        let choice = try? JSONDecoder().decode(VeniceChoice.self, from: data)
                    else { return nil }
                    return choice.id
                },
                preferredModel: { payment in
                    switch payment {
                    case .zkapi:
                        return AppSettings.vModel(in: .standard)
                    case .tempo:
                        return UserDefaults.standard.string(forKey: Wallet.modelKey) ?? Wallet.defaultModel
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
                            return "Local server (127.0.0.1) · \(ext.serverName)"
                        }
                        return "On this Mac (local worker)"
                    case .near:
                        return nearTor
                            ? "Tor · hardware-attested NEAR enclave · \(Near.encryptionLabel)"
                            : "Direct HTTPS · hardware-attested NEAR enclave · \(Near.encryptionLabel)"
                    case .venice:
                        return tokenTor ? "Tor · Venice AI" : "Direct HTTPS · Venice AI"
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
                        nearReady: true, veniceReady: true, boundlessReady: true, zkapiReady: true)
                    let plan = SmartPrivateRouter.plan(
                        preset: preset,
                        availability: availability,
                        profile: profile,
                        health: SmartRouterHealthTracker.shared.snapshot())
                    return plan.orderedRails.compactMap { rail -> Door.MacRoute? in
                        let mapped: Door.MacRoute = switch rail {
                        case .near: .near
                        case .venice: .venice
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
                }),
            port: { AppSettings.standard.doorPort })
        instance.onSecretTripwire = { prompt in
            guard AppSettings.standard.doorTripwireHUD else { return .block }
            return await PrivacyTripwireHUDController.shared.decide(for: prompt)
        }
        return instance
    }()
    /// The door's latest open or close, which the next one waits for, so
    /// the two never cross: the app's own as Cloak starts and stops, and
    /// Agents' Try Again.
    private var doorTurn: Task<Void, Never>?
    private var server: ControlServer?
    private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "app")

    func applicationDidFinishLaunching(_ notification: Notification) {
        // A write to a worker or a guest connection that has gone must fail
        // (the callers handle that), not end Cloak, as the signal's default
        // would. `cloak-host` and the worker do the same.
        signal(SIGPIPE, SIG_IGN)
        // Help shows after a second's rest on a control, not the system's two.
        UserDefaults.standard.register(defaults: ["NSInitialToolTipDelay": 1000])
        NSWindow.allowsAutomaticWindowTabbing = false
        Self.current = self
        // With "quit" below, the two ends of a run in the Mac's log: a run
        // with no "quit" ended some other way (`app/log.sh`).
        logger.notice("opened \(Launch.manifest.release, privacy: .public) (\(Launch.manifest.build, privacy: .public))")
        if AppSettings.standard.doorNeuralPII {
            NeuralPIIManager.shared.refreshInstallState(loadIfPresent: true)
        }
        door.setPaused(AppSettings.standard.doorPaused)
        menu = StatusMenu(
            supervisor: supervisor, download: download, settings: .standard,
            door: door,
            indicator: menuBarIndicator,
            showChat: showChat, showConnectedApps: showAgents, inspectDoorRequest: inspectDoorRequest, showFunds: showFunds, showTour: showTour,
            showDetails: showDetails, showSettings: showSettings, checkForUpdates: updates.check,
            submitPrompt: { [unowned self] text in
                conversations.compose(text)
                showChat()
            },
            tryCloudModel: { [unowned self] in
                guard AppSettings.standard.securityProfile.allowsAnyCloud else {
                    showSettings(on: .general)
                    return
                }
                let target: Chat.Kind = AppSettings.standard.securityProfile == .anonCloud ? .v : .near
                if conversations.isOpen {
                    conversations.selectMode(target)
                } else {
                    conversations.kind = target
                }
                showChat()
                publishWidgetSnapshot()
            },
            selectMode: { [unowned self] mode in
                if conversations.isOpen {
                    conversations.selectMode(mode)
                } else if conversations.isModeAllowed(mode) {
                    conversations.kind = mode
                }
                publishWidgetSnapshot()
            },
            activeMode: { [unowned self] in
                madeChat?.kind ?? .llama
            },
            fundsBadge: { [unowned self] in
                guard let chat = madeChat else { return nil }
                return UnifiedBalanceBuilder.snapshot(
                    settings: .standard,
                    wallet: chat.wallet,
                    veniceMode: chat.veniceMode,
                    arcMode: chat.arcMode,
                    payer: chat.payer,
                    nearMode: nearMode
                ).menuBadge
            },
            menuStatusSnapshot: { [unowned self] in
                let chatLocal = madeChat?.activeLocalRequestCount ?? 0
                let chatCloud = madeChat?.activeCloudRequestCount ?? 0
                let doorLocal = door.activeLocalRequestCount
                let doorCloud = door.activeCloudRequestCount
                let transcribing = madeChat?.isTranscribingLocally ?? false
                let activeLocalMissing: Bool = {
                    if AppSettings.standard.externalLocalSelection != nil { return false }
                    if let chat = madeChat {
                        return chat.llamaBlock != nil
                    }
                    return download.state != .installed
                }()
                let downloadingAny = download.isUnderWay
                    || (madeChat?.downloads.contains(where: \.isUnderWay) ?? false)
                return CloakMenuStatus.Snapshot(
                    localRequests: chatLocal + doorLocal,
                    cloudRequests: chatCloud + doorCloud,
                    transcribingLocally: transcribing,
                    torStarting: supervisor.phase.state == .preparing,
                    torStartingStep: supervisor.startStep?.menuTitle,
                    torNeedsAttention: supervisor.phase.state == .needsAttention,
                    connectedAppsPaused: door.isPaused,
                    localModelMissing: activeLocalMissing,
                    modelDownloading: downloadingAny,
                    servingActive: menuBarIndicator.isDarkbloomServing)
            })
        Task { [door] in
            for await paused in Observations({ AppSettings.standard.doorPaused }) {
                door.setPaused(paused)
            }
        }
        if !Places.isDev {
            startWidgetSync()
            registerWidgetCommandObserver()
        }
        // Made now, so the shortcut chosen works from launch.
        _ = prompt
        // Authoritative Local Only choke point: block VM/Tor starts from CLI, AppleScript,
        // widgets, and UI alike whenever the active Security Profile forbids cloud traffic.
        supervisor.allowStart = { AppSettings.standard.securityProfile.allowsAnyCloud }
        // The agent's model requests from the guest come in at the door.
        supervisor.door = { [door] socket in door.accept(guest: socket) }
        Task { [door] in await door.refreshSpendSnapshot() }
        do {
            server = try ControlServer(path: Places.socket) { [supervisor] request in
                await supervisor.handle(request)
            }
        } catch {
            logger.error("cannot serve the control channel: \(String(describing: error), privacy: .public)")
            Launch.stop("Cloak can't open.", "Quit Cloak, then open it again.")
        }
        // The door is open while Cloak is Running, or immediately when Connected
        // Apps uses a non-VM rail (Local, direct NEAR, or direct Venice); a new port moves it at once.
        Task { [unowned self, supervisor] in
            for await _ in Observations({
                (
                    supervisor.phase == .running,
                    supervisor.phase.state == .stopping,
                    AppSettings.standard.doorPayment,
                    AppSettings.standard.nearTor,
                    AppSettings.standard.tokenTor,
                    AppSettings.standard.securityProfile,
                    AppSettings.standard.doorPort,
                    self.door.apps
                )
            }) {
                turnDoor()
            }
        }
        // Cover Traffic toggles live over Tor without restarting Cloak.
        Task { [supervisor] in
            for await _ in Observations({ (supervisor.phase == .running, AppSettings.standard.cover) }) {
                supervisor.syncCover()
            }
        }
        // Strictly opt-in Clipboard Secret Guard follows its setting live.
        Task {
            for await enabled in Observations({ AppSettings.standard.clipboardSecretGuard }) {
                ClipboardSecretGuard.shared.setEnabled(enabled)
            }
        }
        // Event-driven FSEvents live RAG watcher for approved Local Access & Project Profile folders.
        Task { [folderRAGWatcher] in
            for await folders in Observations({
                ProjectProfileResolver.effectiveApprovedFolders(
                    active: AppSettings.standard.activeProjectProfile,
                    globalFolders: AppSettings.standard.localApprovedFolders
                )
            }) {
                folderRAGWatcher.watch(folders: folders)
            }
        }
        #if DARKBLOOM
        // Keep event-driven Mac QoS guardrails (IOKit AC/battery, Low Power Mode,
        // thermal pressure, quiet hours) active in the background when Darkbloom is installed.
        if Darkbloom.systemFits, FileManager.default.fileExists(atPath: Darkbloom.cli.path) {
            _ = darkbloomMode
        }
        #endif
        // Register system-wide macOS Services ("Ask Cloak Privately",
        // "Scrub Secrets with Cloak", "Rewrite Privately with Cloak").
        NSApp.servicesProvider = servicesProvider
        NSUpdateDynamicServices()
        // Enforcing a stricter Security Profile immediately stops disallowed
        // outbound services (Tor/VM in Local Only, network serving outside Private Cloud).
        Task { [unowned self, supervisor] in
            for await profile in Observations({ AppSettings.standard.securityProfile }) {
                if !profile.allowsAnyCloud,
                    supervisor.phase == .running || supervisor.phase.state == .preparing
                {
                    _ = supervisor.send(.pause)
                }
                if !profile.allowsTokenInference {
                    self.madeChat?.veniceMode.clearSensitiveState()
                    self.madeChat?.wallet.clearSensitiveState()
                }
                if !profile.allowsNear {
                    self.madeChat?.nearMode.clearSensitiveState()
                }
                if profile != .privateCloud {
                    self.madeChat?.arcMode.clearSensitiveState()
                } else if AppSettings.standard.walletTermsAccepted {
                    Task { await self.madeChat?.arcMode.refresh() }
                }
                #if DARKBLOOM
                if !profile.allowsNetworkServing,
                    let dm = self.madeDarkbloomMode,
                    dm.servingMode == .network
                {
                    dm.setServingMode(.localOnly)
                }
                #endif
            }
        }
        // Sleep pauses a run, so a wake finds none running and starts
        // nothing. A worker up for Local Llama chats stays, and rests as
        // ever.
        NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.willSleepNotification, object: nil, queue: .main
        ) { [weak self, supervisor] _ in
            MainActor.assumeIsolated {
                self?.madeChat?.voice.stopAll()
                _ = supervisor.send(.sleep)
            }
        }
        // A minimized window reads "Cloak - Chat" and so on in the Dock;
        // Settings reads "Cloak - Settings" whatever pane it shows. Set as it
        // minimizes, since every change of title resets it.
        NotificationCenter.default.addObserver(
            forName: NSWindow.willMiniaturizeNotification, object: nil, queue: .main
        ) { notification in
            guard let window = notification.object as? ClosingWindow else { return }
            MainActor.assumeIsolated {
                let name = window.contentViewController is NSHostingController<SettingsView> ? "Settings" : window.title
                window.miniwindowTitle = "Cloak - \(name)"
            }
        }
        // Offer to move out of a mounted DMG / Downloads before opening UI.
        if MoveToApplications.promptIfNeeded() { return }

        // Once, on the first launch: open Chat directly on Local mode with the
        // hardware-aware 3-step Welcome Tour (Decision N6b); it starts nothing.
        if !UserDefaults.standard.bool(forKey: Self.welcomed) {
            UserDefaults.standard.set(true, forKey: Self.welcomed)
            if !conversations.recommendedLocalDownload.fits {
                conversations.kind = .near
            }
            conversations.showingTour = true
            showChat()
        } else if AppSettings.standard.depositExpires != nil {
            // Ensure ExpiryGuard is active immediately even when Cloak runs
            // purely in the menu bar without opening Chat or Settings.
            _ = conversations
        }
    }

    /// Reopening Cloak from Spotlight, Finder, or the Dock when no window is
    /// visible opens Chat instead of doing nothing (fixes `LSUIElement`
    /// menu-bar apps feeling unresponsive when the menu icon is behind a notch).
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag { showChat() }
        return true
    }

    /// Handles `cloak://action/<command>` deep links from Control Center controls
    /// and Desktop Widgets. Strictly control-only — never accepts prompt text.
    func application(_ application: NSApplication, open urls: [URL]) {
        for url in urls {
            if url.scheme == "cloak", url.host == "credits" {
                showCredits()
            } else if let command = WidgetBridge.command(from: url) {
                handleWidgetCommand(command)
            }
        }
    }

    /// Opens a fresh private chat, optionally switching to `mode` if permitted by Security Profile.
    func openNewChat(mode: Chat.Kind?) {
        if let mode {
            let resolved: Chat.Kind = conversations.isModeAllowed(mode) ? mode : .llama
            if conversations.isOpen {
                conversations.selectMode(resolved)
            } else {
                conversations.kind = resolved
            }
        } else if conversations.isOpen {
            conversations.newConversation()
        }
        showChat()
        publishWidgetSnapshot()
    }

    /// Executes a privacy-safe control command from Control Center, Desktop
    /// Widgets, Spotlight App Intents, or the menu bar.
    func handleWidgetCommand(_ command: WidgetCommand) {
        let profile = AppSettings.standard.securityProfile
        switch command {
        case .start:
            guard profile.allowsAnyCloud else { return }
            supervisor.send(.start)
        case .pause:
            supervisor.send(.pause)
        case .toggleTor:
            if supervisor.phase == .running || supervisor.phase.state == .preparing {
                supervisor.send(.pause)
            } else if profile.allowsAnyCloud {
                supervisor.send(.start)
            }
        case .enableCover:
            guard profile.allowsAnyCloud else { return }
            AppSettings.standard.cover = true
        case .disableCover:
            guard !profile.enforcesTorAndCover else { return }
            AppSettings.standard.cover = false
        case .toggleCover:
            guard profile.allowsAnyCloud, !profile.enforcesTorAndCover else { return }
            AppSettings.standard.cover.toggle()
        case .newChat:
            openNewChat(mode: nil)
        case .newLocalChat:
            openNewChat(mode: .llama)
        case .newNearChat:
            openNewChat(mode: .near)
        case .newTokenChat:
            openNewChat(mode: .token)
        case .newAnonChat:
            openNewChat(mode: .v)
        case .openFunds:
            guard profile.allowsAnyCloud else { showSettings(on: .general); return }
            showFunds()
        case .openTour:
            showTour()
        case .openSettings:
            showSettings()
        case .openServing:
            #if DARKBLOOM
            showDarkbloom()
            #else
            showChat()
            #endif
        }
        publishWidgetSnapshot()
    }

    /// Publishes non-sensitive operational status to the shared App Group so
    /// Control Center switches and the Desktop Privacy Posture Widget stay live.
    private func startWidgetSync() {
        publishWidgetSnapshot()
        Task { [unowned self, supervisor, download] in
            for await _ in Observations({
                #if DARKBLOOM
                (
                    supervisor.phase,
                    supervisor.startStep,
                    AppSettings.standard.cover,
                    download.state,
                    self.madeChat?.kind,
                    self.madeChat?.payer.expiry,
                    self.madeDarkbloomMode?.state == .serving,
                    self.madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedTPS,
                    self.madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedRequests
                )
                #else
                (
                    supervisor.phase,
                    supervisor.startStep,
                    AppSettings.standard.cover,
                    download.state,
                    self.madeChat?.kind,
                    self.madeChat?.payer.expiry
                )
                #endif
            }) {
                #if DARKBLOOM
                if let dm = self.madeDarkbloomMode {
                    self.menuBarIndicator.isDarkbloomServing = dm.state == .serving
                }
                #endif
                self.publishWidgetSnapshot()
            }
        }
    }

    private func publishWidgetSnapshot() {
        let phase = supervisor.phase
        let phaseRaw: String = switch phase {
        case .running: "running"
        case .preparing: "preparing"
        case .paused: "paused"
        case .ready: "ready"
        case .stopping: "stopping"
        case .needsAttention: "needsAttention"
        }
        let activeKind = madeChat?.kind ?? .llama
        let activeMode: String = switch activeKind {
        case .llama: "local"
        case .near: "near"
        case .token: "token"
        case .v: "v"
        }
        let localReady = downloads.contains { $0.state == .installed }
        let expiryDays: Int? = madeChat?.payer.expiry.map { expiry in
            max(0, Int(expiry.timeIntervalSinceNow / 86_400))
        }
        #if DARKBLOOM
        let servingActive = madeDarkbloomMode.map { $0.state == .serving }
        let servingModel = madeDarkbloomMode?.recommended?.displayName
        let servingTPS = madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedTPS
        let servingRequests = madeDarkbloomMode?.snapshot?.liveMetrics?.resolvedRequests
        #else
        let servingActive: Bool? = nil
        let servingModel: String? = nil
        let servingTPS: Double? = nil
        let servingRequests: Int? = nil
        #endif
        let snapshot = WidgetSnapshot(
            phaseRaw: phaseRaw,
            phaseTitle: phase.title,
            startStepTitle: phase.state == .preparing ? supervisor.startStep?.menuTitle : nil,
            coverEnabled: AppSettings.standard.cover,
            activeMode: activeMode,
            localReady: localReady,
            anonVExpiryDays: expiryDays,
            servingActive: servingActive,
            servingModel: servingModel,
            servingTPS: servingTPS,
            servingRequests: servingRequests,
            updatedAt: .now
        )
        WidgetBridge.writeSnapshot(snapshot)
        WidgetCenter.shared.reloadAllTimelines()
        ControlCenter.shared.reloadAllControls()
    }

    private func registerWidgetCommandObserver() {
        let center = CFNotificationCenterGetDarwinNotifyCenter()
        CFNotificationCenterAddObserver(
            center,
            nil,
            { _, _, _, _, _ in
                Task { @MainActor in
                    guard let command = WidgetBridge.takePendingCommand() else { return }
                    AppDelegate.current?.handleWidgetCommand(command)
                }
            },
            WidgetBridge.darwinCommandNotification as CFString,
            nil,
            .deliverImmediately
        )
    }

    /// The flag in the defaults, set on the first launch.
    private static let welcomed = "welcomed"

    func showChat() {
        menuBarIndicator.hasUnreadAnswer = false
        chat.show()
    }

    /// Chat, with its 3-step Welcome Tour sheet on it.
    func toggleQuickBar() {
        prompt.toggle()
    }

    func showTour() {
        conversations.showingWallet = false
        conversations.showingTour = true
        chat.show()
    }

    /// Opens the unified Funds sheet over Chat.
    func showFunds() {
        conversations.showingTour = false
        conversations.showingWallet = true
        chat.show()
    }

    func showAgents() {
        showSettings(on: .connectedApps)
    }

    /// Opens the door while Cloak is Running (or while the default rail OR any
    /// connected app's configured route is an allowed no-VM rail), or moves it
    /// to a new port, and closes it otherwise.
    private func turnDoor() {
        let settings = AppSettings.standard
        let profile = settings.securityProfile
        let isNoVMRoute: (Door.MacRoute) -> Bool = { route in
            guard AppSettings.doorRouteRefusal(for: route, in: .standard) == nil else { return false }
            switch route {
            case .local: return true
            case .near: return !settings.nearTor
            case .venice: return !settings.tokenTor
            case .tempo, .zkapi: return false
            }
        }
        let defaultNoVMReady = isNoVMRoute(settings.doorPayment.macRoute)
        let appNoVMReady = door.apps.contains { app in
            guard !app.policy.isPaused else { return false }
            let primary = door.effectiveRoute(for: app)
            return isNoVMRoute(primary) || app.policy.allowedAlternatives.contains(where: isNoVMRoute)
        }
        let shouldOpen = supervisor.phase.state != .stopping
            && (supervisor.phase == .running || defaultNoVMReady || appNoVMReady || !profile.allowsAnyCloud)
        doorTurn = Task { [door, last = doorTurn] in
            await last?.value
            if shouldOpen { await door.open() } else { await door.close() }
        }
    }

    /// Converts an OpenAI Chat Completions JSON request into `LocalMessage`s for Cloak's
    /// sandboxed local workers. Preserves base64 images when `supportsVision == true`, and
    /// preserves native `system` / `assistant.tool_calls` / `tool` turns + OpenAI `tools` JSON
    /// when `supportsTools == true` (for `cloak-worker-vmlx` tool-calling Connected Apps).
    private nonisolated static func parseOpenAILocalMessages(
        from body: Data,
        supportsVision: Bool = false,
        supportsTools: Bool = false
    ) -> (model: String?, messages: [LocalMessage], toolsJSON: String?) {
        guard let root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            return (nil, [.user("")], nil)
        }
        let model = root["model"] as? String
        let rawMessages = root["messages"] as? [[String: Any]] ?? []
        let toolsJSON: String? = {
            guard supportsTools,
                let rawTools = root["tools"] as? [[String: Any]], !rawTools.isEmpty,
                let data = try? JSONSerialization.data(withJSONObject: rawTools, options: [.withoutEscapingSlashes]),
                data.count <= (256 << 10)
            else { return nil }
            return String(data: data, encoding: .utf8)
        }()

        // Native structured path for vmlx tool-calling conversations.
        let hasStructuredTurns = supportsTools && (
            toolsJSON != nil
                || rawMessages.contains {
                    let r = ($0["role"] as? String ?? "").lowercased()
                    return r == "tool" || ($0["tool_calls"] as? [[String: Any]])?.isEmpty == false
                }
        )
        if hasStructuredTurns {
            var systemParts: [String] = []
            var out: [LocalMessage] = []
            for item in rawMessages {
                let role = (item["role"] as? String ?? "user").lowercased()
                var chunks: [String] = []
                var messageImages: [Data] = []
                if let s = item["content"] as? String {
                    let t = s.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !t.isEmpty { chunks.append(t) }
                } else if let parts = item["content"] as? [[String: Any]] {
                    for part in parts {
                        if let t = part["text"] as? String {
                            let cleaned = t.trimmingCharacters(in: .whitespacesAndNewlines)
                            if !cleaned.isEmpty { chunks.append(cleaned) }
                        } else if let kind = part["type"] as? String, kind.contains("image") {
                            if supportsVision,
                                messageImages.count < 4,
                                let imageURLObj = part["image_url"] as? [String: Any],
                                let rawURL = imageURLObj["url"] as? String,
                                let marker = rawURL.range(of: ";base64,"),
                                rawURL.hasPrefix("data:image/"),
                                let decoded = Data(base64Encoded: String(rawURL[marker.upperBound...])),
                                !decoded.isEmpty, decoded.count <= LocalAttachment.maxVisionImageBytes
                            {
                                messageImages.append(decoded)
                            } else if !supportsVision {
                                chunks.append("[image omitted: active local model is text-only]")
                            }
                        }
                    }
                }
                let text = chunks.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
                switch role {
                case "system", "developer":
                    if !text.isEmpty { systemParts.append(text) }
                case "assistant":
                    let thinking = (item["reasoning_content"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                    let calls: [LocalToolCall] = (item["tool_calls"] as? [[String: Any]] ?? []).enumerated().compactMap { idx, call in
                        let fn = call["function"] as? [String: Any]
                        guard let name = (fn?["name"] as? String) ?? (call["name"] as? String), !name.isEmpty else {
                            return nil
                        }
                        let id = (call["id"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "call_\(idx)"
                        let args: String
                        if let s = fn?["arguments"] as? String {
                            args = s
                        } else if let dict = fn?["arguments"] as? [String: Any],
                            let data = try? JSONSerialization.data(withJSONObject: dict),
                            let s = String(data: data, encoding: .utf8)
                        {
                            args = s
                        } else {
                            args = "{}"
                        }
                        return LocalToolCall(id: id, name: name, argumentsJSON: args)
                    }
                    if !text.isEmpty || !calls.isEmpty {
                        out.append(.assistant(text, thinking: thinking, toolCalls: calls))
                    }
                case "tool":
                    let callID = (item["tool_call_id"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "call_0"
                    out.append(.tool(text, toolCallID: callID))
                default:
                    if !text.isEmpty || !messageImages.isEmpty {
                        out.append(.user(text, images: Array(messageImages.prefix(4))))
                    }
                }
            }
            if !systemParts.isEmpty {
                out.insert(.system(systemParts.joined(separator: "\n\n")), at: 0)
            }
            if out.isEmpty || (out.last?.role != "user" && out.last?.role != "tool") {
                out.append(.user("Continue."))
            }
            return (model, out, toolsJSON)
        }

        var systemParts: [String] = []
        var normalized: [(role: String, text: String, thinking: String?, images: [Data])] = []

        for item in rawMessages {
            let role = (item["role"] as? String ?? "user").lowercased()
            var chunks: [String] = []
            var messageImages: [Data] = []
            if let s = item["content"] as? String {
                let t = s.trimmingCharacters(in: .whitespacesAndNewlines)
                if !t.isEmpty { chunks.append(t) }
            } else if let parts = item["content"] as? [[String: Any]] {
                for part in parts {
                    if let t = part["text"] as? String {
                        let cleaned = t.trimmingCharacters(in: .whitespacesAndNewlines)
                        if !cleaned.isEmpty { chunks.append(cleaned) }
                    } else if let kind = part["type"] as? String, kind.contains("image") {
                        if supportsVision,
                            messageImages.count < 4,
                            let imageURLObj = part["image_url"] as? [String: Any],
                            let rawURL = imageURLObj["url"] as? String,
                            let marker = rawURL.range(of: ";base64,"),
                            rawURL.hasPrefix("data:image/"),
                            let decoded = Data(base64Encoded: String(rawURL[marker.upperBound...])),
                            !decoded.isEmpty, decoded.count <= LocalAttachment.maxVisionImageBytes
                        {
                            messageImages.append(decoded)
                        } else if !supportsVision {
                            chunks.append("[image omitted: active local model is text-only]")
                        }
                    }
                }
            }
            if role == "assistant", let toolCalls = item["tool_calls"] as? [[String: Any]], !toolCalls.isEmpty {
                for call in toolCalls {
                    let fn = call["function"] as? [String: Any]
                    let name = (fn?["name"] as? String) ?? (call["name"] as? String) ?? "tool"
                    let args = (fn?["arguments"] as? String) ?? ""
                    chunks.append("[tool_call \(name)(\(args))]")
                }
            }
            var trimmed = chunks.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if role == "tool", !trimmed.isEmpty {
                let callID = (item["tool_call_id"] as? String).map { " \($0)" } ?? ""
                trimmed = "[tool_result\(callID)]: \(trimmed)"
            }
            guard !trimmed.isEmpty || !messageImages.isEmpty else { continue }
            if role == "system" || role == "developer" {
                if !trimmed.isEmpty { systemParts.append(trimmed) }
                continue
            }
            let mappedRole = (role == "assistant") ? "assistant" : "user"
            let thinking = mappedRole == "assistant"
                ? (item["reasoning_content"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                : nil
            let nonEmptyThinking = (thinking?.isEmpty == false) ? thinking : nil
            let userImages = mappedRole == "user" ? messageImages : []
            if let last = normalized.last, last.role == mappedRole {
                if !trimmed.isEmpty {
                    normalized[normalized.count - 1].text = normalized[normalized.count - 1].text.isEmpty
                        ? trimmed
                        : normalized[normalized.count - 1].text + "\n\n" + trimmed
                }
                if let nonEmptyThinking {
                    let existing = normalized[normalized.count - 1].thinking
                    normalized[normalized.count - 1].thinking = existing.map { $0 + "\n\n" + nonEmptyThinking } ?? nonEmptyThinking
                }
                if !userImages.isEmpty {
                    normalized[normalized.count - 1].images.append(contentsOf: userImages)
                }
            } else {
                normalized.append((mappedRole, trimmed, nonEmptyThinking, userImages))
            }
        }

        if !systemParts.isEmpty {
            let prefix = systemParts.joined(separator: "\n\n")
            if normalized.first?.role == "user" {
                normalized[0].text = prefix + "\n\n" + normalized[0].text
            } else {
                normalized.insert(("user", prefix, nil, []), at: 0)
            }
        }
        if normalized.isEmpty {
            normalized.append(("user", "Hello", nil, []))
        } else {
            if normalized.first?.role != "user" {
                normalized.insert(("user", "Continue.", nil, []), at: 0)
            }
            if normalized.last?.role != "user" {
                normalized.append(("user", "Continue.", nil, []))
            }
        }
        let localMessages: [LocalMessage] = normalized.map { entry in
            entry.role == "assistant"
                ? .assistant(entry.text, thinking: entry.thinking)
                : .user(entry.text, images: Array(entry.images.prefix(4)))
        }
        return (model, localMessages, nil)
    }

    func showDetails() {
        showGeneralSettings(.status)
    }

    func showSettings() {
        settings.show()
    }

    func showCredits() {
        credits.show()
    }

    /// Settings, on `pane`.
    func showSettings(on pane: SettingsView.Pane) {
        if pane == .general {
            settingsSelection.generalTab = .preferences
        } else if pane == .llama {
            settingsSelection.localTab = .models
        }
        settingsSelection.pane = pane
        settings.show()
    }

    /// Opens Settings → Connected Apps and immediately highlights/opens the given request.
    func inspectDoorRequest(_ id: UUID) {
        settingsSelection.pendingInspectRequestID = id
        showSettings(on: .connectedApps)
    }

    /// Immediately releases any local LLM weights currently held in Apple Silicon unified memory.
    func unloadLocalModels() {
        supervisor.unloadLocalModels()
    }

    /// Opens a fresh Local Mode chat pre-filled with `draft` (e.g. from Offline Voice Notes).
    func openLocalChatWithDraft(_ draft: String) {
        openNewChat(mode: .llama)
        conversations.compose(draft)
        showChat()
    }

    /// Opens Settings → Local Models → Voice Notes directly.
    func showVoiceNotes() {
        showLocalModelsSettings(.voiceNotes)
    }

    func showWebsiteImport() {
        settingsSelection.importingWebsite = true
        showLocalModelsSettings(.offlineData)
    }

    /// Settings, on General with a specific sub-tab selected.
    func showGeneralSettings(_ tab: SettingsView.GeneralSubTab) {
        settingsSelection.generalTab = tab
        settingsSelection.pane = .general
        settings.show()
    }

    /// Settings, on Local Models with a specific sub-tab selected.
    func showLocalModelsSettings(_ tab: SettingsView.LocalSubTab) {
        settingsSelection.localTab = tab
        settingsSelection.pane = .llama
        settings.show()
    }

    /// Settings, on Private Cloud with `provider` selected.
    func showPrivateCloudSettings(_ provider: SettingsView.CloudProviderTab) {
        settingsSelection.cloudProvider = provider
        settingsSelection.pane = .privateCloud
        settings.show()
    }

    /// Quit, from the menu or the system, goes through the one shutdown,
    /// and ends once every app with a request under way has been answered.
    /// NEAR mode's helper ends at once, a message under way or not.
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        #if DARKBLOOM
        darkbloomQoSMonitor.stop(mode: madeDarkbloomMode)
        #endif
        near.stop()
        let pendingDoor = doorTurn
        supervisor.quit { [server, door, logger] in
            server?.close()
            Task {
                await pendingDoor?.value
                await door.close()
                logger.notice("quit")
                NSApp.reply(toApplicationShouldTerminate: true)
            }
        }
        return .terminateLater
    }
}

/// What the app needs before it can show anything: its manifest, being the
/// only Regents Cloak running for this user, and its supervisor, which first
/// clears what a killed app left behind.
@MainActor
enum Launch {
    static let manifest: Manifest = {
        do {
            try Places.makeOwnerOnly(Places.control)
            guard try Instance.claim() else { exit(0) }
            return try Manifest.bundled()
        } catch {
            Logger(subsystem: "sh.regents.cloak.app", category: "app").error("cannot open: \(String(describing: error), privacy: .public)")
            stop("Cloak is damaged.", "Reinstall Cloak.")
        }
    }()

    static let layout = Layout(bundle: Bundle.main.resourceURL!, support: Places.support)

    /// The one way to V's payer in the guest, Chat's and the door's, so
    /// their requests take their turns in one queue.
    static let payQueue = PayQueue { [supervisor] ask, payload in try await supervisor.pay(ask, payload) }

    static let supervisor: Supervisor = {
        do {
            return try Supervisor(manifest: manifest, layout: layout, cover: { AppSettings.standard.cover }) {
                AppSettings.freeMemory(in: .standard).after
            }
        } catch {
            Logger(subsystem: "sh.regents.cloak.app", category: "app").error("cannot clear the boot files: \(String(describing: error), privacy: .public)")
            stop("Cloak can't open.", "Quit Cloak, then open it again.")
        }
    }()

    /// Says why the app cannot run, then ends it.
    static func stop(_ message: String, _ remedy: String) -> Never {
        let alert = NSAlert()
        alert.alertStyle = .critical
        alert.messageText = message
        alert.informativeText = remedy
        NSApp.activate()
        alert.runModal()
        exit(1)
    }
}
