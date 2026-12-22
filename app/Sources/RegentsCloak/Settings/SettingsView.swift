import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakFFI
import CloakSupervisor
import SwiftUI

/// Small, conventional native macOS Settings window (⌘,) focused strictly on app-wide
/// preferences, runtime status & proofs, advanced options, and feedback.
struct SettingsView: View {
    enum GeneralSubTab: String, CaseIterable, Identifiable {
        case preferences, remoteHosts, interface, themes, shortcuts, notifications, status, advanced, developer, feedback
        var id: Self { self }
        var title: String {
            switch self {
            case .preferences: "General"; case .remoteHosts: "Remote Hosts"; case .interface: "Interface"; case .themes: "Themes"; case .shortcuts: "Shortcuts"
            case .notifications: "Notifications"; case .status: "Status & Proofs"; case .advanced: "Advanced"; case .developer: "Developer"; case .feedback: "Feedback"
            }
        }
        var symbol: String {
            switch self {
            case .preferences: "gearshape.fill"; case .remoteHosts: "globe"; case .interface: "macwindow"; case .themes: "paintpalette.fill"; case .shortcuts: "command"
            case .notifications: "bell.badge.fill"; case .status: "checkmark.shield.fill"; case .advanced: "slider.horizontal.3"; case .developer: "hammer.fill"; case .feedback: "bubble.left.and.exclamationmark.bubble.right.fill"
            }
        }
        var iconColors: (Color, Color) {
            switch self {
            case .preferences: (Color(white: 0.56), Color(white: 0.40)); case .remoteHosts: (.purple, .indigo)
            case .interface: (Color(red: 0.24, green: 0.26, blue: 0.32), Color(red: 0.14, green: 0.15, blue: 0.20))
            case .themes: (.pink, .blue); case .shortcuts: (Color(white: 0.45), Color(white: 0.30)); case .notifications: (.orange, .red)
            case .status: (.green, .teal); case .advanced: (.blue, .indigo)
            case .developer: (Color(red: 0.44, green: 0.52, blue: 0.62), Color(red: 0.30, green: 0.36, blue: 0.45)); case .feedback: (.teal, .cyan)
            }
        }
        static let sidebarGroups: [[Self]] = [[.preferences, .remoteHosts], [.interface, .themes], [.shortcuts, .notifications], [.status, .advanced, .developer, .feedback]]
    }

    enum LocalSubTab: String, CaseIterable, Identifiable {
        case models, voiceNotes, localAccess, projects, offlineData
        var id: Self { self }
        var title: String {
            switch self { case .models: "Models"; case .voiceNotes: "Voice Notes"; case .localAccess: "Local Access"; case .projects: "Projects"; case .offlineData: "Offline Data" }
        }
    }

