import AppKit
import CloakChat
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakDoor
import CloakSupervisor
import SwiftUI

struct SettingsView: View {
    /// Sub-tabs inside Settings → General so primary sidebar stays calm (4 pillars).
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
    }

    /// Deep-link targets routed between Local Models and Library.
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

    /// Unified Cloud & Funds tabs: Overview first, then each cloud provider.
    enum CloudProviderTab: String, CaseIterable, Identifiable {
        case wallets, boundless, near, surplus, venice, zkapi
        var id: Self { self }
        var title: String {
            switch self {
            case .wallets: "Overview"; case .boundless: "Boundless"; case .near: "NEAR AI"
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

    @MainActor @Observable
    final class Selection {
        var pane: Pane? = .general { didSet { if pane != oldValue { Speed.untilDrawn("settings pane") } } }
        var generalTab: GeneralSubTab = .preferences { didSet { if generalTab != oldValue { Speed.untilDrawn("settings tab") } } }
        var localTab: LocalSubTab = .models { didSet { if localTab != oldValue { Speed.untilDrawn("settings tab") } } }
        var cloudProvider: CloudProviderTab = .wallets { didSet { if cloudProvider != oldValue { Speed.untilDrawn("settings tab") } } }
        var pendingInspectRequestID: UUID?
    }

    let settings: AppSettings; let prompt: QuickPrompt; let supervisor: Supervisor; let door: Door; let updates: Updates; let near: NearMode
    let wallet: Wallet; let veniceMode: VeniceMode; let surplusMode: SurplusMode; let arcMode: ArcMode; let payer: Payer
    let download: ModelDownload; let downloads: [ModelDownload]; let adapterDownloads: [String: ModelDownload]
    let openDoor: () -> Void; let showChat: () -> Void; let showFunds: () -> Void; let showLibrary: () -> Void; let showTour: () -> Void
    #if DARKBLOOM
    let darkbloom: @MainActor () -> DarkbloomMode
    #endif
    @Bindable var selection: Selection

    private static func makeWindow(rootView: SettingsView) -> NSWindow {
        let window = ClosingWindow(contentRect: .zero, styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView], backing: .buffered, defer: false)
        window.title = "Settings"
        let content = NSHostingController(rootView: rootView)
        content.sceneBridgingOptions = [.toolbars]; content.sizingOptions = []
        window.contentViewController = content
        window.contentMinSize = NSSize(width: 780, height: 480)
        window.minSize = NSSize(width: 780, height: 480)
        window.setContentSize(NSSize(width: 900, height: 600))
        window.setFrameAutosaveName("sh.regents.cloak.window.settings.v4")
        return window
    }

    #if DARKBLOOM
    static func window(
        _ settings: AppSettings, prompt: QuickPrompt, supervisor: Supervisor, door: Door, updates: Updates, near: NearMode,
        wallet: Wallet, veniceMode: VeniceMode, surplusMode: SurplusMode, arcMode: ArcMode, payer: Payer,
        download: ModelDownload, downloads: [ModelDownload], adapterDownloads: [String: ModelDownload] = [:],
        darkbloom: @escaping @MainActor () -> DarkbloomMode,
        openDoor: @escaping () -> Void, showChat: @escaping () -> Void, showFunds: @escaping () -> Void, showLibrary: @escaping () -> Void = {}, showTour: @escaping () -> Void,
        selection: Selection
    ) -> NSWindow {
        makeWindow(rootView: SettingsView(
            settings: settings, prompt: prompt, supervisor: supervisor, door: door, updates: updates, near: near,
            wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, arcMode: arcMode, payer: payer,
            download: download, downloads: downloads, adapterDownloads: adapterDownloads,
            openDoor: openDoor, showChat: showChat, showFunds: showFunds, showLibrary: showLibrary, showTour: showTour, darkbloom: darkbloom, selection: selection))
    }
    #else
    static func window(
        _ settings: AppSettings, prompt: QuickPrompt, supervisor: Supervisor, door: Door, updates: Updates, near: NearMode,
        wallet: Wallet, veniceMode: VeniceMode, surplusMode: SurplusMode, arcMode: ArcMode, payer: Payer,
        download: ModelDownload, downloads: [ModelDownload], adapterDownloads: [String: ModelDownload] = [:],
        openDoor: @escaping () -> Void, showChat: @escaping () -> Void, showFunds: @escaping () -> Void, showLibrary: @escaping () -> Void = {}, showTour: @escaping () -> Void,
        selection: Selection
    ) -> NSWindow {
        makeWindow(rootView: SettingsView(
            settings: settings, prompt: prompt, supervisor: supervisor, door: door, updates: updates, near: near,
            wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, arcMode: arcMode, payer: payer,
            download: download, downloads: downloads, adapterDownloads: adapterDownloads,
            openDoor: openDoor, showChat: showChat, showFunds: showFunds, showLibrary: showLibrary, showTour: showTour, selection: selection))
    }
    #endif

    enum Pane: String, CaseIterable, Identifiable {
        case general, llama, privateCloud, anonFunds, connectedApps
        var id: Self { self }
        var title: String {
            switch self {
            case .general: "General"; case .llama: "Local Models"
            case .privateCloud: "Cloud AI"; case .anonFunds: "Cloak Private Funds"; case .connectedApps: "Connected Apps"
            }
        }
        var pageTitle: String { title }
        var symbol: String {
            switch self {
            case .general: "gearshape"; case .llama: "laptopcomputer"
            case .privateCloud: "cloud"; case .anonFunds: "lock.shield"; case .connectedApps: "cable.connector"
            }
        }
    }

    private func openGeneral(_ tab: GeneralSubTab = .preferences) { selection.generalTab = tab; selection.pane = .general }
    private var allowedCloudTabs: [CloudProviderTab] { CloudProviderTab.allCases.filter { $0.isAllowed(in: settings.securityProfile) } }
    private var activeCloudTab: CloudProviderTab { allowedCloudTabs.contains(selection.cloudProvider) ? selection.cloudProvider : (allowedCloudTabs.first ?? .zkapi) }

    var body: some View {
        let shown = selection.pane ?? .general
        NavigationSplitView {
            List(Pane.allCases, selection: $selection.pane) { row in
                Label(row.title, systemImage: row.symbol).sidebarHover(selected: row == selection.pane)
            }
            .listStyle(.sidebar).toolbar(removing: .sidebarToggle)
            .toolbar {
                ToolbarItem {
                    Button(action: showChat) { Label("Back to Chat", systemImage: "square.and.pencil") }.help("Back to Chat")
                }
            }
            .navigationSplitViewColumnWidth(min: 175, ideal: 195, max: 230)
        } detail: {
            AppKitPaneDeck(selection: shown, onVisibilityChange: { pane, visible in
                if pane == .anonFunds {
                    ShieldedWallet.shared.setSettingsPaneVisible(visible && settings.anonFundsTermsAccepted)
                }
                #if DARKBLOOM
                if pane == .general && selection.generalTab == .darkbloom {
                    if visible { darkbloom().open() } else { AppDelegate.current?.madeDarkbloomMode?.close() }
                } else if !visible && pane == .general {
                    AppDelegate.current?.madeDarkbloomMode?.close()
                }
                #endif
            }) { pane in AnyView(paneContent(for: pane)) }
            .navigationTitle(shown.pageTitle)
            .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity)
        }
        .navigationSplitViewStyle(.balanced)
        .frame(minWidth: 780, minHeight: 480)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .bugReportCornerButton()
    }

    @ViewBuilder
    private func paneContent(for pane: Pane) -> some View {
        Group {
            switch pane {
            case .general:
                GeneralPaneHost(selection: selection) { tab in AnyView(generalTabContent(tab)) }
            case .llama:
                VStack(spacing: 0) {
                    HStack(spacing: 10) {
                        Text("Built-in and loopback local inference engines.").font(.caption).foregroundStyle(.secondary)
                        Spacer()
                        Button(action: showLibrary) {
                            Label("Open Library (Files, Voice, Inbox, Offline Packs)…", systemImage: "books.vertical")
                        }.controlSize(.small)
                    }.padding(.horizontal, 20).padding(.vertical, 8)
                    Divider()
                    LlamaPane(settings: settings, downloads: downloads, adapterDownloads: adapterDownloads, rewording: supervisor.manifest.rewordingModel)
                }
            case .privateCloud:
                CloudPaneHost(settings: settings, selection: selection, openGeneralPreferences: { openGeneral(.preferences) }) { isWallets in
                    AnyView(cloudTabContent(isWallets: isWallets))
                }
            case .anonFunds:
                ShieldedWalletView(
                    embeddedInSettings: true,
                    anonFundsTermsAccepted: Binding(get: { settings.anonFundsTermsAccepted }, set: { if $0 { settings.acceptAnonFundsTerms() } }),
                    anonFundsTermsAcceptedAt: settings.anonFundsTermsAcceptedAt,
                    onAcceptAnonFundsTerms: { settings.acceptAnonFundsTerms() })
            case .connectedApps:
                AgentsView(
                    door: door, supervisor: supervisor, settings: settings, download: download, openDoor: openDoor,
                    showDetails: { openGeneral(.status) }, showDoorSettings: { ArrivalCueStore.shared.pulse(.advancedPort); openGeneral(.advanced) }, showFunds: showFunds,
                    pendingInspectRequestID: $selection.pendingInspectRequestID)
            }
        }
        .settingsPaneStyle()
    }

    @ViewBuilder
    private func generalTabContent(_ tab: GeneralSubTab) -> some View {
        Group {
            switch tab {
            case .preferences: GeneralPane(settings: settings, prompt: prompt, updates: updates, openFirewall: { ArrivalCueStore.shared.pulse(.firewallRules); selection.pane = .connectedApps })
            case .status: DetailsView(supervisor: supervisor, download: download, near: near, door: door, payer: payer, settings: settings, showTour: showTour)
            case .advanced: AdvancedPane(settings: settings, prompt: prompt, supervisor: supervisor, door: door, updates: updates)
            #if DARKBLOOM
            case .darkbloom: DarkbloomView(mode: darkbloom(), settings: settings, embedded: true, isVisible: true)
            #endif
            case .feedback: FeedbackPane(supervisor: supervisor, near: near)
            }
        }
        .settingsPaneStyle()
    }

    @ViewBuilder
    private func cloudTabContent(isWallets: Bool) -> some View {
        Group {
            if isWallets {
                WalletsPane(
                    wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, arcMode: arcMode, payer: payer, settings: settings,
                    nearMode: near, supervisor: supervisor, download: download, showFunds: showFunds,
                    showGeneral: { openGeneral(.preferences) }, showStatus: { openGeneral(.status) },
                    openCloudProvider: { selection.cloudProvider = $0; selection.pane = .privateCloud })
            } else {
                PrivateCloudPane(
                    selectedProvider: Binding(get: { activeCloudTab }, set: { selection.cloudProvider = $0 }),
                    settings: settings, wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, payer: payer, nearMode: near,
                    supervisor: supervisor, download: download, showFunds: showFunds,
                    showGeneral: { openGeneral(.preferences) }, showStatus: { openGeneral(.status) })
            }
        }
        .settingsPaneStyle()
    }
}

