import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import Observation
import SwiftUI

struct CloudCreditGlance: Equatable, Sendable { let title, detail, badgeText: String; let tone: Tone; let symbol: String }

@MainActor
final class MenuPanelController: NSObject {
    struct Actions {
        let showChat, showLocalWork, showConnectedApps, showLocalWorkspace, showShieldedWallet: () -> Void
        let inspectDoorRequest: (UUID) -> Void
        let showFunds, showTour, showDetails, showSettings, showCommandWheel, checkForUpdates, refreshUpdateAvailability: () -> Void
        let selectMode: (Chat.Kind) -> Void; let activeMode: () -> Chat.Kind
        let lastChat: () -> Date?; let continueLastChat: () -> Void; let fundsBadge: () -> String?
        let cloudCreditGlance: () -> CloudCreditGlance?; let menuStatusSnapshot: () -> CloakMenuStatus.Snapshot
        #if DARKBLOOM
        private(set) var showDarkbloom: @MainActor () -> Void = { AppDelegate.current.showDarkbloom() }
        #endif
    }
    @MainActor @Observable final class PanelState {
        var selectedMode: Chat.Kind = .llama
        var choosingCloudFor: UUID?
        var lastChat: Date?
        var showEndpoints = false
        var showCloudRoutingDetails = false
        var showCloudSpendConfig = false
        var showCloudCustomCap = false
        var isVisible = false
    }

    private let supervisor: Supervisor; private let download: ModelDownload; private let settings: AppSettings
    private let door: Door; private let indicator: MenuBarIndicator; private let updateAvailability: UpdateAvailability; private let actions: Actions
    private let state = PanelState()
    private var madePanel: PromptPanel?; private var madeHosting: NSHostingController<MenuPanelView>?
    private var panel: PromptPanel { ensurePanel().0 }; private var hosting: NSHostingController<MenuPanelView> { ensurePanel().1 }
    private var cancelSession: (() -> Void)?; private weak var anchorButtonWindow: NSWindow?
    private var globalClickMonitor: Any?; private var localMouseMonitor: Any?; private var localKeyMonitor: Any?
    private var resizeTask: Task<Void, Never>?; private var isShowing = false; private var hideGeneration: UInt64 = 0