    enum CloudPrivacyTag: String, CaseIterable, Identifiable, Hashable, Codable {
        case unlinkable, anonNet, e2ee, attested, zdr, standard
        var id: Self { self }
        var title: String { switch self { case .unlinkable: "Unlinkable"; case .anonNet: "Anon Net"; case .e2ee: "E2EE"; case .attested: "Attested"; case .zdr: "ZDR"; case .standard: "Standard" } }
        /// Colorblind-safe Okabe-Ito palette tuned for Light and Dark macOS surfaces.
        func color(for scheme: ColorScheme) -> Color {
            let d = scheme == .dark
            switch self {
            case .unlinkable: return d ? Color(red: 0.902, green: 0.643, blue: 0.816) : Color(red: 0.800, green: 0.475, blue: 0.655)
            case .anonNet:    return d ? Color(red: 0.957, green: 0.725, blue: 0.259) : Color(red: 0.902, green: 0.624, blue: 0.000)
            case .e2ee:       return d ? Color(red: 0.337, green: 0.706, blue: 0.914) : Color(red: 0.000, green: 0.447, blue: 0.698)
            case .attested:   return d ? Color(red: 0.208, green: 0.769, blue: 0.604) : Color(red: 0.000, green: 0.620, blue: 0.451)
            case .zdr:        return d ? Color(red: 1.000, green: 0.478, blue: 0.349) : Color(red: 0.835, green: 0.369, blue: 0.000)
            case .standard:   return d ? Color(red: 0.667, green: 0.698, blue: 0.749) : Color(red: 0.420, green: 0.447, blue: 0.502)
            }
        }
        var summary: String {
            switch self {
            case .unlinkable: "Cloak does not send a reusable account, API key, or wallet identity with each inference request."
            case .anonNet: "The inference endpoint does not directly learn your source IP because Cloak routes through Tor or an oblivious relay."
            case .e2ee: "Your prompt is encrypted on your device to the model-serving enclave, not merely protected by website TLS."
            case .attested: "Cloak locally verifies hardware-backed evidence binding the protected execution environment to the key it trusts."
            case .zdr: "This mode is configured not to retain prompt or response content after processing, blocking requests if unavailable."
            case .standard: "Normal account or API inference over HTTPS; no stronger privacy property above is enforced by Cloak for this mode."
            }
        }
    }
    struct CloudPrivacyTaxonomy {
        struct Context: Encodable, Hashable {
            let torRunning, tokenTor, nearTor, orbioTor, primeTor, surplusRequireZdr, veniceAllTiers, openrouterRequireZdr, engyRequireZdr, primeShowGateway, chutesE2eeEnabled: Bool
            let grayTor, grayTrustedHosts, blackthornDirectCvm, blackthornTor: Bool
            @MainActor init(settings: AppSettings, torRunning: Bool) {
                self.torRunning = torRunning; self.tokenTor = settings.tokenTor; self.nearTor = settings.nearTor; self.orbioTor = settings.orbioTor; self.primeTor = settings.primeTor
                self.surplusRequireZdr = settings.surplusRequireZDR; self.veniceAllTiers = settings.veniceAllTiers; self.openrouterRequireZdr = settings.openrouterRequireZDR
                self.engyRequireZdr = settings.engyRequireZDR; self.primeShowGateway = settings.primeShowGatewayModels; self.chutesE2eeEnabled = settings.chutesE2EEEnabled
                self.grayTor = settings.grayViaTor
                self.grayTrustedHosts = settings.grayTrustedHosts
                self.blackthornDirectCvm = settings.blackthornConnectionMode != "localBridge"
                self.blackthornTor = settings.blackthornTor
            }
        }
        struct Mode: Decodable, Identifiable, Hashable { let id, label: String; let runnable: Bool; let enforcedTags, upstreamTags: [CloudPrivacyTag]; let nonPrivacyBadge, caveat: String?; var enforcedSet: Set<CloudPrivacyTag> { Set(enforcedTags) } }
        struct Provider: Decodable { let providerId: String; let modes: [Mode] }
        struct Snapshot: Decodable {
            let providers: [Provider]
            func modes(for tab: CloudProviderTab) -> [Mode] { providers.first(where: { $0.providerId == tab.taxonomyID })?.modes ?? [] }
            func matches(provider tab: CloudProviderTab, selected: Set<CloudPrivacyTag>) -> Bool { selected.isEmpty || modes(for: tab).contains { $0.runnable && selected.isSubset(of: $0.enforcedSet) } }
            func displayMode(for tab: CloudProviderTab, selected: Set<CloudPrivacyTag>) -> Mode? {
                let r = modes(for: tab).filter(\.runnable)
                let picked = !selected.isEmpty
                    ? r.first(where: { selected.isSubset(of: $0.enforcedSet) })
                    : nil
                return picked ?? r.first ?? modes(for: tab).first
            }
        }
        @MainActor private static var cachedContext: Context?
        @MainActor private static var cachedSnapshot: Snapshot?
        @MainActor static func evaluate(settings: AppSettings, torRunning: Bool) -> Snapshot {
            let ctx = Context(settings: settings, torRunning: torRunning)
            if cachedContext == ctx, let cachedSnapshot {
                return cachedSnapshot
            }
            let fresh: Snapshot = (try? CloakFFI.invoke("providers.privacy_taxonomy", params: ctx)) ?? Snapshot(providers: [])
            if !fresh.providers.isEmpty {
                cachedContext = ctx
                cachedSnapshot = fresh
            }
            return fresh
        }
    }
    enum CloudProviderGroup: String, CaseIterable, Identifiable {
        case anonymous = "Anonymous & Unlinkable", attested = "Encrypted & Attested", zdrAndOblivious = "Zero-Retention & Oblivious", directAndGateway = "Direct & Gateway"
        var id: Self { self }
        var providers: [CloudProviderTab] {
            switch self {
            case .anonymous: [.zkapi]
            case .attested: [.near, .phala, .blackthorn, .orbio]
            case .zdrAndOblivious: [.openGradient, .venice, .surplus]
            case .directAndGateway:
                [.pearl, .boundless, .engy, .openRouter, .primeInference, .deepInfra, .chutes, .akashMl, .malibu, .gray]
            }
        }
    }

