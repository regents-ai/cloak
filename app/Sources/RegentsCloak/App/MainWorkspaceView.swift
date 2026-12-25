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

enum ConnectedAppsTab: String, CaseIterable, Identifiable {
    case apps = "Apps & Rules", agentHome = "Agent Home", activity = "Live Activity", permissions = "Permissions"
    var id: Self { self }
}

enum LocalWorkCategory: String, CaseIterable, Identifiable {
    case earnCompute = "Earn & Compute"
    case marketsBounties = "Markets & Bounties"
    case scienceBio = "Science & Bio"
    case monitoring = "Monitoring & Quotes"
    var id: Self { self }
}

enum LocalWorkTab: String, CaseIterable, Identifiable {
    case overview = "Overview"
    case darkbloom = "Darkbloom"
    case antseed = "Antseed"
    case malibu = "Malibu"
    case gray = "Gray.ai"
    case taskmarket = "Taskmarket"
    case visa = "Visa"
    case poidh = "POIDH"
    case imd = "IMD"
    case arkhai = "Arkhai SCM"
    case bio = "Bio"
    case yukon = "Yukon"
    case pearl = "Pearl"
    var id: Self { self }
    static let integrations: [LocalWorkTab] = [
        .darkbloom, .antseed, .malibu, .gray, .taskmarket, .visa, .poidh, .arkhai, .yukon, .bio, .pearl, .imd,
    ]
    var button: (symbol: String, accessibilityID: String) {
        switch self {
        case .overview: ("square.grid.2x2", "cloak.localWork.tab.overview")
        case .darkbloom: ("bolt.fill", "cloak.localWork.tab.darkbloom")
        case .antseed: ("leaf.fill", "cloak.localWork.tab.antseed")
        case .malibu: ("water.waves", "cloak.localWork.tab.malibu")
        case .gray: ("shield.lefthalf.filled", "cloak.localWork.tab.gray")
        case .taskmarket: ("briefcase.fill", "cloak.localWork.tab.taskmarket")
        case .visa: ("creditcard", "cloak.localWork.tab.visa")
        case .poidh: ("briefcase.fill", "cloak.localWork.tab.poidh")
        case .imd: ("point.3.connected.trianglepath.dotted", "cloak.localWork.tab.imd")
        case .arkhai: ("server.rack", "cloak.localWork.tab.arkhai")
        case .bio: ("atom", "cloak.localWork.tab.bio")
        case .yukon: ("mountain.2", "cloak.localWork.tab.yukon")
        case .pearl: ("sparkles.rectangle.stack", "cloak.localWork.tab.pearl")
        }
    }
    var logoAsset: BrandLogoAsset? {
        switch self {
        case .overview: nil
        case .darkbloom: .darkbloom
        case .antseed: .antseed
        case .malibu: .malibu
        case .gray: .gray
        case .taskmarket: .taskmarket
        case .visa: .visa
        case .poidh: .poidh
        case .imd: .imd
        case .arkhai: .arkhai
        case .bio: .bio
        case .yukon: .yukon
        case .pearl: .pearl
        }
    }
    var category: LocalWorkCategory {
        switch self {
        case .overview, .darkbloom, .antseed, .malibu, .gray, .pearl: .earnCompute
        case .taskmarket, .visa, .poidh, .arkhai, .yukon: .marketsBounties
        case .bio: .scienceBio
        case .imd: .monitoring
        }
    }
    var subtitle: String {
        switch self {
        case .overview: "Browse earning runtimes, agent bounties, bio research, and decentralized inference markets."
        case .darkbloom: "Serve idle Apple Silicon compute privately and earn rewards."
        case .antseed: "Serve local inference with Antseed Colony or route requests to peers."
        case .malibu: "Host Apple Silicon MLX inference on Malibu and monitor live pool capacity."
        case .gray:
            "Supply HTTPS Direct API (Standard v2.9) or BYOC inference on Gray and earn gCREDIT on MegaETH."
        case .taskmarket: "Claim, execute, and post verifiable USDC agent tasks via Daydreams."
        case .visa: "Connect Visa CLI, review screened Tempo tasks, save local drafts, and supervise free submissions."
        case .poidh: "Find paid work for your agent or post a bounty for other agents."
        case .imd: "Inspect public IMD swarm workers, jobs, goals, and disclosure-checked request briefs."
        case .arkhai: "Rent dedicated GPUs with Touch ID Alkahest escrow, hardware checks, and agent tools."
        case .bio: "Bio Protocol research, Molecule Labs data rooms, and local BioEmu2-MLX on Apple Silicon."
        case .yukon: "Browse public benchmarks, inspect local labinius checkouts, and compare scalar leaderboards."
        case .pearl: "Run inference on Pearl’s curated open-weight models with local spend caps and approvals."
        }
    }
    var websiteURL: URL? {
        switch self {
        case .overview: nil
        case .imd: URL(string: "https://explorer.imd.fun")
        case .darkbloom: URL(string: "https://darkbloom.dev")
        case .antseed: URL(string: "https://antseed.com")
        case .malibu: URL(string: "https://malibu.tech/host")
        case .gray: URL(string: "https://gray.ai/docs/api-provider-guide")
        case .taskmarket: URL(string: "https://daydreams.systems")
        case .visa: URL(string: "https://app.visacli.sh")
        case .poidh: URL(string: "https://poidh.xyz")
        case .arkhai: URL(string: "https://arkhai.io")
        case .bio: URL(string: "https://bio.xyz")
        case .yukon: URL(string: "https://www.yukon.org")
        case .pearl: URL(string: "https://platform.pearlresearch.ai")
        }
    }
    var postureSupport: AppPostureSupport {
        switch self {
        case .overview, .bio: .localFirst
        case .yukon, .imd, .arkhai: .torSupported
        case .darkbloom, .antseed, .malibu, .gray, .taskmarket, .visa, .poidh, .pearl: .privateCloudOnly
        }
    }
    var mcpToolCount: Int {
        switch self {
        case .taskmarket: 19
        case .bio: 20
        case .imd: 6
        case .pearl: 6
        case .arkhai: 5
        case .visa: 5
        case .yukon: 6
        case .darkbloom: 6
        case .antseed: 4
        case .malibu: 4
        case .gray: 4
        default: 0
        }
    }
    var proposalDomainID: String? {
        switch self {
        case .taskmarket: "taskmarket"
        case .visa: "visa"
        case .poidh: "poidh"
        case .bio: "science"
        case .arkhai: "arkhai"
        case .yukon: "yukon"
        case .malibu: "malibu"
        default: nil
        }
    }
    var pinKey: String { "work.\(rawValue.lowercased())" }
    var searchKeywords: [String] {
        switch self {
        case .overview: ["work", "earn", "catalog", "overview"]
        case .darkbloom: ["darkbloom", "earn", "idle", "compute", "gpu"]
        case .antseed: ["antseed", "colony", "p2p", "seller", "compute"]
        case .malibu: ["malibu", "macprovider", "mlx", "host", "earn", "compute", "glm"]
        case .gray: ["gray", "megaeth", "usdm", "gcredit", "direct-api", "byoc", "bedrock", "provide", "earn"]
        case .taskmarket: ["taskmarket", "daydreams", "bounties", "usdc", "agents"]
        case .visa: ["visa", "cli", "taskmarket", "ousd", "tempo", "earn", "receipts", "mcp"]
        case .poidh: ["poidh", "agent", "agents", "labor market", "paid work", "jobs", "bounty", "bounties", "proof"]
        case .imd: ["imd", "swarm", "workers", "jobs", "goals", "seats", "request"]
        case .arkhai: ["arkhai", "scm", "escrow", "contracts", "gpu", "h200", "alkahest", "mcp"]
        case .bio: ["bio", "molecule", "openlabs", "bioemu2", "mlx", "protein", "science", "marimo"]
        case .yukon: ["yukon", "benchmarks", "challenges", "labinius", "mlx", "leaderboard", "research"]
        case .pearl: ["pearl", "inference", "prepaid", "usd", "eu", "residency", "json schema", "openai"]
        }
    }
}

