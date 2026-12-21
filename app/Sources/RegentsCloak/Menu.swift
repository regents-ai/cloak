import AppKit
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakDoor
import CloakSupervisor
import Observation

@MainActor @Observable
final class MenuBarIndicator {
    var hasUnreadAnswer = false
    var isDarkbloomServing = false
    var modelDownloads: [ModelDownload] = []
    var finishedModels: Set<String> = []

    var modelTransfer: ModelTransfer? { ModelTransfer(downloads: modelDownloads, finished: finishedModels) }

    func showDownloads() {
        finishedModels.removeAll()
        AppDelegate.current?.openLocalModels()
    }
}

extension Door.State {
    var menuDoorStatus: CloakMenuPanelPresentation.DoorStatus {
        switch self {
        case .closed: .closed
        case .open: .open
        case .refused(.appsUnread): .refused("Can’t read app list")
        case .refused(.address): .refused("Address unavailable")
        case .refused(.portTaken(let port)): .refused("Port \(port) in use")
        }
    }
}

extension CloakMenuPanelPresentation.Tone {
    var menuTone: Tone {
        switch self { case .ready: .ready; case .attention: .attention; case .working: .working; case .off: .off }
    }
}

/// Presentation shared by the expanded panel and the macOS 26 status menu.
struct PinnedAppCloud {
    let enabled, canSwitch, needsProvider: Bool; let detail: String; let tone: Tone
    @MainActor
    init(app: AgentApp, door: Door, settings: AppSettings) {
        let primary = app.policy.route ?? settings.doorPayment.macRoute, route = door.configuredCloudRoute(for: app)
        let paused = settings.doorPaused || app.policy.isPaused, allowed = settings.effectiveSecurityProfile.allowsAnyCloud
        canSwitch = !paused && allowed && route != nil; enabled = canSwitch && !app.policy.localOnly; needsProvider = !paused && allowed && route == nil
        if paused { (detail, tone) = ("Paused", .attention) }
        else if !allowed { (detail, tone) = ("Cloud off", .off) }
        else if enabled, let route { (detail, tone) = (route == primary ? route.providerName : "\(route.providerName) instead", .ready) }
        else if primary.isCloud && !app.policy.localOnly { (detail, tone) = ("\(primary.providerName) off", .off) }
        else { (detail, tone) = ("Local", .off) }
    }
}

