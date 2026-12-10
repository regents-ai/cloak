import AppKit
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakDoor
import CloakSupervisor
import Observation

@MainActor
@Observable
final class MenuBarIndicator {
    var hasUnreadAnswer = false
    var isDarkbloomServing = false
}

/// Presentation shared by the expanded panel and the macOS 26 status menu.
struct PinnedAppCloud {
    let enabled, canSwitch, needsProvider: Bool
    let detail: String
    let tone: Tone

    @MainActor
    init(app: AgentApp, door: Door, settings: AppSettings) {
        let primary = app.policy.route ?? settings.doorPayment.macRoute
        let route = door.configuredCloudRoute(for: app)
        let paused = settings.doorPaused || app.policy.isPaused
        let allowed = settings.securityProfile.allowsAnyCloud
        canSwitch = !paused && allowed && route != nil
        enabled = canSwitch && !app.policy.localOnly
        needsProvider = !paused && allowed && route == nil
        if paused { (detail, tone) = ("Paused", .attention) }
        else if !allowed { (detail, tone) = ("Cloud off", .off) }
        else if enabled, let route { (detail, tone) = (route == primary ? route.providerName : "\(route.providerName) instead", .ready) }
        else if primary.isCloud && !app.policy.localOnly { (detail, tone) = ("\(primary.providerName) off", .off) }
        else { (detail, tone) = ("Local", .off) }
    }
}

@MainActor
final class StatusMenu: NSObject, NSMenuDelegate {
    private let supervisor: Supervisor
    private let download: ModelDownload
    private let settings: AppSettings
    private let door: Door
    private let indicator: MenuBarIndicator
    private let updateAvailability: UpdateAvailability
    private let showChat, showLocalWork, showConnectedApps, showLocalWorkspace, showShieldedWallet, showFunds, showTour, showDetails, showSettings, showCommandWheel, checkForUpdates, refreshUpdateAvailability: () -> Void
    private let menuStatusSnapshot: () -> CloakMenuStatus.Snapshot
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    private let menu = NSMenu()
    private let header = NSMenuItem()
    private let headerView = MenuHeaderView()
    private var panelController: MenuPanelController?
    private var rightClickMonitor: Any?
    private var bloomAnimationTask: Task<Void, Never>?
    private var bloomFrame = 0
    private var open = false

    private struct Watched: Equatable {
        var phase: Phase; var startStep: Supervisor.StartStep?; var resting: Bool; var download: ModelDownload.State
        var nearTor: Bool; var securityProfile: SecurityProfile; var doorPaused: Bool; var unread: Bool; var darkbloomServing: Bool
    }