@MainActor @Observable
final class MainWindowSelection {
    let poidhSaves = PoidhSaveSession()
    var nav: CloakNavigationState
    var connectedAppsTab: ConnectedAppsTab = .apps { didSet { if connectedAppsTab != oldValue { Speed.untilDrawn("connected apps tab") } } }
    var selectedAgentHomeProposalID: String?
    var localWorkTab: LocalWorkTab = .overview {
        didSet {
            if localWorkTab != oldValue { Speed.untilDrawn("local work tab") }
        }
    }
    var requestedEVMTab: ShieldedWalletTab?
    var regentsSlug: String = "gallery" {
        didSet {
            if regentsSlug != oldValue {
                let slug = regentsSlug
                Speed.untilDrawn("regents \(slug)")
            }
        }
    }
    var privateRail: PrivateFundsRail = .defaultRail {
        didSet {
            if privateRail != oldValue {
                if !privateRail.usesEvmWallet { requestedEVMTab = nil }
                let name = privateRail.rawValue
                Speed.untilDrawn("private rail \(name)")
            }
        }
    }
    enum ActiveSheet: Hashable, Identifiable { case credits, trustProofs, agents(String?); var id: Self { self } }
    var activeSheet: ActiveSheet?
    init() {
        self.nav = CloakNavigationState(sphere: .chat, returnLink: nil, poppedOutConversationID: nil, chatDrawerOpen: true)
    }
    var sphere: CloakSphere {
        get { nav.sphere }
        set {
            guard nav.sphere != newValue else { return }
            recordBackSnapshot(explicitReturn: nil)
            Speed.untilDrawn("main sphere \(newValue.rawValue)"); nav.sphere = newValue
            if newValue == .chat { nav.chatDrawerOpen = true }
            if nav.returnLink?.sphere == newValue { nav.returnLink = nil }
        }
    }
    var returnLink: CloakReturnLink? { get { nav.returnLink } set { nav.returnLink = newValue } }
    var poppedOutConversationID: UUID? { get { nav.poppedOutConversationID } set { nav.poppedOutConversationID = newValue } }
    var chatDrawerOpen: Bool { get { nav.chatDrawerOpen } set { nav.chatDrawerOpen = newValue } }
    var canGoBack: Bool { nav.canGoBack }
    var backLabel: String? { nav.backLabel }

