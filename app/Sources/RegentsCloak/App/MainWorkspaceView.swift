import AppKit
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakDoor
import CloakSupervisor
import Observation
import SwiftUI

/// Tabs inside the Main Window's `Connected Apps` sphere.
enum ConnectedAppsTab: String, CaseIterable, Identifiable {
    case apps = "Apps & Rules"
    case activity = "Live Activity"
    case permissions = "Permissions"

    var id: Self { self }
}

/// Tabs inside the Main Window's `Local Work` sphere (`Antseed` is intentionally disabled).
enum LocalWorkTab: String, CaseIterable, Identifiable {
    case darkbloom = "Darkbloom"
    case antseed = "Antseed"
    case taskmarket = "Taskmarket"

    var id: Self { self }
}

/// Shared observable navigation state for Cloak's single Main Window + optional Pop-Out Conversation.
@MainActor @Observable
final class MainWindowSelection {
    private static let drawerKey = "sh.regents.cloak.chatDrawerOpen"

    var nav: CloakNavigationState
    var connectedAppsTab: ConnectedAppsTab = .apps {
        didSet { if connectedAppsTab != oldValue { Speed.untilDrawn("connected apps tab") } }
    }
    var localWorkTab: LocalWorkTab = .darkbloom {
        didSet {
            if localWorkTab == .antseed { localWorkTab = oldValue == .antseed ? .darkbloom : oldValue; return }
            if localWorkTab != oldValue { Speed.untilDrawn("local work tab") }
        }
    }
    enum ActiveSheet: String, Identifiable {
        case credits, trustProofs
        var id: Self { self }
    }

    var activeSheet: ActiveSheet?

    init() {
        let savedDrawer = UserDefaults.standard.object(forKey: Self.drawerKey) as? Bool ?? true
        self.nav = CloakNavigationState(sphere: .chat, returnLink: nil, poppedOutConversationID: nil, chatDrawerOpen: savedDrawer)
    }

    var sphere: CloakSphere {
        get { nav.sphere }
        set {
            guard nav.sphere != newValue else { return }
            Speed.untilDrawn("main sphere \(newValue.rawValue)")
            nav.sphere = newValue
            if nav.returnLink?.sphere == newValue { nav.returnLink = nil }
        }
    }

    var returnLink: CloakReturnLink? {
        get { nav.returnLink }
        set { nav.returnLink = newValue }
    }

    var poppedOutConversationID: UUID? {
        get { nav.poppedOutConversationID }
        set { nav.poppedOutConversationID = newValue }
    }

    var chatDrawerOpen: Bool {
        get { nav.chatDrawerOpen }
        set {
            nav.chatDrawerOpen = newValue
            UserDefaults.standard.set(newValue, forKey: Self.drawerKey)
        }
    }

    func navigate(to destination: CloakSphere, returnTo: CloakReturnLink? = nil) {
        if nav.sphere != destination { Speed.untilDrawn("main sphere \(destination.rawValue)") }
        nav.navigate(to: destination, returnTo: returnTo)
    }

    @discardableResult
    func followReturnLink() -> CloakReturnLink? {
        let link = nav.followReturnLink()
        if let link { Speed.untilDrawn("return to \(link.sphere.rawValue)") }
        return link
    }

    func toggleChatDrawer() {
        chatDrawerOpen.toggle()
    }
}

/// Unified primary macOS workspace: fixed 72pt Liquid Glass left rail (never squishable)
/// + state-preserving `AppKitPaneDeck` across all 5 operational spheres.
struct MainWorkspaceView: View {
    let settings: AppSettings
    let prompt: QuickPrompt
    let supervisor: Supervisor
    let door: Door
    let near: NearMode
    let chat: Chat
    let download: ModelDownload
    let downloads: [ModelDownload]
    let adapterDownloads: [String: ModelDownload]
    let indicator: MenuBarIndicator
    let openDoor: () -> Void
    let showSettings: () -> Void
    let showDetails: () -> Void
    let showAdvancedSettings: () -> Void
    let showTour: () -> Void
    #if DARKBLOOM
    let darkbloom: @MainActor () -> DarkbloomMode
    #endif
    @Bindable var selection: MainWindowSelection
    @Bindable var localSelection: LocalWorkspaceView.Selection
    @Bindable var settingsSelection: SettingsView.Selection

