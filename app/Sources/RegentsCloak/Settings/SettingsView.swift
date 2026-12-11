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
            case .zdr: "This mode is configured not to retain prompt or response content after processing, failing closed if unavailable."
            case .standard: "Normal account or API inference over HTTPS; no stronger privacy property above is enforced by Cloak for this mode."
            }
        }
    }
    struct CloudPrivacyTaxonomy {
        struct Context: Encodable {
            let torRunning, tokenTor, nearTor, orbioTor, primeTor, surplusRequireZdr, veniceAllTiers, openrouterRequireZdr, engyRequireZdr, primeShowGateway, chutesE2eeEnabled: Bool
            @MainActor init(settings: AppSettings, torRunning: Bool) {
                self.torRunning = torRunning; self.tokenTor = settings.tokenTor; self.nearTor = settings.nearTor; self.orbioTor = settings.orbioTor; self.primeTor = false
                self.surplusRequireZdr = settings.surplusRequireZDR; self.veniceAllTiers = settings.veniceAllTiers; self.openrouterRequireZdr = settings.openrouterRequireZDR
                self.engyRequireZdr = settings.engyRequireZDR; self.primeShowGateway = settings.primeShowGatewayModels; self.chutesE2eeEnabled = settings.chutesE2EEEnabled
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
                return (!selected.isEmpty ? r.first(where: { selected.isSubset(of: $0.enforcedSet) }) : nil) ?? r.first
            }
        }
        @MainActor static func evaluate(settings: AppSettings, torRunning: Bool) -> Snapshot { (try? CloakFFI.invoke("providers.privacy_taxonomy", params: Context(settings: settings, torRunning: torRunning))) ?? Snapshot(providers: []) }
    }
    enum CloudProviderGroup: String, CaseIterable, Identifiable {
        case anonymous = "Anonymous & Unlinkable", attested = "Encrypted & Attested", zdrAndOblivious = "Zero-Retention & Oblivious", directAndGateway = "Direct & Gateway"
        var id: Self { self }
        var providers: [CloudProviderTab] { switch self { case .anonymous: [.zkapi]; case .attested: [.near, .phala, .orbio]; case .zdrAndOblivious: [.openGradient, .venice, .surplus]; case .directAndGateway: [.boundless, .engy, .openRouter, .primeInference, .deepInfra, .chutes, .akashMl] } }
    }

    enum CloudProviderTab: String, CaseIterable, Identifiable {
        case wallets, near, phala, boundless, venice, surplus, primeInference, openRouter, engy, deepInfra, akashMl, chutes, orbio, openGradient, zkapi
        var id: Self { self }
        var title: String {
            switch self {
            case .wallets: "Overview"; case .boundless: "Boundless"; case .near: "NEAR AI"; case .phala: "Phala"; case .surplus: "Surplus"; case .venice: "Venice"; case .zkapi: "Anon Inference"
            case .primeInference: "Prime"; case .openRouter: "OpenRouter"; case .engy: "Engy"; case .deepInfra: "DeepInfra"; case .akashMl: "AkashML"; case .chutes: "Chutes"; case .orbio: "Orbio"; case .openGradient: "OpenGradient"
            }
        }
        var symbol: String {
            switch self {
            case .wallets: "creditcard"; case .boundless: "arrow.triangle.branch"; case .near: "cpu"; case .phala: "memorychip"; case .surplus: "chart.line.downtrend.xyaxis"; case .venice: "bolt.shield"; case .zkapi: "theatermasks"
            case .primeInference: "sparkles"; case .openRouter: "point.3.connected.trianglepath.dotted"; case .engy: "bolt.horizontal.circle"; case .deepInfra: "server.rack"; case .akashMl: "cloud"; case .chutes: "lock.shield"; case .orbio: "circle.dashed.inset.filled"; case .openGradient: "checkmark.shield"
            }
        }
        var websiteURL: URL? {
            switch self {
            case .wallets: nil; case .zkapi: URL(string: "https://zkapi.openanonymity.ai"); case .near: URL(string: "https://cloud.near.ai"); case .phala: URL(string: "https://phala.com"); case .boundless: URL(string: "https://boundless.network")
            case .venice: URL(string: "https://venice.ai"); case .surplus: URL(string: "https://surplusintelligence.ai"); case .chutes: URL(string: "https://chutes.ai"); case .orbio: URL(string: "https://www.orbio.so")
            case .openGradient: URL(string: "https://opengradient.ai"); case .primeInference: URL(string: "https://www.primeintellect.ai"); case .openRouter: URL(string: "https://openrouter.ai")
            case .engy: URL(string: "https://engy.ai"); case .deepInfra: URL(string: "https://deepinfra.com"); case .akashMl: URL(string: "https://akashml.com")
            }
        }
        static let allProviders: [CloudProviderTab] = [
            .zkapi, .near, .venice, .orbio, .phala, .openGradient, .surplus,
            .boundless, .engy, .openRouter, .primeInference, .deepInfra, .chutes, .akashMl,
        ]
        var taxonomyID: String {
            switch self {
            case .wallets: ""; case .zkapi: "zkapi"; case .near: "near"; case .phala: "phala"; case .orbio: "orbio"; case .openGradient: "opengradient"
            case .venice: "venice"; case .surplus: "surplus"; case .boundless: "boundless"; case .chutes: "chutes"
            case .engy: "engy"; case .openRouter: "openrouter"; case .primeInference: "prime_inference"; case .deepInfra: "deepinfra"; case .akashMl: "akashml"
            }
        }
        func isAllowed(in profile: SecurityProfile) -> Bool {
            switch self {
            case .wallets: profile.allowsAnyCloud
            case .boundless, .surplus, .venice, .phala, .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .chutes, .orbio, .openGradient: profile.allowsTokenInference
            case .near: profile.allowsNear; case .zkapi: profile.allowsZkAPI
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
        if settings.securityProfile == .localOnly { return "Local only" }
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
                        Image(nsImage: CloakAppIconRenderer.previewImage(for: settings.appIconStyle)).resizable().interpolation(.high).frame(width: 28, height: 28).clipShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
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
            .cloakThemeSurface(settings).navigationTitle(trimmedQuery.isEmpty ? selection.generalTab.title : "Search Settings")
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
                Section { RexEmptyStateCard(symbol: "magnifyingglass", title: "No Matching Settings", message: "No settings matched “\(query)”. Try searching for Tor, updates, icon, shortcuts, or notifications.") }
            } else {
                Section("Matches (\(hits.count))") {
                    ForEach(hits) { hit in
                        Button { selection.generalTab = hit.tab } label: {
                            HStack(spacing: 10) {
                                RexSquircleIcon(hit.tab.symbol, hit.tab.iconColors.0, hit.tab.iconColors.1, size: 24)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(hit.title).font(.callout.weight(.medium)).foregroundStyle(.primary)
                                    Text(hit.subtitle).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                }; Spacer(); Text(hit.tab.title).font(.caption).foregroundStyle(.secondary).fixedSize()
                                Image(systemName: "chevron.right").font(.caption2.weight(.semibold)).foregroundStyle(.tertiary)
                            }.contentShape(Rectangle())
                        }.buttonStyle(.plain)
                    }
                }
            }
        }
    }

    @ViewBuilder private func generalTabContent(_ tab: GeneralSubTab) -> some View {
        Group {
            switch tab {
            case .preferences: GeneralPane(settings: settings, prompt: prompt, supervisor: supervisor, download: download, updates: updates, openFirewall: openFirewall)
            case .remoteHosts: RemoteHostsPane(settings: settings); case .interface: InterfacePane(settings: settings)
            case .themes: ThemesPane(settings: settings); case .shortcuts: ShortcutsPane(settings: settings, prompt: prompt)
            case .notifications: NotificationsPane(settings: settings)
            case .status: DetailsView(supervisor: supervisor, download: download, near: near, door: door, payer: payer, settings: settings, showTour: showTour)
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
    private var allowedTabs: [SettingsView.CloudProviderTab] { SettingsView.CloudProviderTab.allCases.filter { $0.isAllowed(in: settings.securityProfile) } }
    private var activeTab: SettingsView.CloudProviderTab { allowedTabs.contains(selection.cloudProvider) ? selection.cloudProvider : (allowedTabs.first ?? .zkapi) }

    var body: some View {
        if !settings.securityProfile.allowsAnyCloud {
            VStack(spacing: 0) { NetworkTrafficTopStrip(title: "Cloud AI"); PrivateCloudDisabledPane(profile: settings.securityProfile, showGeneral: showGeneral).settingsPaneStyle() }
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
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private var visibleGroups: [(group: SettingsView.CloudProviderGroup, providers: [SettingsView.CloudProviderTab])] {
        SettingsView.CloudProviderGroup.allCases.compactMap { g in let items = g.providers.filter { allowedTabs.contains($0) }; return items.isEmpty ? nil : (g, items) }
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
            .font(.callout.weight(onOverview ? .medium : .semibold)).padding(.horizontal, 12).padding(.vertical, 5)
            .background(onOverview ? Color.primary.opacity(0.08) : Color.accentColor, in: Capsule()).foregroundStyle(onOverview ? Color.primary : Color.white)
        }.menuStyle(.button).buttonStyle(.tactile(Capsule(), pressScale: 0.97, hoverOpacity: 0.08, suppressHover: !onOverview)).menuIndicator(.hidden)
            .accessibilityLabel(onOverview ? "Providers" : "Provider: \(selection.title)").accessibilityIdentifier("cloak.cloud.providerMenu")

        VStack(spacing: 0) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    Button { withAnimation(reduceMotion ? nil : Motion.quick) { selection = .wallets } } label: {
                        Label("Overview", systemImage: "square.grid.2x2").font(.callout.weight(onOverview ? .semibold : .medium))
                            .padding(.horizontal, 12).padding(.vertical, 5).background(onOverview ? Color.accentColor : Color.primary.opacity(0.08), in: Capsule()).foregroundStyle(onOverview ? Color.white : Color.primary)
                    }.buttonStyle(.tactile(Capsule(), pressScale: 0.97, hoverOpacity: 0.08, suppressHover: onOverview)).fixedSize(horizontal: true, vertical: false).accessibilityIdentifier("cloak.cloud.overviewTab")
                    providerMenu.fixedSize(horizontal: true, vertical: false)
                    Spacer(minLength: 12); NetworkTrafficSigil()
                }
                HStack(spacing: 6) {
                    Button { withAnimation(reduceMotion ? nil : Motion.quick) { selection = .wallets } } label: {
                        Image(systemName: "square.grid.2x2").font(.callout.weight(onOverview ? .semibold : .medium))
                            .padding(.horizontal, 9).padding(.vertical, 5).background(onOverview ? Color.accentColor : Color.primary.opacity(0.08), in: Capsule()).foregroundStyle(onOverview ? Color.white : Color.primary)
                    }.buttonStyle(.tactile(Capsule(), pressScale: 0.97, hoverOpacity: 0.08, suppressHover: onOverview)).fixedSize().accessibilityLabel("Overview").accessibilityIdentifier("cloak.cloud.overviewTab")
                    providerMenu.frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                    NetworkTrafficSigil()
                }
            }.padding(.horizontal, 16).padding(.vertical, 8).frame(minWidth: 0, maxWidth: .infinity).background(.bar)
            Divider()
        }
    }
}