@MainActor
final class StatusMenu: NSObject, NSMenuDelegate {
    private let supervisor: Supervisor; private let download: ModelDownload; private let settings: AppSettings; private let door: Door
    private let indicator: MenuBarIndicator; private let updateAvailability: UpdateAvailability
    private let actions: MenuPanelController.Actions
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength), menu = NSMenu(), header = NSMenuItem(), headerView = MenuHeaderView()
    private var panelController: MenuPanelController?; private var rightClickMonitor: Any?; private var bloomAnimationTask: Task<Void, Never>?; private var bloomFrame = 0; private var open = false

    private struct Watched: Equatable {
        var phase: Phase
        var startStep: Supervisor.StartStep?
        var resting: Bool
        var download: ModelDownload.State
        var nearTor: Bool
        var tokenTor: Bool
        var securityProfile: SecurityProfile
        var offlineSession: Bool
        var doorPayment: DoorPayment
        var cloudAgentRoute: Door.MacRoute
        var cloudAgentRoutingEnabled: Bool
        var cloudWaterfallRoutes: [Door.MacRoute]
        var cloudWaterfallTiers: [[Door.MacRoute]]
        var cloudWaterfallDisabled: Set<Door.MacRoute>
        var cloudWaterfallLocalFallback: Bool
        var cloudWaterfallMode: CloudWaterfallMode
        var doorPaused: Bool
        var doorState: Door.State
        var availableVersion: String?
        var unread: Bool
        var darkbloomServing: Bool
        var transfer: String?
        var loading: String?
        var loaded: Supervisor.LoadedLocalModel?
    }

    init(
        supervisor: Supervisor, download: ModelDownload, settings: AppSettings, door: Door, indicator: MenuBarIndicator,
        updateAvailability: UpdateAvailability = UpdateAvailability(),
        actions: MenuPanelController.Actions
    ) {
        self.supervisor = supervisor; self.download = download; self.settings = settings; self.door = door; self.indicator = indicator; self.updateAvailability = updateAvailability
        self.actions = actions
        super.init()
        header.view = headerView
        headerView.act = { [unowned self, showChat = actions.showChat, showDetails = actions.showDetails] fix in
            menu.cancelTracking()
            switch fix { case .start: supervisor.send(.start); showChat(); case .download: showDetails(); case .repair: download.repair(); showDetails(); case .showModel: Fix.showModel() }
        }
        menu.autoenablesItems = false; menu.delegate = self
        item.autosaveName = Places.isDev ? "\(Bundle.main.bundleIdentifier ?? "sh.regents.cloak.dev").statusItem" : "sh.regents.cloak.statusItem"
        item.button?.image = MenuBarIcon.image(supervisor.phase)
        if Places.isDev { item.button?.title = Places.devLabel.map { " DEV \($0)" } ?? " DEV"; item.button?.imagePosition = .imageLeading; item.button?.toolTip = "\(Places.devDisplayName) (isolated local test build)" }
        if #available(macOS 27.0, *) {
            panelController = MenuPanelController(supervisor: supervisor, download: download, settings: settings, door: door, indicator: indicator, updateAvailability: updateAvailability, actions: actions)
            item.expandedInterfaceDelegate = self
            rightClickMonitor = NSEvent.addLocalMonitorForEvents(matching: .rightMouseDown) { [weak self] event in
                guard let self, let button = self.item.button, event.window === button.window else { return event }
                let classicMenu = event.modifierFlags.contains(.option)
                Task { @MainActor [weak self, weak button] in
                    guard let self, let button else { return }
                    if classicMenu { self.showContextMenu(below: button) } else { self.item.expandedInterfaceSession?.cancel(); self.actions.showCommandWheel() }
                }
                return nil
            }
        } else { item.menu = menu }
        item.isVisible = settings.appIconVisibility != .dockOnly
        Task { for await vis in Observations({ settings.appIconVisibility }) { self.item.isVisible = vis != .dockOnly } }
        Task {
            for await watched in Observations({
                Watched(phase: supervisor.phase, startStep: supervisor.startStep, resting: supervisor.resting, download: download.state,
                        nearTor: settings.nearTor, tokenTor: settings.tokenTor,
                        securityProfile: settings.effectiveSecurityProfile, offlineSession: settings.offlineSessionEnforced,
                        doorPayment: settings.doorPayment, cloudAgentRoute: settings.cloudAgentRoute,
                        cloudAgentRoutingEnabled: settings.cloudAgentRoutingEnabled,
                        cloudWaterfallRoutes: settings.cloudWaterfallRoutes,
                        cloudWaterfallTiers: settings.cloudWaterfallTiers,
                        cloudWaterfallDisabled: settings.cloudWaterfallDisabledRoutes,
                        cloudWaterfallLocalFallback: settings.cloudWaterfallLocalFallback,
                        cloudWaterfallMode: settings.cloudWaterfallMode,
                        doorPaused: settings.doorPaused, doorState: door.state,
                        availableVersion: updateAvailability.availableVersion, unread: indicator.hasUnreadAnswer, darkbloomServing: indicator.isDarkbloomServing,
                        transfer: indicator.modelTransfer?.title, loading: supervisor.loadingLocalModel, loaded: supervisor.loadedLocalModel)
            }) {
                self.syncBloomAnimation(serving: watched.darkbloomServing); self.renderIcon(); if open { rebuild() }
            }
        }
        #if DARKBLOOM
        Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { break }
                let allowServing = self.settings.effectiveSecurityProfile.allowsNetworkServing
                var sleepDuration: Duration = .seconds(8)
                var sleepTolerance: Duration = .seconds(2)
                if let dm = AppDelegate.current?.madeDarkbloomMode {
                    let serving = allowServing && dm.state == .serving
                    if self.indicator.isDarkbloomServing != serving { self.indicator.isDarkbloomServing = serving }
                } else {
                    let serving = allowServing ? await Self.probeDarkbloomServing() : false
                    guard AppDelegate.current?.madeDarkbloomMode == nil else {
                        try? await Task.sleep(for: .seconds(8), tolerance: .seconds(2))
                        continue
                    }
                    if self.indicator.isDarkbloomServing != serving { self.indicator.isDarkbloomServing = serving }
                    if !serving {
                        sleepDuration = allowServing ? .seconds(30) : .seconds(60)
                        sleepTolerance = .seconds(5)
                    }
                }
                try? await Task.sleep(for: sleepDuration, tolerance: sleepTolerance)
            }
        }
        #endif
    }

    private func renderIcon() { item.button?.image = MenuBarIcon.image(supervisor.phase, unread: indicator.hasUnreadAnswer, darkbloomServing: indicator.isDarkbloomServing, bloomFrame: bloomFrame, appearance: item.button?.effectiveAppearance) }

    private func syncBloomAnimation(serving: Bool) {
        guard serving, !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion else { bloomAnimationTask?.cancel(); bloomAnimationTask = nil; bloomFrame = 0; return }
        guard bloomAnimationTask == nil else { return }
        bloomAnimationTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(140))
                guard let self, !Task.isCancelled, self.indicator.isDarkbloomServing else { break }
                self.bloomFrame = (self.bloomFrame + 1) % MenuBarIcon.bloomFrameCount; self.renderIcon()
            }
        }
    }

    #if DARKBLOOM
    @concurrent private static func probeDarkbloomServing() async -> Bool { Darkbloom.isDaemonAlive() }
    #endif

    private func addCloudRoutingMenuSection() {
        let activeRoute = CloudAgentRoutingController.selectedRoute(settings: settings)
        let desc = CloudAgentRoutingController.descriptor(for: activeRoute)
        let isActive = CloudAgentRoutingController.isActive(settings: settings, door: door)
        let status = CloudAgentRoutingController.statusSummary(settings: settings, door: door, supervisor: supervisor)
        let blocked = settings.offlineSessionEnforced
            || (settings.paranoidModeEnabled
                && AppSettings.doorRouteRefusal(for: activeRoute, in: .standard) != nil)
        let toggleItem = Action("Cloud Routing · \(status)", symbol: "bolt.shield") { [weak self] in
            guard let self else { return }
            _ = CloudAgentRoutingController.setEnabled(
                !isActive,
                route: activeRoute,
                settings: self.settings,
                door: self.door,
                supervisor: self.supervisor,
                boundless: AppDelegate.current?.boundless
            )
        }
        toggleItem.state = isActive ? .on : .off
        toggleItem.isEnabled = !blocked
        menu.addItem(toggleItem)

        let controlsItem = NSMenuItem(title: "Cloud Waterfall · \(desc.shortLabel)", action: nil, keyEquivalent: "")
        let sub = NSMenu()
        let topThree = Array(CloudAgentRoutingController.waterfallRoutes(settings: settings).prefix(3))
        for (idx, route) in topThree.enumerated() {
            let itemDesc = CloudAgentRoutingController.descriptor(for: route)
            let entry = Action("\(idx + 1). \(itemDesc.shortLabel)", symbol: itemDesc.fallbackSymbol) { [weak self] in
                guard let self else { return }
                _ = CloudAgentRoutingController.selectRoute(
                    route,
                    settings: self.settings,
                    door: self.door,
                    supervisor: self.supervisor,
                    boundless: AppDelegate.current?.boundless
                )
            }
            entry.state = route == activeRoute ? .on : .off
            entry.isEnabled = !settings.offlineSessionEnforced
            sub.addItem(entry)
        }
        sub.addItem(.separator())

        let torOn = CloudAgentRoutingController.isTorEnabled(for: activeRoute, settings: settings)
        let canToggleTor = CloudAgentRoutingController.canToggleTor(for: activeRoute, settings: settings)
        let transportTitle = torOn
            ? "Transport: Tor (Switch to Cloud Direct)"
            : "Transport: Cloud Direct (Switch to Tor)"
        let transportItem = Action(
            transportTitle,
            symbol: torOn ? "network.badge.shield.half.filled" : "bolt.horizontal"
        ) { [weak self] in
            guard let self else { return }
            CloudAgentRoutingController.setTorEnabled(
                !torOn,
                for: activeRoute,
                settings: self.settings,
                supervisor: self.supervisor,
                boundless: AppDelegate.current?.boundless
            )
        }
        transportItem.isEnabled = canToggleTor
        sub.addItem(transportItem)
        sub.addItem(.separator())

        let capLabel = desc.allowance == .tempoBudget ? "Budget" : "Daily Cap"
        for (label, micros) in [
            ("\(capLabel): Standard Limits", UInt64?.none),
            ("\(capLabel): $1 / app", UInt64?.some(1_000_000)),
            ("\(capLabel): $5 / app", UInt64?.some(5_000_000)),
            ("\(capLabel): $10 / app", UInt64?.some(10_000_000)),
            ("\(capLabel): $25 / app", UInt64?.some(25_000_000)),
        ] {
            sub.addItem(Action(label, symbol: "dollarsign.circle") { [weak self] in
                guard let self else { return }
                _ = CloudAgentRoutingController.applyAllowance(
                    microUSD: micros,
                    for: activeRoute,
                    to: self.door,
                    settings: self.settings
                )
            })
        }
        if activeRoute == .tempo,
           CloudAgentRoutingController.allowanceSummary(for: .tempo, door: door, settings: settings).depletedCount > 0 {
            sub.addItem(Action("Reset Depleted Tempo Budgets", symbol: "arrow.counterclockwise") { [weak self] in
                guard let self else { return }
                _ = CloudAgentRoutingController.resetDepletedTempoAllowances(in: self.door)
            })
        }
        if let session = AppDelegate.current?.boundless.taskSession, session.live {
            sub.addItem(Action("Stop Active Base 1h Session (\(session.name))", symbol: "stop.circle") {
                AppDelegate.current?.boundless.endTask()
            })
        }
        sub.addItem(.separator())
        sub.addItem(Action("Configure Cloud Waterfall & Apps…", symbol: "cable.connector", run: actions.showConnectedApps))
        sub.addItem(Action("Open \(desc.shortLabel) Settings…", symbol: "gearshape") { [weak self] in
            if let delegate = AppDelegate.current {
                delegate.showPrivateCloudSettings(desc.cloudTab)
            } else {
                self?.actions.showFunds()
            }
        })
        controlsItem.submenu = sub
        menu.addItem(controlsItem)
    }

    private func addPinnedApps() {
        let pinned = door.apps.filter(\.policy.pinnedToMenuBar); guard !pinned.isEmpty else { return }
        menu.addItem(.sectionHeader(title: "Pinned Apps"))
        for app in pinned {
            let cloud = PinnedAppCloud(app: app, door: door, settings: settings)
            if cloud.needsProvider {
                let sub = NSMenuItem(title: "\(app.name) · Choose provider…", action: nil, keyEquivalent: ""), providers = NSMenu()
                for provider in DoorPayment.allCases where provider.macRoute.isCloud && provider.isAllowed(in: settings.effectiveSecurityProfile) {
                    providers.addItem(Action(provider.title, symbol: "cloud") { [weak self] in self?.saveCloudChoice(for: app) { $0.route = provider.macRoute; $0.localOnly = false } })
                }
                sub.submenu = providers; menu.addItem(sub)
            } else {
                let entry = Action("\(app.name) · \(cloud.detail)", symbol: "cloud") { [weak self] in self?.saveCloudChoice(for: app) { $0.localOnly = cloud.enabled } }
                entry.state = cloud.enabled ? .on : .off; entry.isEnabled = cloud.canSwitch; menu.addItem(entry)
            }
        }
        menu.addItem(.separator())
    }

    private func saveCloudChoice(for app: AgentApp, _ change: (inout AgentAppPolicy) -> Void) { if !door.updateAppPolicy(app.id, change) { actions.showConnectedApps() } }
    func menuNeedsUpdate(_ menu: NSMenu) { download.refresh(); rebuild() }
    func menuWillOpen(_ menu: NSMenu) { open = true }
    func menuDidClose(_ menu: NSMenu) { open = false; if #available(macOS 27.0, *), panelController != nil { item.menu = nil; item.expandedInterfaceDelegate = self } }

    func showContextMenu(below button: NSStatusBarButton) {
        if let modal = NSApp.modalWindow {
            if #available(macOS 27.0, *) { item.expandedInterfaceSession?.cancel() }
            NSApp.setActivationPolicy(.regular); NSApp.activate(ignoringOtherApps: true); modal.makeKeyAndOrderFront(nil); return
        }
        if #available(macOS 27.0, *) { item.expandedInterfaceSession?.cancel(); item.expandedInterfaceDelegate = nil }
        item.menu = menu; button.performClick(nil)
    }

    private func rebuild() {
        let phase = supervisor.phase, shown = MenuHeader(phase: phase, startStep: supervisor.startStep, resting: supervisor.resting, download: download)
        let hero = CloakMenuPanelPresentation.incognitoHero(
            doorPaused: settings.doorPaused,
            doorState: door.state.menuDoorStatus,
            port: door.port,
            torRunning: supervisor.torSocket != nil,
            torStarting: phase.state == .preparing,
            needsAttention: phase.state == .needsAttention
        )
        let modelSlot = CloakMenuPanelPresentation.localModelSlot(
            loadingModelName: supervisor.loadingLocalModel,
            loadedModelName: supervisor.loadedLocalModel?.label,
            loadedMemoryDetail: supervisor.loadedLocalModel.map { "~\(Memory.text($0.estimatedMemoryBytes)) in memory" },
            knownLocalModelCount: indicator.modelDownloads.count,
            installedLocalModelCount: indicator.modelDownloads.count(where: { $0.state == .installed }),
            hasActiveTransfer: indicator.modelTransfer != nil,
            hasExternalLocalServer: settings.externalLocalSelection != nil
        )
        let doorItem = NSMenuItem(title: "Cloak Incognito · \(hero.statusLabel)", action: nil, keyEquivalent: ""), endpointsMenu = NSMenu()
        endpointsMenu.addItem(Action(door.address, symbol: "doc.on.doc") { [door] in Clipboard.copy(door.address) })
        endpointsMenu.addItem(Action(door.baseURL, symbol: "doc.on.doc") { [door] in Clipboard.copy(door.baseURL) })
        endpointsMenu.addItem(Action(door.contextMCPURL, symbol: "doc.on.doc") { [door] in Clipboard.copy(door.contextMCPURL) })
        endpointsMenu.addItem(.separator())
        endpointsMenu.addItem(Action(
            settings.doorPaused ? "Resume App Requests" : "Pause App Requests",
            symbol: settings.doorPaused ? "play.circle" : "pause.circle"
        ) { [settings] in settings.doorPaused.toggle() })
        endpointsMenu.addItem(Action(
            settings.doorMaskEntities ? "Turn Off Incognito Masking" : "Turn On Incognito Masking",
            symbol: "theatermasks"
        ) { [settings] in settings.doorMaskEntities.toggle() })
        endpointsMenu.addItem(Action("Configure External Apps…", symbol: "cable.connector", run: actions.showConnectedApps))
        doorItem.submenu = endpointsMenu; menu.removeAllItems(); menu.addItem(doorItem)
        addCloudRoutingMenuSection()
        switch modelSlot {
        case .loading(let name):
            let loadingItem = NSMenuItem(title: "Loading \(name)…", action: nil, keyEquivalent: ""); loadingItem.isEnabled = false; menu.addItem(loadingItem)
        case .loaded(let name, let detail):
            menu.addItem(Action("Unload \(name) (\(detail))", symbol: "memorychip") { [supervisor] in supervisor.unloadLocalModels() })
        case .emptyNeedsFirstModel:
            menu.addItem(Action("Download your first local model…", symbol: "arrow.down.circle", run: indicator.showDownloads))
        case .idleHidden:
            break
        }
        if let transfer = indicator.modelTransfer {
            menu.addItem(Action(transfer.title, symbol: "arrow.down.circle", run: indicator.showDownloads))
        }
        if phase.state == .needsAttention { headerView.show(shown); menu.addItem(header) }
        menu.addItem(.separator())
        menu.addItem(Action("Cloak v\(supervisor.manifest.release) · \(hero.hostDisplay)", symbol: "doc.on.doc") { [supervisor, door] in Clipboard.copy("Cloak v\(supervisor.manifest.release)\nOpenAI: \(door.address)\nAnthropic: \(door.baseURL)\nContext MCP: \(door.contextMCPURL)") })
        menu.addItem(.separator()); addPinnedApps()
        if actions.lastChat() != nil { menu.addItem(Action("Continue Chat", symbol: "arrow.uturn.forward", run: actions.continueLastChat)) }
        menu.addItem(Action("Command Wheel (⌥⇧Space)", symbol: "circle.grid.cross", run: actions.showCommandWheel))
        menu.addItem(Action("Open Chat", symbol: "bubble.left", run: actions.showChat))
        menu.addItem(Action("Local", symbol: "laptopcomputer", run: actions.showLocalWorkspace))
        menu.addItem(Action("Work", symbol: "briefcase", run: actions.showLocalWork))
        menu.addItem(Action("Cloud", symbol: "cloud", run: actions.showFunds))
        if ShieldedWalletView.isAvailable { menu.addItem(Action("Private Funds Wallet", symbol: "lock.shield", run: actions.showShieldedWallet)) }
        menu.addItem(Action("External Apps", symbol: "cable.connector", run: actions.showConnectedApps))
        #if DARKBLOOM
        if indicator.isDarkbloomServing { menu.addItem(Action("Darkbloom Earn…", symbol: "server.rack", run: actions.showDarkbloom)) }
        #endif
        if settings.effectiveSecurityProfile.allowsAnyCloud {
            menu.addItem(.separator())
            switch phase {
            case .preparing, .running: menu.addItem(Action("Stop Tor", symbol: "stop.circle") { [supervisor] in supervisor.send(.pause) })
            case .stopping: let item = Action("Stopping Tor…", symbol: "hourglass") {}; item.isEnabled = false; menu.addItem(item)
            case .paused, .ready, .needsAttention:
                let startTor = Action("Start Tor", symbol: torSymbol) { [supervisor] in supervisor.send(.start) }
                if case .needsAttention(let reason) = phase { startTor.isEnabled = !Fix.startStops(for: reason, download: download) }
                menu.addItem(startTor)
            }
        }
        menu.addItem(.separator())
        let availableUpdate = settings.effectiveSecurityProfile == .privateCloud ? updateAvailability.availableVersion : nil
        menu.addItem(Action(availableUpdate.map { "Update Available \($0.hasPrefix("v") ? $0 : "v\($0)")" } ?? "Check for Updates…", symbol: "arrow.down.circle", run: actions.checkForUpdates))
        menu.addItem(Action("Settings…", symbol: "gearshape", key: ",", run: actions.showSettings))
        menu.addItem(Action("Quit Cloak", symbol: "power", key: "q") { NSApp.terminate(nil) })
    }
}