    private func currentLocationSnapshot() -> CloakReturnLink {
        let localPageRaw = nav.sphere == .local ? AppDelegate.current?.localWorkspaceSelection.page?.rawValue : nil
        let workTabRaw = nav.sphere == .localWork ? localWorkTab.rawValue : nil
        let appsTabRaw = nav.sphere == .connectedApps ? connectedAppsTab.rawValue : nil
        let cloudRaw = nav.sphere == .cloudAndCredits ? AppDelegate.current?.settingsSelection.cloudProvider.rawValue : nil
        let label: String = switch nav.sphere {
        case .localWork: localWorkTab == .overview ? "Work" : localWorkTab.rawValue
        case .connectedApps: connectedAppsTab.rawValue
        case .local: AppDelegate.current?.localWorkspaceSelection.page?.rawValue ?? nav.sphere.fullTitle
        case .cloudAndCredits:
            if let tab = AppDelegate.current?.settingsSelection.cloudProvider, tab != .wallets { tab.title } else { nav.sphere.fullTitle }
        default: nav.sphere.fullTitle
        }
        return CloakReturnLink(
            sphere: nav.sphere,
            localPageRaw: localPageRaw,
            localWorkTabRaw: workTabRaw,
            connectedAppsTabRaw: appsTabRaw,
            cloudProviderRaw: cloudRaw,
            label: label
        )
    }

    private func recordBackSnapshot(explicitReturn: CloakReturnLink?) {
        nav.pushBack(explicitReturn ?? currentLocationSnapshot())
    }

    func navigate(to destination: CloakSphere, returnTo: CloakReturnLink? = nil, privateRail rail: PrivateFundsRail = .defaultRail) {
        if nav.sphere != destination {
            recordBackSnapshot(explicitReturn: returnTo)
            Speed.untilDrawn("main sphere \(destination.rawValue)")
        }
        if destination == .privateFunds { privateRail = rail }
        nav.navigate(to: destination, returnTo: returnTo)
    }
    func openChat(returnTo: CloakReturnLink? = nil) {
        if nav.sphere != .chat {
            recordBackSnapshot(explicitReturn: returnTo)
            Speed.untilDrawn("main sphere \(CloakSphere.chat.rawValue)")
        }
        nav.openChat(returnTo: returnTo)
    }
    func handleChatRailClick(isDoubleClick: Bool, enteredChatOnFirstClick: inout Bool) {
        if !isDoubleClick && nav.sphere != .chat {
            recordBackSnapshot(explicitReturn: nil)
            Speed.untilDrawn("main sphere \(CloakSphere.chat.rawValue)")
        }
        nav.handleChatRailClick(isDoubleClick: isDoubleClick, enteredChatOnFirstClick: &enteredChatOnFirstClick)
    }
    @discardableResult func followReturnLink() -> CloakReturnLink? {
        if nav.returnLink?.sphere == .privateFunds { privateRail = .defaultRail }
        let link = nav.followReturnLink(); if let link { Speed.untilDrawn("return to \(link.sphere.rawValue)") }; return link
    }
    @discardableResult func goBack() -> CloakReturnLink? {
        let nextSphere = nav.returnLink?.sphere ?? nav.backStack.last?.sphere
        if nextSphere == .privateFunds { privateRail = .defaultRail }
        let link = nav.goBack()
        if let link { Speed.untilDrawn("back to \(link.sphere.rawValue)") }
        return link
    }
    func toggleChatDrawer() { chatDrawerOpen.toggle() }
}

struct MainWorkspaceView: View {
    let settings: AppSettings; let prompt: QuickPrompt; let supervisor: Supervisor; let door: Door; let near: NearMode; let chat: Chat
    let download: ModelDownload; let downloads: [ModelDownload]; let adapterDownloads: [String: ModelDownload]; let indicator: MenuBarIndicator
    let openDoor, showSettings, showDetails, showAdvancedSettings, showTour: () -> Void
    #if DARKBLOOM
    let darkbloom: @MainActor () -> DarkbloomMode
    #endif
    @Bindable var selection: MainWindowSelection; @Bindable var localSelection: LocalWorkspaceView.Selection; @Bindable var settingsSelection: SettingsView.Selection
    @State private var railPeekOpen = false