    init(
        supervisor: Supervisor, download: ModelDownload, settings: AppSettings, door: Door, indicator: MenuBarIndicator,
        updateAvailability: UpdateAvailability = UpdateAvailability(),
        showChat: @escaping () -> Void, showLocalWork: @escaping () -> Void, showConnectedApps: @escaping () -> Void, showLocalWorkspace: @escaping () -> Void,
        showShieldedWallet: @escaping () -> Void, inspectDoorRequest: @escaping (UUID) -> Void, showFunds: @escaping () -> Void,
        showTour: @escaping () -> Void, showDetails: @escaping () -> Void, showSettings: @escaping () -> Void,
        showCommandWheel: @escaping () -> Void = {},
        checkForUpdates: @escaping () -> Void, refreshUpdateAvailability: @escaping () -> Void = {}, submitPrompt: @escaping (String) -> Void,
        selectMode: @escaping (Chat.Kind) -> Void, activeMode: @escaping () -> Chat.Kind,
        fundsBadge: @escaping () -> String?, cloudCreditGlance: @escaping () -> CloudCreditGlance? = { nil },
        menuStatusSnapshot: @escaping () -> CloakMenuStatus.Snapshot
    ) {
        self.supervisor = supervisor; self.download = download; self.settings = settings; self.door = door; self.indicator = indicator; self.updateAvailability = updateAvailability
        self.showChat = showChat; self.showLocalWork = showLocalWork; self.showConnectedApps = showConnectedApps; self.showLocalWorkspace = showLocalWorkspace
        self.showShieldedWallet = showShieldedWallet; self.showFunds = showFunds; self.showTour = showTour
        self.showDetails = showDetails; self.showSettings = showSettings; self.showCommandWheel = showCommandWheel; self.checkForUpdates = checkForUpdates; self.refreshUpdateAvailability = refreshUpdateAvailability
        self.menuStatusSnapshot = menuStatusSnapshot
        super.init()
        header.view = headerView
        headerView.act = { [unowned self] fix in
            menu.cancelTracking()
            switch fix {
            case .start: supervisor.send(.start); showChat()
            case .download: showDetails()
            case .repair: download.repair(); showDetails()
            case .showModel: Fix.showModel()
            }
        }
        menu.autoenablesItems = false; menu.delegate = self
        item.autosaveName = Places.isDev ? "\(Bundle.main.bundleIdentifier ?? "sh.regents.cloak.dev").statusItem" : "sh.regents.cloak.statusItem"
        item.button?.image = MenuBarIcon.image(supervisor.phase)
        if Places.isDev {
            item.button?.title = Places.devLabel.map { " DEV \($0)" } ?? " DEV"
            item.button?.imagePosition = .imageLeading
            item.button?.toolTip = "\(Places.devDisplayName) (isolated local test build)"
        }
        if #available(macOS 27.0, *) {
            #if DARKBLOOM
            let actions = MenuPanelController.Actions(
                showChat: showChat, showLocalWork: showLocalWork, showConnectedApps: showConnectedApps, showLocalWorkspace: showLocalWorkspace,
                showShieldedWallet: showShieldedWallet, inspectDoorRequest: inspectDoorRequest, showFunds: showFunds,
                showTour: showTour, showDetails: showDetails, showSettings: showSettings, showCommandWheel: showCommandWheel, checkForUpdates: checkForUpdates, refreshUpdateAvailability: refreshUpdateAvailability,
                submitPrompt: submitPrompt, selectMode: selectMode, activeMode: activeMode,
                lastChat: { AppDelegate.current.lastChat?.at }, continueLastChat: { AppDelegate.current.continueLastChat() },
                fundsBadge: fundsBadge, cloudCreditGlance: cloudCreditGlance, menuStatusSnapshot: menuStatusSnapshot,
                showDarkbloom: { AppDelegate.current.showDarkbloom() }
            )
            #else
            let actions = MenuPanelController.Actions(
                showChat: showChat, showLocalWork: showLocalWork, showConnectedApps: showConnectedApps, showLocalWorkspace: showLocalWorkspace,
                showShieldedWallet: showShieldedWallet, inspectDoorRequest: inspectDoorRequest, showFunds: showFunds,
                showTour: showTour, showDetails: showDetails, showSettings: showSettings, showCommandWheel: showCommandWheel, checkForUpdates: checkForUpdates, refreshUpdateAvailability: refreshUpdateAvailability,
                submitPrompt: submitPrompt, selectMode: selectMode, activeMode: activeMode,
                lastChat: { AppDelegate.current.lastChat?.at }, continueLastChat: { AppDelegate.current.continueLastChat() },
                fundsBadge: fundsBadge, cloudCreditGlance: cloudCreditGlance, menuStatusSnapshot: menuStatusSnapshot
            )
            #endif
            panelController = MenuPanelController(supervisor: supervisor, download: download, settings: settings, door: door, indicator: indicator, updateAvailability: updateAvailability, actions: actions)
            item.expandedInterfaceDelegate = self
            rightClickMonitor = NSEvent.addLocalMonitorForEvents(matching: .rightMouseDown) { [weak self] event in
                guard let self, let button = self.item.button, event.window === button.window else { return event }
                let classicMenu = event.modifierFlags.contains(.option)
                Task { @MainActor [weak self, weak button] in
                    guard let self, let button else { return }
                    if classicMenu { self.showContextMenu(below: button) }
                    else { self.item.expandedInterfaceSession?.cancel(); self.showCommandWheel() }
                }
                return nil
            }
        } else { item.menu = menu }