    init(supervisor: Supervisor, download: ModelDownload, settings: AppSettings, door: Door, indicator: MenuBarIndicator, updateAvailability: UpdateAvailability = UpdateAvailability(), actions: Actions) {
        self.supervisor = supervisor; self.download = download; self.settings = settings
        self.door = door; self.indicator = indicator; self.updateAvailability = updateAvailability; self.actions = actions
        super.init()
    }
    private func ensurePanel() -> (PromptPanel, NSHostingController<MenuPanelView>) {
        if let madePanel, let madeHosting { return (madePanel, madeHosting) }
        let panel = PromptPanel(.menu)
        let hosting = NSHostingController(rootView: MenuPanelView(supervisor: supervisor, download: download, settings: settings, door: door, indicator: indicator, updateAvailability: updateAvailability, state: state, actions: actions, dismiss: { [weak self] in self?.requestDismiss() }))
        hosting.sizingOptions = [.preferredContentSize]; hosting.view.wantsLayer = true; hosting.view.layer?.backgroundColor = NSColor.clear.cgColor
        let glass = NSGlassEffectView(); glass.cornerRadius = 18; glass.wantsLayer = true; glass.layer?.cornerRadius = 18; glass.layer?.cornerCurve = .continuous; glass.layer?.masksToBounds = true
        glass.contentView = hosting.view; panel.contentView = glass
        panel.onResignKey = { [weak self] in self?.requestDismiss() }; panel.onEscape = { [weak self] in self?.requestDismiss() }
        madePanel = panel; madeHosting = hosting; return (panel, hosting)
    }
    func show(below statusItem: NSStatusItem, cancelSession: @escaping () -> Void) {
        if let modal = NSApp.modalWindow { cancelSession(); NSApp.setActivationPolicy(.regular); NSApp.activate(ignoringOtherApps: true); modal.makeKeyAndOrderFront(nil); return }
        Speed.untilDrawn("menu panel"); hideGeneration &+= 1
        state.choosingCloudFor = nil
        state.showEndpoints = false
        state.showCloudSpendConfig = false
        state.showCloudCustomCap = false
        state.isVisible = true
        state.selectedMode = actions.activeMode()
        state.lastChat = actions.lastChat()
        anchorButtonWindow = statusItem.button?.window; self.cancelSession = cancelSession; isShowing = true
        NSAnimationContext.runAnimationGroup { ctx in ctx.duration = 0; panel.animator().alphaValue = 1 }; panel.alphaValue = 1
        let size = measuredSize(); panel.setContentSize(size); position(below: statusItem, size: size)
        installMonitors(); startResizeObserver(); panel.makeKeyAndOrderFront(nil); download.refreshAsync(); actions.refreshUpdateAvailability()
    }
    func hide(animated: Bool) {
        guard isShowing || madePanel?.isVisible == true else { return }
        hideGeneration &+= 1; let gen = hideGeneration; isShowing = false; state.isVisible = false; cancelSession = nil; anchorButtonWindow = nil
        resizeTask?.cancel(); resizeTask = nil; removeMonitors()
        if animated {
            NSAnimationContext.runAnimationGroup { ctx in ctx.duration = 0.12; panel.animator().alphaValue = 0 } completionHandler: { [weak self] in
                MainActor.assumeIsolated { guard let self, self.hideGeneration == gen, !self.isShowing else { return }; self.panel.orderOut(nil); self.panel.alphaValue = 1 }
            }
        } else { panel.orderOut(nil); panel.alphaValue = 1 }
    }
    private func measuredSize() -> NSSize {
        let width: CGFloat = 320, screen = anchorButtonWindow?.screen ?? panel.screen ?? NSScreen.main
        let maximum = min(620, (screen?.visibleFrame.height ?? 640) - 16), fitting = hosting.sizeThatFits(in: CGSize(width: width, height: maximum))
        return NSSize(width: width, height: min(max(fitting.height, 200), maximum))
    }
    private func startResizeObserver() {
        resizeTask?.cancel()
        resizeTask = Task { [weak self, supervisor, download, door, indicator, settings, state] in
            for await _ in Observations({
                (
                    (supervisor.phase, supervisor.startStep, supervisor.loadedLocalModel, supervisor.loadingLocalModel,
                     supervisor.runtimePacks.activeDownload?.state, download.state, door.isPaused, door.state),
                    (door.apps.filter(\.policy.pinnedToMenuBar).count, door.apps.count, indicator.isDarkbloomServing,
                     indicator.modelTransfer?.title, indicator.modelDownloads.map(\.state), settings.externalLocalSelection != nil,
                     state.choosingCloudFor, state.showEndpoints),
                    (door.requests.first?.id, door.requests.first?.stage, settings.doorPayment, settings.cloudAgentRoute,
                     settings.cloudAgentRoutingEnabled, settings.cloudWaterfallTiers, settings.cloudWaterfallDisabledRoutes,
                     settings.cloudWaterfallLocalFallback, settings.cloudWaterfallMode, settings.tokenTor, settings.nearTor,
                     settings.securityProfile, settings.offlineSessionEnforced, state.showCloudRoutingDetails,
                     state.showCloudSpendConfig, state.showCloudCustomCap)
                )
            }) {
                guard let self, self.isShowing else { break }; await Task.yield(); guard self.isShowing else { break }; self.updateHeightPinnedToTop()
            }
        }
    }
    private func updateHeightPinnedToTop() {
        let next = measuredSize(), current = panel.frame; guard abs(current.height - next.height) > 1 else { return }
        let visible = (anchorButtonWindow?.screen ?? panel.screen ?? NSScreen.main)?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        let y = max(visible.minY + 8, min(current.maxY, visible.maxY - 6) - next.height)
        panel.setFrame(NSRect(x: current.minX, y: y, width: next.width, height: next.height), display: true, animate: true)
    }
    private func requestDismiss() { guard isShowing else { return }; if let cancel = cancelSession { cancelSession = nil; cancel() } else { hide(animated: true) } }
    private func position(below statusItem: NSStatusItem, size: NSSize) {
        guard let button = statusItem.button, let buttonWindow = button.window else { panel.center(); return }
        let frame = buttonWindow.convertToScreen(button.convert(button.bounds, to: nil))
        let visible = (buttonWindow.screen ?? NSScreen.main)?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        let x = min(max(frame.midX - size.width / 2, visible.minX + 8), visible.maxX - size.width - 8)
        let y = min(max(frame.minY - size.height - 6, visible.minY + 8), max(visible.minY + 8, visible.maxY - size.height - 6))
        panel.setFrameOrigin(NSPoint(x: x, y: y))
    }
    private func installMonitors() {
        removeMonitors()
        globalClickMonitor = NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self] _ in MainActor.assumeIsolated { self?.requestDismiss() } }
        localMouseMonitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self] event in
            guard let self, self.isShowing else { return event }
            if event.window !== self.panel && event.window !== self.anchorButtonWindow { self.requestDismiss() }; return event
        }
        localKeyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, self.panel.isKeyWindow else { return event }
            if event.keyCode == 53 { self.requestDismiss(); return nil }
            if event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command, let key = event.charactersIgnoringModifiers?.lowercased() {
                switch key {
                case ",": self.requestDismiss(); self.actions.showSettings(); return nil
                case "q": self.requestDismiss(); NSApp.terminate(nil); return nil
                case "o": self.requestDismiss(); self.actions.showChat(); return nil
                default: break
                }
            }
            return event
        }
    }
    private func removeMonitors() {
        for m in [globalClickMonitor, localMouseMonitor, localKeyMonitor].compactMap(\.self) { NSEvent.removeMonitor(m) }
        globalClickMonitor = nil; localMouseMonitor = nil; localKeyMonitor = nil
    }
}

final class PromptPanel: NSPanel {
    enum Kind { case menu, quick }
    var onResignKey: (() -> Void)?
    var onEscape: (() -> Void)?