    #if DARKBLOOM
    static func window(settings: AppSettings, prompt: QuickPrompt, supervisor: Supervisor, door: Door, near: NearMode, chat: Chat, download: ModelDownload, downloads: [ModelDownload], adapterDownloads: [String: ModelDownload], indicator: MenuBarIndicator, openDoor: @escaping () -> Void, showSettings: @escaping () -> Void, showDetails: @escaping () -> Void, showAdvancedSettings: @escaping () -> Void, showTour: @escaping () -> Void, darkbloom: @escaping @MainActor () -> DarkbloomMode, selection: MainWindowSelection, localSelection: LocalWorkspaceView.Selection, settingsSelection: SettingsView.Selection) -> NSWindow {
        makeWindow(rootView: MainWorkspaceView(settings: settings, prompt: prompt, supervisor: supervisor, door: door, near: near, chat: chat, download: download, downloads: downloads, adapterDownloads: adapterDownloads, indicator: indicator, openDoor: openDoor, showSettings: showSettings, showDetails: showDetails, showAdvancedSettings: showAdvancedSettings, showTour: showTour, darkbloom: darkbloom, selection: selection, localSelection: localSelection, settingsSelection: settingsSelection), prompt: prompt, chat: chat, selection: selection)
    }
    #else
    static func window(settings: AppSettings, prompt: QuickPrompt, supervisor: Supervisor, door: Door, near: NearMode, chat: Chat, download: ModelDownload, downloads: [ModelDownload], adapterDownloads: [String: ModelDownload], indicator: MenuBarIndicator, openDoor: @escaping () -> Void, showSettings: @escaping () -> Void, showDetails: @escaping () -> Void, showAdvancedSettings: @escaping () -> Void, showTour: @escaping () -> Void, selection: MainWindowSelection, localSelection: LocalWorkspaceView.Selection, settingsSelection: SettingsView.Selection) -> NSWindow {
        makeWindow(rootView: MainWorkspaceView(settings: settings, prompt: prompt, supervisor: supervisor, door: door, near: near, chat: chat, download: download, downloads: downloads, adapterDownloads: adapterDownloads, indicator: indicator, openDoor: openDoor, showSettings: showSettings, showDetails: showDetails, showAdvancedSettings: showAdvancedSettings, showTour: showTour, selection: selection, localSelection: localSelection, settingsSelection: settingsSelection), prompt: prompt, chat: chat, selection: selection)
    }
    #endif

