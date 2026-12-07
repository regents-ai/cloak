import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import Observation
import SwiftUI

/// Compact, zero-network-call status glance surfaced inside the Menu Bar panel
/// for live Venice DIEM daily credit availability and urgent zkAPI ETH deposit expiry.
struct CloudCreditGlance: Equatable, Sendable {
    let title: String
    let detail: String
    let badgeText: String
    let tone: Tone
    let symbol: String
}

/// Native macOS 27 menu bar panel anchored below Cloak's `NSStatusItem` via
/// `NSStatusItemExpandedInterfaceDelegate` + `NSStatusItemExpandedInterfaceSession`.
///
/// Compact everyday menu answering three quick questions:
/// 1. What can I do now? (Ask Cloak, Open Chat, Connected Apps, Settings)
/// 2. Is anything working or spending? (Accurate activity status, conditional downloads/spend/serving)
/// 3. How do I stop connected apps? (Precise Pause/Resume Connected Apps control)
@MainActor
final class MenuPanelController: NSObject {
    struct Actions {
        let showChat: () -> Void
        let showConnectedApps: () -> Void
        let showLocalWorkspace: () -> Void
        let showShieldedWallet: () -> Void
        let inspectDoorRequest: (UUID) -> Void
        let showFunds: () -> Void
        let showTour: () -> Void
        let showDetails: () -> Void
        let showSettings: () -> Void
        let showCommandWheel: () -> Void
        let checkForUpdates: () -> Void
        let submitPrompt: (String) -> Void
        let tryCloudModel: () -> Void
        let selectMode: (Chat.Kind) -> Void
        let activeMode: () -> Chat.Kind
        /// When an answer last arrived in a saved chat that still exists.
        let lastChat: () -> Date?
        let continueLastChat: () -> Void
        let fundsBadge: () -> String?
        let cloudCreditGlance: () -> CloudCreditGlance?
        let menuStatusSnapshot: () -> CloakMenuStatus.Snapshot
        #if DARKBLOOM
        let showDarkbloom: () -> Void
        #endif
    }

    @MainActor
    @Observable
    fileprivate final class PanelState {
        var selectedMode: Chat.Kind = .llama
        var choosingCloudFor: UUID?
        /// Read as the panel opens: the way back shows a time, never a title.
        var lastChat: Date?
    }

    private let supervisor: Supervisor
    private let download: ModelDownload
    private let settings: AppSettings
    private let door: Door
    private let indicator: MenuBarIndicator
    private let actions: Actions
    private let state = PanelState()
    private var madePanel: MenuBarPanel?
    private var madeHosting: NSHostingController<MenuPanelView>?
    private var panel: MenuBarPanel { ensurePanel().0 }
    private var hosting: NSHostingController<MenuPanelView> { ensurePanel().1 }
    private var cancelSession: (() -> Void)?
    private weak var anchorButtonWindow: NSWindow?
    private var globalClickMonitor: Any?
    private var localMouseMonitor: Any?
    private var localKeyMonitor: Any?
    private var resizeTask: Task<Void, Never>?
    private var isShowing = false
    private var hideGeneration: UInt64 = 0

    init(
        supervisor: Supervisor,
        download: ModelDownload,
        settings: AppSettings,
        door: Door,
        indicator: MenuBarIndicator,
        actions: Actions
    ) {
        self.supervisor = supervisor
        self.download = download
        self.settings = settings
        self.door = door
        self.indicator = indicator
        self.actions = actions
        super.init()
    }

    private func ensurePanel() -> (MenuBarPanel, NSHostingController<MenuPanelView>) {
        if let madePanel, let madeHosting {
            return (madePanel, madeHosting)
        }
        let panel = MenuBarPanel()
        let hosting = NSHostingController(
            rootView: MenuPanelView(
                supervisor: supervisor,
                download: download,
                settings: settings,
                door: door,
                indicator: indicator,
                state: state,
                actions: actions,
                dismiss: { [weak self] in self?.requestDismiss() }
            )
        )
        hosting.sizingOptions = [.preferredContentSize]
        hosting.view.wantsLayer = true
        hosting.view.layer?.backgroundColor = NSColor.clear.cgColor

        let glass = NSGlassEffectView()
        glass.cornerRadius = 18
        glass.wantsLayer = true
        glass.layer?.cornerRadius = 18
        glass.layer?.cornerCurve = .continuous
        glass.layer?.masksToBounds = true
        glass.contentView = hosting.view
        panel.contentView = glass
        panel.onResignKey = { [weak self] in
            self?.requestDismiss()
        }
        panel.onEscape = { [weak self] in
            self?.requestDismiss()
        }
        self.madePanel = panel
        self.madeHosting = hosting
        return (panel, hosting)
    }