    init(_ kind: Kind) {
        let menu = kind == .menu
        let size = menu ? NSSize(width: 320, height: 420) : NSSize(width: 640, height: 100)
        super.init(contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
        isFloatingPanel = true
        level = menu ? .popUpMenu : .floating
        let spaces: NSWindow.CollectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        collectionBehavior = menu ? spaces.union(.transient) : spaces
        hidesOnDeactivate = false
        isReleasedWhenClosed = false
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
    }

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
    override func resignKey() { super.resignKey(); onResignKey?() }
    override func cancelOperation(_ sender: Any?) { onEscape?() }
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        guard let key = event.charactersIgnoringModifiers?.lowercased() else { return super.performKeyEquivalent(with: event) }
        if flags == .command {
            let sel: Selector? = switch key { case "v": #selector(NSText.paste(_:)); case "c": #selector(NSText.copy(_:)); case "x": #selector(NSText.cut(_:)); case "a": #selector(NSText.selectAll(_:)); case "z": Selector(("undo:")); default: nil }
            if let sel { return NSApp.sendAction(sel, to: nil, from: self) }
        } else if flags == [.command, .shift], key == "z" { return NSApp.sendAction(Selector(("redo:")), to: nil, from: self) }
        return super.performKeyEquivalent(with: event)
    }
}

struct MenuPanelView: View {
    let supervisor: Supervisor; let download: ModelDownload; @Bindable var settings: AppSettings
    let door: Door; let indicator: MenuBarIndicator; let updateAvailability: UpdateAvailability; let state: MenuPanelController.PanelState
    let actions: MenuPanelController.Actions; let dismiss: () -> Void
    @State private var cloudSaveError: String?; @State private var copiedTarget: String?
    @ScaledMetric(relativeTo: .caption) private var chipWidth: CGFloat = 14
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private var connectedAppsSpendLine: String? {
        let snap = door.spendSnapshot, spent = snap.spentTodayMicroUSD, pending = snap.reservedMicroUSD; guard spent > 0 || pending > 0 else { return nil }
        let policy = AppSettings.spendPolicy(in: .standard), spentText = Self.usd(spent), pendingSuffix = pending > 0 ? " · \(Self.usd(pending)) pending" : ""
        return (policy.enabled && policy.dailyLimitMicroUSD > 0) ? "Today: \(spentText) of \(Self.usd(policy.dailyLimitMicroUSD))\(pendingSuffix)" : "Today: \(spentText)\(pendingSuffix)"
    }
    private static func usd(_ microUSD: UInt64) -> String { String(format: "$%.2f", Double(microUSD) / 1_000_000.0) }
    private var incognitoHero: CloakMenuPanelPresentation.IncognitoHero {
        CloakMenuPanelPresentation.incognitoHero(
            doorPaused: settings.doorPaused,
            doorState: door.state.menuDoorStatus,
            port: door.port,
            torRunning: supervisor.torSocket != nil,
            torStarting: supervisor.phase.state == .preparing,
            needsAttention: supervisor.phase.state == .needsAttention
        )
    }
    private var localModelSlot: CloakMenuPanelPresentation.LocalModelSlot {
        CloakMenuPanelPresentation.localModelSlot(
            loadingModelName: supervisor.loadingLocalModel,
            loadedModelName: supervisor.loadedLocalModel?.label,
            loadedMemoryDetail: supervisor.loadedLocalModel.map { "~\(Memory.text($0.estimatedMemoryBytes)) in memory" },
            knownLocalModelCount: indicator.modelDownloads.count,
            installedLocalModelCount: indicator.modelDownloads.count(where: { $0.state == .installed }),
            hasActiveTransfer: indicator.modelTransfer != nil,
            hasExternalLocalServer: settings.externalLocalSelection != nil
        )
    }
    private func copyWithFlash(_ key: String, text: String) {
        Clipboard.copy(text); copiedTarget = key
        Task { try? await Task.sleep(for: .seconds(1.5)); if copiedTarget == key { copiedTarget = nil } }
    }

    var body: some View {
        ViewThatFits(in: .vertical) { contents.fixedSize(horizontal: false, vertical: true); ScrollView { contents } }
            .frame(width: 320).background(reduceTransparency ? Color(nsColor: .windowBackgroundColor) : Color.clear).clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
    }