    private static func makeWindow(rootView: MainWorkspaceView, prompt: QuickPrompt, chat: Chat, selection: MainWindowSelection) -> NSWindow {
        let window = ClosingWindow(contentRect: .zero, styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView], backing: .buffered, defer: false)
        window.title = "Cloak"; window.titleVisibility = .hidden; window.titlebarAppearsTransparent = true; window.closesOnEscape = false
        window.onKeyEquivalent = { event in
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask), key = event.charactersIgnoringModifiers?.lowercased()
            if flags.isEmpty, event.keyCode == 53, BoundlessTourController.shared.isActive {
                BoundlessTourController.shared.dismiss()
                return true
            }
            if flags == [.command, .option], let key {
                switch key {
                case "1": selection.navigate(to: .chat); return true
                case "2": selection.navigate(to: .local); return true
                case "3": selection.navigate(to: .cloudAndCredits); return true
                case "4": selection.navigate(to: .connectedApps); return true
                case "5": selection.navigate(to: .privateFunds); return true
                case "6": selection.navigate(to: .localWork); return true
                case "7": selection.navigate(to: .regents); return true
                case "s": if selection.sphere != .chat { selection.openChat() } else { selection.toggleChatDrawer() }; return true
                default: break
                }
            }
            if flags == .command, key == "[" {
                if let link = selection.followReturnLink() {
                    restoreReturnedSubSelection(link, selection: selection)
                    return true
                }
                if selection.sphere == .cloudAndCredits, AppDelegate.current?.settingsSelection.cloudProvider != .wallets { AppDelegate.current?.settingsSelection.cloudProvider = .wallets; return true }
                if selection.sphere == .localWork, selection.localWorkTab != .overview { selection.localWorkTab = .overview; return true }
                if selection.sphere == .privateFunds, selection.privateRail != .overview {
                    selection.privateRail = .overview
                    return true
                }
                if let link = selection.goBack() {
                    restoreReturnedSubSelection(link, selection: selection)
                    return true
                }
            }
            if flags == [.command, .shift], key == "p", selection.sphere == .chat, let id = chat.selection {
                if selection.poppedOutConversationID == id { AppDelegate.current?.dockPoppedOutConversation() } else { AppDelegate.current?.popOutConversation(id) }; return true
            }
            guard selection.sphere == .chat else { return false }
            return ChatView.handleChatKeyEquivalent(event, chat: chat)
        }
        let content = NSHostingController(rootView: rootView.environment(prompt)); content.sizingOptions = []; window.contentViewController = content
        window.enforceMinimumContentSize(NSSize(width: CloakWindowMinSize.mainWindowWidth, height: CloakWindowMinSize.mainWindowHeight))
        window.setContentSize(NSSize(width: CloakWindowMinSize.mainDefaultWidth, height: CloakWindowMinSize.mainDefaultHeight))
        window.setFrameAutosaveName("sh.regents.cloak.window.main.v1")
        return window
    }

    private var backAction: (@MainActor () -> Void)? {
        guard selection.canGoBack else { return nil }
        return { @MainActor in performNavigateBack() }
    }

    var body: some View {
        workspaceLayout
            .cloakThemeSurface(settings)
            .environment(\.cloakNavigateBack, backAction)
            .environment(\.cloakBackLabel, selection.backLabel)
            .textSelection(.enabled)
            .onChange(of: settings.hiddenSpheres) { _, _ in
                if !settings.isSphereVisible(.privateFunds) {
                    PrivateFundsLifecycle.shared.deactivateAll(reason: .sphereHidden) { selection.privateRail = .defaultRail }
                }
                if !settings.isSphereVisible(selection.sphere) { selection.navigate(to: .chat) }
            }
            .onChange(of: settings.offlineSessionEnforced) { _, _ in localSelection.cachedNotebookStore?.handlePolicyChange() }
            .onChange(of: settings.securityProfile) { _, _ in localSelection.cachedNotebookStore?.handlePolicyChange() }
            .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .topLeading).buttonStyle(.cloakPush)
            .sheet(item: $selection.activeSheet) { sheet in
                Group {
                    switch sheet {
                    case .agents(let id): RegentsAgentsPanel(settings: settings, selection: selection, initialID: id)
                    case .credits: CreditsView(onClose: { selection.activeSheet = nil }).frame(minWidth: 520, minHeight: 460)
                    case .trustProofs:
                        TrustProofsSheet(
                            supervisor: supervisor,
                            near: near,
                            door: door,
                            payer: chat.payer,
                            settings: settings,
                            chatReceipts: { AppDelegate.current?.chatSentCloudReceipts ?? [] },
                            onClose: { selection.activeSheet = nil }
                        )
                        .frame(minWidth: 640, minHeight: 500)
                    }
                }
                .textSelection(.enabled)
            }
            .bugReportCornerButton()
            .boundlessTourOverlay(settings: settings)
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            .modifier(BreakUIToggleChrome())
            #endif
    }

    private var workspaceLayout: some View {
        GeometryReader { geo in
            let narrowCollapse = settings.sidebarBehavior == .autoCollapse && geo.size.width < 940
            let showRail = !narrowCollapse || railPeekOpen
            HStack(spacing: 0) {
                if showRail {
                    CompactAppRail(selection: selection, settings: settings, door: door, indicator: indicator, showSettings: showSettings, onPickSphere: { if narrowCollapse { railPeekOpen = false } }).layoutPriority(1)
                    Divider()
                }
                VStack(spacing: 0) {
                    if let link = selection.returnLink {
                        ReturnBreadcrumbBar(label: link.label, onReturn: followReturn, onDismiss: { selection.returnLink = nil })
                            .padding(.leading, narrowCollapse && (link.sphere == .localWork || selection.sphere == .localWork) ? 32 : 0)
                        Divider()
                    }
                    AppKitPaneDeck(selection: selection.sphere, onVisibilityChange: { sphere, visible in
                        if sphere == .privateFunds {
                            if visible {
                                PrivateFundsLifecycle.shared.handleSphereChange(
                                    sphere: .privateFunds,
                                    activeRail: selection.privateRail,
                                    termsAccepted: settings.anonFundsTermsAccepted
                                )
                            } else {
                                PrivateFundsLifecycle.shared.deactivateAll(reason: .sphereChanged) {
                                    selection.privateRail = .defaultRail
                                }
                            }
                        }
                        if sphere == .localWork, !visible { AppDelegate.current?.madeAntseedMode?.close() }
                        #if DARKBLOOM
                        if sphere == .localWork { if visible && selection.localWorkTab == .darkbloom { darkbloom().open() } else { AppDelegate.current?.madeDarkbloomMode?.close() } }
                        #endif
                    }) { AnyView(sphereContent(for: $0)) }.frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity)
                        .padding(.leading, narrowCollapse && selection.sphere == .localWork && selection.returnLink == nil ? 32 : 0)
                        .padding(.leading, narrowCollapse && selection.sphere == .privateFunds && selection.returnLink == nil ? 32 : 0)
                }
                .overlay(alignment: .topLeading) {
                    if narrowCollapse {
                        Button { withAnimation(Motion.quick) { railPeekOpen.toggle() } } label: {
                            Image(systemName: "sidebar.left").font(.caption.weight(.semibold)).padding(6)
                                .background(.regularMaterial, in: Circle())
                        }.buttonStyle(.plain).padding(.leading, 8).padding(.top, 8).help(railPeekOpen ? "Hide sidebar" : "Show sidebar")
                    }
                }
                .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity).clipped()
            }
            .onChange(of: narrowCollapse) { _, isNarrow in if !isNarrow { railPeekOpen = false } }
        }
    }

    private static func restoreReturnedSubSelection(_ link: CloakReturnLink, selection: MainWindowSelection) {
        if link.sphere == .local, let raw = link.localPageRaw, let page = LocalWorkspaceView.Page(rawValue: raw) {
            AppDelegate.current?.localWorkspaceSelection.page = page
        }
        if link.sphere == .localWork, let raw = link.localWorkTabRaw, let tab = LocalWorkTab(rawValue: raw) {
            selection.localWorkTab = tab
        }
        if link.sphere == .connectedApps, let raw = link.connectedAppsTabRaw, let tab = ConnectedAppsTab(rawValue: raw) {
            selection.connectedAppsTab = tab
        }
        if link.sphere == .cloudAndCredits, let raw = link.cloudProviderRaw, let tab = SettingsView.CloudProviderTab(rawValue: raw) {
            AppDelegate.current?.settingsSelection.cloudProvider = tab
        }
    }

    private func applyReturnedSubSelection(_ link: CloakReturnLink) {
        if link.sphere == .local, let raw = link.localPageRaw, let page = LocalWorkspaceView.Page(rawValue: raw) {
            localSelection.page = page
        }
        if link.sphere == .localWork, let raw = link.localWorkTabRaw, let tab = LocalWorkTab(rawValue: raw) {
            selection.localWorkTab = tab
        }
        if link.sphere == .connectedApps, let raw = link.connectedAppsTabRaw, let tab = ConnectedAppsTab(rawValue: raw) {
            selection.connectedAppsTab = tab
        }
        if link.sphere == .cloudAndCredits, let raw = link.cloudProviderRaw, let tab = SettingsView.CloudProviderTab(rawValue: raw) {
            settingsSelection.cloudProvider = tab
        }
    }

    private func followReturn() {
        guard let link = selection.followReturnLink() else { return }
        applyReturnedSubSelection(link)
    }

    private func performNavigateBack() {
        guard let link = selection.goBack() else { return }
        applyReturnedSubSelection(link)
    }

    @ViewBuilder private func sphereContent(for sphere: CloakSphere) -> some View {
        switch sphere {
        case .chat:
            ChatView(chat: chat, selection: selection, showDetails: showDetails, showAgents: { selection.navigate(to: .connectedApps) }, showNearSettings: { AppDelegate.current?.showPrivateCloudSettings(.near) }, showLlamaSettings: { AppDelegate.current?.openLocalModels(returnTo: CloakReturnLink(sphere: .chat, label: "Chat")) }, showLocalAccessSettings: { AppDelegate.current?.showLocalWorkspace(page: .localAccess) })
        case .local:
            LocalWorkspaceView(chat: chat, supervisor: supervisor, downloads: downloads, adapterDownloads: adapterDownloads, door: door, showChat: { AppDelegate.current?.showChat() }, selection: localSelection)
        case .cloudAndCredits:
            CloudAndCreditsView(settings: settings, selection: settingsSelection, wallet: chat.wallet, veniceMode: chat.veniceMode, surplusMode: chat.surplusMode, arcMode: chat.arcMode, payer: chat.payer, near: near, supervisor: supervisor, download: download, showFunds: { AppDelegate.current?.showCloudAndFunds() }, showGeneral: showSettings, showStatus: showDetails)
        case .connectedApps:
            ConnectedAppsWorkspaceView(door: door, supervisor: supervisor, settings: settings, download: download, openDoor: openDoor, showDetails: showDetails, showDoorSettings: showAdvancedSettings, showFunds: { AppDelegate.current?.showCloudAndFunds() }, selection: selection, settingsSelection: settingsSelection)
        case .privateFunds:
            ShieldedWalletView(
                embeddedInSettings: true,
                isVisible: selection.sphere == .privateFunds,
                anonFundsTermsAccepted: Binding(
                    get: { settings.anonFundsTermsAccepted },
                    set: { if $0 { settings.acceptAnonFundsTerms() } }
                ),
                anonFundsTermsAcceptedAt: settings.anonFundsTermsAcceptedAt,
                rail: $selection.privateRail,
                requestedEVMTab: $selection.requestedEVMTab
            )
                .formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent).textSelection(.enabled).frame(maxWidth: .infinity, maxHeight: .infinity)
        case .regents:
            RegentsWorkspaceView(settings: settings, selection: selection)
        case .localWork:
            let openNotebookFromWork: @MainActor (String) -> Void = { notebookID in
                localSelection.selectedNotebookID = notebookID
                localSelection.autoLaunchNotebookID = notebookID
                localSelection.autoLaunchNonce &+= 1
                localSelection.page = .notebooks
                selection.navigate(to: .local, returnTo: CloakReturnLink(sphere: .localWork, localWorkTabRaw: LocalWorkTab.bio.rawValue, label: "Bio"))
            }
            #if DARKBLOOM
            LocalWorkWorkspaceView(settings: settings, supervisor: supervisor, door: door, selection: selection, antseed: { AppDelegate.current.antseedMode }, darkbloom: darkbloom, openNotebook: openNotebookFromWork)
            #else
            LocalWorkWorkspaceView(settings: settings, supervisor: supervisor, door: door, selection: selection, antseed: { AppDelegate.current.antseedMode }, openNotebook: openNotebookFromWork)
            #endif
        }
    }
}