@available(macOS 27.0, *)
extension StatusMenu: NSStatusItemExpandedInterfaceDelegate {
    nonisolated func statusItem(_ statusItem: NSStatusItem, didBegin expandedInterfaceSession: NSStatusItemExpandedInterfaceSession) {
        MainActor.assumeIsolated {
            if let event = NSApp.currentEvent, event.type == .rightMouseDown || event.type == .rightMouseUp || event.modifierFlags.contains(.control), let button = item.button {
                let classicMenu = event.modifierFlags.contains(.option); item.expandedInterfaceSession?.cancel()
                Task { @MainActor [weak self, weak button] in guard let self, let button else { return }; if classicMenu { self.showContextMenu(below: button) } else { self.actions.showCommandWheel() } }
                return
            }
            panelController?.show(below: item) { [weak self] in self?.item.expandedInterfaceSession?.cancel() }
        }
    }
    nonisolated func statusItemDidEndExpandedInterfaceSession(_ statusItem: NSStatusItem, animated: Bool) { MainActor.assumeIsolated { panelController?.hide(animated: animated) } }
}

@MainActor
private final class Action: NSMenuItem {
    private let run: () -> Void
    init(_ title: String, symbol: String, key: String = "", run: @escaping () -> Void) {
        self.run = run; super.init(title: title, action: #selector(choose), keyEquivalent: key)
        image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil); target = self
    }
    required init(coder: NSCoder) { fatalError("not made from a file") }
    @objc private func choose() { perform(#selector(runAction), with: nil, afterDelay: 0, inModes: [.default]) }
    @objc private func runAction() { run() }
}

struct MenuHeader: Equatable {
    enum Dot: Equatable { case running, stopped, attention, changing }
    enum Line: Equatable { case state(String, unloaded: Bool, downloading: Bool), failure(Reason, fix: Fix?) }
    var dot: Dot; var word: String; var line: Line
    @MainActor
    init(phase: Phase, startStep: Supervisor.StartStep? = nil, resting: Bool, download: ModelDownload) {
        let stateLabel = phase.state == .preparing ? (startStep?.menuTitle ?? phase.title) : phase.title; word = stateLabel
        dot = switch phase { case .running: .running; case .paused, .ready: .stopped; case .needsAttention: .attention; case .preparing, .stopping: .changing }
        if case .needsAttention(let reason) = phase { line = .failure(reason, fix: Fix(for: reason, download: download)) }
        else { line = .state(stateLabel, unloaded: phase == .running && resting, downloading: download.isUnderWay) }
    }
}

final class MenuHeaderView: NSView {
    static let width: CGFloat = 310, inset: CGFloat = 16.5
    var act: (Fix) -> Void = { _ in }
    private let dot = StateDot(), line = NSTextField(labelWithString: ""), problem = NSTextField(labelWithString: "")
    private lazy var problemTip = TipArea(on: problem)
    private let fixButton = NSButton(title: "", target: nil, action: nil), remedy = NSTextField(wrappingLabelWithString: ""), failure: NSStackView
    private var fix: Fix?

    init() {
        let title = NSTextField(labelWithString: "Cloak"); title.font = .systemFont(ofSize: 13, weight: .semibold)
        let name = NSStackView(views: [title, dot]); name.alignment = .firstBaseline; name.spacing = 6
        line.font = .systemFont(ofSize: 11); line.textColor = .secondaryLabelColor
        problem.font = .systemFont(ofSize: 11); problem.lineBreakMode = .byTruncatingTail
        problem.setContentHuggingPriority(.defaultLow, for: .horizontal); problem.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        fixButton.controlSize = .small; fixButton.font = .systemFont(ofSize: NSFont.systemFontSize(for: .small)); fixButton.bezelStyle = .push; fixButton.setContentHuggingPriority(.required, for: .horizontal)
        failure = NSStackView(views: [problem, fixButton]); failure.alignment = .firstBaseline; failure.distribution = .fill; failure.spacing = 6
        remedy.font = .systemFont(ofSize: 11); remedy.textColor = .secondaryLabelColor; remedy.preferredMaxLayoutWidth = Self.width - 2 * Self.inset
        let stack = NSStackView(views: [name, line, failure, remedy]); stack.orientation = .vertical; stack.alignment = .leading; stack.spacing = 2; stack.translatesAutoresizingMaskIntoConstraints = false
        super.init(frame: NSRect(x: 0, y: 0, width: Self.width, height: 40))
        fixButton.target = self; fixButton.action = #selector(press); addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: Self.inset), stack.topAnchor.constraint(equalTo: topAnchor, constant: 4),
            stack.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -6), stack.widthAnchor.constraint(equalToConstant: Self.width - 2 * Self.inset),
            failure.widthAnchor.constraint(equalToConstant: Self.width - 2 * Self.inset),
        ])
    }
    required init?(coder: NSCoder) { fatalError("not made from a file") }

    func show(_ header: MenuHeader) {
        dot.show(header.dot, word: header.word)
        switch header.line {
        case .state(let word, let unloaded, let downloading):
            line.stringValue = ([word] + (unloaded ? ["model unloaded"] : []) + (downloading ? ["downloading model"] : [])).joined(separator: ", ")
            line.isHidden = false; failure.isHidden = true; remedy.isHidden = true
        case .failure(let reason, let fix):
            let t = reason.title(with: fix); problem.stringValue = t; problemTip.words = t; remedy.stringValue = reason.remedy(with: fix); self.fix = fix
            fixButton.title = fix?.title ?? ""; fixButton.isHidden = fix == nil; line.isHidden = true; failure.isHidden = false; remedy.isHidden = false
        }
        setFrameSize(NSSize(width: Self.width, height: fittingSize.height))
    }
    @objc private func press() { if let fix { act(fix) } }
}