    private var contents: some View {
        VStack(alignment: .leading, spacing: 8) {
            gatewayHeroSection
            if state.showEndpoints { endpointsDrawer }
            CloudRoutingMenuCard(
                supervisor: supervisor,
                settings: settings,
                door: door,
                state: state,
                onOpenConnectedApps: actions.showConnectedApps,
                onOpenCloudProvider: { tab in
                    if let delegate = AppDelegate.current {
                        delegate.showPrivateCloudSettings(tab)
                    } else {
                        actions.showFunds()
                    }
                },
                dismiss: dismiss
            )
            localModelSlotSection
            if door.apps.contains(where: \.policy.pinnedToMenuBar) { Divider().opacity(0.45); pinnedCloudApps }
            if supervisor.phase.state == .preparing { StartupProgressView(supervisor: supervisor).padding(.vertical, 2) }
            else if case .needsAttention(let reason) = supervisor.phase, Fix(for: reason, download: download) != .download(underWay: true) {
                attentionBanner(reason: reason)
            }
            if supervisor.phase.state != .preparing, let activePack = supervisor.runtimePacks.activeDownload { runtimePackProgressRow(pack: activePack.pack, state: activePack.state) }
            if let transfer = indicator.modelTransfer {
                ModelTransferRow(transfer: transfer) { dismiss(); indicator.showDownloads() }.padding(.horizontal, 8)
            }
            if download.isUnderWay {
                ModelActivity(download: download) {
                    dismiss()
                    actions.showDetails()
                }
                .padding(.horizontal, 8)
            } else if download.state != .installed && settings.effectiveSecurityProfile.allowsAnyCloud {
                MenuActionRow(
                    title: "Download \(download.model.label)",
                    subtitle: "Local rewriter · \(DownloadSection.text(download.total))",
                    symbol: "arrow.down.circle.fill",
                    symbolTint: .accentColor
                ) {
                    dismiss()
                    actions.showDetails()
                }
                .accessibilityHint("Opens download details in Status")
            }
            Divider().opacity(0.45)
            primaryActionsSection
            if state.isVisible && settings.effectiveSecurityProfile.allowsAnyCloud { TimelineView(.everyMinute) { _ in if let glance = actions.cloudCreditGlance() { Divider().opacity(0.45); cloudCreditGlanceRow(glance) } } }
            if let spendLine = connectedAppsSpendLine { Text(spendLine).font(.caption.monospacedDigit()).foregroundStyle(.secondary).padding(.horizontal, 8) }
            #if DARKBLOOM
            if indicator.isDarkbloomServing { Divider().opacity(0.45); MenuActionRow(title: "Darkbloom Earn", symbol: "bolt.fill", symbolTint: .green, pill: ("Earning", .ready)) { dismiss(); actions.showDarkbloom() } }
            #endif
            Divider().opacity(0.45); utilityFooterSection
        }.padding(12).buttonStyle(.cloakPush).textSelection(.enabled)
    }

    private func latestRequest(_ request: AgentRequest) -> some View {
        let state: String = switch request.stage {
        case .rewording: "Preparing"
        case .sending: "Sending"
        case .answered: "Answered"
        case .stopped: "Stopped"
        case .left: "Disconnected"
        }
        let charge: String? = switch request.spendStatus {
        case .settled: request.chargedMicroUSD.map { ArcUSDC(microUnits: $0).formattedUSD }
        case .ambiguous: "Cost unknown"
        case .reserved: "Pending"
        default: nil
        }
        let receipt = request.sentReceipt
        let route: String? = switch request.route {
        case .tempo: "Boundless · Tempo"
        case .boundlessX402: "Boundless · Base"
        default: request.route?.providerName
        }
        let transport = receipt?.transport.components(separatedBy: " · ").first
        let masking = receipt.map { "\($0.replacementCount) masked" }
        return Button {
            dismiss()
            actions.inspectDoorRequest(request.id)
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                HStack {
                    Text(verbatim: request.senderName ?? "App request").fontWeight(.medium).truncationMode(.middle)
                    Spacer(minLength: 4)
                    Text(verbatim: [state, charge].compactMap { $0 }.joined(separator: " · ")).monospacedDigit().fixedSize()
                }
                Text(verbatim: [route, transport, masking].compactMap { $0 }.joined(separator: " · ")).foregroundStyle(.secondary)
            }
            .font(.caption).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
        }.buttonStyle(.plain).help("Inspect the latest app request")
    }