    func show(below statusItem: NSStatusItem, cancelSession: @escaping () -> Void) {
        // Never open an unclickable non-activating panel on top of an active
        // AppKit modal loop (clicks would just beep); surface the modal dialog instead.
        if let modal = NSApp.modalWindow {
            cancelSession()
            NSApp.setActivationPolicy(.regular)
            NSApp.activate(ignoringOtherApps: true)
            modal.makeKeyAndOrderFront(nil)
            return
        }

        Speed.untilDrawn("menu panel")
        hideGeneration &+= 1
        state.choosingCloudFor = nil
        state.selectedMode = actions.activeMode()
        state.lastChat = actions.lastChat()
        anchorButtonWindow = statusItem.button?.window
        self.cancelSession = cancelSession
        isShowing = true

        // Cancel any in-flight fade-out animation so rapid re-opens never appear invisible.
        NSAnimationContext.runAnimationGroup { ctx in
            ctx.duration = 0
            panel.animator().alphaValue = 1
        }
        panel.alphaValue = 1

        let size = measuredSize()
        panel.setContentSize(size)
        position(below: statusItem, size: size)
        installMonitors()
        startResizeObserver()
        panel.makeKeyAndOrderFront(nil)

        // Refresh disk/free-space state off the main thread so opening never stalls on APFS XPC.
        download.refreshAsync()
    }

    func hide(animated: Bool) {
        guard isShowing || madePanel?.isVisible == true else { return }
        hideGeneration &+= 1
        let generation = hideGeneration
        isShowing = false
        cancelSession = nil
        anchorButtonWindow = nil
        resizeTask?.cancel()
        resizeTask = nil
        removeMonitors()
        if animated {
            NSAnimationContext.runAnimationGroup { ctx in
                ctx.duration = 0.12
                panel.animator().alphaValue = 0
            } completionHandler: { [weak self] in
                MainActor.assumeIsolated {
                    guard let self, self.hideGeneration == generation, !self.isShowing else { return }
                    self.panel.orderOut(nil)
                    self.panel.alphaValue = 1
                }
            }
        } else {
            panel.orderOut(nil)
            panel.alphaValue = 1
        }
    }

    private func measuredSize() -> NSSize {
        let width: CGFloat = 336
        let screen = anchorButtonWindow?.screen ?? panel.screen ?? NSScreen.main
        let maximum = min(620, (screen?.visibleFrame.height ?? 640) - 16)
        let fitting = hosting.sizeThatFits(in: CGSize(width: width, height: maximum))
        return NSSize(width: width, height: min(max(fitting.height, 200), maximum))
    }

    /// Keeps the panel's top edge pinned under the menu bar when startup steps
    /// or conditional status banners expand/collapse while the panel is already open.
    private func startResizeObserver() {
        resizeTask?.cancel()
        resizeTask = Task { [weak self, supervisor, download, door, indicator, state] in
            for await _ in Observations({
                (supervisor.phase, supervisor.startStep, supervisor.loadedLocalModel, supervisor.runtimePacks.activeDownload?.state, download.state, door.isPaused, door.apps.filter(\.policy.pinnedToMenuBar).count, door.apps.count, door.requests.count, door.requests.first?.stage, indicator.isDarkbloomServing, state.choosingCloudFor)
            }) {
                guard let self, self.isShowing else { break }
                await Task.yield()
                guard self.isShowing else { break }
                self.updateHeightPinnedToTop()
            }
        }
    }

    private func updateHeightPinnedToTop() {
        let next = measuredSize()
        let current = panel.frame
        guard abs(current.height - next.height) > 1 else { return }
        let screen = anchorButtonWindow?.screen ?? panel.screen ?? NSScreen.main
        let visible = screen?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        let top = min(current.maxY, visible.maxY - 6)
        let y = max(visible.minY + 8, top - next.height)
        let frame = NSRect(x: current.minX, y: y, width: next.width, height: next.height)
        panel.setFrame(frame, display: true, animate: true)
    }

    private func requestDismiss() {
        guard isShowing else { return }
        if let cancel = cancelSession {
            cancelSession = nil
            cancel()
        } else {
            hide(animated: true)
        }
    }

    private func position(below statusItem: NSStatusItem, size: NSSize) {
        guard let button = statusItem.button, let buttonWindow = button.window else {
            panel.center()
            return
        }
        let buttonFrame = buttonWindow.convertToScreen(button.convert(button.bounds, to: nil))
        let screen = buttonWindow.screen ?? NSScreen.main
        let visible = screen?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)