        item.isVisible = settings.appIconVisibility != .dockOnly
        Task {
            for await vis in Observations({ settings.appIconVisibility }) {
                self.item.isVisible = vis != .dockOnly
            }
        }
        Task {
            for await watched in Observations({
                Watched(phase: supervisor.phase, startStep: supervisor.startStep, resting: supervisor.resting,
                        download: download.state, nearTor: settings.nearTor, securityProfile: settings.securityProfile,
                        doorPaused: settings.doorPaused, unread: indicator.hasUnreadAnswer, darkbloomServing: indicator.isDarkbloomServing)
            }) {
                self.syncBloomAnimation(serving: watched.darkbloomServing)
                self.renderIcon()
                if open { rebuild() }
            }
        }
        #if DARKBLOOM
        Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { break }
                if let dm = AppDelegate.current?.madeDarkbloomMode {
                    let serving = dm.state == .serving
                    if self.indicator.isDarkbloomServing != serving { self.indicator.isDarkbloomServing = serving }
                } else {
                    let allowsNetwork = self.settings.securityProfile.allowsNetworkServing
                    let serving = allowsNetwork ? await Self.probeDarkbloomServing() : false
                    guard AppDelegate.current?.madeDarkbloomMode == nil else {
                        try? await Task.sleep(for: .seconds(8))
                        continue
                    }
                    if self.indicator.isDarkbloomServing != serving { self.indicator.isDarkbloomServing = serving }
                }
                try? await Task.sleep(for: .seconds(8))
            }
        }
        #endif
    }

    private func renderIcon() {
        item.button?.image = MenuBarIcon.image(
            supervisor.phase, unread: indicator.hasUnreadAnswer, darkbloomServing: indicator.isDarkbloomServing,
            bloomFrame: bloomFrame, appearance: item.button?.effectiveAppearance)
    }

    private func syncBloomAnimation(serving: Bool) {
        guard serving, !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion else {
            bloomAnimationTask?.cancel(); bloomAnimationTask = nil; bloomFrame = 0; return
        }
        guard bloomAnimationTask == nil else { return }
        bloomAnimationTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(140))
                guard let self, !Task.isCancelled, self.indicator.isDarkbloomServing else { break }
                self.bloomFrame = (self.bloomFrame + 1) % MenuBarIcon.bloomFrameCount
                self.renderIcon()
            }
        }
    }

    #if DARKBLOOM
    @concurrent private static func probeDarkbloomServing() async -> Bool { Darkbloom.isDaemonAlive() }
    #endif

    private func addPinnedApps() {
        let pinned = door.apps.filter(\.policy.pinnedToMenuBar)
        guard !pinned.isEmpty else { return }
        menu.addItem(.sectionHeader(title: "Pinned Apps"))
        for app in pinned {
            let cloud = PinnedAppCloud(app: app, door: door, settings: settings)
            if cloud.needsProvider {
                let sub = NSMenuItem(title: "\(app.name) · Choose provider…", action: nil, keyEquivalent: "")
                let providers = NSMenu()
                for provider in DoorPayment.allCases where provider.macRoute.isCloud && provider.isAllowed(in: settings.securityProfile) {
                    providers.addItem(Action(provider.title, symbol: "cloud") { [weak self] in
                        self?.saveCloudChoice(for: app) { $0.route = provider.macRoute; $0.localOnly = false }
                    })
                }
                sub.submenu = providers; menu.addItem(sub)
            } else {
                let entry = Action("\(app.name) · \(cloud.detail)", symbol: "cloud") { [weak self] in
                    self?.saveCloudChoice(for: app) { $0.localOnly = cloud.enabled }
                }
                entry.state = cloud.enabled ? .on : .off; entry.isEnabled = cloud.canSwitch; menu.addItem(entry)
            }
        }
        menu.addItem(.separator())
    }

    private func saveCloudChoice(for app: AgentApp, _ change: (inout AgentAppPolicy) -> Void) {
        if !door.updateAppPolicy(app.id, change) { showConnectedApps() }
    }

    func menuNeedsUpdate(_ menu: NSMenu) { download.refresh(); rebuild() }
    func menuWillOpen(_ menu: NSMenu) { open = true }
    func menuDidClose(_ menu: NSMenu) {
        open = false
        if #available(macOS 27.0, *), panelController != nil { item.menu = nil; item.expandedInterfaceDelegate = self }
    }

    func showContextMenu(below button: NSStatusBarButton) {
        if let modal = NSApp.modalWindow {
            if #available(macOS 27.0, *) { item.expandedInterfaceSession?.cancel() }
            NSApp.setActivationPolicy(.regular); NSApp.activate(ignoringOtherApps: true); modal.makeKeyAndOrderFront(nil); return
        }
        if #available(macOS 27.0, *) { item.expandedInterfaceSession?.cancel(); item.expandedInterfaceDelegate = nil }
        item.menu = menu; button.performClick(nil)
    }

    private func rebuild() {
        let phase = supervisor.phase
        let shown = MenuHeader(phase: phase, startStep: supervisor.startStep, resting: supervisor.resting, download: download)
        let status = CloakMenuStatus.resolve(menuStatusSnapshot())
        let doorStatus = settings.doorPaused ? "Apps Paused" : (door.state == .open ? "Running" : status.title)
        let doorItem = NSMenuItem(title: "Cloak Door · \(doorStatus)", action: nil, keyEquivalent: "")
        let endpointsMenu = NSMenu()
        endpointsMenu.addItem(Action(door.address, symbol: "doc.on.doc") { [door] in Clipboard.copy(door.address) })
        endpointsMenu.addItem(Action(door.baseURL, symbol: "doc.on.doc") { [door] in Clipboard.copy(door.baseURL) })
        endpointsMenu.addItem(Action(door.contextMCPURL, symbol: "doc.on.doc") { [door] in Clipboard.copy(door.contextMCPURL) })
        endpointsMenu.addItem(.separator())
        endpointsMenu.addItem(Action(settings.doorPaused ? "Resume Connected Apps" : "Pause Connected Apps", symbol: settings.doorPaused ? "play.circle" : "pause.circle") { [settings] in
            settings.doorPaused.toggle()
        })
        doorItem.submenu = endpointsMenu
        menu.removeAllItems()
        menu.addItem(doorItem)
        if phase.state == .needsAttention { headerView.show(shown); menu.addItem(header) }
        menu.addItem(.separator())
        let verLine = Action("Cloak \(supervisor.manifest.release) · Port \(door.port)", symbol: "doc.on.doc") { [supervisor, door] in
            Clipboard.copy("Cloak \(supervisor.manifest.release)\nOpenAI: \(door.address)\nAnthropic: \(door.baseURL)\nContext MCP: \(door.contextMCPURL)")
        }
        menu.addItem(verLine)
        menu.addItem(.separator())
        addPinnedApps()
        if AppDelegate.current.lastChat != nil { menu.addItem(Action("Continue Chat", symbol: "arrow.uturn.forward") { AppDelegate.current.continueLastChat() }) }
        menu.addItem(Action("Command Wheel (⌥⇧Space)", symbol: "circle.grid.cross", run: showCommandWheel))
        menu.addItem(Action("Open Chat", symbol: "bubble.left", run: showChat))
        menu.addItem(Action("Local", symbol: "laptopcomputer", run: showLocalWorkspace))
        if settings.securityProfile.allowsAnyCloud, (door.hasSpendOrActivityToday || phase == .running) {
            menu.addItem(Action("Cloud AI", symbol: "cloud", run: showFunds))
        }
        menu.addItem(Action("Work", symbol: "briefcase", run: showLocalWork))
        menu.addItem(Action("Connected Apps", symbol: "cable.connector", run: showConnectedApps))
        if ShieldedWalletView.isAvailable { menu.addItem(Action("Private Funds", symbol: "lock.shield", run: showShieldedWallet)) }
        #if DARKBLOOM
        if indicator.isDarkbloomServing { menu.addItem(Action("Darkbloom Earn…", symbol: "server.rack") { AppDelegate.current.showDarkbloom() }) }
        #endif
        if settings.securityProfile.allowsAnyCloud {
            menu.addItem(.separator())
            switch phase {
            case .preparing, .running: menu.addItem(Action("Stop Tor", symbol: "stop.circle") { [supervisor] in supervisor.send(.pause) })
            case .stopping:
                let item = Action("Stopping Tor…", symbol: "hourglass") {}; item.isEnabled = false; menu.addItem(item)
            case .paused, .ready, .needsAttention:
                let startTor = Action("Start Tor", symbol: torSymbol) { [supervisor] in supervisor.send(.start) }
                if case .needsAttention(let reason) = phase { startTor.isEnabled = !Fix.startStops(for: reason, download: download) }
                menu.addItem(startTor)
            }
        }
        menu.addItem(.separator())
        let availableUpdate = settings.securityProfile == .privateCloud ? updateAvailability.availableVersion : nil
        menu.addItem(Action(availableUpdate.map { "Update Available (\($0))…" } ?? "Check for Updates…", symbol: "arrow.down.circle", run: checkForUpdates))
        menu.addItem(Action("Settings…", symbol: "gearshape", key: ",", run: showSettings))
        menu.addItem(Action("Quit Cloak", symbol: "power", key: "q") { NSApp.terminate(nil) })
    }
}