    #if DARKBLOOM
    static func window(
        settings: AppSettings, prompt: QuickPrompt, supervisor: Supervisor, door: Door, near: NearMode,
        chat: Chat, download: ModelDownload, downloads: [ModelDownload], adapterDownloads: [String: ModelDownload],
        indicator: MenuBarIndicator,
        openDoor: @escaping () -> Void, showSettings: @escaping () -> Void, showDetails: @escaping () -> Void,
        showAdvancedSettings: @escaping () -> Void, showTour: @escaping () -> Void,
        darkbloom: @escaping @MainActor () -> DarkbloomMode,
        selection: MainWindowSelection, localSelection: LocalWorkspaceView.Selection, settingsSelection: SettingsView.Selection
    ) -> NSWindow {
        makeWindow(
            rootView: MainWorkspaceView(
                settings: settings, prompt: prompt, supervisor: supervisor, door: door, near: near,
                chat: chat, download: download, downloads: downloads, adapterDownloads: adapterDownloads,
                indicator: indicator, openDoor: openDoor, showSettings: showSettings,
                showDetails: showDetails, showAdvancedSettings: showAdvancedSettings, showTour: showTour,
                darkbloom: darkbloom, selection: selection, localSelection: localSelection, settingsSelection: settingsSelection
            ),
            prompt: prompt, chat: chat, selection: selection
        )
    }
    #else
    static func window(
        settings: AppSettings, prompt: QuickPrompt, supervisor: Supervisor, door: Door, near: NearMode,
        chat: Chat, download: ModelDownload, downloads: [ModelDownload], adapterDownloads: [String: ModelDownload],
        indicator: MenuBarIndicator,
        openDoor: @escaping () -> Void, showSettings: @escaping () -> Void, showDetails: @escaping () -> Void,
        showAdvancedSettings: @escaping () -> Void, showTour: @escaping () -> Void,
        selection: MainWindowSelection, localSelection: LocalWorkspaceView.Selection, settingsSelection: SettingsView.Selection
    ) -> NSWindow {
        makeWindow(
            rootView: MainWorkspaceView(
                settings: settings, prompt: prompt, supervisor: supervisor, door: door, near: near,
                chat: chat, download: download, downloads: downloads, adapterDownloads: adapterDownloads,
                indicator: indicator, openDoor: openDoor, showSettings: showSettings,
                showDetails: showDetails, showAdvancedSettings: showAdvancedSettings, showTour: showTour,
                selection: selection, localSelection: localSelection, settingsSelection: settingsSelection
            ),
            prompt: prompt, chat: chat, selection: selection
        )
    }
    #endif