        let idealX = buttonFrame.midX - size.width / 2
        let clampedX = min(max(idealX, visible.minX + 8), visible.maxX - size.width - 8)
        let idealY = buttonFrame.minY - size.height - 6
        let minY = visible.minY + 8
        let maxY = max(minY, visible.maxY - size.height - 6)
        let clampedY = min(max(idealY, minY), maxY)
        panel.setFrameOrigin(NSPoint(x: clampedX, y: clampedY))
    }

    private func installMonitors() {
        removeMonitors()
        globalClickMonitor = NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.requestDismiss()
            }
        }
        localMouseMonitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self] event in
            guard let self, self.isShowing else { return event }
            if event.window !== self.panel && event.window !== self.anchorButtonWindow {
                self.requestDismiss()
            }
            return event
        }
        localKeyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, self.panel.isKeyWindow else { return event }
            if event.keyCode == 53 { // Escape
                self.requestDismiss()
                return nil
            }
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            if flags == .command, let key = event.charactersIgnoringModifiers?.lowercased() {
                switch key {
                case ",":
                    self.requestDismiss()
                    self.actions.showSettings()
                    return nil
                case "q":
                    self.requestDismiss()
                    NSApp.terminate(nil)
                    return nil
                case "o":
                    self.requestDismiss()
                    self.actions.showChat()
                    return nil
                default:
                    break
                }
            }
            return event
        }
    }

    private func removeMonitors() {
        if let globalClickMonitor {
            NSEvent.removeMonitor(globalClickMonitor)
            self.globalClickMonitor = nil
        }
        if let localMouseMonitor {
            NSEvent.removeMonitor(localMouseMonitor)
            self.localMouseMonitor = nil
        }
        if let localKeyMonitor {
            NSEvent.removeMonitor(localKeyMonitor)
            self.localKeyMonitor = nil
        }
    }
}

private final class MenuBarPanel: NSPanel {
    var onResignKey: (() -> Void)?
    var onEscape: (() -> Void)?