    private var gatewayHeroSection: some View {
        let hero = incognitoHero, copiedHost = copiedTarget == "local-url"
        return VStack(spacing: 7) {
            HStack(spacing: 8) {
                Button { withAnimation(reduceMotion ? nil : Motion.quick) { state.showEndpoints.toggle() } } label: {
                    HStack(spacing: 9) {
                        Group {
                            if let icon = NSApp?.applicationIconImage { Image(nsImage: icon).resizable().interpolation(.high) }
                            else { Image(systemName: "shield.lefthalf.filled").font(.title3).foregroundStyle(.tint) }
                        }.frame(width: 28, height: 28).clipShape(RoundedRectangle(cornerRadius: 7, style: .continuous)).accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(alignment: .firstTextBaseline, spacing: 5) {
                                Text("App requests").font(.callout.weight(.semibold)).foregroundStyle(.primary).lineLimit(1)
                                Text("v\(supervisor.manifest.release)").font(.caption2.monospacedDigit()).foregroundStyle(.tertiary).lineLimit(1)
                            }
                            HStack(spacing: 5) {
                                Circle().fill(hero.tone.menuTone.color).frame(width: 7, height: 7).accessibilityHidden(true)
                                Text(hero.statusLabel).font(.caption).foregroundStyle(hero.tone == .attention ? .orange : .secondary).lineLimit(1)
                            }
                        }
                        Spacer(minLength: 4)
                    }.contentShape(Rectangle())
                }.buttonStyle(.plain).tip("Show connection addresses and app settings.")
                AppRequestsSwitch(settings: settings, compact: true).labelsHidden()
            }
            IncognitoSwitch(settings: settings, compact: true)
            if let latest = door.requests.first(where: { if case .app = $0.sender { return true } else { return false } }) {
                latestRequest(latest)
            }
            Divider().opacity(0.35)
            HStack(spacing: 5) {
                Button { copyWithFlash("local-url", text: door.baseURL) } label: {
                    HStack(spacing: 5) {
                        Image(systemName: copiedHost ? "checkmark" : "doc.on.doc").font(.caption2.weight(.medium)).foregroundStyle(copiedHost ? .green : .secondary)
                        Text(copiedHost ? "Copied" : hero.hostDisplay).font(.caption.monospaced()).foregroundStyle(copiedHost ? .green : .primary).lineLimit(1).fixedSize(horizontal: true, vertical: false)
                    }.padding(.horizontal, 6).padding(.vertical, 3).contentShape(.rect)
                }
                .buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.97, hoverOpacity: 0.08))
                .tip("Copy \(door.baseURL)")
                .accessibilityLabel("Copy local app address \(hero.hostDisplay)")
                Spacer(minLength: 4)
                torQuickToggleButton
                Button { dismiss(); actions.showCommandWheel() } label: {
                    Image(systemName: "circle.grid.cross").font(.caption.weight(.medium)).foregroundStyle(.secondary).frame(width: 24, height: 24).contentShape(Circle())
                }
                .buttonStyle(.tactile(Circle(), pressScale: 0.93, hoverOpacity: 0.08))
                .accessibilityLabel("Command Wheel").tip("Open Cloak Command Wheel (⌥⇧Space or right-click menu bar icon).")
                Button { withAnimation(reduceMotion ? nil : Motion.quick) { state.showEndpoints.toggle() } } label: {
                    Image(systemName: state.showEndpoints ? "chevron.down" : "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(.secondary).frame(width: 22, height: 24).contentShape(Circle())
                }
                .buttonStyle(.tactile(Circle(), pressScale: 0.93, hoverOpacity: 0.08))
                .accessibilityLabel(state.showEndpoints ? "Hide app connection addresses" : "Show app connection addresses")
                .tip("Show local endpoints and configure external apps.")
            }
        }
        .padding(.horizontal, 10).padding(.vertical, 8)
        .background((state.showEndpoints ? Color.accentColor.opacity(0.11) : Color.primary.opacity(0.06)), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(state.showEndpoints ? Color.accentColor.opacity(0.30) : Color.primary.opacity(0.08), lineWidth: 0.75))
    }

    private var torQuickToggleButton: some View {
        let offline = settings.offlineSessionEnforced
        let allowed = settings.effectiveSecurityProfile.allowsAnyCloud, phase = supervisor.phase
        let isOn = phase == .running, isBusy = phase.state == .preparing || phase.state == .stopping
        let blocked: Bool = { if case .needsAttention(let r) = phase { return Fix.startStops(for: r, download: download) }; return false }()
        let disabled = !allowed || phase.state == .stopping || blocked
        let purple = Color(red: 0.62, green: 0.36, blue: 0.88)
        let tip = offline ? "Tor is paused while Offline Session is enabled." : (!allowed ? "Tor is disabled in Local only mode." : (isOn ? "Tor running — click to stop Tor." : (phase.state == .preparing ? "Starting Tor — click to cancel." : "Start Tor.")))
        return Button {
            if isOn || phase.state == .preparing { supervisor.send(.pause) } else { supervisor.send(.start) }
        } label: {
            ZStack {
                Circle().fill(isOn ? purple.opacity(0.24) : Color.primary.opacity(0.07))
                Circle().strokeBorder(isOn ? purple.opacity(0.58) : Color.primary.opacity(0.14), lineWidth: 0.9)
                if isBusy { ProgressView().controlSize(.mini) }
                else { TorOnionMark().stroke(isOn ? purple : Color.secondary, style: StrokeStyle(lineWidth: 1.25, lineCap: .round, lineJoin: .round)).frame(width: 13, height: 13) }
            }.frame(width: 24, height: 24).contentShape(Circle())
        }
        .buttonStyle(.tactile(Circle(), pressScale: 0.93, hoverOpacity: 0.08)).disabled(disabled).opacity(disabled ? 0.42 : 1)
        .tip(tip).accessibilityLabel("Toggle Tor").accessibilityValue(isOn ? "On" : (isBusy ? "Starting" : "Off"))
    }

    private var endpointsDrawer: some View {
        let copiedAll = copiedTarget == "versions"
        let allInfoCopy = "Cloak v\(supervisor.manifest.release)\nOpenAI: \(door.address)\nAnthropic: \(door.baseURL)\nContext MCP: \(door.contextMCPURL)"
        let appCount = door.apps.count
        return VStack(alignment: .leading, spacing: 4) {
            endpointCopyRow(id: "openai", label: "OpenAI", value: door.address, display: "localhost:\(door.port)/v1")
            endpointCopyRow(id: "anthropic", label: "Anthropic", value: door.baseURL, display: "localhost:\(door.port)")
            endpointCopyRow(id: "mcp", label: "Context MCP", value: door.contextMCPURL, display: "localhost:\(door.port)/v1/context/mcp")
            Divider().opacity(0.35).padding(.vertical, 2)
            HStack(spacing: 6) {
                Text(settings.doorPaused ? "External app requests blocked" : "\(appCount) \(appCount == 1 ? "app" : "apps") connected").font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                Spacer(minLength: 4)
                Button(copiedAll ? "Copied" : "Copy All") { copyWithFlash("versions", text: allInfoCopy) }.controlSize(.mini)
                    .tip("Copy Cloak version and all local Incognito endpoints.")
                Button("Configure…") { dismiss(); actions.showConnectedApps() }.controlSize(.mini)
                    .tip("Set up coding agents and manage external apps.")
            }.padding(.horizontal, 6).padding(.vertical, 2)
        }.padding(8).background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 10, style: .continuous)).overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75))
    }

    private func endpointCopyRow(id: String, label: String, value: String, display: String? = nil) -> some View {
        let copied = copiedTarget == id
        return Button { copyWithFlash(id, text: value) } label: {
            HStack(spacing: 6) {
                Image(systemName: copied ? "checkmark" : "doc.on.doc").font(.caption2.weight(.medium)).foregroundStyle(copied ? .green : .secondary).frame(width: 14)
                Text(label).font(.caption2.weight(.semibold)).foregroundStyle(.secondary).frame(width: 68, alignment: .leading)
                Text(display ?? value).font(.caption2.monospaced()).foregroundStyle(.primary).lineLimit(1).minimumScaleFactor(0.85).truncationMode(.tail)
                Spacer(minLength: 0)
            }.padding(.horizontal, 6).padding(.vertical, 4).contentShape(.rect)
        }.buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.99, hoverOpacity: 0.08)).tip("Copy \(value)")
    }

    @ViewBuilder
    private var localModelSlotSection: some View {
        switch localModelSlot {
        case .loading(let name):
            HStack(spacing: 8) {
                ProgressView().controlSize(.mini).frame(width: chipWidth)
                VStack(alignment: .leading, spacing: 1) {
                    Text(name).font(.caption.weight(.medium)).lineLimit(1).minimumScaleFactor(0.8)
                    Text("Loading into memory…").font(.caption2).foregroundStyle(.secondary)
                }
                Spacer(minLength: 4)
            }
            .padding(.horizontal, 10).padding(.vertical, 7)
            .background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75))
        case .loaded(let name, let detail):
            HStack(spacing: 8) {
                Image(systemName: "memorychip").font(.caption.weight(.semibold)).foregroundStyle(.green).frame(width: chipWidth).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 1) {
                    Text(name).font(.caption.weight(.medium)).lineLimit(1).minimumScaleFactor(0.8)
                    Text(detail).font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                }
                Spacer(minLength: 6)
                Button("Unload") { supervisor.unloadLocalModels() }.buttonStyle(.glass).controlSize(.mini).tip("Free this model's unified memory right now. It loads automatically on your next local prompt.")
            }
            .padding(.horizontal, 10).padding(.vertical, 7)
            .background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75))
        case .emptyNeedsFirstModel:
            MenuActionRow(title: "Download your first local model", subtitle: "Runs offline on this device", symbol: "arrow.down.circle.fill", symbolTint: .accentColor) {
                dismiss(); indicator.showDownloads()
            }.accessibilityHint("Opens Local Models to download a local model")
        case .idleHidden:
            EmptyView()
        }
    }

    private var primaryActionsSection: some View {
        let appsPill = CloakMenuPanelPresentation.externalAppsPill(doorPaused: settings.doorPaused, liveGrantCount: door.liveActiveGrants.count).map { ($0.0, $0.1.menuTone) }
        return VStack(spacing: 2) {
            if let last = state.lastChat { MenuActionRow(title: "Continue Chat", symbol: "arrow.uturn.forward", trailingText: last.formatted(.relative(presentation: .named))) { dismiss(); actions.continueLastChat() } }
            MenuActionRow(title: "Open Chat", symbol: "bubble.left") { dismiss(); actions.showChat() }
            MenuActionRow(title: "Local", symbol: "laptopcomputer") { dismiss(); actions.showLocalWorkspace() }
            MenuActionRow(title: "Work", symbol: "briefcase") { dismiss(); actions.showLocalWork() }
            MenuActionRow(title: "Cloud", symbol: "cloud", trailingText: settings.effectiveSecurityProfile.allowsAnyCloud ? actions.fundsBadge() : nil, trailingTint: .green) { dismiss(); actions.showFunds() }
            if ShieldedWalletView.isAvailable { MenuActionRow(title: "Private Funds Wallet", symbol: "lock.shield") { dismiss(); actions.showShieldedWallet() } }
            MenuActionRow(title: "External Apps", symbol: "cable.connector", pill: appsPill) { dismiss(); actions.showConnectedApps() }
        }
    }

    private var utilityFooterSection: some View {
        let availableUpdate = settings.effectiveSecurityProfile == .privateCloud ? updateAvailability.availableVersion : nil
        return VStack(spacing: 2) {
            MenuActionRow(title: availableUpdate.map { "Update Available \($0.hasPrefix("v") ? $0 : "v\($0)")" } ?? "Check for Updates…", symbol: "arrow.down.circle", symbolTint: availableUpdate != nil ? .blue : .secondary, dotColor: availableUpdate != nil ? .blue : nil) { dismiss(); actions.checkForUpdates() }
            MenuActionRow(title: "Settings…", symbol: "gearshape", trailingText: "⌘,", trailingTint: .secondary) { dismiss(); actions.showSettings() }
            MenuActionRow(title: "Quit Cloak", symbol: "power", trailingText: "⌘Q", trailingTint: .secondary) { dismiss(); NSApp.terminate(nil) }
        }
    }

    private func cloudCreditGlanceRow(_ glance: CloudCreditGlance) -> some View {
        MenuActionRow(title: glance.title, subtitle: glance.detail, symbol: glance.symbol, symbolTint: glance.tone.color, pill: (glance.badgeText, glance.tone)) { dismiss(); actions.showFunds() }.accessibilityHint("Opens Funds")
    }

    private func runtimePackProgressRow(pack: Manifest.RuntimePack, state: RuntimePackManager.PackState) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 6) {
                ProgressView().controlSize(.mini); Text(runtimePackStatusText(pack: pack, state: state)).font(.caption.weight(.medium)).lineLimit(2); Spacer(minLength: 4)
                if state.isBusy { Button("Cancel") { supervisor.runtimePacks.cancel(pack.id) }.buttonStyle(.borderless).font(.caption2.weight(.medium)).foregroundStyle(.secondary) }
            }
            if case .downloading(let done, let total) = state, total > 0 { ProgressView(value: Double(done), total: Double(total)).controlSize(.small).accessibilityLabel("Download") }
            DownloadSourceLink(url: pack.archiveURL)
        }.padding(.horizontal, 6).padding(.vertical, 2)
    }

    private func runtimePackStatusText(pack: Manifest.RuntimePack, state: RuntimePackManager.PackState) -> String {
        let torSuffix = supervisor.runtimePacks.isDownloadingOverTor(pack.id) ? " over Tor" : ""
        return switch state {
        case .startingTor: "Starting Tor for \(pack.title)…"
        case .downloading(let done, let total): "Downloading \(pack.title)\(torSuffix) (\(CloakByteFormat.string(done)) / \(CloakByteFormat.string(total)))…"
        case .extracting: "Checking \(pack.title)…"; default: pack.title
        }
    }

    private func attentionBanner(reason: Reason) -> some View {
        let fix = Fix(for: reason, download: download)
        return InlineNoticeBanner(text: reason.remedy(with: fix), title: reason.title(with: fix), tone: .attention) {
            if let fix {
                Button(fix.title) {
                    dismiss()
                    switch fix {
                    case .start: supervisor.send(.start); actions.showChat(); case .download: actions.showDetails()
                    case .repair: download.repair(); actions.showDetails(); case .showModel: Fix.showModel()
                    }
                }.controlSize(.small)
            }
        }
    }

    private var pinnedCloudApps: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Pinned Apps").font(.caption.weight(.semibold)).foregroundStyle(.secondary).padding(.horizontal, 6)
            ForEach(door.apps.filter(\.policy.pinnedToMenuBar)) { app in
                let cloud = PinnedAppCloud(app: app, door: door, settings: settings)
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(app.name).font(.callout.weight(.medium)).lineLimit(1).minimumScaleFactor(0.8)
                        Text(cloud.detail).font(.caption).foregroundStyle(cloud.tone == .attention ? .orange : .secondary)
                        if door.effectiveRoute(for: app) == .tempo, let budget = app.policy.tempoAllowance {
                            Text(budget.remainingLabel).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                        }
                    }
                    Spacer(minLength: 4)
                    if cloud.needsProvider {
                        Button(state.choosingCloudFor == app.id ? "Cancel" : "Choose provider…") { state.choosingCloudFor = state.choosingCloudFor == app.id ? nil : app.id }
                            .controlSize(.small).accessibilityLabel("Choose a cloud provider for \(app.name)")
                    } else {
                        Toggle("Cloud for \(app.name)", isOn: Binding(get: { cloud.enabled }, set: { on in saveCloudChoice(for: app) { $0.localOnly = !on } }))
                            .labelsHidden().toggleStyle(.switch).controlSize(.small).disabled(!cloud.canSwitch).accessibilityLabel("Cloud for \(app.name)").tip("Off sends this app's new requests to Local only.")
                    }
                }.padding(.horizontal, 6)
                if state.choosingCloudFor == app.id && cloud.needsProvider {
                    ForEach(DoorPayment.allCases.filter { $0.macRoute.isCloud && $0.isAllowed(in: settings.effectiveSecurityProfile) }) { provider in
                        Button(provider.title) { saveCloudChoice(for: app) { $0.route = provider.macRoute; $0.localOnly = false }; state.choosingCloudFor = nil }.buttonStyle(.borderless).padding(.leading, 10)
                    }
                }
            }
            if let cloudSaveError { Text(cloudSaveError).font(.caption).foregroundStyle(.orange).padding(.horizontal, 6) }
        }
    }
    private func saveCloudChoice(for app: AgentApp, _ change: (inout AgentAppPolicy) -> Void) { cloudSaveError = door.updateAppPolicy(app.id, change) ? nil : "Couldn't save the cloud setting for \(app.name)." }
}

