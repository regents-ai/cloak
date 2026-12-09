import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI

/// Small, conventional native macOS Settings window (⌘,) focused strictly on app-wide
/// preferences, runtime status & proofs, advanced options, and feedback.
/// Operational workspaces (Local Models, Cloud AI, Connected Apps, Private Funds)
/// live in Cloak's single Main Window.
struct SettingsView: View {
    enum GeneralSubTab: String, CaseIterable, Identifiable {
        case preferences, status, advanced, feedback
        var id: Self { self }
        var title: String {
            switch self {
            case .preferences: "Preferences"; case .status: "Status & Proofs"
            case .advanced: "Advanced"; case .feedback: "Feedback"
            }
        }
        var symbol: String {
            switch self {
            case .preferences: "gearshape"; case .status: "checkmark.shield"
            case .advanced: "slider.horizontal.3"; case .feedback: "bubble.left.and.exclamationmark.bubble.right"
            }
        }
    }

    /// Deep-link targets routed to Local workspace tabs.
    enum LocalSubTab: String, CaseIterable, Identifiable {
        case models, voiceNotes, localAccess, projects, offlineData
        var id: Self { self }
        var title: String {
            switch self {
            case .models: "Models"; case .voiceNotes: "Voice Notes"; case .localAccess: "Local Access"
            case .projects: "Projects"; case .offlineData: "Offline Data"
            }
        }
    }

    /// Unified Cloud AI tabs: Overview first, then Private Cloud & zkAPI on top and Other Cloud Providers below.
    enum CloudProviderGroup: String, CaseIterable, Identifiable {
        case privateCloudAndZkapi = "Private Cloud & zkAPI"
        case otherCloud = "Other Cloud Providers"
        var id: Self { self }
        var providers: [CloudProviderTab] {
            switch self {
            case .privateCloudAndZkapi: [.zkapi, .near, .boundless, .venice, .surplus, .chutes, .orbio, .openGradient]
            case .otherCloud: [.primeInference, .openRouter, .engy, .deepInfra, .akashMl]
            }
        }
    }

    enum CloudProviderTab: String, CaseIterable, Identifiable {
        case wallets, near, boundless, venice, surplus, primeInference, openRouter, engy, deepInfra, akashMl, chutes, orbio, openGradient, zkapi
        var id: Self { self }
        var title: String {
            switch self {
            case .wallets: "Overview"; case .boundless: "Boundless"; case .near: "NEAR AI"
            case .surplus: "Surplus"; case .venice: "Venice"; case .zkapi: "Anon Inference"
            case .primeInference: "Prime"; case .openRouter: "OpenRouter"; case .engy: "Engy"
            case .deepInfra: "DeepInfra"; case .akashMl: "AkashML"; case .chutes: "Chutes"; case .orbio: "Orbio"; case .openGradient: "OpenGradient"
            }
        }
        var symbol: String {
            switch self {
            case .wallets: "creditcard"; case .boundless: "arrow.triangle.branch"; case .near: "cpu"
            case .surplus: "chart.line.downtrend.xyaxis"; case .venice: "bolt.shield"; case .zkapi: "theatermasks"
            case .primeInference: "sparkles"; case .openRouter: "point.3.connected.trianglepath.dotted"
            case .engy: "bolt.horizontal.circle"; case .deepInfra: "server.rack"
            case .akashMl: "cloud"; case .chutes: "lock.shield"; case .orbio: "circle.dashed.inset.filled"; case .openGradient: "checkmark.shield"
            }
        }
        var websiteURL: URL? {
            switch self {
            case .wallets: nil
            case .zkapi: URL(string: "https://zkapi.openanonymity.ai")
            case .near: URL(string: "https://cloud.near.ai")
            case .boundless: URL(string: "https://boundless.network")
            case .venice: URL(string: "https://venice.ai")
            case .surplus: URL(string: "https://surplusintelligence.ai")
            case .chutes: URL(string: "https://chutes.ai")
            case .orbio: URL(string: "https://www.orbio.so")
            case .openGradient: URL(string: "https://opengradient.ai")
            case .primeInference: URL(string: "https://www.primeintellect.ai")
            case .openRouter: URL(string: "https://openrouter.ai")
            case .engy: URL(string: "https://engy.ai")
            case .deepInfra: URL(string: "https://deepinfra.com")
            case .akashMl: URL(string: "https://akashml.com")
            }
        }
        func isAllowed(in profile: SecurityProfile) -> Bool {
            switch self {
            case .wallets: profile.allowsAnyCloud
            case .boundless, .surplus, .venice, .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .chutes, .orbio, .openGradient: profile.allowsTokenInference
            case .near: profile.allowsNear
            case .zkapi: profile.allowsZkAPI
            }
        }
    }