    init() {
        super.init(
            contentRect: NSRect(x: 0, y: 0, width: 336, height: 420),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: true
        )
        isFloatingPanel = true
        level = .popUpMenu
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient]
        hidesOnDeactivate = false
        isReleasedWhenClosed = false
        isOpaque = false
        backgroundColor = .clear
        // NSGlassEffectView provides its own native Liquid Glass rim and elevation;
        // enabling NSWindow.hasShadow on a borderless glass panel causes WindowServer
        // to draw rectangular dark shadow artifacts outside the 18pt rounded corners.
        hasShadow = false
    }

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }

    override func resignKey() {
        super.resignKey()
        onResignKey?()
    }

    override func cancelOperation(_ sender: Any?) {
        onEscape?()
    }

    /// Routes standard Edit shortcuts (`⌘C`, `⌘V`, `⌘X`, `⌘A`, `⌘Z`, `⇧⌘Z`)
    /// directly to the responder chain so text editing works cleanly even when
    /// Cloak is running in `.accessory` (menu-bar-only) mode with no main menu.
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        guard let key = event.charactersIgnoringModifiers?.lowercased() else {
            return super.performKeyEquivalent(with: event)
        }
        if flags == .command {
            switch key {
            case "v": return NSApp.sendAction(#selector(NSText.paste(_:)), to: nil, from: self)
            case "c": return NSApp.sendAction(#selector(NSText.copy(_:)), to: nil, from: self)
            case "x": return NSApp.sendAction(#selector(NSText.cut(_:)), to: nil, from: self)
            case "a": return NSApp.sendAction(#selector(NSText.selectAll(_:)), to: nil, from: self)
            case "z": return NSApp.sendAction(Selector(("undo:")), to: nil, from: self)
            default: break
            }
        } else if flags == [.command, .shift], key == "z" {
            return NSApp.sendAction(Selector(("redo:")), to: nil, from: self)
        }
        return super.performKeyEquivalent(with: event)
    }
}

private struct MenuPanelView: View {
    let supervisor: Supervisor
    let download: ModelDownload
    @Bindable var settings: AppSettings
    let door: Door
    let indicator: MenuBarIndicator
    let state: MenuPanelController.PanelState
    let actions: MenuPanelController.Actions
    let dismiss: () -> Void

    @State private var draft = ""
    @State private var cloudSaveError: String?
    /// The memory chip's column, which grows with its caption.
    @ScaledMetric(relativeTo: .caption) private var chipWidth: CGFloat = 14
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorSchemeContrast) private var contrast

    private var surfaceFill: Color {
        reduceTransparency ? Color(nsColor: .controlBackgroundColor) : Color.primary.opacity(0.06)
    }

    private var surfaceStroke: Color {
        contrast == .increased ? Color(nsColor: .labelColor).opacity(0.35) : Color.primary.opacity(0.10)
    }

    private var cardShape: ConcentricRectangle {
        ConcentricRectangle(corners: .concentric(minimum: .fixed(10)), isUniform: true)
    }

    private var statusPresentation: CloakMenuStatus.Presentation {
        CloakMenuStatus.resolve(actions.menuStatusSnapshot())
    }

    private var statusTone: Tone {
        switch statusPresentation.tone {
        case .ready: .ready
        case .active: .working
        case .warning: .attention
        case .error: .blocked
        }
    }

    private var showConnectedAppsBar: Bool {
        !door.apps.isEmpty || door.hasSpendOrActivityToday || settings.doorPaused
    }

    private var showFundsShortcut: Bool {
        settings.securityProfile.allowsAnyCloud && (state.selectedMode != .llama || door.hasSpendOrActivityToday)
    }

    private var connectedAppsSpendLine: String? {
        let snap = door.spendSnapshot
        let spent = snap.spentTodayMicroUSD
        let pending = snap.reservedMicroUSD
        let policy = AppSettings.spendPolicy(in: .standard)
        guard spent > 0 || pending > 0 else { return nil }
        let spentText = Self.formatMicroUSD(spent)
        if policy.enabled, policy.dailyLimitMicroUSD > 0 {
            let limitText = Self.formatMicroUSD(policy.dailyLimitMicroUSD)
            if pending > 0 {
                return "Today: \(spentText) of \(limitText) · \(Self.formatMicroUSD(pending)) pending"
            }
            return "Today: \(spentText) of \(limitText)"
        }
        if pending > 0 {
            return "Today: \(spentText) · \(Self.formatMicroUSD(pending)) pending"
        }
        return "Today: \(spentText)"
    }

    private static func formatMicroUSD(_ microUSD: UInt64) -> String {
        String(format: "$%.2f", Double(microUSD) / 1_000_000.0)
    }

    var body: some View {
        ViewThatFits(in: .vertical) {
            contents.fixedSize(horizontal: false, vertical: true)
            ScrollView { contents }
        }
        .frame(width: 336)
        .background(reduceTransparency ? Color(nsColor: .windowBackgroundColor) : Color.clear)
        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
    }

    private var contents: some View {
        VStack(alignment: .leading, spacing: 11) {
            headerSection

            if door.apps.contains(where: \.policy.pinnedToMenuBar) {
                pinnedCloudApps
            }

            if supervisor.phase.state == .preparing {
                VStack(alignment: .leading, spacing: 8) {
                    StartupProgressView(supervisor: supervisor)
                }
                .padding(10)
                .background(surfaceFill, in: cardShape)
                .overlay(cardShape.stroke(surfaceStroke, lineWidth: 1))
            } else if case .needsAttention(let reason) = supervisor.phase {
                attentionBanner(reason: reason)
            }

            if supervisor.phase.state != .preparing,
               let activePack = supervisor.runtimePacks.activeDownload {
                runtimePackProgressCard(pack: activePack.pack, state: activePack.state)
            }

            if download.state != .installed && (download.isUnderWay || settings.securityProfile.allowsAnyCloud) {
                Button {
                    dismiss()
                    actions.showDetails()
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "arrow.down.circle.fill")
                            .foregroundStyle(Color.accentColor)
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(download.isUnderWay
                                ? "Downloading \(download.model.label)…"
                                : "Download \(download.model.label)")
                                .font(.callout.weight(.medium))
                            Text("Prompt rewriter for Tor · \(DownloadSection.text(download.total))")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.right")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .accessibilityHidden(true)
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 8)
                    .background(surfaceFill, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(surfaceStroke, lineWidth: 1))
                    .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
                .buttonStyle(.plain)
                .hover(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .accessibilityHint("Opens download details in Status")
            }

            quickPromptField
            primaryActionsSection

            if let loaded = supervisor.loadedLocalModel {
                localMemoryRow(loaded: loaded)
            }

            if settings.securityProfile.allowsAnyCloud {
                TimelineView(.everyMinute) { _ in
                    if let glance = actions.cloudCreditGlance() {
                        cloudCreditGlanceRow(glance)
                    }
                }
            }

            if let spendLine = connectedAppsSpendLine {
                Text(spendLine)
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary)
            }

            if !door.requests.isEmpty {
                liveTrafficFeedSection
            }

            #if DARKBLOOM
            if indicator.isDarkbloomServing {
                Button {
                    dismiss()
                    actions.showDarkbloom()
                } label: {
                    HStack(spacing: 8) {
                        Text("Darkbloom Earn")
                            .font(.caption.weight(.medium))
                        Spacer(minLength: 0)
                        StatusPill("Earning", .ready)
                        Image(systemName: "chevron.right")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.tertiary)
                            .accessibilityHidden(true)
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 7)
                    .background(surfaceFill, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(surfaceStroke, lineWidth: 1))
                    .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
                .buttonStyle(.plain)
                .hover(RoundedRectangle(cornerRadius: 10, style: .continuous))
            }
            #endif

            Divider().opacity(0.5)
            footerRow
        }
        .padding(14)
        .textSelection(.enabled)
    }

    private func cloudCreditGlanceRow(_ glance: CloudCreditGlance) -> some View {
        let accent: Color = switch glance.tone {
        case .blocked: .red
        case .attention: .orange
        case .working: .accentColor
        case .ready: .green
        case .off: .secondary
        }
        return Button {
            dismiss()
            actions.showFunds()
        } label: {
            HStack(spacing: 8) {
                Image(systemName: glance.symbol)
                    .font(.callout)
                    .foregroundStyle(accent)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 1) {
                    Text(glance.title)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.primary)
                        .monospacedDigit()
                        .lineLimit(1)
                    Text(glance.detail)
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                        .lineLimit(1)
                }
                Spacer(minLength: 4)
                StatusPill(glance.badgeText, glance.tone)
                Image(systemName: "chevron.right")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(.tertiary)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 7)
            .background(surfaceFill, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(surfaceStroke, lineWidth: 1))
            .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        }
        .buttonStyle(.plain)
        .hover(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .accessibilityHint("Opens Funds")
    }

    private var headerSection: some View {
        HStack(spacing: 10) {
            HStack(spacing: 8) {
                Text("Cloak")
                    .font(.headline)
                StatusPill(statusPresentation.title, statusTone)
            }
            Spacer(minLength: 8)
            Button {
                dismiss()
                actions.showCommandWheel()
            } label: {
                Image(systemName: "circle.grid.cross")
                    .font(.caption.weight(.medium))
            }
            .buttonStyle(.glass)
            .controlSize(.small)
            .accessibilityLabel("Command Wheel")
            .tip("Open Cloak Command Wheel (⌥⇧Space or right-click menu bar icon).")
            if settings.doorPaused {
                Button {
                    settings.doorPaused = false
                } label: {
                    Label("Resume apps", systemImage: "play.fill")
                        .font(.caption.weight(.medium))
                }
                .buttonStyle(.glassProminent)
                .controlSize(.small)
                .tip("Resume Connected Apps requests through Cloak.")
            } else if showConnectedAppsBar {
                Button {
                    settings.doorPaused = true
                } label: {
                    Label("Pause apps", systemImage: "pause.fill")
                        .font(.caption.weight(.medium))
                }
                .buttonStyle(.glass)
                .controlSize(.small)
                .tip("Stops new Connected Apps requests through Cloak and cancels queued requests. Requests already sent may still incur charges.")
            }
        }
    }

    @ViewBuilder
    private func runtimePackProgressCard(
        pack: Manifest.RuntimePack,
        state: RuntimePackManager.PackState
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                ProgressView()
                    .controlSize(.mini)
                Text(runtimePackStatusText(pack: pack, state: state))
                    .font(.caption.weight(.medium))
                    .lineLimit(2)
                Spacer(minLength: 4)
                if case .downloading = state {
                    Button("Cancel") {
                        supervisor.runtimePacks.cancel(pack.id)
                    }
                    .buttonStyle(.borderless)
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(.secondary)
                }
            }
            if case .downloading(let done, let total) = state, total > 0 {
                ProgressView(value: Double(done), total: Double(total))
                    .controlSize(.small)
                    .accessibilityLabel("Download")
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(surfaceFill, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(surfaceStroke, lineWidth: 1))
    }

    private func runtimePackStatusText(
        pack: Manifest.RuntimePack,
        state: RuntimePackManager.PackState
    ) -> String {
        switch state {
        case .downloading(let done, let total):
            let doneText = ByteCountFormatter.string(fromByteCount: done, countStyle: .file)
            let totalText = ByteCountFormatter.string(fromByteCount: total, countStyle: .file)
            return "Downloading \(pack.title) (\(doneText) / \(totalText))…"
        case .extracting:
            return "Checking \(pack.title)…"
        default:
            return pack.title
        }
    }

    private func attentionBanner(reason: Reason) -> some View {
        let fix = Fix(for: reason, download: download)
        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: "exclamationmark.triangle.fill")
                    .foregroundStyle(.orange)
                    .font(.callout)
                    .accessibilityHidden(true)
                Text(reason.title(with: fix))
                    .font(.callout.weight(.medium))
                    .lineLimit(2)
                Spacer(minLength: 0)
            }
            Text(reason.remedy(with: fix))
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if let fix {
                HStack {
                    Spacer()
                    Button(fix.title) {
                        dismiss()
                        switch fix {
                        case .start:
                            supervisor.send(.start)
                            actions.showChat()
                        case .download:
                            actions.showDetails()
                        case .repair:
                            download.repair()
                            actions.showDetails()
                        case .showModel:
                            Fix.showModel()
                        }
                    }
                    .buttonStyle(.glass)
                    .controlSize(.small)
                }
            }
        }
        .padding(10)
        .background(Color.orange.opacity(reduceTransparency ? 0.18 : 0.12), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.orange.opacity(0.35), lineWidth: 1))
    }

    private var quickPromptField: some View {
        QuickDraftField(
            draft: $draft,
            fill: surfaceFill,
            stroke: surfaceStroke,
            shape: cardShape,
            submit: submitDraft
        )
    }

    private func submitDraft() {
        let trimmed = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        draft = ""
        dismiss()
        actions.submitPrompt(trimmed)
    }

    private var primaryActionsSection: some View {
        VStack(spacing: 6) {
            if let last = state.lastChat {
                PanelTileButton(
                    title: "Continue Chat",
                    symbol: "arrow.uturn.forward",
                    badge: last.formatted(.relative(presentation: .named)),
                    fill: surfaceFill,
                    stroke: surfaceStroke
                ) {
                    dismiss()
                    actions.continueLastChat()
                }
            }
            LazyVGrid(columns: [GridItem(.flexible(), spacing: 6), GridItem(.flexible(), spacing: 6)], spacing: 6) {
                PanelTileButton(title: "Open Chat", symbol: "bubble.left", fill: surfaceFill, stroke: surfaceStroke) {
                    dismiss()
                    actions.showChat()
                }
                PanelTileButton(
                    title: "Connected Apps",
                    symbol: "cable.connector",
                    fill: surfaceFill,
                    stroke: surfaceStroke
                ) {
                    dismiss()
                    actions.showConnectedApps()
                }
                PanelTileButton(
                    title: "Local AI & Data",
                    symbol: "books.vertical",
                    fill: surfaceFill,
                    stroke: surfaceStroke
                ) {
                    dismiss()
                    actions.showLocalWorkspace()
                }
                if ShieldedWalletView.isAvailable {
                    PanelTileButton(title: "Shielded Wallet", symbol: "lock.shield", fill: surfaceFill, stroke: surfaceStroke) {
                        dismiss()
                        actions.showShieldedWallet()
                    }
                }
            }
            HStack(spacing: 6) {
                PanelTileButton(title: "Settings", symbol: "gearshape", fill: surfaceFill, stroke: surfaceStroke) {
                    dismiss()
                    actions.showSettings()
                }
                if showFundsShortcut {
                    let balanceBadge = actions.fundsBadge()
                    PanelTileButton(
                        title: "Funds",
                        symbol: "creditcard",
                        badge: balanceBadge,
                        badgeTint: .green,
                        fill: surfaceFill,
                        stroke: surfaceStroke
                    ) {
                        dismiss()
                        actions.showFunds()
                    }
                    .frame(width: balanceBadge == nil ? 108 : 140)
                }
            }
            if settings.securityProfile.allowsAnyCloud && state.selectedMode == .llama {
                Button {
                    dismiss()
                    actions.tryCloudModel()
                } label: {
                    HStack(spacing: 7) {
                        Image(systemName: "cloud")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .accessibilityHidden(true)
                        Text("Cloud Model…")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.secondary)
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.right")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.tertiary)
                            .accessibilityHidden(true)
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                    .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                }
                .buttonStyle(.plain)
                .hover(RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
        }
    }

    private func localMemoryRow(loaded: Supervisor.LoadedLocalModel) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "memorychip")
                .font(.caption.weight(.semibold))
                .foregroundStyle(.green)
                .frame(width: chipWidth)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(loaded.label)
                    .font(.caption.weight(.medium))
                    .lineLimit(1)
                    .minimumScaleFactor(0.8)
                Text("~\(Memory.text(loaded.estimatedMemoryBytes)) in memory")
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 6)
            StatusPill("Loaded", .ready)
            Button("Unload") {
                supervisor.unloadLocalModels()
            }
            .buttonStyle(.glass)
            .controlSize(.mini)
            .tip("Free this model's unified memory right now. It loads automatically again on your next local prompt.")
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(surfaceFill, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(surfaceStroke, lineWidth: 1))
    }

    private var pinnedCloudApps: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Pinned Apps")
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
            ForEach(door.apps.filter(\.policy.pinnedToMenuBar)) { app in
                let cloud = PinnedAppCloud(app: app, door: door, settings: settings)
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(app.name)
                            .font(.callout.weight(.medium))
                            .lineLimit(1)
                            .minimumScaleFactor(0.8)
                        StatusPill(cloud.detail, cloud.tone)
                    }
                    Spacer(minLength: 4)
                    if cloud.needsProvider {
                        Button(state.choosingCloudFor == app.id ? "Cancel" : "Choose provider…") {
                            state.choosingCloudFor = state.choosingCloudFor == app.id ? nil : app.id
                        }
                        .controlSize(.small)
                        .accessibilityLabel("Choose a cloud provider for \(app.name)")
                    } else {
                        Toggle("Cloud for \(app.name)", isOn: Binding(
                            get: { cloud.enabled },
                            set: { on in saveCloudChoice(for: app) { $0.localOnly = !on } }))
                            .labelsHidden()
                            .toggleStyle(.switch)
                            .controlSize(.small)
                            .disabled(!cloud.canSwitch)
                            .accessibilityLabel("Cloud for \(app.name)")
                            .tip("Off sends this app's new requests to Local only.")
                    }
                }
                if state.choosingCloudFor == app.id && cloud.needsProvider {
                    ForEach(DoorPayment.allCases.filter { $0.macRoute.isCloud && $0.isAllowed(in: settings.securityProfile) }) { provider in
                        Button(provider.title) {
                            saveCloudChoice(for: app) {
                                $0.route = provider.macRoute
                                $0.localOnly = false
                            }
                            state.choosingCloudFor = nil
                        }
                        .buttonStyle(.borderless)
                    }
                }
            }
            if let cloudSaveError {
                Text(cloudSaveError)
                    .font(.caption)
                    .foregroundStyle(.orange)
            }
        }
        .padding(10)
        .background(surfaceFill, in: cardShape)
        .overlay(cardShape.stroke(surfaceStroke, lineWidth: 1))
    }

    private func saveCloudChoice(for app: AgentApp, _ change: (inout AgentAppPolicy) -> Void) {
        cloudSaveError = door.updateAppPolicy(app.id, change) ? nil : "Couldn't save the cloud setting for \(app.name)."
    }

    private var liveTrafficFeedSection: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: "waveform.path.ecg")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                Text("Traffic")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Spacer(minLength: 0)
                Button("Inspect") {
                    dismiss()
                    actions.showConnectedApps()
                }
                .buttonStyle(.link)
                .font(.caption2)
            }

            ForEach(door.requests.prefix(3)) { req in
                Button {
                    dismiss()
                    actions.inspectDoorRequest(req.id)
                } label: {
                    HStack(alignment: .center, spacing: 7) {
                        VStack(alignment: .leading, spacing: 1) {
                            HStack(spacing: 4) {
                                Text(door.sender(of: req))
                                    .font(.caption.weight(.medium))
                                    .lineLimit(1)
                                    .minimumScaleFactor(0.8)
                                if let dest = req.destination ?? req.route?.providerName {
                                    Text("→ \(dest)")
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                        .truncationMode(.tail)
                                }
                            }
                            HStack(spacing: 5) {
                                if let secret = req.blockedSecret {
                                    Text(secret)
                                        .font(.caption2.weight(.medium))
                                        .foregroundStyle(.red)
                                        .lineLimit(1)
                                        .minimumScaleFactor(0.8)
                                } else {
                                    if let masked = req.shielded, masked > 0 {
                                        Text("\(masked) masked")
                                            .font(.caption2.weight(.medium))
                                            .foregroundStyle(.teal)
                                    }
                                    if let charged = req.chargedMicroUSD, charged > 0 {
                                        Text(Self.formatMicroUSD(charged))
                                            .font(.caption2.monospacedDigit())
                                            .foregroundStyle(.secondary)
                                    } else if req.route == .local {
                                        Text("$0 local")
                                            .font(.caption2)
                                            .foregroundStyle(.secondary)
                                    }
                                }
                            }
                        }
                        Spacer(minLength: 0)
                        trafficPill(for: req)
                    }
                    .padding(.vertical, 3)
                    .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
                .buttonStyle(.plain)
                .hover(RoundedRectangle(cornerRadius: 6, style: .continuous))
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(surfaceFill, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(surfaceStroke, lineWidth: 1))
    }

    /// A request's state, as Connected Apps shows it.
    private func trafficPill(for req: AgentRequest) -> StatusPill {
        if req.blockedSecret != nil { return StatusPill("Blocked", .blocked) }
        return switch req.stage {
        case .rewording: StatusPill("Rewording", .working)
        case .sending: StatusPill("Sending", .working)
        case .answered: StatusPill("Answered", .ready)
        case .stopped: StatusPill("Stopped", .attention)
        case .left(let paid): StatusPill("Disconnected", paid ? .attention : .off)
        }
    }

    private var footerRow: some View {
        HStack(spacing: 10) {
            SkillPilotLink()
                .font(.caption.weight(.medium))
            FooterLinkButton(title: "Welcome") {
                dismiss()
                actions.showTour()
            }
            FooterLinkButton(title: "Updates") {
                dismiss()
                actions.checkForUpdates()
            }
            FooterLinkButton(title: "Quit") {
                dismiss()
                NSApp.terminate(nil)
            }
            Spacer()
            Text("\(supervisor.manifest.release)")
                .font(.caption2)
                .foregroundStyle(.tertiary)
        }
        .padding(.horizontal, 2)
    }
}