    private static func makeWindow(
        rootView: MainWorkspaceView, prompt: QuickPrompt, chat: Chat, selection: MainWindowSelection
    ) -> NSWindow {
        let window = ClosingWindow(
            contentRect: .zero,
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = "Cloak"
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.closesOnEscape = false
        window.onKeyEquivalent = { event in
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            let key = event.charactersIgnoringModifiers?.lowercased()
            if flags == [.command, .option], let key {
                switch key {
                case "1": selection.navigate(to: .chat); return true
                case "2": selection.navigate(to: .local); return true
                case "3": selection.navigate(to: .cloudAndCredits); return true
                case "4": selection.navigate(to: .connectedApps); return true
                case "5": selection.navigate(to: .privateFunds); return true
                case "6": selection.navigate(to: .localWork); return true
                case "s":
                    if selection.sphere != .chat { selection.navigate(to: .chat) }
                    selection.toggleChatDrawer()
                    return true
                default: break
                }
            }
            if flags == .command, key == "[" {
                if selection.followReturnLink() != nil { return true }
                if selection.sphere == .cloudAndCredits, AppDelegate.current?.settingsSelection.cloudProvider != .wallets {
                    AppDelegate.current?.settingsSelection.cloudProvider = .wallets
                    return true
                }
            }
            if flags == [.command, .shift], key == "p" {
                if selection.sphere == .chat, let id = chat.selection {
                    if selection.poppedOutConversationID == id { AppDelegate.current?.dockPoppedOutConversation() }
                    else { AppDelegate.current?.popOutConversation(id) }
                    return true
                }
            }
            guard selection.sphere == .chat else { return false }
            return ChatView.handleChatKeyEquivalent(event, chat: chat)
        }

        let content = NSHostingController(rootView: rootView.environment(prompt))
        content.sizingOptions = []
        window.contentViewController = content
        window.enforceMinimumContentSize(NSSize(width: CloakWindowMinSize.mainWindowWidth, height: CloakWindowMinSize.mainWindowHeight))
        window.setContentSize(NSSize(width: CloakWindowMinSize.mainDefaultWidth, height: CloakWindowMinSize.mainDefaultHeight))
        window.setFrameAutosaveName("sh.regents.cloak.window.main.v1")
        return window
    }

    var body: some View {
        HStack(spacing: 0) {
            CompactAppRail(
                selection: selection,
                settings: settings,
                door: door,
                indicator: indicator,
                showSettings: showSettings
            )
            .layoutPriority(1)
            Divider()
            VStack(spacing: 0) {
                if let link = selection.returnLink {
                    ReturnBreadcrumbBar(label: link.label, onReturn: followReturn, onDismiss: { selection.returnLink = nil })
                    Divider()
                }
                AppKitPaneDeck(selection: selection.sphere, onVisibilityChange: { sphere, visible in
                    if sphere == .privateFunds {
                        ShieldedWallet.shared.setPaneVisible(visible && settings.anonFundsTermsAccepted)
                    }
                    #if DARKBLOOM
                    if sphere == .localWork {
                        if visible && selection.localWorkTab == .darkbloom { darkbloom().open() }
                        else { AppDelegate.current?.madeDarkbloomMode?.close() }
                    }
                    #endif
                }) { sphere in
                    AnyView(sphereContent(for: sphere))
                }
                .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity)
            }
            .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity)
            .clipped()
        }
        .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .topLeading)
        .buttonStyle(.cloakPush)
        .sheet(item: $selection.activeSheet) { sheet in
            switch sheet {
            case .credits:
                CreditsView(onClose: { selection.activeSheet = nil })
                    .frame(minWidth: 520, minHeight: 460)
            case .trustProofs:
                TrustProofsSheet(
                    supervisor: supervisor, near: near, door: door, payer: chat.payer, settings: settings,
                    chatReceipts: { AppDelegate.current?.chatSentCloudReceipts ?? [] },
                    onClose: { selection.activeSheet = nil }
                )
                .frame(minWidth: 640, minHeight: 500)
            }
        }
        .bugReportCornerButton()
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        .modifier(BreakUIToggleChrome())
        #endif
    }

    private func followReturn() {
        guard let link = selection.followReturnLink() else { return }
        if link.sphere == .local, let raw = link.localPageRaw, let page = LocalWorkspaceView.Page(rawValue: raw) {
            localSelection.page = page
        }
    }

    @ViewBuilder
    private func sphereContent(for sphere: CloakSphere) -> some View {
        switch sphere {
        case .chat:
            ChatView(
                chat: chat,
                selection: selection,
                showDetails: showDetails,
                showAgents: { selection.navigate(to: .connectedApps) },
                showNearSettings: { AppDelegate.current?.showPrivateCloudSettings(.near) },
                showLlamaSettings: { AppDelegate.current?.openLocalModels(returnTo: CloakReturnLink(sphere: .chat, label: "Chat")) },
                showLocalAccessSettings: { AppDelegate.current?.showLocalWorkspace(page: .localAccess) }
            )
        case .local:
            LocalWorkspaceView(
                chat: chat,
                supervisor: supervisor,
                downloads: downloads,
                adapterDownloads: adapterDownloads,
                door: door,
                showChat: { AppDelegate.current?.showChat() },
                selection: localSelection
            )
        case .cloudAndCredits:
            CloudAndCreditsView(
                settings: settings,
                selection: settingsSelection,
                wallet: chat.wallet,
                veniceMode: chat.veniceMode,
                surplusMode: chat.surplusMode,
                arcMode: chat.arcMode,
                payer: chat.payer,
                near: near,
                supervisor: supervisor,
                download: download,
                showFunds: { AppDelegate.current?.showCloudAndFunds() },
                showGeneral: showSettings,
                showStatus: showDetails
            )
        case .connectedApps:
            ConnectedAppsWorkspaceView(
                door: door,
                supervisor: supervisor,
                settings: settings,
                download: download,
                openDoor: openDoor,
                showDetails: showDetails,
                showDoorSettings: showAdvancedSettings,
                showFunds: { AppDelegate.current?.showCloudAndFunds() },
                selection: selection,
                settingsSelection: settingsSelection
            )
        case .privateFunds:
            ShieldedWalletView(
                embeddedInSettings: true,
                anonFundsTermsAccepted: Binding(get: { settings.anonFundsTermsAccepted }, set: { if $0 { settings.acceptAnonFundsTerms() } }),
                anonFundsTermsAcceptedAt: settings.anonFundsTermsAcceptedAt
            )
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
            .contentMargins(.top, 8, for: .scrollContent)
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .localWork:
            #if DARKBLOOM
            LocalWorkWorkspaceView(
                settings: settings, supervisor: supervisor, selection: selection,
                isVisible: selection.sphere == .localWork, darkbloom: darkbloom
            )
            #else
            LocalWorkWorkspaceView(
                settings: settings, supervisor: supervisor, selection: selection,
                isVisible: selection.sphere == .localWork
            )
            #endif
        }
    }
}