private struct MenuActionRow: View {
    let title: String; var subtitle: String? = nil; let symbol: String; var symbolTint: Color = .secondary
    var trailingText: String? = nil; var trailingTint: Color = .secondary; var pill: (String, Tone)? = nil; var dotColor: Color? = nil; let action: () -> Void
    @State private var hovering = false; @Environment(\.accessibilityReduceMotion) private var reduceMotion; @ScaledMetric(relativeTo: .callout) private var symbolWidth: CGFloat = 16
    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Image(systemName: symbol).font(.callout).foregroundStyle(hovering && symbolTint == .secondary ? .primary : symbolTint).frame(width: symbolWidth).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 1) {
                    Text(title).font(.callout.weight(.medium)).foregroundStyle(.primary).lineLimit(1).minimumScaleFactor(0.85)
                    if let subtitle { Text(subtitle).font(.caption2).foregroundStyle(.secondary).lineLimit(1) }
                }
                Spacer(minLength: 4)
                if let dotColor { Circle().fill(dotColor).frame(width: 6, height: 6).accessibilityHidden(true) }
                if let pill { CalmStatusLabel(pill.0, pill.1, truncatable: false) }
                if let trailingText { Text(trailingText).font(.caption.monospacedDigit()).foregroundStyle(trailingTint) }
                if subtitle != nil || pill != nil {
                    Image(systemName: "chevron.right").font(.caption2.weight(.semibold)).foregroundStyle(.tertiary).offset(x: hovering && !reduceMotion ? 2 : 0).animation(reduceMotion ? nil : .hover, value: hovering).accessibilityHidden(true)
                }
            }.padding(.horizontal, 8).padding(.vertical, 5)
        }.buttonStyle(.tactile(cornerRadius: 8, pressScale: 0.985, hoverOpacity: 0.08)).onHover { hovering = $0 }
    }
}