private struct GeneralPaneHost: View {
    @Bindable var selection: SettingsView.Selection
    let makeContent: (SettingsView.GeneralSubTab) -> AnyView
    var body: some View {
        VStack(spacing: 0) {
            SettingsSubTabBar(tabs: SettingsView.GeneralSubTab.allCases, selection: $selection.generalTab, title: \.title)
            AppKitPaneDeck(selection: selection.generalTab, makeContent: makeContent).frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

private struct CloudPaneHost: View {
    let settings: AppSettings; @Bindable var selection: SettingsView.Selection
    let openGeneralPreferences: () -> Void; let makeCloudContent: (Bool) -> AnyView
    private var allowedTabs: [SettingsView.CloudProviderTab] { SettingsView.CloudProviderTab.allCases.filter { $0.isAllowed(in: settings.securityProfile) } }
    private var activeTab: SettingsView.CloudProviderTab { allowedTabs.contains(selection.cloudProvider) ? selection.cloudProvider : (allowedTabs.first ?? .zkapi) }

    var body: some View {
        if !settings.securityProfile.allowsAnyCloud {
            PrivateCloudDisabledPane(profile: settings.securityProfile, showGeneral: openGeneralPreferences)
        } else {
            VStack(spacing: 0) {
                SettingsSubTabBar(tabs: allowedTabs, selection: Binding(get: { activeTab }, set: { selection.cloudProvider = $0 }), title: \.title)
                AppKitPaneDeck(selection: activeTab == .wallets, makeContent: makeCloudContent).frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }
}

private struct SettingsSubTabBar<Tab: Hashable & Identifiable>: View {
    let tabs: [Tab]; @Binding var selection: Tab; let title: (Tab) -> String
    var body: some View {
        VStack(spacing: 0) {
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
            .padding(.horizontal, 16).padding(.vertical, 10)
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