    enum CloudProviderTab: String, CaseIterable, Identifiable {
        case wallets, near, phala, blackthorn, boundless, venice, surplus, pearl, primeInference
        case openRouter, engy, deepInfra, akashMl, malibu, gray, chutes, orbio, openGradient, zkapi
        var id: Self { self }
        private typealias Meta = (title: String, symbol: String, url: String?, tax: String)
        private var meta: Meta {
            switch self {
            case .wallets: ("Overview", "creditcard", nil, "")
            case .boundless: ("Boundless", "arrow.triangle.branch", IntegrationCardSpec.boundlessGuide, "boundless")
            case .near: ("NEAR AI", "cpu", "https://cloud.near.ai", "near")
            case .phala: ("Phala", "memorychip", "https://phala.com", "phala")
            case .blackthorn: ("Blackthorn", "lock.shield", "https://www.arcium.com/blackthorn", "blackthorn")
            case .gray: ("Gray.ai", "shield.lefthalf.filled", "https://gray.ai", "gray")
            case .surplus: ("Surplus", "chart.line.downtrend.xyaxis", "https://surplusintelligence.ai", "surplus")
            case .venice: ("Venice", "bolt.shield", "https://venice.ai", "venice")
            case .zkapi: ("Anon Inference", "theatermasks", "https://zkapi.openanonymity.ai", "zkapi")
            case .pearl: ("Pearl", "sparkles.rectangle.stack", "https://platform.pearlresearch.ai", "pearl")
            case .primeInference: ("Prime", "sparkles", "https://www.primeintellect.ai", "prime_inference")
            case .openRouter: ("OpenRouter", "point.3.connected.trianglepath.dotted", "https://openrouter.ai", "openrouter")
            case .engy: ("Engy", "bolt.horizontal.circle", "https://engy.ai", "engy")
            case .deepInfra: ("DeepInfra", "server.rack", "https://deepinfra.com", "deepinfra")
            case .akashMl: ("AkashML", "cloud", "https://akashml.com", "akashml")
            case .malibu: ("Malibu", "water.waves", "https://malibu.tech", "malibu")
            case .chutes: ("Chutes", "lock.shield", "https://chutes.ai", "chutes")
            case .orbio: ("Orbio", "circle.dashed.inset.filled", "https://www.orbio.so", "orbio")
            case .openGradient: ("OpenGradient", "checkmark.shield", "https://opengradient.ai", "opengradient")
            }
        }
        var title: String { meta.title }
        var symbol: String { meta.symbol }
        var websiteURL: URL? { meta.url.flatMap(URL.init(string:)) }
        var taxonomyID: String { meta.tax }
        static let allProviders: [CloudProviderTab] = [
            .zkapi, .near, .venice, .orbio, .phala, .blackthorn, .openGradient, .surplus,
            .pearl, .boundless, .engy, .openRouter, .primeInference, .deepInfra, .chutes, .akashMl, .malibu, .gray,
        ]
        func isAllowed(in profile: SecurityProfile) -> Bool {
            switch self {
            case .wallets: profile.allowsAnyCloud
            case .boundless, .surplus, .venice, .phala, .blackthorn, .pearl, .primeInference, .openRouter, .engy,
                 .deepInfra, .akashMl, .malibu, .gray, .chutes, .orbio, .openGradient:
                profile.allowsTokenInference
            case .near: profile.allowsNear
            case .zkapi: profile.allowsZkAPI
            }
        }
    }

    enum Pane: String, CaseIterable, Identifiable {
        case general, llama, privateCloud, anonFunds, connectedApps
        var id: Self { self }
        var title: String { switch self { case .general: "Settings"; case .llama: "Local Models"; case .privateCloud: "Cloud AI"; case .anonFunds: "Private Funds Wallet"; case .connectedApps: "Connected Apps" } }
    }

