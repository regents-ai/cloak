import AppKit
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakDoor
import CloakSupervisor
import SwiftUI

/// Small, conventional native macOS Settings window (⌘,) focused strictly on app-wide
/// preferences, runtime status & proofs, advanced options, and feedback.
/// Operational workspaces (Local Models, Cloud & Credits, Connected Apps, Private Funds)
/// live in Cloak's single Main Window.
struct SettingsView: View {
    enum GeneralSubTab: String, CaseIterable, Identifiable {
        case preferences, status, advanced
        #if DARKBLOOM
        case darkbloom
        #endif
        case feedback

        var id: Self { self }
        var title: String {
            switch self {
            case .preferences: "Preferences"
            case .status: "Status & Proofs"
            case .advanced: "Advanced"
            #if DARKBLOOM
            case .darkbloom: "Darkbloom Earn"
            #endif
            case .feedback: "Feedback"
            }
        }
        var symbol: String {
            switch self {
            case .preferences: "gearshape"
            case .status: "checkmark.shield"
            case .advanced: "slider.horizontal.3"
            #if DARKBLOOM
            case .darkbloom: "bolt.fill"
            #endif
            case .feedback: "bubble.left.and.exclamationmark.bubble.right"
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

    /// Unified Cloud & Credits tabs: AI Credits first, then each cloud model provider.
    enum CloudProviderTab: String, CaseIterable, Identifiable {
        case wallets, near, boundless, venice, surplus, zkapi
        var id: Self { self }
        var title: String {
            switch self {
            case .wallets: "AI Credits"; case .boundless: "Boundless"; case .near: "NEAR AI"
            case .surplus: "Surplus"; case .venice: "Venice"; case .zkapi: "Anon Inference"
            }
        }
        var symbol: String {
            switch self {
            case .wallets: "creditcard"; case .boundless: "arrow.triangle.branch"; case .near: "cpu"
            case .surplus: "chart.line.downtrend.xyaxis"; case .venice: "bolt.shield"; case .zkapi: "theatermasks"
            }
        }
        func isAllowed(in profile: SecurityProfile) -> Bool {
            switch self {
            case .wallets: profile.allowsAnyCloud
            case .boundless, .surplus, .venice: profile.allowsTokenInference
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
            case .privateCloud: "Cloud & Credits"; case .anonFunds: "Private Funds"; case .connectedApps: "Connected Apps"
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

    let settings: AppSettings
    let prompt: QuickPrompt
    let supervisor: Supervisor
    let door: Door
    let updates: Updates
    let near: NearMode
    let payer: Payer
    let download: ModelDownload
    let showTour: () -> Void
    let openFirewall: () -> Void
    #if DARKBLOOM
    let darkbloom: @MainActor () -> DarkbloomMode
    #endif
    @Bindable var selection: Selection

    private static func makeWindow(rootView: SettingsView) -> NSWindow {
        let window = ClosingWindow(
            contentRect: .zero,
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = "Settings"
        let content = NSHostingController(rootView: rootView)
        content.sceneBridgingOptions = [.toolbars]; content.sizingOptions = []
        window.contentViewController = content
        let minSize = NSSize(width: CloakWindowMinSize.settingsWidth, height: CloakWindowMinSize.settingsHeight)
        window.contentMinSize = minSize
        window.minSize = minSize
        window.setContentSize(NSSize(width: CloakWindowMinSize.settingsDefaultWidth, height: CloakWindowMinSize.settingsDefaultHeight))
        window.setFrameAutosaveName("sh.regents.cloak.window.settings.v5")
        return window
    }

    #if DARKBLOOM
    static func window(
        _ settings: AppSettings, prompt: QuickPrompt, supervisor: Supervisor, door: Door, updates: Updates,
        near: NearMode, payer: Payer, download: ModelDownload,
        darkbloom: @escaping @MainActor () -> DarkbloomMode,
        showTour: @escaping () -> Void, openFirewall: @escaping () -> Void, selection: Selection
    ) -> NSWindow {
        makeWindow(rootView: SettingsView(
            settings: settings, prompt: prompt, supervisor: supervisor, door: door, updates: updates,
            near: near, payer: payer, download: download, showTour: showTour, openFirewall: openFirewall,
            darkbloom: darkbloom, selection: selection
        ))
    }
    #else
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
    #endif

    var body: some View {
        NavigationSplitView(columnVisibility: .constant(.all)) {
            List(GeneralSubTab.allCases, selection: Binding<GeneralSubTab?>(get: { selection.generalTab }, set: { if let v = $0 { selection.generalTab = v } })) { tab in
                Label(tab.title, systemImage: tab.symbol)
                    .sidebarHover(selected: tab == selection.generalTab)
                    .tag(tab)
            }
            .listStyle(.sidebar)
            .toolbar(removing: .sidebarToggle)
            .navigationSplitViewColumnWidth(min: 170, ideal: 185, max: 215)
        } detail: {
            AppKitPaneDeck(selection: selection.generalTab, onVisibilityChange: { tab, visible in
                #if DARKBLOOM
                if tab == .darkbloom {
                    if visible { darkbloom().open() } else { AppDelegate.current?.madeDarkbloomMode?.close() }
                }
                #endif
            }) { tab in
                AnyView(generalTabContent(tab))
            }
            .navigationTitle(selection.generalTab.title)
            .toolbar { ToolbarItem(placement: .automatic) { NetworkTrafficSigil() } }
            .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity)
        }
        .navigationSplitViewStyle(.balanced)
        .frame(minWidth: CloakWindowMinSize.settingsWidth, minHeight: CloakWindowMinSize.settingsHeight)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .bugReportCornerButton()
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
            #if DARKBLOOM
            case .darkbloom:
                DarkbloomView(mode: darkbloom(), settings: settings, embedded: true, isVisible: true)
            #endif
            case .feedback:
                FeedbackPane(supervisor: supervisor, near: near)
            }
        }
        .settingsPaneStyle()
    }
}

/// Cloud Models + AI Credits sphere inside the Main Window.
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
                NetworkTrafficTopStrip(title: "Cloud & Credits")
                PrivateCloudDisabledPane(profile: settings.securityProfile, showGeneral: showGeneral)
                    .settingsPaneStyle()
            }
        } else {
            VStack(spacing: 0) {
                SettingsSubTabBar(
                    tabs: allowedTabs,
                    selection: Binding(get: { activeTab }, set: { selection.cloudProvider = $0 }),
                    title: \.title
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

struct SettingsSubTabBar<Tab: Hashable & Identifiable>: View {
    let tabs: [Tab]; @Binding var selection: Tab; let title: (Tab) -> String
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                ViewThatFits(in: .horizontal) {
                    Picker("Section", selection: $selection) { ForEach(tabs) { Text(title($0)).tag($0) } }
                        .pickerStyle(.segmented).labelsHidden().fixedSize(horizontal: true, vertical: false)
                    Picker("Section", selection: $selection) { ForEach(tabs) { Text(title($0)).tag($0) } }
                        .pickerStyle(.segmented).labelsHidden().controlSize(.small).fixedSize(horizontal: true, vertical: false)
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 4) {
                            ForEach(tabs) { tab in
                                let active = selection == tab
                                Button(title(tab)) { selection = tab }
                                    .buttonStyle(.plain)
                                    .font(.caption.weight(active ? .semibold : .medium))
                                    .padding(.horizontal, 10).padding(.vertical, 4)
                                    .background(active ? Color.accentColor : Color.primary.opacity(0.08), in: Capsule())
                                    .foregroundStyle(active ? Color.white : Color.primary)
                            }
                        }
                    }
                }
                .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                NetworkTrafficSigil()
            }
            .padding(.horizontal, 16).padding(.vertical, 8)
            .frame(minWidth: 0, maxWidth: .infinity)
            Divider()
        }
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