/// Fixed 72pt Liquid Glass left navigation rail sized to sit cleanly below macOS traffic lights.
private struct CompactAppRail: View {
    @Bindable var selection: MainWindowSelection
    @Bindable var settings: AppSettings
    let door: Door
    let indicator: MenuBarIndicator
    let showSettings: () -> Void
    @Namespace private var railNS
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private static let railWidth: CGFloat = 72

    private var profileShortLabel: String {
        switch settings.securityProfile {
        case .localOnly: "Local"
        case .anonCloud: "Anon"
        case .privateCloud: "All"
        }
    }

    private var profileDotColor: Color {
        switch settings.securityProfile {
        case .localOnly: .green
        case .anonCloud: .purple
        case .privateCloud: .accentColor
        }
    }

    var body: some View {
        VStack(spacing: 6) {
            Spacer().frame(height: 36)

            ForEach(CloakSphere.allCases) { sphere in
                RailButton(
                    title: sphere.railLabel,
                    fullTitle: sphere.fullTitle,
                    symbol: sphere.symbol,
                    shortcutHint: "⌘⌥\(sphere.shortcutDigit)",
                    selected: selection.sphere == sphere,
                    badgeCount: badgeCount(for: sphere),
                    badgeColor: sphere == .connectedApps ? .green : .accentColor,
                    hasUnreadDot: sphere == .chat && indicator.hasUnreadAnswer,
                    isPoppedOut: sphere == .chat && selection.poppedOutConversationID != nil,
                    selectionNS: railNS
                ) {
                    withAnimation(reduceMotion ? nil : Motion.quick) { selection.navigate(to: sphere) }
                    if sphere == .chat { indicator.hasUnreadAnswer = false }
                }
            }

            Spacer(minLength: 12)

            VStack(spacing: 8) {
                Button(action: showSettings) {
                    HStack(spacing: 4) {
                        Circle().fill(profileDotColor).frame(width: 6, height: 6)
                        Text(profileShortLabel).font(.system(size: 9.5, weight: .medium)).foregroundStyle(.secondary).lineLimit(1)
                    }
                    .padding(.horizontal, 7).padding(.vertical, 3)
                    .background(Color.primary.opacity(0.06), in: Capsule())
                }
                .buttonStyle(.tactile(Capsule(), pressScale: 0.95, hoverOpacity: 0.08))
                .tip("Security Profile: \(settings.securityProfile.title) — click to change in Settings")
                .accessibilityLabel("Security Profile: \(settings.securityProfile.title)")

                RailButton(
                    title: "Settings",
                    fullTitle: "Settings",
                    symbol: "gearshape",
                    shortcutHint: "⌘,",
                    selected: false,
                    badgeCount: 0,
                    badgeColor: .secondary,
                    hasUnreadDot: false,
                    isPoppedOut: false,
                    selectionNS: nil,
                    action: showSettings
                )
            }
            .padding(.bottom, 12)
        }
        .padding(.horizontal, 6)
        .frame(width: Self.railWidth)
        .frame(maxHeight: .infinity)
        .background(.ultraThinMaterial)
    }

    private func badgeCount(for sphere: CloakSphere) -> Int {
        switch sphere {
        case .connectedApps: settings.doorPaused ? 0 : door.liveActiveGrants.count
        default: 0
        }
    }
}

private struct RailButton: View {
    let title: String
    let fullTitle: String
    let symbol: String
    let shortcutHint: String
    let selected: Bool
    let badgeCount: Int
    let badgeColor: Color
    let hasUnreadDot: Bool
    let isPoppedOut: Bool
    let selectionNS: Namespace.ID?
    let action: () -> Void