    @MainActor @Observable
    final class Selection {
        var pane: Pane? = .general
        var searchQuery = ""
        var pendingUpdatesScroll: UUID?
        var generalTab: GeneralSubTab = .preferences {
            didSet {
                searchQuery = ""
                guard generalTab != oldValue else { return }; Speed.untilDrawn("settings tab")
                if !navigatingHistory { backStack.append(oldValue); if backStack.count > 24 { backStack.removeFirst() }; forwardStack.removeAll() }
            }
        }
        private var navigatingHistory = false
        private(set) var backStack: [GeneralSubTab] = []; private(set) var forwardStack: [GeneralSubTab] = []
        var canGoBack: Bool { !backStack.isEmpty }; var canGoForward: Bool { !forwardStack.isEmpty }
        func goBack() { guard let prev = backStack.popLast() else { return }; navigatingHistory = true; forwardStack.append(generalTab); generalTab = prev; navigatingHistory = false }
        func goForward() { guard let next = forwardStack.popLast() else { return }; navigatingHistory = true; backStack.append(generalTab); generalTab = next; navigatingHistory = false }
        var localTab: LocalSubTab = .models { didSet { if localTab != oldValue { Speed.untilDrawn("local tab") } } }
        var cloudProvider: CloudProviderTab = .wallets { didSet { if cloudProvider != oldValue { Speed.untilDrawn("cloud tab") } } }
        var pendingInspectRequestID: UUID?
    }

    let settings: AppSettings; let prompt: QuickPrompt; let supervisor: Supervisor; let door: Door; let updates: Updates
    let near: NearMode; let payer: Payer; let download: ModelDownload; let showTour: () -> Void; let openFirewall: () -> Void
    @Bindable var selection: Selection
    @State private var hoveringEngine = false