@available(macOS 27.0, *)
extension StatusMenu: NSStatusItemExpandedInterfaceDelegate {
    nonisolated func statusItem(_ statusItem: NSStatusItem, didBegin expandedInterfaceSession: NSStatusItemExpandedInterfaceSession) {
        MainActor.assumeIsolated {
            if let event = NSApp.currentEvent, event.type == .rightMouseDown || event.type == .rightMouseUp || event.modifierFlags.contains(.control), let button = item.button {
                let classicMenu = event.modifierFlags.contains(.option)
                item.expandedInterfaceSession?.cancel()
                Task { @MainActor [weak self, weak button] in
                    guard let self, let button else { return }
                    if classicMenu { self.showContextMenu(below: button) } else { self.showCommandWheel() }
                }
                return
            }
            panelController?.show(below: item) { [weak self] in self?.item.expandedInterfaceSession?.cancel() }
        }
    }
    nonisolated func statusItemDidEndExpandedInterfaceSession(_ statusItem: NSStatusItem, animated: Bool) {
        MainActor.assumeIsolated { panelController?.hide(animated: animated) }
    }
}

@MainActor
private final class Action: NSMenuItem {
    private let run: () -> Void
    init(_ title: String, symbol: String, key: String = "", run: @escaping () -> Void) {
        self.run = run
        super.init(title: title, action: #selector(choose), keyEquivalent: key)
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
        let stateLabel = phase.state == .preparing ? (startStep?.menuTitle ?? phase.title) : phase.title
        word = stateLabel
        dot = switch phase { case .running: .running; case .paused, .ready: .stopped; case .needsAttention: .attention; case .preparing, .stopping: .changing }
        if case .needsAttention(let reason) = phase { line = .failure(reason, fix: Fix(for: reason, download: download)) }
        else { line = .state(stateLabel, unloaded: phase == .running && resting, downloading: download.isUnderWay) }
    }
    var offersDownload: Bool { if case .failure(_, .download?) = line { true } else { false } }
}

final class MenuHeaderView: NSView {
    static let width: CGFloat = 310
    static let inset: CGFloat = 16.5