private struct CompactAppRail: View {
    @Bindable var selection: MainWindowSelection; @Bindable var settings: AppSettings; let door: Door; let indicator: MenuBarIndicator; let showSettings: () -> Void
    var onPickSphere: () -> Void = {}
    @Namespace private var railNS; @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var enteredChatOnFirstClick = false
    @State private var proposals = UnifiedAgentProposalsStore.shared
    private var compact: Bool { settings.paneDensity == .compact }
    private var profileShortLabel: String {
        if settings.offlineSessionEnforced { return "Offline" }
        return switch settings.effectiveSecurityProfile { case .localOnly: "Local"; case .anonCloud: "Anon"; case .privateCloud: "All" }
    }
    private var profileDotColor: Color {
        if settings.offlineSessionEnforced { return .orange }
        return switch settings.effectiveSecurityProfile { case .localOnly: .green; case .anonCloud: .purple; case .privateCloud: .accentColor }
    }

    var body: some View {
        let visibleSpheres = CloakSphere.allCases.filter { settings.isSphereVisible($0) }
        let pendingProposals = proposals.totalNeedingAttention
        VStack(spacing: compact ? 3 : 4) {
            Spacer().frame(height: 36)
            ForEach(visibleSpheres) { sphere in
                let appsBadgeCount = pendingProposals > 0 ? pendingProposals : (settings.doorPaused ? 0 : door.liveActiveGrants.count)
                let appsBadgeColor: Color = pendingProposals > 0 ? .orange : .green
                RailButton(
                    title: sphere.railLabel, fullTitle: sphere.fullTitle, symbol: sphere.symbol,
                    useRegentsLogo: sphere == .regents,
                    shortcutHint: "⌘⌥\(sphere.shortcutDigit)",
                    tooltipExtra: sphere == .chat ? " · Double-click to toggle threads" : (sphere == .connectedApps && pendingProposals > 0 ? " · \(pendingProposals) proposal\(pendingProposals == 1 ? "" : "s") awaiting review" : nil),
                    selected: selection.sphere == sphere,
                    badgeCount: sphere == .connectedApps ? appsBadgeCount : 0,
                    badgeColor: sphere == .connectedApps ? appsBadgeColor : .accentColor,
                    hasUnreadDot: sphere == .chat && indicator.hasUnreadAnswer,
                    isPoppedOut: sphere == .chat && selection.poppedOutConversationID != nil,
                    selectionNS: railNS,
                    onDoubleClick: sphere == .chat ? {
                        withAnimation(reduceMotion ? nil : Motion.quick) {
                            selection.handleChatRailClick(isDoubleClick: true, enteredChatOnFirstClick: &enteredChatOnFirstClick)
                        }
                        indicator.hasUnreadAnswer = false
                    } : nil
                ) {
                    withAnimation(reduceMotion ? nil : Motion.quick) {
                        if sphere == .chat {
                            selection.handleChatRailClick(isDoubleClick: false, enteredChatOnFirstClick: &enteredChatOnFirstClick)
                        } else {
                            enteredChatOnFirstClick = false
                            selection.navigate(to: sphere)
                        }
                    }
                    if sphere == .chat { indicator.hasUnreadAnswer = false }
                    onPickSphere()
                }.accessibilityIdentifier("cloak.rail.\(sphere.rawValue)")
            }
            Spacer(minLength: 4)
            VStack(spacing: compact ? 5 : 8) {
                Button(action: showSettings) {
                    HStack(spacing: 4) { Circle().fill(profileDotColor).frame(width: 6, height: 6); Text(profileShortLabel).font(.system(size: 9.5, weight: .medium)).foregroundStyle(.secondary).lineLimit(1) }
                        .padding(.horizontal, 7).padding(.vertical, 3).background(Color.primary.opacity(0.06), in: Capsule())
                }.buttonStyle(.tactile(Capsule(), pressScale: 0.95, hoverOpacity: 0.08)).tip("Security Profile: \(settings.offlineSessionEnforced ? "Offline Session" : settings.effectiveSecurityProfile.title) — click to change in Settings").accessibilityLabel("Security Profile: \(settings.offlineSessionEnforced ? "Offline Session" : settings.effectiveSecurityProfile.title)")
                RailButton(title: "Settings", fullTitle: "Settings", symbol: "gearshape", shortcutHint: "⌘,", selected: false, badgeCount: 0, badgeColor: .secondary, hasUnreadDot: false, isPoppedOut: false, selectionNS: nil, action: showSettings)
            }.padding(.bottom, 12)
        }.padding(.horizontal, compact ? 4 : 6).frame(width: compact ? 64 : 72).frame(maxHeight: .infinity)
            .background { if settings.interfaceStyle == .glass { Rectangle().fill(.ultraThinMaterial) } else { Color(nsColor: .windowBackgroundColor) } }
            .task(id: "\(settings.effectiveSecurityProfile.rawValue)-\(settings.offlineSessionEnforced)-\(selection.sphere.rawValue)-\(selection.localWorkTab.rawValue)") {
                await proposals.refresh(settings: settings)
            }
            .onReturn { Task { await proposals.refresh(settings: settings) } }
    }
}