private final class StateDot: NSView {
    private static let size: CGFloat = 6
    private var colour = NSColor.systemGray; private lazy var tip = TipArea(on: self)
    init() { super.init(frame: NSRect(x: 0, y: 0, width: Self.size, height: Self.size)); setAccessibilityElement(true); setAccessibilityRole(.image) }
    required init?(coder: NSCoder) { fatalError("not made from a file") }
    override var intrinsicContentSize: NSSize { NSSize(width: Self.size, height: Self.size) }
    override var firstBaselineOffsetFromTop: CGFloat { Self.size + 0.5 }
    func show(_ dot: MenuHeader.Dot, word: String) {
        colour = switch dot { case .running: .systemGreen; case .stopped: .systemYellow; case .attention: .systemRed; case .changing: .systemGray }
        tip.words = word; setAccessibilityLabel(word); needsDisplay = true
    }
    override func draw(_ dirtyRect: NSRect) { colour.setFill(); NSBezierPath(ovalIn: bounds).fill() }
}

@MainActor
enum MenuBarIcon {
    static let bloomFrameCount = 12
    private static let crownBlocks: [(x: CGFloat, y: CGFloat)] = [(31, 46), (103, 46), (175, 46), (31, 82), (67, 82), (103, 82), (139, 82), (175, 82), (31, 118), (67, 118), (103, 118), (139, 118), (175, 118)]