    private static func makeWindow(rootView: SettingsView, selection: Selection) -> NSWindow {
        let window = ClosingWindow(contentRect: .zero, styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView], backing: .buffered, defer: false)
        window.title = "Settings"
        window.onKeyEquivalent = { event in
            guard event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command, let key = event.charactersIgnoringModifiers else { return false }
            if key == "[", selection.canGoBack { selection.goBack(); return true }
            if key == "]", selection.canGoForward { selection.goForward(); return true }
            return false
        }
        let content = NSHostingController(rootView: rootView); content.sceneBridgingOptions = [.toolbars]; content.sizingOptions = []
        window.contentViewController = content
        window.enforceMinimumContentSize(NSSize(width: CloakWindowMinSize.settingsWidth, height: CloakWindowMinSize.settingsHeight))
        window.setContentSize(NSSize(width: CloakWindowMinSize.settingsDefaultWidth, height: CloakWindowMinSize.settingsDefaultHeight))
        window.setFrameAutosaveName("sh.regents.cloak.window.settings.v5")
        return window
    }

    static func window(_ settings: AppSettings, prompt: QuickPrompt, supervisor: Supervisor, door: Door, updates: Updates, near: NearMode, payer: Payer, download: ModelDownload, showTour: @escaping () -> Void, openFirewall: @escaping () -> Void, selection: Selection) -> NSWindow {
        makeWindow(rootView: SettingsView(settings: settings, prompt: prompt, supervisor: supervisor, door: door, updates: updates, near: near, payer: payer, download: download, showTour: showTour, openFirewall: openFirewall, selection: selection), selection: selection)
    }

    private var engineStatusSubtitle: String {
        if settings.effectiveSecurityProfile == .localOnly { return settings.offlineSessionEnforced ? "Offline session" : "Local only" }
        if supervisor.phase == .running { return settings.doorPaused ? "Tor On · Apps paused" : "Running · Tor On" }
        if supervisor.phase.state == .preparing { return "Starting Tor…" }
        return door.state == .open ? (settings.doorPaused ? "Apps paused" : "Running · :\(door.port)") : "Ready"
    }

    var body: some View {
        let trimmedQuery = selection.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        NavigationSplitView(columnVisibility: .constant(.all)) {
            VStack(spacing: 0) {
                HStack(spacing: 6) {
                    Image(systemName: "magnifyingglass").font(.caption).foregroundStyle(.secondary)
                    TextField("Search Settings", text: $selection.searchQuery).textFieldStyle(.plain).font(.callout)
                    if !selection.searchQuery.isEmpty { Button { selection.searchQuery = "" } label: { Image(systemName: "xmark.circle.fill").font(.caption).foregroundStyle(.secondary) }.buttonStyle(.plain).accessibilityLabel("Clear search") }
                }.padding(.horizontal, 9).padding(.vertical, 6).background(Color.primary.opacity(0.08), in: Capsule()).padding(.horizontal, 12).padding(.top, 8).padding(.bottom, 10)

                Button { AppDelegate.current?.showMainWindow() } label: {
                    HStack(spacing: 9) {
                        Image(nsImage: NSApp?.applicationIconImage
                            ?? NSImage(named: NSImage.applicationIconName)
                            ?? NSImage())
                            .resizable()
                            .interpolation(.high)
                            .frame(width: 28, height: 28)
                            .clipShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
                        VStack(alignment: .leading, spacing: 1) {
                            Text("Cloak Engine").font(.callout.weight(.semibold)).foregroundStyle(.primary).lineLimit(1)
                            Text(engineStatusSubtitle).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                        }; Spacer(minLength: 0)
                    }.padding(.horizontal, 8).padding(.vertical, 6)
                        .background(hoveringEngine ? Color.primary.opacity(0.09) : Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8, style: .continuous)).contentShape(Rectangle())
                }.buttonStyle(.plain).onHover { hoveringEngine = $0 }.tip("Open or bring Cloak to the foreground.").accessibilityLabel("Open Cloak main window").padding(.horizontal, 10).padding(.bottom, 6)

                List(selection: Binding<GeneralSubTab?>(get: { trimmedQuery.isEmpty ? selection.generalTab : nil }, set: { if let v = $0 { selection.generalTab = v } })) {
                    ForEach(Array(GeneralSubTab.sidebarGroups.enumerated()), id: \.offset) { idx, group in
                        Section {
                            ForEach(group) { tab in
                                HStack(spacing: 9) { RexSquircleIcon(tab.symbol, tab.iconColors.0, tab.iconColors.1); Text(tab.title).font(.callout) }
                                    .sidebarHover(selected: trimmedQuery.isEmpty && tab == selection.generalTab).tag(tab)
                            }
                        } header: { if idx > 0 { Spacer().frame(height: 2) } }
                    }
                }.listStyle(.sidebar).scrollEdgeEffectStyleSoftIfAvailable()
            }.toolbar(removing: .sidebarToggle).navigationSplitViewColumnWidth(min: 200, ideal: 214, max: 240)
        } detail: {
            Group {
                if !trimmedQuery.isEmpty { settingsSearchResults(query: trimmedQuery).settingsPaneStyle() }
                else { AppKitPaneDeck(selection: selection.generalTab) { AnyView(generalTabContent($0)) } }
            }
            .cloakThemeSurface(settings).textSelection(.enabled).navigationTitle(trimmedQuery.isEmpty ? selection.generalTab.title : "Search Settings")
            .toolbar {
                ToolbarItem(placement: .navigation) {
                    HStack(spacing: 0) {
                        Button { selection.goBack() } label: { Image(systemName: "chevron.left").font(.system(size: 13, weight: .medium)).frame(width: 26, height: 24).contentShape(Rectangle()) }.disabled(!selection.canGoBack).help("Back (⌘[)").accessibilityLabel("Back")
                        Divider().frame(height: 14)
                        Button { selection.goForward() } label: { Image(systemName: "chevron.right").font(.system(size: 13, weight: .medium)).frame(width: 26, height: 24).contentShape(Rectangle()) }.disabled(!selection.canGoForward).help("Forward (⌘])").accessibilityLabel("Forward")
                    }.buttonStyle(.borderless)
                }
                ToolbarItem(placement: .automatic) { NetworkTrafficSigil() }.sharedBackgroundVisibility(.hidden)
            }.frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity)
        }.navigationSplitViewStyle(.balanced).frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .topLeading)
    }

    @ViewBuilder private func settingsSearchResults(query: String) -> some View {
        let hits = SettingsSearchIndex.search(query)
        Form {
            if hits.isEmpty {
                Section { RexEmptyStateCard(symbol: "magnifyingglass", title: "No Matching Settings", message: "No settings or integrations matched “\(query)”. Try searching for Tor, Venice, Taskmarket, Privacy Pools, or shortcuts.") }
            } else {
                Section("Matches (\(hits.count))") {
                    ForEach(hits) { hit in
                        Button { navigateSearchHit(hit) } label: {
                            HStack(spacing: 10) {
                                RexSquircleIcon(hit.destination.symbol, hit.destination.iconColors.0, hit.destination.iconColors.1, size: 24)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(hit.title).font(.callout.weight(.medium)).foregroundStyle(.primary)
                                    Text(hit.subtitle).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                }; Spacer(); Text(hit.destination.sectionTitle).font(.caption).foregroundStyle(.secondary).fixedSize()
                                Image(systemName: "chevron.right").font(.caption2.weight(.semibold)).foregroundStyle(.tertiary)
                            }.contentShape(Rectangle())
                        }.buttonStyle(.plain)
                    }
                }
            }
        }
    }

    private func navigateSearchHit(_ hit: SettingsSearchEntry) {
        selection.searchQuery = ""
        switch hit.destination {
        case .general(let tab):
            if hit.id == "upd" { selection.pendingUpdatesScroll = UUID() }
            selection.generalTab = tab
        case .localSwarm:
            AppDelegate.current?.showLocalWorkspace(page: .swarm)
        case .cloud(let provider):
            AppDelegate.current?.showPrivateCloudSettings(provider)
        case .work(let tab):
            AppDelegate.current?.showLocalWork(tab: tab)
        case .privateFunds(let rail, let tab):
            AppDelegate.current?.showShieldedWallet(rail: rail, tab: tab)
        }
    }

    @ViewBuilder private func generalTabContent(_ tab: GeneralSubTab) -> some View {
        Group {
            switch tab {
            case .preferences:
                ScrollViewReader { proxy in
                    GeneralPane(
                        settings: settings, prompt: prompt, supervisor: supervisor, download: download,
                        updates: updates, payer: payer, openFirewall: openFirewall
                    )
                    .task(id: selection.pendingUpdatesScroll) {
                        guard let request = selection.pendingUpdatesScroll else { return }
                        // The pane may still be entering the window or returning from the cached deck.
                        await Task.yield()
                        guard !Task.isCancelled, selection.pendingUpdatesScroll == request else { return }
                        selection.pendingUpdatesScroll = nil
                        if selection.generalTab == .preferences {
                            proxy.scrollTo(GeneralPane.updatesAnchor, anchor: .top)
                        }
                    }
                }
            case .remoteHosts: RemoteHostsPane(settings: settings); case .interface: InterfacePane(settings: settings)
            case .themes: ThemesPane(settings: settings); case .shortcuts: ShortcutsPane(settings: settings, prompt: prompt)
            case .notifications: NotificationsPane(settings: settings)
            case .status: DetailsView(supervisor: supervisor, download: download, near: near, door: door, payer: payer, settings: settings, isVisible: selection.generalTab == .status, showTour: showTour)
            case .advanced: AdvancedPane(settings: settings, prompt: prompt, supervisor: supervisor, door: door, updates: updates)
            case .developer: DeveloperPane(settings: settings, supervisor: supervisor, door: door, openFeedback: { selection.generalTab = .feedback })
            case .feedback: FeedbackPane(supervisor: supervisor, near: near)
            }
        }.buttonStyle(.cloakPush).settingsPaneStyle()
    }
}