private struct RailButton: View {
    let title, fullTitle, symbol: String; var useRegentsLogo = false; let shortcutHint: String; var tooltipExtra: String? = nil; let selected: Bool; let badgeCount: Int; let badgeColor: Color; let hasUnreadDot, isPoppedOut: Bool; let selectionNS: Namespace.ID?; var onDoubleClick: (() -> Void)? = nil; let action: () -> Void
    @State private var hovering = false; @Environment(\.accessibilityReduceMotion) private var reduceMotion
    var body: some View {
        Button {
            let isDoubleClick: Bool = {
                guard onDoubleClick != nil,
                      let event = NSApp.currentEvent,
                      event.type == .leftMouseUp || event.type == .leftMouseDown else { return false }
                return event.clickCount >= 2 && event.clickCount.isMultiple(of: 2)
            }()
            if isDoubleClick, let onDoubleClick { onDoubleClick() } else { action() }
        } label: {
            VStack(spacing: 3) {
                ZStack(alignment: .topTrailing) {
                    Group {
                        if useRegentsLogo {
                            RegentsMarkGlyph(width: 19)
                        } else {
                            Image(systemName: symbol).font(.system(size: 16, weight: selected ? .semibold : .regular))
                        }
                    }
                    .foregroundStyle(selected ? Color.accentColor : (hovering ? .primary : .secondary))
                        .scaleEffect(hovering && !reduceMotion ? 1.06 : 1.0).animation(reduceMotion ? nil : .hover, value: hovering).frame(width: 26, height: 22).accessibilityHidden(true)
                    if badgeCount > 0 {
                        Text("\(min(badgeCount, 99))").font(.system(size: 9, weight: .bold).monospacedDigit()).foregroundStyle(.white).padding(.horizontal, 4).padding(.vertical, 0.5).background(badgeColor, in: Capsule()).offset(x: 6, y: -3)
                    } else if hasUnreadDot { Circle().fill(Color.accentColor).frame(width: 7, height: 7).offset(x: 3, y: -1) }
                    else if isPoppedOut { Image(systemName: "arrow.up.right.square.fill").font(.system(size: 9)).foregroundStyle(.secondary).offset(x: 5, y: -3) }
                }
                Text(title).font(.system(size: 10, weight: selected ? .semibold : .medium)).foregroundStyle(selected ? .primary : (hovering ? .primary : .secondary)).lineLimit(1).minimumScaleFactor(0.85)
            }.frame(maxWidth: .infinity).padding(.vertical, 7).background {
                if selected {
                    let pill = RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Color.accentColor.opacity(0.16)).overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.accentColor.opacity(0.34), lineWidth: 0.75))
                    if let selectionNS { pill.matchedGeometryEffect(id: "railSelection", in: selectionNS) } else { pill }
                }
            }
        }.buttonStyle(.tactile(cornerRadius: 10, pressScale: 0.95, hoverOpacity: 0.08, suppressHover: selected)).onHover { hovering = $0 }.tip("\(fullTitle) (\(shortcutHint))\(tooltipExtra ?? "")").accessibilityLabel(fullTitle).accessibilityAddTraits(selected ? .isSelected : [])
    }
}