    @State private var hovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        Button(action: action) {
            VStack(spacing: 3) {
                ZStack(alignment: .topTrailing) {
                    Image(systemName: symbol)
                        .font(.system(size: 16, weight: selected ? .semibold : .regular))
                        .foregroundStyle(selected ? Color.accentColor : (hovering ? .primary : .secondary))
                        .scaleEffect(hovering && !reduceMotion ? 1.06 : 1.0)
                        .animation(reduceMotion ? nil : .hover, value: hovering)
                        .frame(width: 26, height: 22)
                        .accessibilityHidden(true)

                    if badgeCount > 0 {
                        Text("\(min(badgeCount, 99))")
                            .font(.system(size: 9, weight: .bold).monospacedDigit())
                            .foregroundStyle(.white)
                            .padding(.horizontal, 4).padding(.vertical, 0.5)
                            .background(badgeColor, in: Capsule())
                            .offset(x: 6, y: -3)
                    } else if hasUnreadDot {
                        Circle()
                            .fill(Color.accentColor)
                            .frame(width: 7, height: 7)
                            .offset(x: 3, y: -1)
                    } else if isPoppedOut {
                        Image(systemName: "arrow.up.right.square.fill")
                            .font(.system(size: 9))
                            .foregroundStyle(.secondary)
                            .offset(x: 5, y: -3)
                    }
                }
                Text(title)
                    .font(.system(size: 10, weight: selected ? .semibold : .medium))
                    .foregroundStyle(selected ? .primary : (hovering ? .primary : .secondary))
                    .lineLimit(1)
                    .minimumScaleFactor(0.85)
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 7)
            .background {
                if selected {
                    let pill = RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .fill(Color.accentColor.opacity(0.16))
                        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.accentColor.opacity(0.34), lineWidth: 0.75))
                    if let selectionNS {
                        pill.matchedGeometryEffect(id: "railSelection", in: selectionNS)
                    } else {
                        pill
                    }
                }
            }
        }
        .buttonStyle(.tactile(cornerRadius: 10, pressScale: 0.95, hoverOpacity: 0.08, suppressHover: selected))
        .onHover { hovering = $0 }
        .tip("\(fullTitle) (\(shortcutHint))")
        .accessibilityLabel(fullTitle)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

private struct ReturnBreadcrumbBar: View {
    let label: String
    let onReturn: () -> Void
    let onDismiss: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Button(action: onReturn) {
                Label("Return to \(label)", systemImage: "chevron.left")
                    .font(.caption.weight(.medium))
            }
            .buttonStyle(.cloakPush)
            .controlSize(.small)
            Spacer()
            Button(action: onDismiss) {
                Image(systemName: "xmark")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(.secondary)
                    .frame(width: 20, height: 20)
            }
            .buttonStyle(.tactile(Circle(), pressScale: 0.92, hoverOpacity: 0.10))
            .accessibilityLabel("Dismiss return bar")
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 7)
        .background(Color.accentColor.opacity(0.06))
    }
}

/// Connected Apps sphere uniting Apps & Firewall Rules, Live Activity, and Permissions.
struct ConnectedAppsWorkspaceView: View {
    let door: Door
    let supervisor: Supervisor
    let settings: AppSettings
    let download: ModelDownload
    let openDoor: () -> Void
    let showDetails: () -> Void
    let showDoorSettings: () -> Void
    let showFunds: () -> Void
    @Bindable var selection: MainWindowSelection
    @Bindable var settingsSelection: SettingsView.Selection

    var body: some View {
        VStack(spacing: 0) {
            SettingsSubTabBar(tabs: ConnectedAppsTab.allCases, selection: $selection.connectedAppsTab, title: \.rawValue)
            AppKitPaneDeck(selection: selection.connectedAppsTab) { tab in
                AnyView(content(for: tab))
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    @ViewBuilder
    private func content(for tab: ConnectedAppsTab) -> some View {
        switch tab {
        case .apps:
            AgentsView(
                door: door, supervisor: supervisor, settings: settings, download: download, openDoor: openDoor,
                showDetails: showDetails, showDoorSettings: showDoorSettings, showFunds: showFunds,
                pendingInspectRequestID: $settingsSelection.pendingInspectRequestID
            )
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
            .contentMargins(.top, 8, for: .scrollContent)
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .activity:
            ActivityDashboardView(
                door: door, settings: settings,
                openPermissions: { selection.connectedAppsTab = .permissions },
                openConnectedApps: { selection.connectedAppsTab = .apps }
            )
        case .permissions:
            PermissionsView(
                door: door, settings: settings,
                openConnectedApps: { selection.connectedAppsTab = .apps }
            )
        }
    }
}