    /// Legacy routing enum preserved for deep-link call sites that target Settings or operational spheres.
    enum Pane: String, CaseIterable, Identifiable {
        case general, llama, privateCloud, anonFunds, connectedApps
        var id: Self { self }
        var title: String {
            switch self {
            case .general: "Settings"; case .llama: "Local Models"
            case .privateCloud: "Cloud AI"; case .anonFunds: "Private Funds"; case .connectedApps: "Connected Apps"
            }
        }
    }

    @MainActor @Observable
    final class Selection {
        var pane: Pane? = .general
        var generalTab: GeneralSubTab = .preferences { didSet { if generalTab != oldValue { Speed.untilDrawn("settings tab") } } }
        var localTab: LocalSubTab = .models { didSet { if localTab != oldValue { Speed.untilDrawn("local tab") } } }
        var cloudProvider: CloudProviderTab = .wallets { didSet { if cloudProvider != oldValue { Speed.untilDrawn("cloud tab") } } }
        var pendingInspectRequestID: UUID?
    }

    let settings: AppSettings; let prompt: QuickPrompt; let supervisor: Supervisor; let door: Door; let updates: Updates
    let near: NearMode; let payer: Payer; let download: ModelDownload
    let showTour: () -> Void; let openFirewall: () -> Void
    @Bindable var selection: Selection

    private static func makeWindow(rootView: SettingsView) -> NSWindow {
        let window = ClosingWindow(contentRect: .zero, styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView], backing: .buffered, defer: false)
        window.title = "Settings"
        let content = NSHostingController(rootView: rootView)
        content.sceneBridgingOptions = [.toolbars]; content.sizingOptions = []
        window.contentViewController = content
        window.enforceMinimumContentSize(NSSize(width: CloakWindowMinSize.settingsWidth, height: CloakWindowMinSize.settingsHeight))
        window.setContentSize(NSSize(width: CloakWindowMinSize.settingsDefaultWidth, height: CloakWindowMinSize.settingsDefaultHeight))
        window.setFrameAutosaveName("sh.regents.cloak.window.settings.v5")
        return window
    }

    static func window(
        _ settings: AppSettings, prompt: QuickPrompt, supervisor: Supervisor, door: Door, updates: Updates,
        near: NearMode, payer: Payer, download: ModelDownload,
        showTour: @escaping () -> Void, openFirewall: @escaping () -> Void, selection: Selection
    ) -> NSWindow {
        makeWindow(rootView: SettingsView(
            settings: settings, prompt: prompt, supervisor: supervisor, door: door, updates: updates,
            near: near, payer: payer, download: download, showTour: showTour, openFirewall: openFirewall,
            selection: selection
        ))
    }

    var body: some View {
        NavigationSplitView(columnVisibility: .constant(.all)) {
            List(GeneralSubTab.allCases, selection: Binding<GeneralSubTab?>(get: { selection.generalTab }, set: { if let v = $0 { selection.generalTab = v } })) { tab in
                Label(tab.title, systemImage: tab.symbol)
                    .sidebarHover(selected: tab == selection.generalTab)
                    .tag(tab)
            }
            .listStyle(.sidebar)
            .toolbar(removing: .sidebarToggle)
            .toolbar {
                ToolbarSpacer(.flexible)
                ToolbarItem(placement: .automatic) {
                    Button { AppDelegate.current.showMainWindow() } label: {
                        Image(systemName: "bubble.left.and.bubble.right")
                    }
                    .tip("Open Cloak main window (Chat, Local, Cloud, Apps, Private, Work)")
                    .accessibilityLabel("Open Cloak Main Window")
                }
            }
            .navigationSplitViewColumnWidth(min: 170, ideal: 185, max: 215)
        } detail: {
            AppKitPaneDeck(selection: selection.generalTab) { tab in
                AnyView(generalTabContent(tab))
            }
            .navigationTitle(selection.generalTab.title)
            .toolbar { ToolbarItem(placement: .automatic) { NetworkTrafficSigil(inToolbar: true) } }
            .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity)
        }
        .navigationSplitViewStyle(.balanced)
        .buttonStyle(.cloakPush)
        .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .topLeading)
    }

    @ViewBuilder
    private func generalTabContent(_ tab: GeneralSubTab) -> some View {
        Group {
            switch tab {
            case .preferences:
                GeneralPane(settings: settings, prompt: prompt, updates: updates, openFirewall: openFirewall)
            case .status:
                DetailsView(supervisor: supervisor, download: download, near: near, door: door, payer: payer, settings: settings, showTour: showTour)
            case .advanced:
                AdvancedPane(settings: settings, prompt: prompt, supervisor: supervisor, door: door, updates: updates)
            case .feedback:
                FeedbackPane(supervisor: supervisor, near: near)
            }
        }
        .settingsPaneStyle()
    }
}