    var act: (Fix) -> Void = { _ in }
    private let dot = StateDot()
    private let line = NSTextField(labelWithString: "")
    private let problem = NSTextField(labelWithString: "")
    private lazy var problemTip = TipArea(on: problem)
    private let fixButton = NSButton(title: "", target: nil, action: nil)
    private let remedy = NSTextField(wrappingLabelWithString: "")
    private let failure: NSStackView
    private var fix: Fix?

    init() {
        let title = NSTextField(labelWithString: "Cloak"); title.font = .systemFont(ofSize: 13, weight: .semibold)
        let name = NSStackView(views: [title, dot]); name.alignment = .firstBaseline; name.spacing = 6
        line.font = .systemFont(ofSize: 11); line.textColor = .secondaryLabelColor
        problem.font = .systemFont(ofSize: 11); problem.lineBreakMode = .byTruncatingTail
        problem.setContentHuggingPriority(.defaultLow, for: .horizontal); problem.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        fixButton.controlSize = .small; fixButton.font = .systemFont(ofSize: NSFont.systemFontSize(for: .small))
        fixButton.bezelStyle = .push; fixButton.setContentHuggingPriority(.required, for: .horizontal)
        failure = NSStackView(views: [problem, fixButton]); failure.alignment = .firstBaseline; failure.distribution = .fill; failure.spacing = 6
        remedy.font = .systemFont(ofSize: 11); remedy.textColor = .secondaryLabelColor; remedy.preferredMaxLayoutWidth = Self.width - 2 * Self.inset
        let stack = NSStackView(views: [name, line, failure, remedy])
        stack.orientation = .vertical; stack.alignment = .leading; stack.spacing = 2; stack.translatesAutoresizingMaskIntoConstraints = false
        super.init(frame: NSRect(x: 0, y: 0, width: Self.width, height: 40))
        fixButton.target = self; fixButton.action = #selector(press); addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: Self.inset),
            stack.topAnchor.constraint(equalTo: topAnchor, constant: 4),
            stack.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -6),
            stack.widthAnchor.constraint(equalToConstant: Self.width - 2 * Self.inset),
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
            let t = reason.title(with: fix); problem.stringValue = t; problemTip.words = t
            remedy.stringValue = reason.remedy(with: fix); self.fix = fix
            fixButton.title = fix?.title ?? ""; fixButton.isHidden = fix == nil
            line.isHidden = true; failure.isHidden = false; remedy.isHidden = false
        }
        setFrameSize(NSSize(width: Self.width, height: fittingSize.height))
    }
    @objc private func press() { if let fix { act(fix) } }
}