/// Cloud AI sphere inside the Main Window.
struct CloudAndCreditsView: View {
    let settings: AppSettings; @Bindable var selection: SettingsView.Selection
    let wallet: Wallet; let veniceMode: VeniceMode; let surplusMode: SurplusMode; let arcMode: ArcMode
    let payer: Payer; let near: NearMode; let supervisor: Supervisor; let download: ModelDownload
    let showFunds, showGeneral, showStatus: () -> Void
    private var allowedTabs: [SettingsView.CloudProviderTab] { SettingsView.CloudProviderTab.allCases.filter { $0.isAllowed(in: settings.effectiveSecurityProfile) } }
    private var activeTab: SettingsView.CloudProviderTab { allowedTabs.contains(selection.cloudProvider) ? selection.cloudProvider : (allowedTabs.first ?? .zkapi) }

    var body: some View {
        if !settings.effectiveSecurityProfile.allowsAnyCloud {
            VStack(spacing: 0) { NetworkTrafficTopStrip(title: "Cloud AI"); PrivateCloudDisabledPane(profile: settings.effectiveSecurityProfile, offlineSession: settings.offlineSessionEnforced, showGeneral: showGeneral).settingsPaneStyle() }
        } else {
            VStack(spacing: 0) {
                CloudProviderTopBar(allowedTabs: allowedTabs, selection: Binding(get: { activeTab }, set: { selection.cloudProvider = $0 }))
                AppKitPaneDeck(selection: activeTab == .wallets) { AnyView(cloudContent(isWallets: $0)) }.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    @ViewBuilder private func cloudContent(isWallets: Bool) -> some View {
        Group {
            if isWallets {
                WalletsPane(wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, arcMode: arcMode, payer: payer, settings: settings, nearMode: near, supervisor: supervisor, download: download, showFunds: showFunds, showGeneral: showGeneral, showStatus: showStatus, openCloudProvider: { selection.cloudProvider = $0 })
            } else {
                PrivateCloudPane(selectedProvider: Binding(get: { activeTab }, set: { selection.cloudProvider = $0 }), settings: settings, wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, payer: payer, nearMode: near, supervisor: supervisor, download: download, showFunds: showFunds, showGeneral: showGeneral, showStatus: showStatus)
            }
        }.settingsPaneStyle()
    }
}

struct CloudProviderTopBar: View {
    let allowedTabs: [SettingsView.CloudProviderTab]; @Binding var selection: SettingsView.CloudProviderTab
    @Environment(\.accessibilityReduceMotion) private var reduceMotion; @Environment(\.colorScheme) private var colorScheme
    private var visibleGroups: [(group: SettingsView.CloudProviderGroup, providers: [SettingsView.CloudProviderTab])] {
        SettingsView.CloudProviderGroup.allCases.compactMap { g in let items = g.providers.filter { allowedTabs.contains($0) }; return items.isEmpty ? nil : (g, items) }
    }

    @ViewBuilder private func activeChipBackground(_ active: Bool) -> some View {
        if active {
            RoundedRectangle(cornerRadius: 6, style: .continuous).fill(colorScheme == .dark ? Color.white.opacity(0.14) : Color(nsColor: .controlBackgroundColor))
                .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(Color.primary.opacity(colorScheme == .dark ? 0.18 : 0.10), lineWidth: 0.5))
                .shadow(color: .black.opacity(colorScheme == .dark ? 0.25 : 0.08), radius: 2, y: 0.5)
        }
    }

    var body: some View {
        let onOverview = selection == .wallets
        let providerMenu = Menu {
            ForEach(visibleGroups, id: \.group.id) { entry in
                Section(entry.group.rawValue) {
                    ForEach(entry.providers) { provider in
                        Button { withAnimation(reduceMotion ? nil : Motion.quick) { selection = provider } } label: {
                            Label(provider.title, systemImage: selection == provider ? "checkmark" : provider.symbol)
                        }
                    }
                }
            }
        } label: {
            HStack(spacing: 5) {
                Image(systemName: onOverview ? "cloud" : selection.symbol)
                Text(onOverview ? "Providers" : selection.title).lineLimit(1).truncationMode(.tail)
                Image(systemName: "chevron.down").font(.caption2.weight(.semibold))
            }
            .font(.callout.weight(onOverview ? .medium : .semibold)).foregroundStyle(onOverview ? .secondary : .primary)
            .padding(.horizontal, 10).padding(.vertical, 4.5).background { activeChipBackground(!onOverview) }
        }.menuStyle(.button).buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.97, hoverOpacity: 0.075, suppressHover: !onOverview)).menuIndicator(.hidden)
            .accessibilityLabel(onOverview ? "Providers" : "Provider: \(selection.title)").accessibilityIdentifier("cloak.cloud.providerMenu")

        let tray = { (compact: Bool) in
            HStack(spacing: 2) {
                Button { withAnimation(reduceMotion ? nil : Motion.quick) { selection = .wallets } } label: {
                    Group {
                        if compact { Image(systemName: "square.grid.2x2") }
                        else { Label("Overview", systemImage: "square.grid.2x2") }
                    }
                    .font(.callout.weight(onOverview ? .semibold : .medium)).foregroundStyle(onOverview ? .primary : .secondary)
                    .padding(.horizontal, compact ? 9 : 10).padding(.vertical, 4.5).background { activeChipBackground(onOverview) }
                }.buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.97, hoverOpacity: 0.075, suppressHover: onOverview)).fixedSize()
                    .accessibilityLabel("Overview").accessibilityAddTraits(onOverview ? .isSelected : []).accessibilityIdentifier("cloak.cloud.overviewTab")
                providerMenu.fixedSize(horizontal: !compact, vertical: false)
            }.padding(3).background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.5))
        }

        VStack(spacing: 0) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) {
                    CloakBackButton()
                    tray(false)
                    Spacer(minLength: 12)
                    RegentsAgentsButton()
                    NetworkTrafficSigil()
                }
                HStack(spacing: 6) {
                    CloakBackButton()
                    tray(true)
                    Spacer(minLength: 6)
                    RegentsAgentsButton()
                    NetworkTrafficSigil()
                }
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        CloakBackButton()
                        tray(true)
                    }
                    .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                    HStack(spacing: 6) {
                        Spacer(minLength: 0)
                        RegentsAgentsButton()
                        NetworkTrafficSigil()
                    }
                }
            }.padding(.horizontal, 16).padding(.vertical, 8).frame(minWidth: 0, maxWidth: .infinity).background(.bar)
            Divider()
        }
    }
}