private struct QuickDraftField: View {
    @Binding var draft: String
    let fill: Color
    let stroke: Color
    let shape: ConcentricRectangle
    let submit: () -> Void
    /// Send's symbol and the square it sits in, which grow with the field's text.
    @ScaledMetric(relativeTo: .callout) private var sendSize: CGFloat = 18
    @ScaledMetric(relativeTo: .callout) private var sendSide: CGFloat = 22

    private var hasDraft: Bool {
        !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "lock.fill")
                .font(.caption)
                .foregroundStyle(.secondary)
                .accessibilityHidden(true)

            ZStack(alignment: .leading) {
                if draft.isEmpty {
                    Text("Ask Cloak…")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
                TextField("", text: $draft)
                    .textFieldStyle(.plain)
                    .focusEffectDisabled()
                    .font(.callout)
                    .foregroundStyle(.primary)
                    .onSubmit(submit)
                    .accessibilityLabel("Ask Cloak")
            }
            .frame(maxWidth: .infinity, minHeight: 22, alignment: .leading)

            ZStack {
                if hasDraft {
                    Button(action: submit) {
                        Image(systemName: "arrow.up.circle.fill")
                            .font(.system(size: sendSize))
                            .foregroundStyle(Color.accentColor)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Open Draft in Chat")
                } else {
                    Text("↵")
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                        .accessibilityHidden(true)
                }
            }
            .frame(width: sendSide, height: sendSide)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(fill, in: shape)
        .overlay(shape.stroke(stroke, lineWidth: 1))
    }
}

private struct PanelTileButton: View {
    let title: String
    let symbol: String
    var badge: String? = nil
    var badgeTint: Color = .secondary
    let fill: Color
    let stroke: Color
    let action: () -> Void
    @State private var hovering = false
    /// The symbol's column, which grows with the title.
    @ScaledMetric(relativeTo: .callout) private var symbolWidth: CGFloat = 16