struct SettingsSubTabBar<Tab: Hashable & Identifiable>: View {
    let tabs: [Tab]; @Binding var selection: Tab; let title: (Tab) -> String; var showsTrafficSigil = true
    @Namespace private var activeTabNS
    @Environment(\.accessibilityReduceMotion) private var reduceMotion; @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                ViewThatFits(in: .horizontal) { tabStrip; ScrollView(.horizontal, showsIndicators: false) { tabStrip } }.frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                if showsTrafficSigil { NetworkTrafficSigil() }
            }.padding(.horizontal, 16).padding(.vertical, 8).frame(minWidth: 0, maxWidth: .infinity).background(.bar)
            Divider()
        }
    }

    private var tabStrip: some View {
        HStack(spacing: 2) {
            ForEach(tabs) { tab in
                let active = selection == tab
                Button { withAnimation(reduceMotion ? nil : Motion.quick) { selection = tab } } label: {
                    Text(title(tab)).font(.callout.weight(active ? .semibold : .medium)).foregroundStyle(active ? .primary : .secondary).lineLimit(1)
                        .padding(.horizontal, 10).padding(.vertical, 4.5).background {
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
    func keepAliveActive(_ active: Bool) -> some View {
        self.opacity(active ? 1 : 0).allowsHitTesting(active).accessibilityHidden(!active).zIndex(active ? 1 : 0)
    }
}