    private struct CacheKey: Hashable {
        let phaseTitle: String
        let unread: Bool
        let darkbloomServing: Bool
        let bloomFrame: Int
        let appearanceName: String
    }

    @MainActor private static var iconCache: [CacheKey: NSImage] = [:]

    @MainActor
    static func image(_ phase: Phase, unread: Bool = false, darkbloomServing: Bool = false, bloomFrame: Int = 0, appearance: NSAppearance? = nil) -> NSImage {
        let drawAppearance = appearance ?? NSApp.effectiveAppearance
        let frame = darkbloomServing ? (bloomFrame % bloomFrameCount) : 0
        let key = CacheKey(
            phaseTitle: phase.title,
            unread: unread,
            darkbloomServing: darkbloomServing,
            bloomFrame: frame,
            appearanceName: unread ? drawAppearance.name.rawValue : ""
        )
        if let cached = iconCache[key] { return cached }
        let badge = NSRect(x: 12, y: 6, width: 12, height: 12)
        let glyph: (name: String, size: CGFloat, knockedOut: Bool) = switch phase {
        case .running: ("play.fill", 8, true); case .paused, .ready: ("pause.fill", 8, true); case .preparing: ("circle.dotted", 12, false)
        case .stopping: ("stop.fill", 6, true); case .needsAttention: ("exclamationmark", 8, true)
        }
        let image = NSImage(size: NSSize(width: 26, height: 20), flipped: true) { _ in
            let render: () -> Bool = {
                guard let context = NSGraphicsContext.current else { return false }
                let foreground: NSColor = unread ? .labelColor : .black; foreground.setFill(); foreground.setStroke()
                let crown = NSBezierPath()
                for b in crownBlocks { crown.appendRect(NSRect(x: (b.x - 31) / 9, y: (b.y - 46) / 9 + 0.5, width: 34 / 9, height: 34 / 9)) }
                crown.fill(); context.compositingOperation = .destinationOut
                NSBezierPath(ovalIn: badge.insetBy(dx: unread ? -1.8 : -1.0, dy: unread ? -1.8 : -1.0)).fill(); context.compositingOperation = .sourceOver
                if darkbloomServing { Self.drawBloom(in: badge, frame: frame, color: foreground) } else {
                    if glyph.knockedOut { foreground.setFill(); NSBezierPath(ovalIn: badge).fill() }
                    if let raw = NSImage(systemSymbolName: glyph.name, accessibilityDescription: nil) {
                        let base = raw.withSymbolConfiguration(.init(pointSize: glyph.size, weight: .heavy)) ?? raw
                        let symbol = (!glyph.knockedOut && unread) ? (base.withSymbolConfiguration(.init(hierarchicalColor: foreground)) ?? base) : base, s = symbol.size
                        symbol.draw(in: NSRect(x: (badge.midX - s.width / 2).rounded(), y: (badge.midY - s.height / 2).rounded(), width: s.width, height: s.height), from: .zero, operation: glyph.knockedOut ? .destinationOut : .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
                    }
                }
                if unread { NSColor.systemBlue.setStroke(); let ring = NSBezierPath(ovalIn: badge.insetBy(dx: -0.75, dy: -0.75)); ring.lineWidth = 1.6; ring.stroke() }
                return true
            }
            if unread { var ok = false; drawAppearance.performAsCurrentDrawingAppearance { ok = render() }; return ok }
            return render()
        }
        image.isTemplate = !unread
        image.accessibilityDescription = (["Cloak", phase.title] + (darkbloomServing ? ["Darkbloom Earn on"] : []) + (unread ? ["Unread reply"] : [])).joined(separator: ", ")
        if iconCache.count > 96 { iconCache.removeAll(keepingCapacity: true) }
        iconCache[key] = image
        return image
    }

    private static func drawBloom(in badge: NSRect, frame: Int, color: NSColor) {
        let phaseFrac = Double(frame % bloomFrameCount) / Double(bloomFrameCount), angleStep = phaseFrac * (.pi / 3.0), pulse = 0.80 + 0.20 * sin(phaseFrac * 2.0 * .pi)
        let center = CGPoint(x: badge.midX, y: badge.midY), outerR = badge.width * 0.48 * CGFloat(pulse), innerR = badge.width * 0.17
        color.setStroke(); color.setFill()
        for i in 0..<6 {
            let t = angleStep + Double(i) * (.pi / 3.0), p = NSBezierPath()
            p.move(to: CGPoint(x: center.x + CGFloat(cos(t)) * innerR, y: center.y + CGFloat(sin(t)) * innerR))
            p.line(to: CGPoint(x: center.x + CGFloat(cos(t)) * outerR, y: center.y + CGFloat(sin(t)) * outerR))
            p.lineWidth = 1.75; p.lineCapStyle = .round; p.stroke()
        }
        NSBezierPath(ovalIn: NSRect(x: center.x - 1.5, y: center.y - 1.5, width: 3, height: 3)).fill()
    }
}

extension Phase {
    var symbol: String {
        if self == .stopping(.restart) { return "arrow.clockwise.circle" }
        return switch state { case .paused: "pause.circle"; case .preparing: "circle.dotted"; case .running: "play.circle.fill"; case .ready: "circle"; case .stopping: "stop.circle"; case .needsAttention: "exclamationmark.triangle.fill" }
    }
}