    var body: some View {
        Button(action: action) {
            HStack(spacing: 7) {
                Image(systemName: symbol)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .frame(width: symbolWidth)
                    .accessibilityHidden(true)
                Text(title)
                    .font(.callout.weight(.medium))
                    .lineLimit(1)
                    .minimumScaleFactor(0.8)
                Spacer(minLength: 0)
                if let badge {
                    Text(badge)
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(badgeTint)
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(badgeTint.opacity(0.14), in: Capsule())
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .background(
                hovering ? Color.primary.opacity(0.10) : fill,
                in: ConcentricRectangle(corners: .concentric(minimum: .fixed(10)), isUniform: true)
            )
            .overlay(ConcentricRectangle(corners: .concentric(minimum: .fixed(10)), isUniform: true).stroke(stroke, lineWidth: 1))
            .contentShape(ConcentricRectangle(corners: .concentric(minimum: .fixed(10)), isUniform: true))
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
    }
}

/// Compact circular/pill icon button for genuinely toggleable privacy features
/// (Tor in NEAR mode, Cover Traffic in Tor-backed modes). Turns green when on.
struct CompactPrivacyToggleButton: View {
    let symbol: String
    let label: String
    let isOn: Bool
    let isActive: Bool
    let isBusy: Bool
    let tip: String
    let action: () -> Void
    @State private var hovering = false
    /// The symbol and its circle, which grow with the text beside them.
    @ScaledMetric(relativeTo: .callout) private var symbolSize: CGFloat = 12
    @ScaledMetric(relativeTo: .callout) private var side: CGFloat = 26

    private var iconColor: Color {
        if isActive { return .green }
        if isOn { return .green.opacity(0.8) }
        return hovering ? .primary : .secondary
    }

    var body: some View {
        Button(action: action) {
            ZStack {
                if isBusy {
                    ProgressView()
                        .controlSize(.mini)
                } else {
                    Image(systemName: symbol)
                        .font(.system(size: symbolSize, weight: .semibold))
                        .foregroundStyle(iconColor)
                }
            }
            .frame(width: side, height: side)
            .background(
                isOn
                    ? Color.green.opacity(hovering ? 0.22 : 0.14)
                    : (hovering ? Color.primary.opacity(0.10) : Color.primary.opacity(0.05)),
                in: Circle()
            )
            .overlay(
                Circle()
                    .strokeBorder(
                        isOn ? Color.green.opacity(0.45) : Color.primary.opacity(0.12),
                        lineWidth: 1
                    )
            )
            .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .tip(tip)
        .accessibilityLabel("\(label): \(isOn ? "on" : "off")")
    }
}

private struct FooterLinkButton: View {
    let title: String
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            Text(title)
                .font(.caption)
                .foregroundStyle(hovering ? .primary : .secondary)
                .padding(.horizontal, 6)
                .padding(.vertical, 4)
                .background(
                    hovering ? Color.primary.opacity(0.08) : Color.clear,
                    in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                )
                .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
    }
}