struct SettingsSubTabBar<Tab: Hashable & Identifiable>: View {
    let tabs: [Tab]; @Binding var selection: Tab; let title: (Tab) -> String; var showsTrafficSigil = true, emphasizePairing = false
    @Namespace private var activeTabNS
    @Environment(\.accessibilityReduceMotion) private var reduceMotion; @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                if showsTrafficSigil { CloakBackButton() }
                ViewThatFits(in: .horizontal) {
                    tabStrip(horizontalPadding: 10)
                    tabStrip(horizontalPadding: 6)
                    Picker("Section", selection: $selection) {
                        ForEach(tabs) { tab in
                            Text(title(tab)).tag(tab)
                        }
                    }
                    .pickerStyle(.menu)
                    .labelsHidden()
                    .controlSize(.small)
                }.frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                if showsTrafficSigil { RegentsAgentsButton(prominent: emphasizePairing); NetworkTrafficSigil() }
            }.padding(.horizontal, 16).padding(.vertical, 8).frame(minWidth: 0, maxWidth: .infinity).background(.bar)
            Divider()
        }
    }

    private func tabStrip(horizontalPadding: CGFloat) -> some View {
        HStack(spacing: 2) {
            ForEach(tabs) { tab in
                let active = selection == tab
                Button { withAnimation(reduceMotion ? nil : Motion.quick) { selection = tab } } label: {
                    Text(title(tab)).font(.callout.weight(active ? .semibold : .medium)).foregroundStyle(active ? .primary : .secondary).lineLimit(1)
                        .padding(.horizontal, horizontalPadding).padding(.vertical, 4.5).background {
                            if active {
                                RoundedRectangle(cornerRadius: 6, style: .continuous).fill(colorScheme == .dark ? Color.white.opacity(0.14) : Color(nsColor: .controlBackgroundColor))
                                    .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(Color.primary.opacity(colorScheme == .dark ? 0.18 : 0.10), lineWidth: 0.5))
                                    .shadow(color: .black.opacity(colorScheme == .dark ? 0.25 : 0.08), radius: 2, y: 0.5).matchedGeometryEffect(id: "subTabActive", in: activeTabNS)
                            }
                        }
                }.buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.97, hoverOpacity: 0.075, suppressHover: active)).accessibilityAddTraits(active ? .isSelected : [])
            }
        }.padding(3).background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.5)).fixedSize(horizontal: true, vertical: false)
    }
}

extension View {
    fileprivate func settingsPaneStyle() -> some View {
        self.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent).textSelection(.enabled).frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