struct CompactPrivacyToggleButton: View {
    let symbol, label: String; let isOn, isActive, isBusy: Bool; let tip: String; let action: () -> Void
    @State private var hovering = false; @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @ScaledMetric(relativeTo: .callout) private var symbolSize: CGFloat = 12; @ScaledMetric(relativeTo: .callout) private var side: CGFloat = 26
    private var iconColor: Color { isActive ? .green : (isOn ? .green.opacity(0.8) : (hovering ? .primary : .secondary)) }
    var body: some View {
        Button(action: action) {
            ZStack {
                if isBusy { ProgressView().controlSize(.mini) } else { Image(systemName: symbol).font(.system(size: symbolSize, weight: .semibold)).foregroundStyle(iconColor) }
            }.frame(width: side, height: side).background(isOn ? Color.green.opacity(hovering ? 0.22 : 0.14) : Color.primary.opacity(hovering ? 0.10 : 0.05), in: Circle())
                .overlay(Circle().strokeBorder(isOn ? Color.green.opacity(0.45) : Color.primary.opacity(0.12), lineWidth: 1))
                .animation(reduceMotion ? nil : .hover, value: hovering).animation(reduceMotion ? nil : Motion.quick, value: isOn)
        }.buttonStyle(.tactile(Circle(), pressScale: 0.93, hoverOpacity: 0)).onHover { hovering = $0 }.tip(tip).accessibilityLabel("\(label): \(isOn ? "on" : "off")")
    }
}