private final class StateDot: NSView {
    private static let size: CGFloat = 6
    private var colour = NSColor.systemGray
    private lazy var tip = TipArea(on: self)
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
    private static let crownBlocks: [(x: CGFloat, y: CGFloat)] = [
        (31, 46), (103, 46), (175, 46),
        (31, 82), (67, 82), (103, 82), (139, 82), (175, 82),
        (31, 118), (67, 118), (103, 118), (139, 118), (175, 118),
    ]

    static func image(_ phase: Phase, unread: Bool = false, darkbloomServing: Bool = false, bloomFrame: Int = 0, appearance: NSAppearance? = nil) -> NSImage {
        let badge = NSRect(x: 12, y: 6, width: 12, height: 12)
        let glyph: (name: String, size: CGFloat, knockedOut: Bool) = switch phase {
        case .running: ("play.fill", 8, true)
        case .paused, .ready: ("pause.fill", 8, true)
        case .preparing: ("circle.dotted", 12, false)
        case .stopping: ("stop.fill", 6, true)
        case .needsAttention: ("exclamationmark", 8, true)
        }
        let drawAppearance = appearance ?? NSApp.effectiveAppearance
        let image = NSImage(size: NSSize(width: 26, height: 20), flipped: true) { _ in
            let render: () -> Bool = {
                guard let context = NSGraphicsContext.current else { return false }
                let foreground: NSColor = unread ? .labelColor : .black
                foreground.setFill(); foreground.setStroke()
                let crown = NSBezierPath()
                for b in crownBlocks { crown.appendRect(NSRect(x: (b.x - 31) / 9, y: (b.y - 46) / 9 + 0.5, width: 34 / 9, height: 34 / 9)) }
                crown.fill()
                context.compositingOperation = .destinationOut
                NSBezierPath(ovalIn: badge.insetBy(dx: unread ? -1.8 : -1.0, dy: unread ? -1.8 : -1.0)).fill()
                context.compositingOperation = .sourceOver
                if darkbloomServing {
                    Self.drawBloom(in: badge, frame: bloomFrame, color: foreground)
                } else {
                    if glyph.knockedOut { foreground.setFill(); NSBezierPath(ovalIn: badge).fill() }
                    let base = NSImage(systemSymbolName: glyph.name, accessibilityDescription: nil)!.withSymbolConfiguration(.init(pointSize: glyph.size, weight: .heavy))!
                    let symbol = (!glyph.knockedOut && unread) ? (base.withSymbolConfiguration(.init(hierarchicalColor: foreground)) ?? base) : base
                    let s = symbol.size
                    symbol.draw(in: NSRect(x: (badge.midX - s.width / 2).rounded(), y: (badge.midY - s.height / 2).rounded(), width: s.width, height: s.height),
                                from: .zero, operation: glyph.knockedOut ? .destinationOut : .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
                }
                if unread {
                    NSColor.systemBlue.setStroke()
                    let ring = NSBezierPath(ovalIn: badge.insetBy(dx: -0.75, dy: -0.75)); ring.lineWidth = 1.6; ring.stroke()
                }
                return true
            }
            if unread { var ok = false; drawAppearance.performAsCurrentDrawingAppearance { ok = render() }; return ok }
            return render()
        }
        image.isTemplate = !unread
        image.accessibilityDescription = (["Cloak", phase.title] + (darkbloomServing ? ["Darkbloom Earn on"] : []) + (unread ? ["Unread reply"] : [])).joined(separator: ", ")
        return image
    }

    private static func drawBloom(in badge: NSRect, frame: Int, color: NSColor) {
        let phaseFrac = Double(frame % bloomFrameCount) / Double(bloomFrameCount)
        let angleStep = phaseFrac * (.pi / 3.0), pulse = 0.80 + 0.20 * sin(phaseFrac * 2.0 * .pi)
        let center = CGPoint(x: badge.midX, y: badge.midY), outerR = badge.width * 0.48 * CGFloat(pulse), innerR = badge.width * 0.17
        color.setStroke(); color.setFill()
        for i in 0..<6 {
            let t = angleStep + Double(i) * (.pi / 3.0)
            let p = NSBezierPath()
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
        return switch state {
        case .paused: "pause.circle"
        case .preparing: "circle.dotted"
        case .running: "play.circle.fill"
        case .ready: "circle"
        case .stopping: "stop.circle"
        case .needsAttention: "exclamationmark.triangle.fill"
        }
    }
}