/// Cloud AI sphere inside the Main Window.
struct CloudAndCreditsView: View {
    let settings: AppSettings
    @Bindable var selection: SettingsView.Selection
    let wallet: Wallet
    let veniceMode: VeniceMode
    let surplusMode: SurplusMode
    let arcMode: ArcMode
    let payer: Payer
    let near: NearMode
    let supervisor: Supervisor
    let download: ModelDownload
    let showFunds: () -> Void
    let showGeneral: () -> Void
    let showStatus: () -> Void

    private var allowedTabs: [SettingsView.CloudProviderTab] {
        SettingsView.CloudProviderTab.allCases.filter { $0.isAllowed(in: settings.securityProfile) }
    }

    private var activeTab: SettingsView.CloudProviderTab {
        allowedTabs.contains(selection.cloudProvider) ? selection.cloudProvider : (allowedTabs.first ?? .zkapi)
    }

    var body: some View {
        if !settings.securityProfile.allowsAnyCloud {
            VStack(spacing: 0) {
                NetworkTrafficTopStrip(title: "Cloud AI")
                PrivateCloudDisabledPane(profile: settings.securityProfile, showGeneral: showGeneral)
                    .settingsPaneStyle()
            }
        } else {
            VStack(spacing: 0) {
                CloudProviderTopBar(
                    allowedTabs: allowedTabs,
                    selection: Binding(get: { activeTab }, set: { selection.cloudProvider = $0 })
                )
                AppKitPaneDeck(selection: activeTab == .wallets) { isWallets in
                    AnyView(cloudContent(isWallets: isWallets))
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    @ViewBuilder
    private func cloudContent(isWallets: Bool) -> some View {
        Group {
            if isWallets {
                WalletsPane(
                    wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, arcMode: arcMode, payer: payer,
                    settings: settings, nearMode: near, supervisor: supervisor, download: download, showFunds: showFunds,
                    showGeneral: showGeneral, showStatus: showStatus,
                    openCloudProvider: { selection.cloudProvider = $0 }
                )
            } else {
                PrivateCloudPane(
                    selectedProvider: Binding(get: { activeTab }, set: { selection.cloudProvider = $0 }),
                    settings: settings, wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, payer: payer,
                    nearMode: near, supervisor: supervisor, download: download, showFunds: showFunds,
                    showGeneral: showGeneral, showStatus: showStatus
                )
            }
        }
        .settingsPaneStyle()
    }
}

struct CloudProviderTopBar: View {
    let allowedTabs: [SettingsView.CloudProviderTab]
    @Binding var selection: SettingsView.CloudProviderTab
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var visibleGroups: [(group: SettingsView.CloudProviderGroup, providers: [SettingsView.CloudProviderTab])] {
        SettingsView.CloudProviderGroup.allCases.compactMap { g in
            let items = g.providers.filter { allowedTabs.contains($0) }
            return items.isEmpty ? nil : (g, items)
        }
    }

    var body: some View {
        let onOverview = selection == .wallets
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Button { withAnimation(reduceMotion ? nil : Motion.quick) { selection = .wallets } } label: {
                    Label("Overview", systemImage: "square.grid.2x2")
                        .font(.callout.weight(onOverview ? .semibold : .medium))
                        .padding(.horizontal, 12).padding(.vertical, 5)
                        .background(onOverview ? Color.accentColor : Color.primary.opacity(0.08), in: Capsule())
                        .foregroundStyle(onOverview ? Color.white : Color.primary)
                }
                .buttonStyle(.tactile(Capsule(), pressScale: 0.97, hoverOpacity: 0.08, suppressHover: onOverview))
                .fixedSize(horizontal: true, vertical: false)
                .accessibilityIdentifier("cloak.cloud.overviewTab")

                Menu {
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
                        Text(onOverview ? "Providers" : selection.title)
                        Image(systemName: "chevron.down").font(.caption2.weight(.semibold))
                    }
                    .font(.callout.weight(onOverview ? .medium : .semibold))
                    .padding(.horizontal, 12).padding(.vertical, 5)
                    .background(onOverview ? Color.primary.opacity(0.08) : Color.accentColor, in: Capsule())
                    .foregroundStyle(onOverview ? Color.primary : Color.white)
                }
                .menuStyle(.button)
                .buttonStyle(.tactile(Capsule(), pressScale: 0.97, hoverOpacity: 0.08, suppressHover: !onOverview))
                .menuIndicator(.hidden)
                .fixedSize(horizontal: true, vertical: false)
                .accessibilityLabel(onOverview ? "Providers" : "Provider: \(selection.title)")
                .accessibilityIdentifier("cloak.cloud.providerMenu")

                Spacer(minLength: 12)
                NetworkTrafficSigil()
            }
            .padding(.horizontal, 16).padding(.vertical, 8)
            .frame(minWidth: 0, maxWidth: .infinity).background(.bar)
            Divider()
        }
    }
}

struct SettingsSubTabBar<Tab: Hashable & Identifiable>: View {
    let tabs: [Tab]; @Binding var selection: Tab; let title: (Tab) -> String
    @Namespace private var activeTabNS
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                ViewThatFits(in: .horizontal) {
                    tabStrip
                    ScrollView(.horizontal, showsIndicators: false) { tabStrip }
                }
                .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                NetworkTrafficSigil()
            }
            .padding(.horizontal, 16).padding(.vertical, 8)
            .frame(minWidth: 0, maxWidth: .infinity).background(.bar)
            Divider()
        }
    }

    private var tabStrip: some View {
        HStack(spacing: 2) {
            ForEach(tabs) { tab in
                let active = selection == tab
                Button {
                    withAnimation(reduceMotion ? nil : Motion.quick) { selection = tab }
                } label: {
                    Text(title(tab))
                        .font(.callout.weight(active ? .semibold : .medium))
                        .foregroundStyle(active ? .primary : .secondary)
                        .lineLimit(1)
                        .padding(.horizontal, 10).padding(.vertical, 4.5)
                        .background {
                            if active {
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .fill(colorScheme == .dark ? Color.white.opacity(0.14) : Color(nsColor: .controlBackgroundColor))
                                    .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(Color.primary.opacity(colorScheme == .dark ? 0.18 : 0.10), lineWidth: 0.5))
                                    .shadow(color: .black.opacity(colorScheme == .dark ? 0.25 : 0.08), radius: 2, y: 0.5)
                                    .matchedGeometryEffect(id: "subTabActive", in: activeTabNS)
                            }
                        }
                }
                .buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.97, hoverOpacity: 0.075, suppressHover: active))
                .accessibilityAddTraits(active ? .isSelected : [])
            }
        }
        .padding(3)
        .background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.5))
        .fixedSize(horizontal: true, vertical: false)
    }
}

extension View {
    fileprivate func settingsPaneStyle() -> some View {
        self.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
            .textSelection(.enabled).frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    func keepAliveActive(_ active: Bool) -> some View {
        self.opacity(active ? 1 : 0).allowsHitTesting(active).accessibilityHidden(!active).zIndex(active ? 1 : 0)
    }
}