private struct TorOnionMark: Shape {
    func path(in r: CGRect) -> Path {
        func pt(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: r.minX + r.width * x, y: r.minY + r.height * y) }
        var p = Path()
        p.move(to: pt(0.50, 0.22)); p.addQuadCurve(to: pt(0.36, 0.06), control: pt(0.45, 0.11))
        p.move(to: pt(0.50, 0.22)); p.addQuadCurve(to: pt(0.64, 0.06), control: pt(0.55, 0.11))
        p.move(to: pt(0.50, 0.22))
        p.addCurve(to: pt(0.84, 0.62), control1: pt(0.62, 0.28), control2: pt(0.84, 0.42))
        p.addCurve(to: pt(0.50, 0.94), control1: pt(0.84, 0.82), control2: pt(0.68, 0.94))
        p.addCurve(to: pt(0.16, 0.62), control1: pt(0.32, 0.94), control2: pt(0.16, 0.82))
        p.addCurve(to: pt(0.50, 0.22), control1: pt(0.16, 0.42), control2: pt(0.38, 0.28))
        p.move(to: pt(0.50, 0.25)); p.addCurve(to: pt(0.50, 0.93), control1: pt(0.31, 0.48), control2: pt(0.31, 0.78))
        p.move(to: pt(0.50, 0.25)); p.addCurve(to: pt(0.50, 0.93), control1: pt(0.69, 0.48), control2: pt(0.69, 0.78))
        return p
    }
}