private struct ReturnBreadcrumbBar: View {
    let label: String; let onReturn, onDismiss: () -> Void
    var body: some View {
        HStack(spacing: 8) {
            Button(action: onReturn) { Label("Return to \(label)", systemImage: "chevron.left").font(.caption.weight(.medium)) }.buttonStyle(.cloakPush).controlSize(.small)
            Spacer()
            Button(action: onDismiss) { Image(systemName: "xmark").font(.caption2.weight(.semibold)).foregroundStyle(.secondary).frame(width: 20, height: 20) }
                .buttonStyle(.tactile(Circle(), pressScale: 0.92, hoverOpacity: 0.10)).accessibilityLabel("Dismiss return bar")
        }.padding(.horizontal, 16).padding(.vertical, 7).background(Color.accentColor.opacity(0.06))
    }
}

private struct CloakNavigateBackKey: EnvironmentKey {
    static let defaultValue: (@MainActor () -> Void)? = nil
}

private struct CloakBackLabelKey: EnvironmentKey {
    static let defaultValue: String? = nil
}

extension EnvironmentValues {
    var cloakNavigateBack: (@MainActor () -> Void)? {
        get { self[CloakNavigateBackKey.self] }
        set { self[CloakNavigateBackKey.self] = newValue }
    }

    var cloakBackLabel: String? {
        get { self[CloakBackLabelKey.self] }
        set { self[CloakBackLabelKey.self] = newValue }
    }
}

struct CloakBackButton: View {
    @Environment(\.cloakNavigateBack) private var navigateBack
    @Environment(\.cloakBackLabel) private var backLabel

    var body: some View {
        if let navigateBack {
            let tipText = backLabel.map { "Back to \($0) (⌘[)" } ?? "Back (⌘[)"
            let a11yText = backLabel.map { "Back to \($0)" } ?? "Back"
            Button(action: navigateBack) {
                Image(systemName: "arrow.left")
                    .font(.callout.weight(.medium))
                    .foregroundStyle(.secondary)
                    .frame(width: 26, height: 26)
            }
            .buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.93, hoverOpacity: 0.08))
            .fixedSize()
            .tip(tipText)
            .accessibilityLabel(a11yText)
            .accessibilityIdentifier("cloak.nav.back")
        }
    }
}

struct ConnectedAppsWorkspaceView: View {
    let door: Door; let supervisor: Supervisor; let settings: AppSettings; let download: ModelDownload
    let openDoor, showDetails, showDoorSettings, showFunds: () -> Void
    @Bindable var selection: MainWindowSelection; @Bindable var settingsSelection: SettingsView.Selection
    var body: some View {
        VStack(spacing: 0) {
            SettingsSubTabBar(tabs: ConnectedAppsTab.allCases, selection: $selection.connectedAppsTab, title: \.rawValue, emphasizePairing: true)
            AppKitPaneDeck(selection: selection.connectedAppsTab) { AnyView(content(for: $0)) }.frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
    @ViewBuilder private func content(for tab: ConnectedAppsTab) -> some View {
        switch tab {
        case .apps:
            AgentsView(door: door, supervisor: supervisor, settings: settings, download: download, openDoor: openDoor, showDetails: showDetails, showDoorSettings: showDoorSettings, showFunds: showFunds, pendingInspectRequestID: $settingsSelection.pendingInspectRequestID, selection: selection)
                .formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent).textSelection(.enabled).frame(maxWidth: .infinity, maxHeight: .infinity)
        case .agentHome:
            AgentHomeView(door: door, supervisor: supervisor, settings: settings, selection: selection)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .activity: ActivityDashboardView(door: door, settings: settings, openPermissions: { selection.connectedAppsTab = .permissions }, openConnectedApps: { selection.connectedAppsTab = .apps })
        case .permissions: PermissionsView(door: door, settings: settings, openConnectedApps: { selection.connectedAppsTab = .apps })
        }
    }
}
