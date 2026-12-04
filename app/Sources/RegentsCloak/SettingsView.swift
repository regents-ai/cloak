import AppKit
import Carbon.HIToolbox
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakDoor
import CloakSupervisor
import OSLog
import SwiftUI

/// The Settings window, where every setting changes (`AppSettings`):
/// General (whether the app opens at login, whether Chat never rewords,
/// whether it shows each reworded message before sending it, whether it
/// saves chats, whether the guest sends cover traffic, how long the model
/// may go unused before it leaves memory, and whether the app checks for
/// updates by itself), NEAR (the NEAR key, Tor, how
/// long a passed check is used again, and the model), Local Llama (the
/// model that answers its chats, and each model's download; listed only
/// while there is a choice) and Advanced (the quick prompt's shortcut, the
/// port on 127.0.0.1 that the door answers on, how Cloak started its
/// parts, this session's log, and Restore Defaults).
struct SettingsView: View {
    /// Sub-tabs inside Settings → General so primary sidebar stays calm (5 tabs).
    enum GeneralSubTab: String, CaseIterable, Identifiable {
        case preferences
        case status
        case advanced
        case feedback

        var id: Self { self }

        var title: String {
            switch self {
            case .preferences: "Preferences"
            case .status: "Status"
            case .advanced: "Advanced"
            case .feedback: "Feedback"
            }
        }
    }

    /// Sub-tabs inside Settings → Local Models.
    enum LocalSubTab: String, CaseIterable, Identifiable {
        case models
        case voiceNotes
        case localAccess
        case projects
        case offlineData

        var id: Self { self }

        var title: String {
            switch self {
            case .models: "Models"
            case .voiceNotes: "Voice Notes"
            case .localAccess: "Local Access"
            case .projects: "Projects"
            case .offlineData: "Offline Data"
            }
        }
    }

    /// Equal peer tabs inside Settings → Private Cloud (4 providers alphabetically, plus Wallets).
    enum CloudProviderTab: String, CaseIterable, Identifiable {
        case boundless
        case near
        case venice
        case zkapi
        case wallets

        var id: Self { self }

        var title: String {
            switch self {
            case .boundless: "Boundless"
            case .near: "NEAR AI"
            case .venice: "Venice"
            case .zkapi: "zkAPI"
            case .wallets: "Wallets"
            }
        }

        var symbol: String {
            switch self {
            case .boundless: "arrow.triangle.branch"
            case .near: "cpu"
            case .venice: "bolt.shield"
            case .zkapi: "theatermasks"
            case .wallets: "wallet.bifold"
            }
        }

        func isAllowed(in profile: SecurityProfile) -> Bool {
            switch self {
            case .boundless, .venice: profile.allowsTokenInference
            case .near: profile.allowsNear
            case .zkapi: profile.allowsZkAPI
            case .wallets: profile.allowsAnyCloud
            }
        }
    }

    /// The pane and sub-tab shown, kept with the window so deep-links land directly on target.
    @MainActor
    @Observable
    final class Selection {
        var pane: Pane? = .general
        var generalTab: GeneralSubTab = .preferences
        var localTab: LocalSubTab = .models
        var cloudProvider: CloudProviderTab = .boundless
        var pendingInspectRequestID: UUID?
    }

    let settings: AppSettings
    let prompt: QuickPrompt
    let supervisor: Supervisor
    let door: Door
    let updates: Updates
    let near: NearMode
    let wallet: Wallet
    let veniceMode: VeniceMode
    let arcMode: ArcMode
    let payer: Payer
    /// The download of the model that rewords, for Connected Apps' Start row.
    let download: ModelDownload
    /// One for each model that answers Local Llama chats, smallest first.
    let downloads: [ModelDownload]
    /// Optional 44 MB uncensored LoRA adapter downloads, keyed by adapter name.
    let adapterDownloads: [String: ModelDownload]
    let openDoor: () -> Void
    let showChat: () -> Void
    let showFunds: () -> Void
    let showTour: () -> Void
    #if DARKBLOOM
    let darkbloom: DarkbloomMode
    #endif
    @Bindable var selection: Selection

    private static func makeWindow(rootView: SettingsView) -> NSWindow {
        let window = ClosingWindow(
            contentRect: .zero, styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered, defer: false)
        window.title = "Settings"
        let content = NSHostingController(rootView: rootView)
        content.sceneBridgingOptions = [.toolbars]
        content.sizingOptions = []
        window.contentViewController = content
        window.contentMinSize = NSSize(width: 780, height: 480)
        window.setContentSize(NSSize(width: 860, height: 560))
        window.setFrameAutosaveName("sh.regents.cloak.window.settings.v3")
        return window
    }

    #if DARKBLOOM
    static func window(
        _ settings: AppSettings, prompt: QuickPrompt, supervisor: Supervisor, door: Door, updates: Updates, near: NearMode,
        wallet: Wallet, veniceMode: VeniceMode, arcMode: ArcMode, payer: Payer,
        download: ModelDownload, downloads: [ModelDownload], adapterDownloads: [String: ModelDownload] = [:],
        darkbloom: DarkbloomMode,
        openDoor: @escaping () -> Void, showChat: @escaping () -> Void, showFunds: @escaping () -> Void, showTour: @escaping () -> Void,
        selection: Selection
    ) -> NSWindow {
        makeWindow(rootView: SettingsView(
            settings: settings, prompt: prompt, supervisor: supervisor, door: door, updates: updates, near: near,
            wallet: wallet, veniceMode: veniceMode, arcMode: arcMode, payer: payer,
            download: download, downloads: downloads, adapterDownloads: adapterDownloads,
            openDoor: openDoor, showChat: showChat, showFunds: showFunds, showTour: showTour, darkbloom: darkbloom, selection: selection))
    }
    #else
    static func window(
        _ settings: AppSettings, prompt: QuickPrompt, supervisor: Supervisor, door: Door, updates: Updates, near: NearMode,
        wallet: Wallet, veniceMode: VeniceMode, arcMode: ArcMode, payer: Payer,
        download: ModelDownload, downloads: [ModelDownload], adapterDownloads: [String: ModelDownload] = [:],
        openDoor: @escaping () -> Void, showChat: @escaping () -> Void, showFunds: @escaping () -> Void, showTour: @escaping () -> Void,
        selection: Selection
    ) -> NSWindow {
        makeWindow(rootView: SettingsView(
            settings: settings, prompt: prompt, supervisor: supervisor, door: door, updates: updates, near: near,
            wallet: wallet, veniceMode: veniceMode, arcMode: arcMode, payer: payer,
            download: download, downloads: downloads, adapterDownloads: adapterDownloads,
            openDoor: openDoor, showChat: showChat, showFunds: showFunds, showTour: showTour, selection: selection))
    }
    #endif

    enum Pane: String, CaseIterable, Identifiable {
        case general, llama, privateCloud, connectedApps
        #if DARKBLOOM
        case serving
        #endif

        var id: Self { self }

        var title: String {
            switch self {
            case .general: "General"
            case .llama: "Local Models"
            case .privateCloud: "Private Cloud"
            case .connectedApps: "Connected Apps"
            #if DARKBLOOM
            case .serving: "Darkbloom Earn"
            #endif
            }
        }

        var pageTitle: String {
            title
        }

        var symbol: String {
            switch self {
            case .general: "gearshape"
            case .llama: "laptopcomputer"
            case .privateCloud: "cloud"
            case .connectedApps: "cable.connector"
            #if DARKBLOOM
            case .serving: "server.rack"
            #endif
            }
        }
    }

    private func openGeneral(_ tab: GeneralSubTab = .preferences) {
        selection.generalTab = tab
        selection.pane = .general
    }

    private var allowedCloudTabs: [CloudProviderTab] {
        CloudProviderTab.allCases.filter { $0.isAllowed(in: settings.securityProfile) }
    }

    private var activeCloudTab: CloudProviderTab {
        if allowedCloudTabs.contains(selection.cloudProvider) {
            return selection.cloudProvider
        }
        return allowedCloudTabs.first ?? .zkapi
    }

    var body: some View {
        // The sidebar's list can be left with nothing chosen.
        let shown = selection.pane ?? .general
        NavigationSplitView {
            List(Pane.allCases, selection: $selection.pane) { row in
                Label(row.title, systemImage: row.symbol)
                    .sidebarHover(selected: row == selection.pane)
            }
            .listStyle(.sidebar)
            .toolbar(removing: .sidebarToggle)
            .toolbar {
                ToolbarItem {
                    Button {
                        showChat()
                    } label: {
                        Label("Back to Chat", systemImage: "square.and.pencil")
                    }
                    .help("Back to Chat")
                }
            }
            .navigationSplitViewColumnWidth(min: 195, ideal: 210, max: 250)
        } detail: {
            Group {
                switch shown {
                case .general:
                    VStack(spacing: 0) {
                        SettingsSubTabBar(
                            tabs: GeneralSubTab.allCases,
                            selection: $selection.generalTab,
                            title: \.title
                        )
                        Group {
                            switch selection.generalTab {
                            case .preferences:
                                GeneralPane(
                                    settings: settings,
                                    prompt: prompt,
                                    updates: updates,
                                    openFirewall: { selection.pane = .connectedApps }
                                )
                            case .status:
                                DetailsView(
                                    supervisor: supervisor,
                                    download: download,
                                    near: near,
                                    door: door,
                                    payer: payer,
                                    settings: settings,
                                    showTour: showTour)
                            case .advanced:
                                AdvancedPane(settings: settings, prompt: prompt, supervisor: supervisor, door: door, updates: updates)
                            case .feedback:
                                FeedbackPane(supervisor: supervisor, near: near)
                            }
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                case .llama:
                    VStack(spacing: 0) {
                        SettingsSubTabBar(
                            tabs: LocalSubTab.allCases,
                            selection: $selection.localTab,
                            title: \.title
                        )
                        Group {
                            switch selection.localTab {
                            case .models:
                                LlamaPane(
                                    settings: settings, downloads: downloads, adapterDownloads: adapterDownloads,
                                    rewording: supervisor.manifest.rewordingModel)
                            case .voiceNotes:
                                VoiceNotesView(
                                    supervisor: supervisor,
                                    downloads: downloads,
                                    openInChat: { draft in
                                        AppDelegate.current?.openLocalChatWithDraft(draft)
                                    }
                                )
                            case .localAccess:
                                LocalAccessPane(settings: settings)
                            case .projects:
                                ProjectsPane(settings: settings)
                            case .offlineData:
                                OfflineDataPane(settings: settings, manager: OfflineDataManager.shared)
                            }
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                case .privateCloud:
                    if !settings.securityProfile.allowsAnyCloud {
                        PrivateCloudDisabledPane(
                            profile: settings.securityProfile,
                            showGeneral: { openGeneral(.preferences) }
                        )
                    } else {
                        VStack(spacing: 0) {
                            SettingsSubTabBar(
                                tabs: allowedCloudTabs,
                                selection: Binding(
                                    get: { activeCloudTab },
                                    set: { selection.cloudProvider = $0 }
                                ),
                                title: \.title
                            )
                            Group {
                                if activeCloudTab == .wallets {
                                    WalletsPane(
                                        wallet: wallet, veniceMode: veniceMode, arcMode: arcMode, payer: payer, settings: settings,
                                        nearMode: near, supervisor: supervisor, download: download,
                                        showFunds: showFunds,
                                        showGeneral: { openGeneral(.preferences) },
                                        showStatus: { openGeneral(.status) },
                                        openCloudProvider: { provider in
                                            selection.cloudProvider = provider
                                            selection.pane = .privateCloud
                                        })
                                } else {
                                    PrivateCloudPane(
                                        selectedProvider: Binding(
                                            get: { activeCloudTab },
                                            set: { selection.cloudProvider = $0 }
                                        ),
                                        settings: settings,
                                        wallet: wallet,
                                        veniceMode: veniceMode,
                                        payer: payer,
                                        nearMode: near,
                                        supervisor: supervisor,
                                        download: download,
                                        showFunds: showFunds,
                                        showGeneral: { openGeneral(.preferences) },
                                        showStatus: { openGeneral(.status) })
                                }
                            }
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                        }
                    }
                case .connectedApps:
                    AgentsView(
                        door: door, supervisor: supervisor, settings: settings, download: download, openDoor: openDoor,
                        showDetails: { openGeneral(.status) }, showDoorSettings: { openGeneral(.advanced) }, showFunds: showFunds,
                        pendingInspectRequestID: $selection.pendingInspectRequestID)
                #if DARKBLOOM
                case .serving:
                    DarkbloomView(mode: darkbloom, settings: settings, embedded: true)
                #endif
                }
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
            .contentMargins(.top, 8, for: .scrollContent)
            .textSelection(.enabled)
            .navigationTitle(shown.pageTitle)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .navigationSplitViewStyle(.balanced)
        .frame(minWidth: 780, minHeight: 480)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// Pinned macOS segmented sub-tab strip placed directly beneath the Settings toolbar.
private struct SettingsSubTabBar<Tab: Hashable & Identifiable>: View {
    let tabs: [Tab]
    @Binding var selection: Tab
    let title: (Tab) -> String

    var body: some View {
        VStack(spacing: 0) {
            Picker("", selection: $selection) {
                ForEach(tabs) { tab in
                    Text(title(tab)).tag(tab)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .padding(.horizontal, 20)
            .padding(.vertical, 10)
            Divider()
        }
    }
}

/// Shown in Settings → Private Cloud when Allowed connections is set to Local Mac only.
private struct PrivateCloudDisabledPane: View {
    let profile: SecurityProfile
    let showGeneral: () -> Void

    var body: some View {
        Form {
            Section {
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: profile.symbol)
                        .font(.title2)
                        .foregroundStyle(.orange)
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Private Cloud is disabled with the '\(profile.title)' security profile")
                            .font(.headline)
                        Text("All cloud inference providers (Boundless, NEAR AI, Venice, and zkAPI) and cloud wallets are disabled with the 'Local Mac only' security profile.")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        Button("Open Allowed Connections…", action: showGeneral)
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                    }
                }
                .padding(.vertical, 4)
            }
        }
    }
}

/// Unified Wallets settings pane focused strictly on balances, self-custodial
/// funding status, encrypted `.cloakvault` backup, and the Arc / Circle USDC bridge.
/// Provider-specific setup (keys, models, Tor toggles) lives on equal footing in
/// Settings → Private Cloud.
private struct WalletsPane: View {
    @Bindable var wallet: Wallet
    let veniceMode: VeniceMode
    let arcMode: ArcMode
    let payer: Payer
    @Bindable var settings: AppSettings
    let nearMode: NearMode
    let supervisor: Supervisor
    let download: ModelDownload
    let showFunds: () -> Void
    let showGeneral: () -> Void
    let showStatus: () -> Void
    let openCloudProvider: (SettingsView.CloudProviderTab) -> Void
    @State private var showingTerms = false
    @State private var showingRecovery = false
    @State private var showingCrossRailBridge = false

    private var boundlessStatus: String {
        if let deposit = wallet.look?.deposit, deposit.gone != true, deposit.left.units > 0 {
            return "\(deposit.left.text) active"
        }
        if let balance = wallet.look?.balance {
            return "\(balance.text) Tempo"
        }
        switch wallet.presence {
        case .held: return "Wallet ready"
        case .absent: return "Not created"
        case .creating: return "Creating…"
        case .looking: return "Checking…"
        case .unreadable: return "Unavailable"
        }
    }

    private var nearStatus: String {
        switch nearMode.hasKey {
        case true: return "API key saved"
        case false: return "Key not saved"
        case nil: return "Checking…"
        }
    }

    private var veniceStatus: String {
        if settings.venicePays == .key {
            if let usd = veniceMode.keyAccount?.usd {
                return "API key · \(usd.formatted(.currency(code: "USD")))"
            }
            return veniceMode.hasKey == true ? "API key saved" : "Key not saved"
        }
        if let usd = veniceMode.credit?.usd, usd > 0 {
            return "\(usd.formatted(.currency(code: "USD"))) credit"
        }
        if let funds = veniceMode.funds {
            return "\(funds.text) Base"
        }
        switch veniceMode.presence {
        case .held: return "Wallet ready"
        case .absent: return "Not created"
        case .creating: return "Creating…"
        case .looking: return "Checking…"
        case .unreadable: return "Unavailable"
        }
    }

    private var zkAPIStatus: String {
        if let balance = payer.withdrawal?.privateBalance, balance > 0 {
            return "\(Ether.text(gwei: balance)) deposit"
        }
        if let funding = payer.funding, let eth = Ether.text(wei: funding.ethBalance) {
            return eth
        }
        return supervisor.phase == .running ? "No active deposit" : "Start Cloak to read"
    }

    var body: some View {
        let running = supervisor.phase == .running
        let tokenReady = !settings.tokenTor || running
        Group {
            if !settings.securityProfile.allowsAnyCloud {
                Form {
                    Section {
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: settings.securityProfile.symbol)
                                .font(.title2)
                                .foregroundStyle(.orange)
                            VStack(alignment: .leading, spacing: 6) {
                                Text("Wallets disabled with the '\(settings.securityProfile.title)' security profile")
                                    .font(.headline)
                                Text("No cloud wallet RPC reads, crypto deposits, or cloud API keys are active with the 'Local Mac only' security profile. Switch Allowed connections to zkAPI only or Cloud allowed in General to unlock wallets.")
                                    .font(.callout)
                                    .foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                                Button("Open Allowed Connections…", action: showGeneral)
                                    .buttonStyle(.borderedProminent)
                                    .controlSize(.small)
                            }
                        }
                        .padding(.vertical, 4)
                    }
                }
            } else if !settings.walletTermsAccepted {
                WalletTermsGateView(settings: settings, embeddedInForm: true)
            } else {
                let unified = UnifiedBalanceBuilder.snapshot(
                    settings: settings,
                    wallet: wallet,
                    veniceMode: veniceMode,
                    arcMode: arcMode,
                    payer: payer,
                    nearMode: nearMode
                )
                Form {
                    UnifiedBalanceCard(
                        summary: unified,
                        primaryActionTitle: "Open Funds",
                        primaryAction: showFunds
                    )

                    Section {
                        BetaWalletNotice(includeZkAPILimit: true)
                        HStack(spacing: 8) {
                            Text("All Cloak wallets stay on this Mac only (never synced to iCloud).")
                                .font(.callout)
                                .foregroundStyle(.secondary)
                            Spacer()
                            if settings.securityProfile == .privateCloud {
                                Button {
                                    showingCrossRailBridge = true
                                } label: {
                                    Label("Bridge to other chains…", systemImage: "arrow.left.arrow.right")
                                }
                                .buttonStyle(.borderedProminent)
                                .controlSize(.small)
                                .tip("Bridge across Arc USDC, Venice Base USDC (gasless), Boundless Tempo USDC.e, and zkAPI Ethereum ETH in 1–5 seconds via Relay.link.")
                            }
                            Button {
                                showingRecovery = true
                            } label: {
                                Label("Encrypted Backup…", systemImage: "lock.shield")
                            }
                            .controlSize(.small)
                            .tip("Export or restore a password-encrypted .cloakvault backup of your self-custodial EVM wallets.")
                            Button("Terms & Privacy") {
                                showingTerms = true
                            }
                            .controlSize(.small)
                            if running || tokenReady {
                                Button {
                                    refreshAll()
                                } label: {
                                    Label("Refresh All", systemImage: "arrow.clockwise")
                                }
                                .controlSize(.small)
                            }
                        }
                    } header: {
                        Text("Backup & Safety")
                    }

                    if !running {
                        Section {
                            StartRow(supervisor: supervisor, download: download, showDetails: showStatus)
                        }
                    }

                    // Equal alphabetical overview of all 4 Private Cloud rails
                    Section {
                        if settings.securityProfile.allowsTokenInference {
                            walletOverviewRow(
                                provider: .boundless,
                                rail: "Tempo USDC.e · MPP pay-per-prompt",
                                status: boundlessStatus
                            )
                        }
                        if settings.securityProfile.allowsNear {
                            walletOverviewRow(
                                provider: .near,
                                rail: "NEAR AI Cloud API key · hardware TEE",
                                status: nearStatus
                            )
                        }
                        if settings.securityProfile.allowsTokenInference {
                            walletOverviewRow(
                                provider: .venice,
                                rail: settings.venicePays == .key ? "Venice API key · zero-retention" : "Base USDC (x402) · zero-retention",
                                status: veniceStatus
                            )
                        }
                        if settings.securityProfile.allowsZkAPI {
                            walletOverviewRow(
                                provider: .zkapi,
                                rail: "Ethereum Mainnet ETH · unlinkable ZK proofs",
                                status: zkAPIStatus
                            )
                        }
                    } header: {
                        Text("Provider Funding & Connections")
                    } footer: {
                        Text("Configure models, Tor routing, and provider details on equal footing in Private Cloud.")
                            .foregroundStyle(.secondary)
                    }

                    // Arc Mainnet (chainID: 5042) & Circle CCTP V2 / Gateway Bridge
                    if settings.securityProfile == .privateCloud {
                        Section {
                            WalletGroupHeader(
                                symbol: "arrow.triangle.2.circlepath.circle",
                                title: "Arc Mainnet · Circle Gateway & CCTP V2",
                                subtitle: "Live Arc (chainID 5042) USDC wallet & instant Circle bridge to Base USDC (public ledger).")
                        }
                        ArcFundsSections(arc: arcMode, veniceAddress: veniceMode.presence.address, settings: settings)
                    }

                    if settings.securityProfile == .anonCloud {
                        Section {
                            HStack(spacing: 8) {
                                Image(systemName: "theatermasks")
                                    .foregroundStyle(.secondary)
                                Text("Boundless, NEAR AI, and Venice are hidden while Allowed connections is set to zkAPI only.")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                Spacer()
                                Button("Change…", action: showGeneral)
                                    .controlSize(.small)
                            }
                        }
                    }
                }
            }
        }
        .sheet(isPresented: $showingTerms) {
            WalletTermsGateView(settings: settings, readOnly: true) {
                showingTerms = false
            }
            .frame(width: 640, height: 580)
        }
        .sheet(isPresented: $showingRecovery) {
            WalletRecoverySheet(wallet: wallet, veniceMode: veniceMode, arcMode: arcMode)
        }
        .sheet(isPresented: $showingCrossRailBridge) {
            CrossRailBridgeSheet(
                supervisor: supervisor,
                settings: settings,
                wallet: wallet,
                veniceMode: veniceMode,
                arcMode: arcMode,
                payer: payer,
                openZkAPITab: {
                    showingCrossRailBridge = false
                    showFunds()
                },
                onClose: { showingCrossRailBridge = false }
            )
        }
        .task(id: "\(settings.walletTermsAccepted)-\(settings.securityProfile.rawValue)-\(running)-\(tokenReady)") {
            guard settings.securityProfile.allowsAnyCloud, settings.walletTermsAccepted else { return }
            if settings.securityProfile.allowsTokenInference {
                await wallet.ensureLoaded()
            }
            if running || tokenReady {
                refreshAll()
            }
        }
        .onReturn {
            guard settings.securityProfile.allowsAnyCloud, settings.walletTermsAccepted else { return }
            if settings.securityProfile.allowsTokenInference {
                Task { await wallet.ensureLoaded() }
            }
            if running || tokenReady {
                refreshAll()
            }
        }
    }

    private func walletOverviewRow(
        provider: SettingsView.CloudProviderTab,
        rail: String,
        status: String
    ) -> some View {
        LabeledContent {
            HStack(spacing: 10) {
                Text(status)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
                Button("Configure…") {
                    openCloudProvider(provider)
                }
                .controlSize(.small)
            }
        } label: {
            HStack(spacing: 8) {
                Image(systemName: provider.symbol)
                    .foregroundStyle(.secondary)
                    .frame(width: 18)
                VStack(alignment: .leading, spacing: 2) {
                    Text(provider.title)
                        .fontWeight(.medium)
                    Text(rail)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
        }
    }

    private func refreshAll() {
        guard settings.securityProfile.allowsAnyCloud, settings.walletTermsAccepted else { return }
        if supervisor.phase == .running && settings.securityProfile.allowsZkAPI {
            payer.follow()
        }
        if settings.securityProfile.allowsTokenInference, !settings.tokenTor || supervisor.phase == .running {
            Task { await veniceMode.refresh() }
            Task { await wallet.refresh() }
        }
        if settings.securityProfile == .privateCloud {
            Task { await arcMode.refresh() }
        }
    }
}

private struct WalletGroupHeader: View {
    let symbol: String
    let title: String
    let subtitle: String

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: symbol)
                .font(.title3)
                .foregroundStyle(.tint)
                .frame(width: 24)
                .padding(.top, 1)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.headline)
                Text(subtitle)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 2)
    }
}

private struct GeneralPane: View {
    @Bindable var settings: AppSettings
    let prompt: QuickPrompt
    let updates: Updates
    let openFirewall: () -> Void
    @State private var login = LoginItem.stage

    var body: some View {
        let profile = settings.securityProfile
        let firewall = settings.firewallLevel
        let customNotes = firewall == .custom ? FirewallLevel.customHighlights(from: settings.firewallSnapshot) : []
        Form {
            Section {
                VStack(alignment: .leading, spacing: 10) {
                    Picker("Allowed connections", selection: $settings.securityProfile) {
                        ForEach(SecurityProfile.allCases) { option in
                            Text(option.shortTitle).tag(option)
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    Text(profile.summary)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(profile.allowedItems, id: \.self) { item in
                            Label(item, systemImage: "checkmark.circle.fill")
                                .font(.caption)
                                .foregroundStyle(.primary)
                                .symbolRenderingMode(.hierarchical)
                                .tint(.green)
                        }
                        ForEach(profile.blockedItems, id: \.self) { item in
                            Label(item, systemImage: profile == .privateCloud ? "info.circle" : "slash.circle")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    .padding(.top, 2)
                }
                .padding(.vertical, 2)
            } header: {
                Text("1. Where AI can run (Allowed connections)")
            }

            Section {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        Picker(
                            "Cloak Firewall",
                            selection: Binding<FirewallPreset?>(
                                get: { firewall.preset },
                                set: { picked in
                                    if let picked {
                                        settings.applyFirewallPreset(picked)
                                    }
                                }
                            )
                        ) {
                            ForEach(FirewallPreset.allCases) { preset in
                                Text(preset.title).tag(Optional(preset))
                            }
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        if firewall == .custom {
                            Text("Custom")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(.orange)
                                .padding(.horizontal, 7)
                                .padding(.vertical, 2)
                                .background(Color.orange.opacity(0.14), in: Capsule())
                            Button("Reset") {
                                settings.applyFirewallPreset(.standard)
                            }
                            .controlSize(.small)
                        }
                    }
                    Text(firewall.summary)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    if let preset = firewall.preset {
                        VStack(alignment: .leading, spacing: 4) {
                            ForEach(preset.bullets, id: \.self) { item in
                                Label(item, systemImage: "checkmark.shield.fill")
                                    .font(.caption)
                                    .foregroundStyle(.primary)
                                    .symbolRenderingMode(.hierarchical)
                                    .tint(.green)
                            }
                        }
                    } else if !customNotes.isEmpty {
                        Label(customNotes.joined(separator: " · "), systemImage: "slider.horizontal.3")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    HStack {
                        Text("Your local files and notes never leave this Mac.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button("Private words, spend cap & rules…", action: openFirewall)
                            .controlSize(.small)
                    }
                }
                .padding(.vertical, 2)
            } header: {
                Text("2. Cloak Firewall")
            }

            Section {
                Row("Launch at login", note: "Opens Cloak ready in the menu bar — local models load on demand, and Tor starts only when you pick a Tor route.") {
                    VStack(alignment: .trailing, spacing: 4) {
                        Switch("Launch at login", isOn: Binding(get: { login.isOn }, set: { login = LoginItem.set($0) }))
                        if let words = login.words {
                            HStack(spacing: 2) {
                                Text(words)
                                    .font(.caption)
                                    .foregroundStyle(login == .needsApproval ? Color.secondary : Color.red)
                                SymbolButton("Open Login Items", symbol: "arrow.up.forward.app", action: LoginItem.openSettings)
                                    .overhanging()
                            }
                        }
                    }
                }
                Row("Save chat history", note: "Off: new chats stay in memory only and disappear when Cloak quits.") {
                    Switch("Save chat history", isOn: $settings.savedChats)
                }
            }
            Section("Local Voice") {
                Row(
                    "Read replies aloud automatically",
                    note: "Reads new answers aloud on this Mac. Dictation and read-aloud work offline."
                ) {
                    Switch("Read replies aloud automatically", isOn: $settings.localVoiceAutoSpeak)
                }
                if let download = LocalVoice.modelDownload {
                    Row(
                        download.model.label,
                        note: "Download this English voice from Hugging Face, then choose to use it for English replies offline."
                    ) {
                        if download.state == .installed {
                            HStack {
                                Switch("Use downloaded voice", isOn: $settings.localUseDownloadedVoice)
                                Button("Download Again") { download.repair() }
                                    .controlSize(.small)
                            }
                        } else if download.isUnderWay {
                            Button("Pause") { download.pause() }
                                .controlSize(.small)
                        } else {
                            let title = download.hasPartials ? "Continue Download" : "Download"
                            Button("\(title) (\(DownloadSection.text(download.total)))") { download.start() }
                                .controlSize(.small)
                                .disabled(download.blocked != nil)
                        }
                    }
                    if download.isUnderWay {
                        ProgressView(value: Double(download.done), total: Double(max(download.total, 1))) {
                            Text(DownloadSection.status(download.state))
                        }
                        .font(.caption)
                    } else if download.state != .installed,
                              let note = download.blocked.map(DownloadSection.text) ?? DownloadSection.note(download) {
                        Text(note).font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
            Section("Quick Bar & Shortcuts") {
                Row(
                    "Floating Quick Bar",
                    note: "Summon Cloak over any app for instant offline answers, voice dictation, and opt-in clipboard actions."
                ) {
                    VStack(alignment: .trailing, spacing: 6) {
                        HStack(spacing: 6) {
                            ShortcutRecorder(shortcut: settings.shortcut, refusal: prompt.refusal, choose: prompt.choose)
                            Button("Open") { prompt.toggle() }
                                .controlSize(.small)
                        }
                        if settings.shortcut == nil {
                            HStack(spacing: 6) {
                                Button("Use ⌥Space") { prompt.choose(.optionSpace) }
                                    .controlSize(.mini)
                                Button("Use ⌘⇧K") { prompt.choose(.commandShiftK) }
                                    .controlSize(.mini)
                            }
                        }
                    }
                }
                Row(
                    "macOS Services & Shortcuts",
                    note: "Right-click selected text in any Mac app → Services for Ask Cloak Privately, Scrub Secrets with Cloak (in-place), or Rewrite Privately. Also exposes Apple Shortcuts actions for Scrub Secrets, Switch Security Profile, Quick Bar, and Unload Models."
                ) {
                    Button("Keyboard Shortcuts…") {
                        if let url = URL(string: "x-apple.systempreferences:com.apple.Keyboard-Settings.extension") {
                            NSWorkspace.shared.open(url)
                        }
                    }
                    .controlSize(.small)
                }
            }
            UpdatesSection(updates: updates)
        }
        // The login item can change in System Settings while the window is
        // away, so it is read again each time the window comes back, and the
        // words of a refused change go.
        .onReturn { login = LoginItem.stage }
    }
}

/// Whether Sparkle checks for updates by itself: its own setting, which it
/// keeps, shown here and changed here.
private struct UpdatesSection: View {
    let updates: Updates
    @State private var checks: Bool

    init(updates: Updates) {
        self.updates = updates
        _checks = State(initialValue: updates.checksAutomatically)
    }

    var body: some View {
        Section("Software Updates") {
            Row("Check automatically", note: "Checks the update server directly from this Mac — never shares chat data.") {
                Switch("Check automatically", isOn: Binding(get: { checks }, set: { updates.checksAutomatically = $0; checks = $0 }))
            }
        }
        // Sparkle's own question about checking can be answered while the
        // window is away, so the setting is read again when it comes back.
        .onReturn { checks = updates.checksAutomatically }
    }
}

/// Opt-in offline context & macOS Personal Data connectors strictly for Local Mode.
/// Nothing configured here is ever sent to NEAR, Venice, Boundless, or Anon V.
private struct LocalAccessPane: View {
    @Bindable var settings: AppSettings
    private let memoryStore = LocalMemoryStore()

    @State private var userMemory = ""
    @State private var notesMemory = ""
    @State private var memoryDirty = false
    @State private var memoryStatus: String?
    @State private var ragStats = LocalFolderRAGStats.empty
    @State private var isReindexingRAG = false
    @State private var calendarStatus = PersonalDataConnectors.calendarStatus()
    @State private var remindersStatus = PersonalDataConnectors.remindersStatus()
    @State private var contactsStatus = PersonalDataConnectors.contactsStatus()

    var body: some View {
        Form {
            Section {
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: "checkmark.shield.fill")
                        .font(.title3)
                        .foregroundStyle(.green)
                    VStack(alignment: .leading, spacing: 3) {
                        Text("Local Mode only — never leaves this Mac")
                            .font(.subheadline.weight(.semibold))
                        Text("Everything enabled below is strictly offline and only included when chatting with a local model. Cloud modes (NEAR, Token Inference, zkAPI Anon Inference) never read this data.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.vertical, 2)
            }

            Section("Offline Context") {
                Row(
                    "Share basic Mac info",
                    note: "Shares local date, time, timezone, Mac model, chip, RAM, macOS version, and available disk space with Local Mode. Never includes serial numbers, usernames, or network addresses."
                ) {
                    Switch("Share basic Mac info", isOn: $settings.localShareMacInfo)
                }

                Row(
                    "Local memory (USER.md & MEMORY.md)",
                    note: "Hermes-compatible local memory stored owner-only on this Mac and excluded from Spotlight and Time Machine. Included only in Local Mode."
                ) {
                    Switch("Local memory", isOn: $settings.localUseMemory)
                }

                if settings.localUseMemory {
                    Row(
                        "Sync with ~/.hermes/memories",
                        note: "Optionally mirrors USER.md and MEMORY.md with ~/.hermes/memories so Hermes Agent and Cloak Local Mode share the same bounded memory."
                    ) {
                        Switch("Sync with ~/.hermes/memories", isOn: $settings.localSyncHermesMemory)
                    }

                    VStack(alignment: .leading, spacing: 10) {
                        VStack(alignment: .leading, spacing: 4) {
                            HStack {
                                Text("USER.md (about you & preferences)")
                                    .font(.caption.weight(.semibold))
                                Spacer()
                                Text("\(userMemory.count) / \(LocalMemoryStore.userLimit)")
                                    .font(.caption.monospacedDigit())
                                    .foregroundStyle(userMemory.count >= LocalMemoryStore.userLimit ? .orange : .secondary)
                            }
                            TextEditor(text: Binding(
                                get: { userMemory },
                                set: {
                                    userMemory = LocalMemoryStore.clamped($0, limit: LocalMemoryStore.userLimit)
                                    memoryDirty = true
                                    memoryStatus = nil
                                }))
                                .font(.system(.caption, design: .monospaced))
                                .frame(minHeight: 74, maxHeight: 110)
                                .padding(4)
                                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
                                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
                        }

                        VStack(alignment: .leading, spacing: 4) {
                            HStack {
                                Text("MEMORY.md (notes, projects & context)")
                                    .font(.caption.weight(.semibold))
                                Spacer()
                                Text("\(notesMemory.count) / \(LocalMemoryStore.memoryLimit)")
                                    .font(.caption.monospacedDigit())
                                    .foregroundStyle(notesMemory.count >= LocalMemoryStore.memoryLimit ? .orange : .secondary)
                            }
                            TextEditor(text: Binding(
                                get: { notesMemory },
                                set: {
                                    notesMemory = LocalMemoryStore.clamped($0, limit: LocalMemoryStore.memoryLimit)
                                    memoryDirty = true
                                    memoryStatus = nil
                                }))
                                .font(.system(.caption, design: .monospaced))
                                .frame(minHeight: 90, maxHeight: 140)
                                .padding(4)
                                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
                                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
                        }

                        HStack(spacing: 8) {
                            Button("Save Memory") { saveMemory() }
                                .buttonStyle(.borderedProminent)
                                .controlSize(.small)
                                .disabled(!memoryDirty)
                            if memoryStore.hasHermesMemories {
                                Button("Import from ~/.hermes") { importHermes() }
                                    .controlSize(.small)
                            }
                            Button("Open Folder") { openMemoryFolder() }
                                .controlSize(.small)
                            Spacer()
                            if let memoryStatus {
                                Text(memoryStatus)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                    .padding(.vertical, 4)
                }
            }

            Section {
                ApprovedFoldersRows(
                    folders: $settings.localApprovedFolders,
                    emptyText: "No folders approved yet. Local Mode and Quick Bar can search indexed read-only Markdown, PDFs, text, and code excerpts inside folders you explicitly approve.")
                HStack {
                    Button("Add Folder…") {
                        pickLocalFolders(
                            title: "Approve Local Folder",
                            message: "Cloak Local Mode indexes read-only text, PDFs, Markdown, and code files locally on this Mac. Never uploaded.",
                            existing: settings.localApprovedFolders
                        ) {
                            settings.localApprovedFolders = $0
                            reindexApprovedFolders()
                        }
                    }
                    Spacer()
                    Text("Always skips dotfiles, .env, and private keys.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                if !settings.localApprovedFolders.isEmpty || ragStats.chunkCount > 0 {
                    HStack(spacing: 8) {
                        if isReindexingRAG {
                            ProgressView()
                                .controlSize(.small)
                            Text("Indexing local folders on this Mac…")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        } else {
                            let sizeText = ByteCountFormatter.string(fromByteCount: ragStats.databaseBytes, countStyle: .file)
                            Text("Local RAG Index: \(ragStats.fileCount) files · \(ragStats.chunkCount) chunks (\(sizeText))")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .monospacedDigit()
                        }
                        Spacer()
                        Button("Re-index Now") {
                            reindexApprovedFolders()
                        }
                        .controlSize(.small)
                        .disabled(isReindexingRAG || settings.localApprovedFolders.isEmpty)
                        if ragStats.chunkCount > 0 {
                            Button("Clear Index") {
                                clearRAGIndex()
                            }
                            .controlSize(.small)
                            .disabled(isReindexingRAG)
                        }
                    }
                }
            } header: {
                Text("Approved Local Folders & RAG Index")
            } footer: {
                Text("Indexed locally with SQLite FTS5 + Apple NaturalLanguage inside Application Support (excluded from Spotlight & Time Machine). Private Cloud Quick Bar queries always scrub secrets locally first.")
            }

            Section {
                connectorRow(
                    title: "Calendar (next 7 days)",
                    note: "Read-only access to upcoming macOS Calendar events for Local Mode. macOS asks for permission only when you switch this on.",
                    status: calendarStatus,
                    privacyPane: "Privacy_Calendars",
                    isOn: permissionBinding(
                        \.localUseCalendar,
                        request: PersonalDataConnectors.requestCalendarAccess,
                        refresh: { calendarStatus = PersonalDataConnectors.calendarStatus() }))

                connectorRow(
                    title: "Reminders (open items)",
                    note: "Read-only access to incomplete macOS Reminders for Local Mode. macOS asks for permission only when you switch this on.",
                    status: remindersStatus,
                    privacyPane: "Privacy_Reminders",
                    isOn: permissionBinding(
                        \.localUseReminders,
                        request: PersonalDataConnectors.requestRemindersAccess,
                        refresh: { remindersStatus = PersonalDataConnectors.remindersStatus() }))

                connectorRow(
                    title: "Contacts (mentioned names only)",
                    note: "Read-only lookup of macOS Contacts only when a name appears in your Local Mode prompt — never loads your full address book.",
                    status: contactsStatus,
                    privacyPane: "Privacy_Contacts",
                    isOn: permissionBinding(
                        \.localUseContacts,
                        request: PersonalDataConnectors.requestContactsAccess,
                        refresh: { contactsStatus = PersonalDataConnectors.contactsStatus() }))
            } header: {
                Text("macOS Personal Data (Opt-in)")
            } footer: {
                Text("You can also attach PDFs, documents, photos (vision Q&A or OCR), audio/video files (local transcription), Markdown, text, or code per message directly from Local Mode's composer bar.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .onAppear {
            loadMemory()
            refreshStatuses()
            refreshRAGStats()
        }
        .onReturn {
            refreshStatuses()
            refreshRAGStats()
        }
        .onChange(of: settings.localApprovedFolders) {
            reindexApprovedFolders()
        }
    }

    @ViewBuilder
    private func connectorRow(
        title: String,
        note: String,
        status: PersonalDataConnectors.AccessStatus,
        privacyPane: String,
        isOn: Binding<Bool>
    ) -> some View {
        Row(title, note: note) {
            VStack(alignment: .trailing, spacing: 4) {
                Switch(title, isOn: isOn)
                if status == .denied || status == .restricted {
                    HStack(spacing: 4) {
                        Text(status.label)
                            .font(.caption)
                            .foregroundStyle(.orange)
                        Button("Open Settings") {
                            if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(privacyPane)") {
                                NSWorkspace.shared.open(url)
                            }
                        }
                        .controlSize(.mini)
                    }
                }
            }
        }
    }

    private func loadMemory() {
        let loaded = memoryStore.load(syncHermes: settings.localSyncHermesMemory)
        userMemory = loaded.user
        notesMemory = loaded.memory
        memoryDirty = false
    }

    private func saveMemory() {
        do {
            try memoryStore.save(
                LocalMemoryStore.Contents(user: userMemory, memory: notesMemory),
                syncHermes: settings.localSyncHermesMemory)
            memoryDirty = false
            memoryStatus = settings.localSyncHermesMemory ? "Saved & synced" : "Saved"
        } catch {
            memoryStatus = "Couldn't save"
        }
    }

    private func importHermes() {
        do {
            if let imported = try memoryStore.importFromHermes() {
                userMemory = imported.user
                notesMemory = imported.memory
                memoryDirty = false
                memoryStatus = "Imported from ~/.hermes"
            } else {
                memoryStatus = "No Hermes files found"
            }
        } catch {
            memoryStatus = "Import failed"
        }
    }

    private func openMemoryFolder() {
        try? FileManager.default.createDirectory(at: memoryStore.folder, withIntermediateDirectories: true)
        NSWorkspace.shared.open(memoryStore.folder)
    }

    private func refreshRAGStats() {
        Task {
            let stats = await Task.detached(priority: .utility) {
                LocalFolderRAGIndex.shared.stats()
            }.value
            ragStats = stats
        }
    }

    private func reindexApprovedFolders() {
        let folders = settings.localApprovedFolders
        guard !isReindexingRAG else { return }
        isReindexingRAG = true
        Task {
            let updated = await Task.detached(priority: .utility) {
                LocalFolderRAGIndex.shared.index(folders: folders)
            }.value
            ragStats = updated
            isReindexingRAG = false
        }
    }

    private func clearRAGIndex() {
        Task {
            await Task.detached(priority: .utility) {
                LocalFolderRAGIndex.shared.clear()
            }.value
            ragStats = .empty
        }
    }

    private func permissionBinding(
        _ keyPath: ReferenceWritableKeyPath<AppSettings, Bool>,
        request: @escaping @Sendable () async -> Bool,
        refresh: @escaping @MainActor () -> Void
    ) -> Binding<Bool> {
        let appSettings = settings
        return Binding(
            get: { MainActor.assumeIsolated { appSettings[keyPath: keyPath] } },
            set: { enable in
                MainActor.assumeIsolated {
                    guard enable else {
                        appSettings[keyPath: keyPath] = false
                        return
                    }
                    Task { @MainActor in
                        let granted = await request()
                        refresh()
                        appSettings[keyPath: keyPath] = granted
                    }
                }
            })
    }

    private func refreshStatuses() {
        calendarStatus = PersonalDataConnectors.calendarStatus()
        remindersStatus = PersonalDataConnectors.remindersStatus()
        contactsStatus = PersonalDataConnectors.contactsStatus()
        if calendarStatus != .authorized && settings.localUseCalendar { settings.localUseCalendar = false }
        if remindersStatus != .authorized && settings.localUseReminders { settings.localUseReminders = false }
        if contactsStatus != .authorized && settings.localUseContacts { settings.localUseContacts = false }
    }
}

private struct ApprovedFoldersRows: View {
    @Binding var folders: [String]
    let emptyText: String

    var body: some View {
        if folders.isEmpty {
            Text(emptyText)
                .font(.caption)
                .foregroundStyle(.secondary)
        } else {
            ForEach(folders, id: \.self) { path in
                HStack(spacing: 8) {
                    Image(systemName: "folder")
                        .foregroundStyle(.secondary)
                    Text(abbreviateHomePath(path))
                        .font(.callout)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer()
                    Button("Remove", role: .destructive) {
                        folders.removeAll { $0 == path }
                    }
                    .controlSize(.small)
                }
            }
        }
    }
}

@MainActor
private func pickLocalFolders(
    title: String,
    message: String,
    existing: [String],
    onUpdate: @escaping ([String]) -> Void
) {
    let panel = NSOpenPanel()
    panel.title = title
    panel.message = message
    panel.canChooseFiles = false
    panel.canChooseDirectories = true
    panel.allowsMultipleSelection = true
    let apply: (NSApplication.ModalResponse) -> Void = { response in
        guard response == .OK else { return }
        var updated = existing
        for url in panel.urls {
            let path = url.standardizedFileURL.path
            if !updated.contains(path) {
                updated.append(path)
            }
        }
        onUpdate(updated)
    }
    if let window = NSApp.keyWindow {
        panel.beginSheetModal(for: window, completionHandler: apply)
    } else {
        panel.begin(completionHandler: apply)
    }
}

private func abbreviateHomePath(_ path: String) -> String {
    let home = FileManager.default.homeDirectoryForCurrentUser.path
    return path.hasPrefix(home) ? "~" + path.dropFirst(home.count) : path
}

/// Saved Project Profiles (free and unlocked during beta): keeps each client or
/// codebase isolated across approved Local folders, Privacy Shield private terms,
/// preferred route, and Connected Apps model override.
private struct ProjectsPane: View {
    @Bindable var settings: AppSettings
    @State private var editingProfile: ProjectProfile?
    @State private var creatingNew = false
    @State private var deletingProfile: ProjectProfile?

    var body: some View {
        Form {
            Section {
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: "folder.badge.gearshape")
                        .font(.title3)
                        .foregroundStyle(.tint)
                    VStack(alignment: .leading, spacing: 3) {
                        Text("Saved Project Profiles")
                            .font(.subheadline.weight(.semibold))
                        Text("Keep each client or repository cleanly separated. Switching a project swaps approved Local folders, Privacy Shield terms, and preferred route across Chat and Connected Apps.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.vertical, 2)
            }

            Section {
                Button {
                    settings.activateProjectProfile(nil)
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: settings.activeProjectProfileID == nil ? "largecircle.fill.circle" : "circle")
                            .foregroundStyle(settings.activeProjectProfileID == nil ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Default (No Project)")
                                .fontWeight(settings.activeProjectProfileID == nil ? .semibold : .regular)
                            Text("Uses your global Local Access folders and Connected Apps Privacy Shield terms.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                    }
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)

                ForEach(settings.projectProfiles) { profile in
                    let active = settings.activeProjectProfileID == profile.id
                    HStack(spacing: 8) {
                        Button {
                            settings.activateProjectProfile(profile.id)
                        } label: {
                            HStack(spacing: 8) {
                                Image(systemName: active ? "largecircle.fill.circle" : "circle")
                                    .foregroundStyle(active ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(profile.name)
                                        .fontWeight(active ? .semibold : .regular)
                                    let summary = profile.summaryParts.isEmpty
                                        ? "No custom folders or shielded terms yet"
                                        : profile.summaryParts.joined(separator: " · ")
                                    Text(summary)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                Spacer()
                            }
                            .contentShape(.rect)
                        }
                        .buttonStyle(.plain)

                        Button("Edit") {
                            editingProfile = profile
                        }
                        .controlSize(.small)

                        Button(role: .destructive) {
                            deletingProfile = profile
                        } label: {
                            Image(systemName: "trash")
                                .foregroundStyle(.red)
                        }
                        .buttonStyle(.borderless)
                        .tip("Delete \(profile.name)")
                    }
                }
            } header: {
                HStack {
                    Text("Profiles")
                    Spacer()
                    SymbolButton("New Project", symbol: "plus") {
                        creatingNew = true
                    }
                }
            } footer: {
                Text("Project folders and notes stay strictly local to this Mac (Local Mode only). Private Terms are merged into CloakDoor's in-memory Privacy Shield whenever a project is active.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .sheet(isPresented: $creatingNew) {
            ProjectProfileEditorSheet(profile: nil) { saved in
                settings.saveProjectProfile(saved)
                settings.activateProjectProfile(saved.id)
            }
        }
        .sheet(item: $editingProfile) { profile in
            ProjectProfileEditorSheet(profile: profile) { saved in
                settings.saveProjectProfile(saved)
            }
        }
        .confirmationDialog(
            "Delete project “\(deletingProfile?.name ?? "")”?",
            isPresented: Binding(get: { deletingProfile != nil }, set: { if !$0 { deletingProfile = nil } }),
            presenting: deletingProfile
        ) { target in
            Button("Delete Project", role: .destructive) {
                settings.deleteProjectProfile(target.id)
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("Removes this saved profile from Cloak. None of your files or chats are deleted.")
        }
    }
}

private struct ProjectProfileEditorSheet: View {
    let existing: ProjectProfile?
    let onSave: (ProjectProfile) -> Void
    @Environment(\.dismiss) private var dismiss

    @State private var name: String
    @State private var route: ProjectProfile.RoutePreference
    @State private var doorModelOverride: String
    @State private var privateTerms: String
    @State private var approvedFolders: [String]
    @State private var localNotes: String

    init(profile: ProjectProfile?, onSave: @escaping (ProjectProfile) -> Void) {
        self.existing = profile
        self.onSave = onSave
        _name = State(initialValue: profile?.name ?? "")
        _route = State(initialValue: profile?.route ?? .keepCurrent)
        _doorModelOverride = State(initialValue: profile?.doorModelOverride ?? "")
        _privateTerms = State(initialValue: profile?.privateTerms ?? "")
        _approvedFolders = State(initialValue: profile?.approvedFolders ?? [])
        _localNotes = State(initialValue: profile?.localNotes ?? "")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(existing == nil ? "New Project Profile" : "Edit Project Profile")
                .font(.headline)
                .padding(.horizontal, 20)
                .padding(.vertical, 16)
            Divider()
            Form {
                Section("Basics") {
                    TextField("Project name", text: $name, prompt: Text("e.g. Acme Client Audit"))
                    SettingsMenuRow("Preferred route", value: route.title, selection: $route) {
                        ForEach(ProjectProfile.RoutePreference.allCases) { option in
                            Text(option.title).tag(option)
                        }
                    }
                    TextField("Connected Apps model override", text: $doorModelOverride, prompt: Text("Auto (optional)"))
                        .font(.callout.monospaced())
                }
                Section {
                    TextField(
                        "Private terms",
                        text: $privateTerms,
                        prompt: Text("e.g. Acme Corp, cedar-relay, alice.eth"),
                        axis: .vertical
                    )
                    .lineLimit(2...4)
                } header: {
                    Text("Privacy Shield Terms (Connected Apps)")
                } footer: {
                    Text("Comma- or newline-separated names, companies, or repo slugs masked with reversible aliases whenever this project is active.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Section {
                    ApprovedFoldersRows(
                        folders: $approvedFolders,
                        emptyText: "No project folders selected yet.")
                    Button("Add Folder…") {
                        pickLocalFolders(
                            title: "Add Project Folder",
                            message: "Read-only folder scoped strictly to this project in Local Mode.",
                            existing: approvedFolders
                        ) { approvedFolders = $0 }
                    }
                } header: {
                    Text("Approved Local Folders (Local Mode Only)")
                }
                Section {
                    TextEditor(text: Binding(
                        get: { localNotes },
                        set: { localNotes = ProjectProfile.clampedNotes($0) }))
                        .font(.system(.caption, design: .monospaced))
                        .frame(minHeight: 72, maxHeight: 110)
                        .padding(4)
                        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
                } header: {
                    HStack {
                        Text("Local Project Notes (Local Mode Only)")
                        Spacer()
                        Text("\(localNotes.count) / \(ProjectProfile.localNotesLimit)")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                }
            }
            .formStyle(.grouped)
            Divider()
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button(existing == nil ? "Create Project" : "Save") {
                    let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !trimmed.isEmpty else { return }
                    let saved = ProjectProfile(
                        id: existing?.id ?? UUID(),
                        name: trimmed,
                        approvedFolders: approvedFolders,
                        privateTerms: privateTerms,
                        route: route,
                        doorModelOverride: doorModelOverride,
                        localNotes: localNotes,
                        createdAt: existing?.createdAt ?? .now,
                        updatedAt: .now)
                    onSave(saved)
                    dismiss()
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 14)
        }
        .frame(width: 520, height: 560)
    }
}

/// Dedicated Feedback pane listing every official channel for bug reports,
/// feature requests, and questions.
private struct FeedbackPane: View {
    let supervisor: Supervisor
    let near: NearMode
    @State private var showingDiagnostics = false
    @State private var recentCrash: DiagnosticReport.CrashInfo?

    /// The release, which `build.sh` writes into the app.
    private static let release = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "0.5.4"
    private static let email = "build@regents.sh"
    private static let emailURL = URL(string: "mailto:build@regents.sh?subject=Cloak%20\(release)%20Feedback")!
    private static let patchbayURL = URL(string: "https://regents.sh/patchbay/cloak")!
    private static let xURL = URL(string: "https://x.com/regents_sh")!
    private static let githubURL = URL(string: "https://github.com/regents-ai/cloak")!

    private static let agentPrompt = """
        Post my feedback about the Regents Cloak Mac app, version \(release), on Patchbay at https://regents.sh/patchbay/cloak. \
        Ask me what I was doing, what happened and what I expected, and post exactly that. \
        Leave out keys, passwords, wallet addresses and what my chats said.
        """

    var body: some View {
        Form {
            Section {
                Text("Have a bug report, question, or feature idea for Cloak \(Self.release)? Reach us through any of the options below:")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }

            Section("Crash & Bug Diagnostics") {
                LabeledContent {
                    Button("Create Report…") { showingDiagnostics = true }
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text("Redacted Diagnostic Report")
                            if recentCrash != nil {
                                Text("Crash found")
                                    .font(.caption2.weight(.medium))
                                    .foregroundStyle(.orange)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 1)
                                    .background(Color.orange.opacity(0.14), in: Capsule())
                            }
                        }
                        Text("Zero telemetry — inspect and copy redacted local logs & macOS crash trace before sharing.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
            }

            Section("Support & Feedback") {
                LabeledContent {
                    HStack(spacing: 6) {
                        CopyButton("Copy Agent Prompt", side: 26, text: Self.agentPrompt)
                        Button("Open Patchbay…") { NSWorkspace.shared.open(Self.patchbayURL) }
                            .buttonStyle(.borderedProminent)
                    }
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Patchbay (Primary)")
                        Text("regents.sh/patchbay/cloak")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }

                LabeledContent {
                    HStack(spacing: 6) {
                        CopyButton("Copy Email", side: 26, text: Self.email)
                        Button("Email…") { NSWorkspace.shared.open(Self.emailURL) }
                    }
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Email")
                        Text(Self.email)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }

                LabeledContent {
                    Button("Open…") { NSWorkspace.shared.open(Self.xURL) }
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("X")
                        Text("x.com/regents_sh")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }

                LabeledContent {
                    Button("Open…") { NSWorkspace.shared.open(Self.githubURL) }
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("GitHub")
                        Text("github.com/regents-ai/cloak")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
            }

            Section {
                Text("Posts on Patchbay, X, and GitHub are public. Please leave out API keys, recovery phrases, wallet addresses, and private chat transcripts.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .sheet(isPresented: $showingDiagnostics) {
            DiagnosticReportSheet(
                supervisor: supervisor,
                negotiatedCryptoSummary: near.negotiatedCryptoSummary
            )
        }
        .task {
            recentCrash = await Task.detached(priority: .utility) {
                DiagnosticReport.latestCrash()
            }.value
        }
    }
}

/// Curated open-source & public-domain offline datasets on this Mac or an
/// external drive, with progressive Minimum → Maximum sliders that remember
/// each downloaded level so users can start small and download more later.
private struct OfflineDataPane: View {
    @Bindable var settings: AppSettings
    @Bindable var manager: OfflineDataManager

    private static let pmcRegistryURL = URL(string: "https://registry.opendata.aws/ncbi-pmc/")!
    private static let pmcSyncCommand = "aws s3 ls s3://pmc-oa-opendata/ --no-sign-request"

    var body: some View {
        Form {
            ForEach(OfflineDataset.all) { dataset in
                OfflineDatasetSection(dataset: dataset, settings: settings, manager: manager)
            }

            Section {
                LabeledContent {
                    HStack(spacing: 6) {
                        CopyButton("Copy AWS CLI Command", side: 26, text: Self.pmcSyncCommand)
                        Button {
                            NSWorkspace.shared.open(Self.pmcRegistryURL)
                        } label: {
                            Label("Open", systemImage: "arrow.up.right.square")
                        }
                        .controlSize(.small)
                    }
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("PubMed Central Open Access")
                        Text("Millions of peer-reviewed full-text biomedical & clinical articles in plain text and XML via anonymous AWS S3 download (~8M articles, selective per-PMCID sync).")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
            } footer: {
                Text("Downloads connect directly to each dataset's public host — never through Tor and never tied to an account. Stored locally in Application Support and excluded from Time Machine.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .onAppear { manager.refreshFromDisk() }
        .onReturn { manager.refreshFromDisk() }
    }
}

private struct OfflineDatasetSection: View {
    let dataset: OfflineDataset
    @Bindable var settings: AppSettings
    @Bindable var manager: OfflineDataManager
    @State private var confirmingRemove = false

    private var selected: Int {
        manager.selectedLevel[dataset.id] ?? dataset.minLevel
    }

    private var downloaded: Int {
        manager.downloadedLevel[dataset.id] ?? 0
    }

    private var hasAnyDownloaded: Bool {
        downloaded > 0 || !(manager.installedFiles[dataset.id]?.isEmpty ?? true)
    }

    private var active: OfflineDataManager.ProgressState? {
        manager.activeDownloads[dataset.id]
    }

    private var missingCount: Int {
        manager.missingFiles(for: dataset, upTo: selected).count
    }

    private var missingBytes: Int64 {
        manager.missingBytes(for: dataset, upTo: selected)
    }

    private var totalAtSelected: Int64 {
        dataset.totalBytes(upTo: selected)
    }

    private var folderPath: String {
        manager.folder(for: dataset.id).standardizedFileURL.path
    }

    private var isApprovedForLocalMode: Bool {
        settings.localApprovedFolders.contains(folderPath)
    }

    var body: some View {
        let tier = dataset.tier(for: selected)
        Section {
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .top, spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(dataset.name)
                                .font(.body.weight(.medium))
                            if downloaded > 0 {
                                let dlTier = dataset.tier(for: downloaded)
                                Text("Saved · \(dlTier.label) (\(OfflineDataset.formatBytes(dataset.totalBytes(upTo: downloaded))))")
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(.green)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(Color.green.opacity(0.14), in: Capsule())
                            }
                        }
                        Text(dataset.subtitle)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 8)
                    Button {
                        NSWorkspace.shared.open(dataset.websiteURL)
                    } label: {
                        Label(dataset.sourceLabel, systemImage: "arrow.up.right.square")
                    }
                    .controlSize(.small)
                }

                // Minimum -> Maximum progressive scale slider (shown for multi-tier datasets)
                if dataset.hasScaleSlider {
                    VStack(alignment: .leading, spacing: 4) {
                        HStack {
                            Text("Scale: \(tier.label)")
                                .font(.caption.weight(.semibold))
                            Spacer()
                            Text("Total \(OfflineDataset.formatBytes(totalAtSelected))")
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(.secondary)
                        }
                        Slider(
                            value: Binding(
                                get: { Double(selected) },
                                set: { manager.setSelectedLevel(Int($0.rounded()), for: dataset) }),
                            in: Double(dataset.minLevel)...Double(dataset.maxLevel),
                            step: 1
                        )
                        .labelsHidden()
                        .disabled(active != nil)
                        HStack {
                            Text("Min (\(OfflineDataset.formatBytes(dataset.totalBytes(upTo: dataset.minLevel))))")
                            Spacer()
                            Text(tier.summary)
                                .lineLimit(1)
                                .truncationMode(.tail)
                            Spacer()
                            Text("Max (\(OfflineDataset.formatBytes(dataset.totalBytes(upTo: dataset.maxLevel))))")
                        }
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                    }
                }

                if let active {
                    VStack(alignment: .leading, spacing: 4) {
                        ProgressView(value: active.fraction)
                        HStack {
                            Text("Downloading \(active.currentFileName) (\(active.completedFiles + 1)/\(active.totalFiles))…")
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer()
                            Text("\(OfflineDataset.formatBytes(active.completedBytes)) / \(OfflineDataset.formatBytes(active.totalBytes))")
                                .monospacedDigit()
                        }
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    }
                }

                if let error = manager.errors[dataset.id] {
                    Label(error, systemImage: "exclamationmark.triangle.fill")
                        .font(.caption)
                        .foregroundStyle(.orange)
                }

                HStack(spacing: 8) {
                    if active != nil {
                        Button("Cancel") { manager.cancel(dataset.id) }
                            .controlSize(.small)
                    } else if missingCount > 0 {
                        let sizeText = OfflineDataset.formatBytes(missingBytes)
                        let label = downloaded > 0 ? "Download More (+\(sizeText))" : "Download (\(sizeText))"
                        Button {
                            manager.download(dataset, upTo: selected)
                        } label: {
                            Label(label, systemImage: "arrow.down.circle.fill")
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                    } else if downloaded > 0 {
                        Label(
                            dataset.hasScaleSlider && selected < downloaded
                                ? "Included in \(dataset.tier(for: downloaded).label)"
                                : "Downloaded",
                            systemImage: "checkmark.circle.fill"
                        )
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.green)
                    }

                    if hasAnyDownloaded {
                        Button("Open Folder") { manager.revealFolder(for: dataset.id) }
                            .controlSize(.small)
                        if dataset.searchableInLocalMode {
                            Button(isApprovedForLocalMode ? "Linked to Local Mode" : "Use in Local Mode") {
                                if isApprovedForLocalMode {
                                    settings.localApprovedFolders.removeAll { $0 == folderPath }
                                } else {
                                    var updated = settings.localApprovedFolders
                                    updated.append(folderPath)
                                    settings.localApprovedFolders = updated
                                }
                            }
                            .controlSize(.small)
                        }
                        Spacer(minLength: 0)
                        Button(role: .destructive) {
                            confirmingRemove = true
                        } label: {
                            Image(systemName: "trash")
                                .foregroundStyle(.red)
                        }
                        .buttonStyle(.borderless)
                        .controlSize(.small)
                        .accessibilityLabel("Delete \(dataset.name)")
                        .tip("Delete downloaded \(dataset.name) files from this Mac.")
                    }
                }
            }
            .padding(.vertical, 4)
        }
        .confirmationDialog("Delete \(dataset.name) files?", isPresented: $confirmingRemove) {
            Button("Delete Files", role: .destructive) {
                settings.localApprovedFolders.removeAll { $0 == folderPath }
                manager.remove(dataset)
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Deletes downloaded \(dataset.name) files from this Mac. You can download them again anytime.")
        }
    }
}

/// Unified Private Cloud pane placing all four private cloud inference partners
/// (Boundless, NEAR AI, Venice, zkAPI) on equal footing under a single segmented
/// switcher — zero implied favoritism in the Settings sidebar while preserving
/// every provider's native controls (models, Tor routing, keys/wallets, and
/// NEAR's TEE attestation & Trace Commons).
private struct PrivateCloudPane: View {
    @Binding var selectedProvider: SettingsView.CloudProviderTab
    @Bindable var settings: AppSettings
    @Bindable var wallet: Wallet
    let veniceMode: VeniceMode
    let payer: Payer
    let nearMode: NearMode
    let supervisor: Supervisor
    let download: ModelDownload
    let showFunds: () -> Void
    let showGeneral: () -> Void
    let showStatus: () -> Void
    @State private var confirmingDisableTraces = false
    @State private var showProviderAdvanced = false

    private var allowedProviders: [SettingsView.CloudProviderTab] {
        SettingsView.CloudProviderTab.allCases.filter { $0.isAllowed(in: settings.securityProfile) }
    }

    private var activeProvider: SettingsView.CloudProviderTab {
        if allowedProviders.contains(selectedProvider) {
            return selectedProvider
        }
        return allowedProviders.first ?? .zkapi
    }

    var body: some View {
        let running = supervisor.phase == .running
        let tokenReady = !settings.tokenTor || running
        let traces = nearMode.traces

        Group {
            if !settings.securityProfile.allowsAnyCloud {
                PrivateCloudDisabledPane(profile: settings.securityProfile, showGeneral: showGeneral)
            } else {
                ScrollViewReader { proxy in
                    Form {
                        if settings.securityProfile == .anonCloud {
                            Section {
                                HStack(spacing: 8) {
                                    Image(systemName: "theatermasks")
                                        .foregroundStyle(.secondary)
                                    Text("Only zkAPI and Wallets are enabled with the 'zkAPI only' security profile.")
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                    Spacer()
                                    Button("Change…", action: showGeneral)
                                        .controlSize(.small)
                                }
                            }
                        }

                        switch activeProvider {
                        case .wallets:
                            EmptyView()
                        case .boundless:
                            PrivateCloudBrandHeader(spec: .boundless, showFunds: showFunds)
                            if !settings.walletTermsAccepted {
                                Section {
                                    walletTermsPrompt
                                }
                            } else {
                                if !tokenReady {
                                    Section {
                                        StartRow(supervisor: supervisor, download: download, showDetails: showStatus)
                                    }
                                }
                                WalletSections(wallet: wallet, running: tokenReady)
                                Section {
                                    DisclosureGroup(
                                        "Advanced transport (\(settings.tokenTor ? "Tor" : "Direct HTTPS") · \(settings.firewallLevel.title) Firewall)",
                                        isExpanded: $showProviderAdvanced
                                    ) {
                                        tokenTorToggle
                                    }
                                }
                            }

                        case .near:
                            PrivateCloudBrandHeader(spec: .near, showFunds: showFunds)
                            Section {
                                Row("Key", note: "Your API key from cloud.near.ai, kept in macOS Keychain. NEAR ties requests to your account.") {
                                    KeyRow(mode: nearMode)
                                }
                            } footer: {
                                if nearMode.hasKey != true {
                                    Text("Get a free or paid API key at [cloud.near.ai](https://cloud.near.ai).")
                                }
                            }
                            Section {
                                Row("Share traces", note: "Export selected NEAR AI Gateway chats to Cloak's local Traces folder for handoff to NEAR AI Gateway.") {
                                    Switch(
                                        "Share traces",
                                        isOn: Binding(
                                            get: { settings.nearShareTraces },
                                            set: { on in
                                                if on {
                                                    traces.setEnabled(true)
                                                } else if traces.exportedCount > 0 {
                                                    confirmingDisableTraces = true
                                                } else {
                                                    traces.setEnabled(false)
                                                }
                                            }
                                        )
                                    )
                                }
                                if settings.nearShareTraces {
                                    LabeledContent("Traces folder") {
                                        HStack(spacing: 4) {
                                            Text(traces.exportedCount == 0 ? "Empty" : "\(traces.exportedCount) exported")
                                                .foregroundStyle(.secondary)
                                            SymbolButton("Copy Path", symbol: "doc.on.doc") { traces.copyFolderPath() }
                                                .overhanging()
                                            SymbolButton("Show in Finder", symbol: "folder") { traces.revealInFinder() }
                                                .overhanging()
                                        }
                                    }
                                }
                            } footer: {
                                Text("Cloak keeps chats end-to-end encrypted and uploads nothing itself. Add the folder as Exported traces in [NEAR AI Gateway](https://gateway.near.ai) ([Trace Commons](https://github.com/TraceCommons/trace-commons)).")
                            }
                            Section {
                                HStack(spacing: 6) {
                                    SettingsMenuRow(
                                        "Model",
                                        value: nearMode.selectedModel.name,
                                        selection: $settings.nearModel,
                                        note: "Confidential TEE models on NEAR's hardware-attested GPU fleet. Incognito third-party models are excluded."
                                    ) {
                                        ForEach(nearMode.standardModels) { model in
                                            Text(model.name).tag(model.id)
                                        }
                                        if !nearMode.redTeamModels.isEmpty {
                                            Divider()
                                            ForEach(nearMode.redTeamModels) { model in
                                                Text(model.name).tag(model.id)
                                            }
                                        }
                                    }

                                    if nearMode.loadingModels {
                                        ProgressView()
                                            .controlSize(.small)
                                    } else {
                                        Button {
                                            Task { await nearMode.refreshModels(force: true) }
                                        } label: {
                                            Label("Refresh", systemImage: "arrow.clockwise")
                                        }
                                        .buttonStyle(.borderless)
                                        .controlSize(.small)
                                        .accessibilityLabel("Refresh NEAR models")
                                        .disabled(nearMode.route == nil)
                                    }
                                }
                                if !nearMode.selectedModel.compactSummary.isEmpty {
                                    LabeledContent("Details") {
                                        Text(nearMode.selectedModel.compactSummary)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                    }
                                }
                                if let err = nearMode.modelsError {
                                    Text(err)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                SettingsDisclosureButton(
                                    title: "Advanced transport & verification (\(settings.nearTor ? "Tor" : "Direct"))",
                                    isExpanded: $showProviderAdvanced
                                )
                                if showProviderAdvanced {
                                    Row("Route through Tor", note: "Hides your IP from NEAR and Intel via Tor (~30s hardware check).") {
                                        Switch("Route through Tor", isOn: $settings.nearTor)
                                    }
                                    Row(
                                        "Encryption",
                                        note: "Cloak encrypts your whole request on this Mac, including your messages and request settings. Only the protected NEAR model servers holding the verified key can open it. NEAR encrypts the whole reply, and Cloak checks and opens it on this Mac."
                                    ) {
                                        Text(Near.encryptionLabel)
                                            .foregroundStyle(.secondary)
                                    }
                                }
                            } footer: {
                                Text("Hardware attestation verifies the enclave server and its Ed25519 signing/encryption key, not model weights. Powered by [NEAR AI Cloud](https://cloud.near.ai) · [NEAR AI Gateway](https://gateway.near.ai) · [Trace Commons](https://github.com/TraceCommons/trace-commons) · [Dstack TEE](https://github.com/Dstack-TEE/dstack).")
                            }

                        case .venice:
                            PrivateCloudBrandHeader(spec: .venice, showFunds: showFunds)
                            if !settings.walletTermsAccepted {
                                Section {
                                    walletTermsPrompt
                                }
                            } else {
                                if !tokenReady {
                                    Section {
                                        StartRow(supervisor: supervisor, download: download, showDetails: showStatus)
                                    }
                                }
                                VeniceFundsSections(venice: veniceMode, settings: settings, running: tokenReady)
                                Section {
                                    DisclosureGroup(
                                        "Advanced transport (\(settings.tokenTor ? "Tor" : "Direct HTTPS") · \(settings.firewallLevel.title) Firewall)",
                                        isExpanded: $showProviderAdvanced
                                    ) {
                                        tokenTorToggle
                                    }
                                }
                            }

                        case .zkapi:
                            PrivateCloudBrandHeader(spec: .zkapi, showFunds: showFunds)
                            if !settings.walletTermsAccepted {
                                Section {
                                    walletTermsPrompt
                                }
                            } else {
                                if !running {
                                    Section {
                                        StartRow(supervisor: supervisor, download: download, showDetails: showStatus)
                                    }
                                }
                                VWallet(payer: payer, settings: settings, running: running)
                            }
                        }
                    }
                    .onChange(of: payer.review) { _, review in
                        guard activeProvider == .zkapi, review != nil else { return }
                        DispatchQueue.main.async {
                            withAnimation(.easeOut(duration: 0.2)) {
                                proxy.scrollTo("v-review-actions", anchor: .bottom)
                            }
                        }
                    }
                    .onChange(of: payer.stop) { _, stop in
                        guard activeProvider == .zkapi, stop != nil else { return }
                        DispatchQueue.main.async {
                            withAnimation(.easeOut(duration: 0.2)) {
                                proxy.scrollTo("v-stop-banner", anchor: .center)
                            }
                        }
                    }
                }
            }
        }
        .onAppear {
            if !allowedProviders.contains(selectedProvider), let first = allowedProviders.first {
                selectedProvider = first
            }
            refreshActiveProvider()
        }
        .onChange(of: selectedProvider) { _, _ in
            showProviderAdvanced = false
            refreshActiveProvider()
        }
        .onChange(of: settings.securityProfile) { _, _ in
            if !allowedProviders.contains(selectedProvider), let first = allowedProviders.first {
                selectedProvider = first
            }
        }
        .task(id: "\(activeProvider.rawValue)-\(settings.walletTermsAccepted)-\(running)-\(tokenReady)") {
            refreshActiveProvider()
        }
        .alert("Remove \(traces.exportedCount) exported \(traces.exportedCount == 1 ? "trace" : "traces")?", isPresented: $confirmingDisableTraces) {
            Button("Remove Traces", role: .destructive) { traces.setEnabled(false, deleteFiles: true) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("The copies in Cloak's Traces folder are deleted. Traces NEAR AI Gateway already submitted stay with Trace Commons until you withdraw them there.")
        }
    }

    private var tokenTorToggle: some View {
        Toggle(isOn: $settings.tokenTor) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Route through Tor")
                Text(
                    settings.tokenTor
                        ? "Hides your IP from Boundless and Venice (slower, requires Cloak running)."
                        : "Direct HTTPS — faster, no Tor/VM needed (provider sees your IP)."
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }
        }
    }

    private var walletTermsPrompt: some View {
        HStack(spacing: 10) {
            Image(systemName: "doc.text")
                .foregroundStyle(.secondary)
            Text("Review and accept the Beta Wallet Terms in Funds or Wallets to use wallet-funded inference.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            Button("Review Terms…", action: showFunds)
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
        }
        .padding(.vertical, 2)
    }

    private func refreshActiveProvider() {
        guard settings.securityProfile.allowsAnyCloud else { return }
        let running = supervisor.phase == .running
        let tokenReady = !settings.tokenTor || running
        switch activeProvider {
        case .wallets:
            break
        case .boundless:
            guard settings.walletTermsAccepted else { return }
            Task {
                await wallet.ensureLoaded()
                if tokenReady { await wallet.refresh() }
            }
        case .near:
            nearMode.traces.refresh()
            Task { await nearMode.refreshModels() }
        case .venice:
            guard settings.walletTermsAccepted else { return }
            if tokenReady {
                Task { await veniceMode.refresh() }
            }
        case .zkapi:
            guard settings.walletTermsAccepted, running else { return }
            payer.follow()
        }
    }
}

/// The NEAR key's control: Saved, with Replace and Remove, which asks
/// first, while a key is kept; the field and Save while none is, or over
/// the one kept after Replace, with Cancel back to Saved. Each press's stop
/// shows here, with its way on: a read's has Try Again; a save's keeps what
/// was typed, so Save tries again; a remove's keeps the key shown as saved,
/// so Remove tries again.
private struct KeyRow: View {
    let mode: NearMode
    @State private var stage = Stage.reading
    @State private var key = ""
    @State private var confirmingRemove = false

    /// The row's own stage. Whether a key is kept is the keychain's last
    /// answer (`NearMode.hasKey`), which any read, the Wallet's included,
    /// keeps; each read's stop stays with whoever asked.
    enum Stage: Equatable {
        /// Asking whether a key is kept, as the row appears and at Try Again.
        case reading
        /// The keychain didn't say.
        case unread
        /// As the keychain answered: Saved, or the field to add a key.
        case shown
        /// The field over the key kept, after Replace.
        case replacing
        case saving
        /// The keychain didn't keep what was typed, which stays in the field.
        case notSaved
        case removing
        /// The keychain didn't remove the key, which is still kept.
        case notRemoved
    }

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            switch stage {
            case .reading:
                ProgressView()
                    .controlSize(.small)
                    .accessibilityLabel("Checking")
            case .unread:
                HStack(spacing: 2) {
                    Text("Couldn't check")
                        .foregroundStyle(.secondary)
                    SymbolButton("Try Again", symbol: "arrow.clockwise") { Task { await read() } }
                        .overhanging()
                }
            case .shown where mode.hasKey == true, .removing, .notRemoved:
                saved
            case .shown, .replacing, .saving, .notSaved:
                field
            }
            if let stop {
                Text(stop)
                    .font(.caption)
                    .foregroundStyle(.red)
            }
        }
        .task { await read() }
        // The words about a save go once what was typed changes.
        .onChange(of: key) {
            if stage == .notSaved { stage = mode.hasKey == true ? .replacing : .shown }
        }
        .alert("Remove key?", isPresented: $confirmingRemove) {
            Button("Remove", role: .destructive, action: remove)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("NEAR AI Gateway chats can't send until you save a key again.")
        }
    }

    private var saved: some View {
        HStack(spacing: 2) {
            Text("Saved")
                .foregroundStyle(.secondary)
            if stage == .removing {
                ProgressView()
                    .controlSize(.small)
                    .accessibilityLabel("Removing")
            } else {
                SymbolButton("Replace", symbol: "pencil") { stage = .replacing }
                    .overhanging()
                SymbolButton("Remove", symbol: "trash") { confirmingRemove = true }
                    .overhanging()
            }
        }
    }

    private var field: some View {
        HStack(spacing: 6) {
            SecureField("NEAR key", text: $key, prompt: Text("NEAR key"))
                .labelsHidden()
                .accessibilityLabel("NEAR API key")
                .frame(width: 220)
                .onSubmit(save)
                .disabled(stage == .saving)
            if stage == .saving {
                ProgressView()
                    .controlSize(.small)
                    .accessibilityLabel("Saving")
            } else {
                if mode.hasKey == true {
                    Button("Cancel") {
                        key = ""
                        stage = .shown
                    }
                }
                Button("Save", action: save)
                    .disabled(key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
    }

    private var stop: String? {
        switch stage {
        case .notSaved: "Couldn't save the key."
        case .notRemoved: "Couldn't remove the key."
        case .reading, .unread, .shown, .replacing, .saving, .removing: nil
        }
    }

    private func read() async {
        stage = .reading
        do {
            try await mode.find()
            stage = .shown
        } catch {
            stage = .unread
        }
    }

    /// Keeps the key typed; the field empties once it is kept.
    private func save() {
        let typed = key.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !typed.isEmpty else { return }
        stage = .saving
        Task {
            do {
                try await mode.save(typed)
                key = ""
                stage = .shown
            } catch {
                stage = .notSaved
            }
        }
    }

    private func remove() {
        stage = .removing
        Task {
            do {
                try await mode.remove()
                stage = .shown
            } catch {
                stage = .notRemoved
            }
        }
    }
}

/// The model that answers Local Llama chats (`AppSettings.answerModel`,
/// decision 21 in docs/plan.md), one row for each model that can, smallest
/// first, each with its own download. Rewording always uses the model that
/// rewords, whichever is chosen. A model this Mac can't run is dimmed and
/// can be neither chosen nor downloaded; any model but the one that rewords
/// can be removed, once asked.
private struct LlamaPane: View {
    @Bindable var settings: AppSettings
    let downloads: [ModelDownload]
    let adapterDownloads: [String: ModelDownload]
    let rewording: Manifest.Model
    @State private var discovered: [DiscoveredLocalModel] = []
    @State private var scanningServers = false
    @State private var showMoreModels = false

    /// Sorts Cloak's built-in models by hardware fit, then tested catalog recommendation status.
    private static func ranked(_ models: [ModelDownload]) -> [ModelDownload] {
        models.sorted { lhs, rhs in
            if lhs.fits != rhs.fits { return lhs.fits && !rhs.fits }
            let lRec = LocalModelCatalog.builtInRecord(for: lhs.model.name)
            let rRec = LocalModelCatalog.builtInRecord(for: rhs.model.name)
            let lRank: Int = switch lRec?.status {
            case .verifiedDefault: 0
            case .verifiedAlternative: 1
            case .evaluationCandidate: 2
            case .experimentalEngine: 3
            case nil: 4
            }
            let rRank: Int = switch rRec?.status {
            case .verifiedDefault: 0
            case .verifiedAlternative: 1
            case .evaluationCandidate: 2
            case .experimentalEngine: 3
            case nil: 4
            }
            if lRank != rRank { return lRank < rRank }
            let roleOrder: (LocalModelRole?) -> Int = { role in
                switch role {
                case .everyday: 0
                case .fastSmall: 1
                case .codingTools: 2
                case .specialist: 3
                case nil: 4
                }
            }
            let lRole = roleOrder(lRec?.role)
            let rRole = roleOrder(rRec?.role)
            if lRole != rRole { return lRole < rRole }
            let lHighlight = lRec?.highlightBadge != nil
            let rHighlight = rRec?.highlightBadge != nil
            if lHighlight != rHighlight { return lHighlight && !rHighlight }
            return lhs.model.memory < rhs.model.memory
        }
    }

    var body: some View {
        let hardware = MacHardwareProfile.current
        let chipTier: LocalChipTier = switch hardware.tier {
        case .base: .base
        case .pro: .pro
        case .max: .max
        case .ultra: .ultra
        }
        let guidance = hardware.localModelGuidance
        let chatDownloads = Self.ranked(downloads.filter { !$0.rewords })
        let rewriterDownload = downloads.first(where: \.rewords)
        let bestDownload = chatDownloads.first(where: { $0.fits && $0.model.name == guidance.recommendedBuiltInID })
            ?? chatDownloads.first(where: { $0.fits && $0.model.engine == .vmlx })
            ?? chatDownloads.first(where: \.fits)
        let externalSelection = settings.externalLocalSelection
        let chosenBuiltIn = settings.answerModel.flatMap { id in chatDownloads.contains { $0.model.name == id } ? id : nil } ?? bestDownload?.model.name
        let chosenDownload = chatDownloads.first { $0.model.name == chosenBuiltIn } ?? bestDownload
        let best = bestDownload?.model.name
        let hosts = downloads.flatMap(\.hosts).reduce(into: [String]()) { if !$0.contains($1) { $0.append($1) } }
        let bullets = [
            "Downloads fetch verified weights straight from \(hosts.joined(separator: " and ")), which sees this Mac's IP address.",
            "Download size, working memory (weights + KV cache + runtime buffers), and tested Cloak context are listed separately.",
            "Inkling 2 Mini JANGH2 measured on M4 Max 48 GB: 74.1 tok/s lean (5.6 GB RSS; ~10.3 GB peak autoregressive, ~12.9 GB peak with DSpark MTP on ≥24 GB).",
            "Prompt rewriting always uses \(rewording.label) separately from your Local chat model.",
        ]
        Form {
            Section {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 6) {
                        Image(systemName: "cpu")
                            .foregroundStyle(.tint)
                        Text("Recommended for This Mac")
                            .font(.subheadline.weight(.semibold))
                        Spacer()
                        Text(hardware.summaryBadge)
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(Color.primary.opacity(0.06), in: Capsule())
                    }
                    Text(
                        LocalModelCatalog.hardwareGuidance(
                            memoryGiB: hardware.memoryGiB,
                            chipTier: chipTier,
                            chipGeneration: hardware.generation
                        )
                    )
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.vertical, 2)

                ForEach([LocalModelRole.everyday, .fastSmall, .codingTools]) { role in
                    if let rec = LocalModelCatalog.recommended(
                        for: role,
                        memoryGiB: hardware.memoryGiB,
                        chipTier: chipTier,
                        chipGeneration: hardware.generation
                    ) {
                        let matchingDownload = rec.builtInModelName.flatMap { name in
                            chatDownloads.first(where: { $0.model.name == name })
                        }
                        let isSelected = externalSelection == nil && matchingDownload?.model.name == chosenBuiltIn
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: role.symbol)
                                .foregroundStyle(.tint)
                                .frame(width: 16)
                                .padding(.top, 2)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text(role.title)
                                        .font(.callout.weight(.semibold))
                                    Text("· \(rec.name)")
                                        .font(.callout)
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                    if let highlight = rec.highlightBadge {
                                        Text(highlight)
                                            .font(.caption2.weight(.semibold))
                                            .foregroundStyle(.tint)
                                            .padding(.horizontal, 6)
                                            .padding(.vertical, 1)
                                            .background(.tint.opacity(0.14), in: Capsule())
                                            .fixedSize()
                                    } else {
                                        Text(rec.status.badge)
                                            .font(.caption2.weight(.medium))
                                            .foregroundStyle(rec.status == .verifiedDefault ? .green : .secondary)
                                            .padding(.horizontal, 6)
                                            .padding(.vertical, 1)
                                            .background(
                                                (rec.status == .verifiedDefault ? Color.green : Color.primary).opacity(0.10),
                                                in: Capsule())
                                    }
                                }
                                Text(rec.resourceSummary)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .monospacedDigit()
                                if !rec.capabilities.badges.isEmpty {
                                    HStack(spacing: 4) {
                                        ForEach(rec.capabilities.badges, id: \.self) { pill in
                                            Text(pill)
                                                .font(.caption2)
                                                .foregroundStyle(.secondary)
                                                .padding(.horizontal, 5)
                                                .padding(.vertical, 1)
                                                .background(Color.primary.opacity(0.05), in: Capsule())
                                        }
                                    }
                                    .padding(.top, 1)
                                }
                            }
                            Spacer(minLength: 6)
                            if let matchingDownload, matchingDownload.fits {
                                if isSelected {
                                    Text("Active")
                                        .font(.caption.weight(.medium))
                                        .foregroundStyle(.green)
                                } else {
                                    Button("Use") {
                                        settings.selectExternalLocal(nil)
                                        settings.answerModel = matchingDownload.model.name
                                    }
                                    .controlSize(.small)
                                }
                            } else if let url = rec.repositoryURL {
                                Link(destination: url) {
                                    Image(systemName: "arrow.up.right.square")
                                }
                                .help("View \(rec.repo) on Hugging Face")
                            }
                        }
                        .padding(.vertical, 1)
                    }
                }
            } header: {
                Text("Choose by Task")
            } footer: {
                Text("Capability badges (Photos, Coding tools) only appear when the complete Cloak engine path is verified end-to-end.")
            }

            if hardware.isM5OrNewer || hardware.canRunInkling2Small {
                Section {
                    ForEach(MacHardwareProfile.verifiedInkling2SmallQuants) { quant in
                        let fits = hardware.memoryGiB >= quant.minRAMGiB
                        let isTopPick = guidance.recommendedSmallQuant?.id == quant.id
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: fits ? "checkmark.circle.fill" : "exclamationmark.circle")
                                .foregroundStyle(fits ? .green : .secondary)
                                .padding(.top, 2)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text(quant.title)
                                        .fontWeight(isTopPick ? .semibold : .regular)
                                    if fits && isTopPick {
                                        Text("Best for \(hardware.brandString)")
                                            .font(.caption2.weight(.medium))
                                            .foregroundStyle(.green)
                                            .padding(.horizontal, 6)
                                            .padding(.vertical, 1)
                                            .background(Color.green.opacity(0.14), in: Capsule())
                                    } else if !fits {
                                        Text("Needs ≥\(quant.minRAMGiB) GB RAM")
                                            .font(.caption2.weight(.medium))
                                            .foregroundStyle(.orange)
                                            .padding(.horizontal, 6)
                                            .padding(.vertical, 1)
                                            .background(Color.orange.opacity(0.12), in: Capsule())
                                    }
                                }
                                Text("\(quant.engine) · \(String(format: "%.1f", quant.sizeGB)) GB · \(quant.highlight)")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            Spacer(minLength: 6)
                            Link(destination: quant.url) {
                                Image(systemName: "arrow.up.right.square")
                            }
                            .help("Open \(quant.repo) on Hugging Face")
                        }
                        .opacity(fits ? 1.0 : 0.78)
                    }
                } header: {
                    Text("Inkling 2 Small (594B MoE · M5 / High-Memory Macs)")
                } footer: {
                    Text("Inkling 2 Small activates 17B/594B parameters (384 experts). On 192 GB–512 GB Macs (e.g. M5 Ultra / high-RAM Mac Studio), serve a quant above via oMLX, mlx-serve, or llama-server on 127.0.0.1 and pick it under Models on Local Servers below. On 16–128 GB M5 / M5 Max Macs, use Inkling 2 Mini below.")
                }
            }

            Section {
                if let ext = externalSelection,
                    !discovered.contains(where: { $0.baseURL == ext.baseURL && $0.modelID == ext.modelID })
                {
                    HStack(spacing: 8) {
                        Image(systemName: "largecircle.fill.circle")
                            .foregroundStyle(.tint)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(ext.displayName)
                                .fontWeight(.medium)
                            Text("\(ext.serverName) · \(ext.baseURL.absoluteString) (not currently running)")
                                .font(.caption)
                                .foregroundStyle(.orange)
                        }
                        Spacer()
                    }
                }
                if scanningServers && discovered.isEmpty {
                    HStack(spacing: 8) {
                        ProgressView()
                            .controlSize(.small)
                        Text("Scanning 127.0.0.1 for Splash, TensorFold, LM Studio, mlx-serve, Ollama & Darkbloom…")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                    }
                } else if discovered.isEmpty {
                    Text("No running local servers detected on 127.0.0.1 (checked Splash :8000, TensorFold :8080, mlx-serve :11234, LM Studio :1234, Ollama :11434, and Darkbloom Local).")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                } else {
                    ForEach(discovered) { model in
                        let selected = externalSelection?.baseURL == model.baseURL && externalSelection?.modelID == model.modelID
                        let caps = LocalModelCatalog.externalCapabilities(server: model.server, modelID: model.modelID)
                        Button {
                            settings.selectExternalLocal(model)
                        } label: {
                            HStack(spacing: 8) {
                                Image(systemName: selected ? "largecircle.fill.circle" : "circle")
                                    .foregroundStyle(selected ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(model.displayName)
                                        .fontWeight(selected ? .semibold : .regular)
                                    HStack(spacing: 5) {
                                        Text("\(model.server.rawValue) · \(model.baseURL.absoluteString)")
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                        ForEach(caps.badges, id: \.self) { pill in
                                            Text(pill)
                                                .font(.caption2.weight(.medium))
                                                .foregroundStyle(pill == "Photos" ? Color.accentColor : .secondary)
                                                .padding(.horizontal, 5)
                                                .padding(.vertical, 1)
                                                .background(
                                                    (pill == "Photos" ? Color.accentColor : Color.primary).opacity(0.08),
                                                    in: Capsule())
                                        }
                                    }
                                }
                                Spacer()
                                Text(model.server.rawValue)
                                    .font(.caption2.weight(.medium))
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(Color.primary.opacity(0.06), in: Capsule())
                            }
                            .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                    }
                }
            } header: {
                HStack {
                    Text("Models on Local Servers")
                    Spacer()
                    if externalSelection != nil {
                        Button("Use Built-in") {
                            settings.selectExternalLocal(nil)
                        }
                        .buttonStyle(.borderless)
                        .font(.caption)
                    }
                    Button {
                        scanLocalServers()
                    } label: {
                        Label("Refresh", systemImage: "arrow.clockwise")
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("Refresh local server models")
                    .disabled(scanningServers)
                    .tip("Scan loopback ports (127.0.0.1) for running local servers.")
                }
            } footer: {
                Text("\(LocalModelCatalog.externalServerBoundaryNote) Choose a running server’s model for Local chat.")
            }

            Section {
                ForEach(chatDownloads, id: \.model.name) { download in
                    ModelRow(
                        download: download,
                        chosen: externalSelection == nil && download.model.name == chosenBuiltIn,
                        best: download.model.name == best,
                        selectable: true
                    ) {
                        settings.selectExternalLocal(nil)
                        settings.answerModel = download.model.name
                    }
                }
            } header: {
                HStack(spacing: 2) {
                    Text("Built-in Model Downloads")
                    InfoButton("About Model", hint: bullets.joined(separator: " ")) {
                        BulletNote("Local Models", bullets: bullets)
                    }
                }
            } footer: {
                Text("Engines: [vmlx-swift](https://github.com/osaurus-ai/vmlx-swift) (pinned 52fdb628 · RAM-only KV cache) · [nanoattention](https://github.com/justrach/nanoattention) (v0.3.4 · Zig + Metal · DFlash 2) · [llama.cpp](https://github.com/ggml-org/llama.cpp) (GGUF & prompt rewriter).")
            }

            Section {
                LabeledContent("Thinking Depth") {
                    Picker("Thinking Depth", selection: $settings.localReasoningEffort) {
                        ForEach(LocalReasoningEffort.allCases) { effort in
                            Text(effort.title).tag(effort)
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .fixedSize()
                }
            } header: {
                Text("Reasoning Effort")
            } footer: {
                Text(settings.localReasoningEffort.detail)
            }

            Section {
                let catalogExtras = LocalModelCatalog.records.filter { $0.builtInModelName == nil }
                Button {
                    withAnimation(.easeInOut(duration: 0.18)) {
                        showMoreModels.toggle()
                    }
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: showMoreModels ? "chevron.down" : "chevron.right")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .frame(width: 12)
                        Text("More models & Evaluation Catalog…")
                            .foregroundStyle(.primary)
                        Spacer()
                        Text("\(catalogExtras.count) models")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                if showMoreModels {
                    ForEach(catalogExtras) { rec in
                        let fits = rec.fits(memoryGiB: hardware.memoryGiB)
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: rec.role.symbol)
                                .foregroundStyle(fits ? .secondary : .tertiary)
                                .frame(width: 16)
                                .padding(.top, 2)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text(rec.name)
                                        .font(.callout.weight(.medium))
                                    Text(rec.status.badge)
                                        .font(.caption2.weight(.medium))
                                        .foregroundStyle(rec.status == .experimentalEngine ? .orange : .secondary)
                                        .padding(.horizontal, 5)
                                        .padding(.vertical, 1)
                                        .background(
                                            (rec.status == .experimentalEngine ? Color.orange : Color.primary).opacity(0.10),
                                            in: Capsule())
                                    if !fits {
                                        Text("Needs ≥\(rec.minMacRAMGiB) GB")
                                            .font(.caption2)
                                            .foregroundStyle(.orange)
                                    } else if let bwNote = rec.bandwidthNote(chipTier: chipTier) {
                                        Text(bwNote)
                                            .font(.caption2)
                                            .foregroundStyle(.secondary)
                                    }
                                }
                                Text("\(rec.role.title) · \(rec.resourceSummary) · \(rec.engine)")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .monospacedDigit()
                                Text(rec.evidence)
                                    .font(.caption)
                                    .foregroundStyle(.tertiary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            Spacer(minLength: 6)
                            if let url = rec.repositoryURL {
                                Link(destination: url) {
                                    Image(systemName: "arrow.up.right.square")
                                }
                                .help("View \(rec.repo) on Hugging Face")
                            }
                        }
                        .opacity(fits ? 1.0 : 0.78)
                        .padding(.vertical, 3)
                    }
                }
            } header: {
                Text("Evaluation & Experimental Track")
            } footer: {
                Text("Candidates are evaluated on this hardware (task completion, latency, peak RAM, loop rate, and cancellation) before promotion into the Built-in list.")
            }

            if externalSelection == nil,
                let adapter = chosenDownload?.model.unfilteredLora,
                let adapterDownload = adapterDownloads[adapter.name]
            {
                UnfilteredAdapterSection(settings: settings, adapter: adapter, download: adapterDownload)
            }
            if let rewriterDownload {
                Section {
                    ModelRow(download: rewriterDownload, chosen: false, best: false, selectable: false) {}
                } header: {
                    Text("Prompt Rewriter")
                } footer: {
                    Text("Used automatically to rewrite prompts locally before sending over Tor (Token Inference, zkAPI Anon Inference, Connected Apps, and Agent tasks). Not selectable for Local chat.")
                }
            }
        }
        // The files and the free space are read again, so the words about
        // space and Download's state follow them: as the pane shows, as its
        // window comes back, and as any model's download changes stage,
        // since a download that ends, stops or is removed changes the space
        // the others have. Download reads them again at its press.
        .onAppear {
            refresh()
            scanLocalServers()
        }
        .onReturn {
            refresh()
            scanLocalServers()
        }
        .onChange(of: downloads.map(\.state), refresh)
    }

    private func refresh() {
        downloads.forEach { $0.refresh() }
        adapterDownloads.values.forEach { $0.refresh() }
    }

    private func scanLocalServers() {
        guard !scanningServers else { return }
        scanningServers = true
        Task {
            let found = await LocalServerDiscovery.discover()
            discovered = found
            scanningServers = false
        }
    }
}

/// Optional 44 MB AtomicChat uncensored LoRA adapter toggle for Inkling 2 Mini.
/// Toggling it on automatically starts downloading the pinned 44 MB GGUF LoRA
/// if not already installed; toggling it off immediately restores the standard
/// model without re-downloading weights.
private struct UnfilteredAdapterSection: View {
    @Bindable var settings: AppSettings
    let adapter: Manifest.Model.Adapter
    let download: ModelDownload

    var body: some View {
        let size = DownloadSection.text(download.total)
        let repoURL = adapter.repositoryURL ?? URL(string: "https://huggingface.co/AtomicChat/Inkling-2-Mini-Uncensored-GGUF")!
        Section {
            Toggle(
                "Unfiltered (Uncensored)",
                isOn: Binding(
                    get: { settings.unfilteredLocal },
                    set: { enabled in
                        settings.unfilteredLocal = enabled
                        if enabled, download.state != .installed, !download.isUnderWay {
                            download.start()
                        }
                    })
            )
            if settings.unfilteredLocal && download.state != .installed {
                HStack(spacing: 8) {
                    if download.isUnderWay {
                        ProgressView(value: Double(download.done), total: Double(max(download.total, 1)))
                            .controlSize(.small)
                        Text("\(DownloadSection.status(download.state)) \(DownloadSection.text(download.done)) of \(size)")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                        Spacer()
                        Button("Pause") { download.pause() }
                            .controlSize(.small)
                    } else {
                        Text(DownloadSection.note(download) ?? "Adapter download required (\(size)).")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button(download.done > 0 ? "Continue" : "Download") { download.start() }
                            .controlSize(.small)
                            .disabled(download.blocked != nil)
                    }
                }
            }
        } header: {
            Text("Behavior")
        } footer: {
            Text(
                "Optional \(size) uncensored LoRA from [HuggingFace](\(repoURL.absoluteString)). Removes refusals (~1.5% lower benchmark accuracy)."
            )
        }
    }
}

/// One model in Local Llama: its radio mark, which chooses it, its name,
/// "Best for this Mac" under the name of the last one that fits, why its
/// download stopped, its download size, and its download's symbols:
/// Download or Continue; while under way, what it waits for when it isn't
/// fetching (the network, or its next try), its progress and Pause; and
/// Remove.
private struct ModelRow: View {
    let download: ModelDownload
    let chosen: Bool
    let best: Bool
    var selectable = true
    let choose: () -> Void
    @State private var removing = false

    var body: some View {
        let label = download.model.label
        let size = DownloadSection.text(download.total)
        let unfit = "Needs more memory than this Mac has."
        LabeledContent {
            HStack(spacing: 2) {
                Text(size)
                    .monospacedDigit()
                    .foregroundStyle(download.fits ? .secondary : .tertiary)
                    .padding(.trailing, 4)
                if let repoURL = download.model.repositoryURL {
                    SymbolButton("Open on HuggingFace", symbol: "arrow.up.right.square") {
                        NSWorkspace.shared.open(repoURL)
                    }
                    .overhanging()
                }
                if download.isUnderWay {
                    let status = DownloadSection.status(download.state)
                    let progress = "\(status), \(DownloadSection.text(download.done)) of \(size)"
                    if let waiting {
                        Image(systemName: waiting)
                            .foregroundStyle(.secondary)
                            .tip(status)
                            .accessibilityHidden(true)
                    }
                    ProgressView(value: Double(download.done), total: Double(max(download.total, 1)))
                        .progressViewStyle(.circular)
                        .controlSize(.small)
                        .frame(width: 28, height: 28)
                        .overhanging()
                        .tip(progress)
                        .accessibilityLabel("Download")
                        .accessibilityValue(progress)
                    SymbolButton("Pause", symbol: "pause.circle") { download.pause() }
                        .overhanging()
                } else if download.state == .installed {
                    Image(systemName: "checkmark.circle.fill")
                        .foregroundStyle(.green)
                        .tip("Installed")
                        .accessibilityLabel("Installed")
                        .padding(.horizontal, 4)
                } else {
                    SymbolButton(download.done > 0 ? "Continue" : "Download", symbol: "arrow.down.circle") { download.start() }
                        .disabled(download.blocked != nil)
                        .overhanging()
                }
                if !download.rewords, download.isUnderWay || download.done > 0 {
                    SymbolButton("Remove", symbol: "trash") { removing = true }
                        .overhanging()
                }
            }
        } label: {
            if selectable {
                Button(action: choose) {
                    HStack(spacing: 8) {
                        Image(systemName: chosen ? "largecircle.fill.circle" : "circle")
                            .foregroundStyle(chosen ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                            .accessibilityHidden(true)
                        rowText(label)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .disabled(!download.fits)
                .accessibilityAddTraits(chosen ? .isSelected : [])
                .accessibilityHint(download.fits ? "" : unfit)
            } else {
                rowText(label)
            }
        }
        .tip(download.fits ? "" : unfit)
        .alert("Remove \(label)?", isPresented: $removing) {
            Button("Remove", role: .destructive) { download.remove() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Its files are deleted from this Mac. You can download it again.")
        }
    }

    private func rowText(_ label: String) -> some View {
        let record = LocalModelCatalog.builtInRecord(for: download.model.name)
        return VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 6) {
                Text(label)
                if let highlight = record?.highlightBadge {
                    Label(highlight, systemImage: "star.fill")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.tint)
                        .lineLimit(1)
                        .fixedSize()
                        .padding(.horizontal, 6)
                        .padding(.vertical, 1.5)
                        .background(.tint.opacity(0.14), in: Capsule())
                }
                if let record {
                    InfoButton(
                        record.name,
                        note: "\(record.engine) · \(record.license) · rev \(record.revision.prefix(8))\n\n\(record.evidence)"
                    )
                }
            }
            if let subtitle {
                Text(subtitle)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
            }
            if let record, !record.capabilities.badges.isEmpty || !download.fits {
                HStack(spacing: 4) {
                    if !download.fits {
                        Text("Needs ≥\(record.minMacRAMGiB) GB RAM")
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(.orange)
                            .lineLimit(1)
                            .fixedSize()
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1.5)
                            .background(Color.orange.opacity(0.12), in: Capsule())
                    }
                    ForEach(record.capabilities.badges, id: \.self) { pill in
                        Text(pill)
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .fixedSize()
                            .padding(.horizontal, 5)
                            .padding(.vertical, 1.5)
                            .background(Color.primary.opacity(0.06), in: Capsule())
                    }
                }
                .padding(.top, 1)
            }
            if let problem {
                Text(problem)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var subtitle: String? {
        if !selectable && download.rewords {
            return "Local prompt rewriter · GGUF"
        }
        if let record = LocalModelCatalog.builtInRecord(for: download.model.name) {
            let prefix = best ? "Recommended for this Mac · " : "\(record.role.title) · "
            return prefix + record.resourceSummary
        }
        var parts: [String] = []
        if download.model.engine == .vmlx { parts.append("MLX · RAM-only KV cache") }
        if download.model.engine == .nano { parts.append("Zig + Metal · DFlash 2 · KV cache") }
        if best { parts.append("Best for this Mac") }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    /// The symbol for a download under way that isn't fetching: one waiting
    /// for the network, or one waiting for its next try after a failed one.
    private var waiting: String? {
        switch download.state {
        case .waitingForNetwork: "wifi.slash"
        case .retrying: "exclamationmark.arrow.circlepath"
        case .downloading, .installed, .stopped: nil
        }
    }

    /// Why the download stopped, or why it can't start for want of space.
    private var problem: String? {
        guard !download.isUnderWay else { return nil }
        if let block = download.blocked, case .disk = block { return DownloadSection.text(block) }
        return DownloadSection.note(download)
    }
}

/// The shortcut, or Record Shortcut. Pressed, it records: it takes the
/// keyboard, and the next keys typed into it are the shortcut. Escape, a
/// second press or the keyboard going elsewhere stops it with nothing
/// changed. Keys without Command, Option or Control are refused, with the
/// words why, and so is a shortcut macOS won't take, with words that say
/// what is still the shortcut (`QuickPrompt.refusal`).
private struct ShortcutRecorder: View {
    let shortcut: Shortcut?
    let refusal: String?
    let choose: (Shortcut?) -> Void
    @State private var stage = Stage.idle

    enum Stage: Equatable {
        case idle
        /// Taking the keys typed into the recorder; `refused` once one came
        /// without Command, Option or Control.
        case recording(refused: Bool)
    }

    var body: some View {
        let recording = stage != .idle
        VStack(alignment: .trailing, spacing: 4) {
            HStack(spacing: 6) {
                RecorderButton.Field(
                    title: recording ? "Press Keys…" : shortcut?.title ?? "Record Shortcut",
                    hint: recording ? "Stops recording" : "Records a new shortcut",
                    recording: recording,
                    press: { stage = recording ? .idle : .recording(refused: false) },
                    end: { stage = .idle },
                    take: take
                )
                .fixedSize()
                if shortcut != nil, !recording {
                    Button("Clear Shortcut", systemImage: "xmark.circle.fill") { choose(nil) }
                        .labelStyle(.iconOnly)
                        .buttonStyle(.borderless)
                        .foregroundStyle(.secondary)
                        .hover(Circle(), outset: 4)
                        .tip("Clear Shortcut")
                }
            }
            if let words = stage == .recording(refused: true) ? "Hold ⌘, ⌥ or ⌃ with the key." : refusal {
                Text(words)
                    .font(.caption)
                    .foregroundStyle(.red)
            }
        }
        .onDisappear { stage = .idle }
    }

    private func take(_ event: NSEvent) {
        if let shortcut = Shortcut(event) {
            stage = .idle
            choose(shortcut)
        } else if Int(event.keyCode) == kVK_Escape {
            stage = .idle
        } else {
            stage = .recording(refused: true)
        }
    }
}

/// The recorder's button: an AppKit one, so that while it records it holds
/// the keyboard and takes the keys typed into it, those with Command among
/// them, before the menus do. Keys typed anywhere else go where they always
/// go. It takes the keyboard at the press that starts recording; losing it
/// ends recording.
private final class RecorderButton: NSButton {
    var recording = false
    var press: () -> Void = {}
    var end: () -> Void = {}
    var take: (NSEvent) -> Void = { _ in }

    override var acceptsFirstResponder: Bool { true }

    @objc private func pressed() {
        // Recording starts only once this has the keyboard.
        guard recording || window?.makeFirstResponder(self) == true else { return }
        press()
    }

    override func keyDown(with event: NSEvent) {
        if recording { take(event) } else { super.keyDown(with: event) }
    }

    // A key with Command or Control comes here before it reaches this as a
    // key press, and before the menus see it. Let Command-W close the window
    // instead of recording it as a global shortcut.
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard recording, window?.firstResponder === self else { return super.performKeyEquivalent(with: event) }
        if event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command,
            event.charactersIgnoringModifiers == "w"
        {
            end()
            return false
        }
        take(event)
        return true
    }

    override func resignFirstResponder() -> Bool {
        let resigned = super.resignFirstResponder()
        if resigned, recording { end() }
        return resigned
    }

    // Taken off screen, as when the pane changes, it records no more; the
    // recorder's own stage ends as it disappears.
    override func viewWillMove(toWindow window: NSWindow?) {
        if let old = self.window {
            NotificationCenter.default.removeObserver(self, name: NSWindow.didResignKeyNotification, object: old)
        }
        if window == nil, recording {
            recording = false
            end()
        }
        super.viewWillMove(toWindow: window)
        if let window {
            NotificationCenter.default.addObserver(
                self, selector: #selector(windowResignedKey), name: NSWindow.didResignKeyNotification, object: window)
        }
    }

    @objc private func windowResignedKey() {
        if recording { end() }
    }

    struct Field: NSViewRepresentable {
        let title: String
        let hint: String
        let recording: Bool
        let press: () -> Void
        let end: () -> Void
        let take: (NSEvent) -> Void

        func makeNSView(context: Context) -> RecorderButton {
            let button = RecorderButton(title: title, target: nil, action: #selector(RecorderButton.pressed))
            button.target = button
            return button
        }

        func updateNSView(_ button: RecorderButton, context: Context) {
            button.title = title
            button.setAccessibilityHelp(hint)
            button.recording = recording
            button.press = press
            button.end = end
            button.take = take
        }
    }
}

/// The door's port, in Advanced: a field and Save, with what refused the
/// last Save under them until the field changes.
private struct PortRow: View {
    let settings: AppSettings
    let door: Door
    @State private var text = ""
    @State private var problem: String?

    var body: some View {
        Row(
            "Port",
            note: "Local port on 127.0.0.1 for Settings → Connected Apps. Only apps on this Mac can connect."
        ) {
            VStack(alignment: .trailing, spacing: 4) {
                HStack(spacing: 6) {
                    TextField("Port", text: $text, prompt: Text(String(AppSettings.defaultDoorPort)))
                        .labelsHidden()
                        .accessibilityLabel("Local server port")
                        .multilineTextAlignment(.trailing)
                        .frame(width: 80)
                        .onSubmit(save)
                    Button("Save", action: save)
                        .disabled(text == String(settings.doorPort))
                }
                if let problem {
                    Text(problem)
                        .font(.caption)
                        .foregroundStyle(.red)
                }
            }
        }
        .onAppear { text = String(settings.doorPort) }
        .onChange(of: settings.doorPort) {
            text = String(settings.doorPort)
            problem = nil
        }
        .onChange(of: text) { problem = nil }
    }

    private func save() {
        do throws(AppSettings.PortRefusal) {
            try settings.choose(port: text, open: door.state == .open ? door.port : nil)
            text = String(settings.doorPort)
        } catch {
            problem = error.words
        }
    }
}

private struct AdvancedPane: View {
    @Bindable var settings: AppSettings
    let prompt: QuickPrompt
    let supervisor: Supervisor
    let door: Door
    let updates: Updates
    @State private var log: Result<[String], any Error>?
    @State private var restoring = false

    var body: some View {
        let commands = supervisor.commands.map(Self.line).joined(separator: "\n")
        let coverEntries = supervisor.coverLog.entries
        let coverLastHour = supervisor.coverLog.countInLastHour()
        Form {
            Section {
                Row(
                    "Cover traffic",
                    note: "Periodically fetches random public web pages over isolated Tor circuits (~3 requests/min) to blur when your real prompts leave this Mac. Toggles live with no restart."
                ) {
                    Switch("Cover traffic", isOn: $settings.cover)
                        .disabled(!settings.securityProfile.allowsAnyCloud || settings.securityProfile.enforcesTorAndCover)
                }
                if settings.securityProfile.enforcesTorAndCover {
                    Label("Locked ON when Allowed connections is set to zkAPI only.", systemImage: "lock.fill")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else if !settings.securityProfile.allowsAnyCloud {
                    Label("Disabled with the 'Local Mac only' security profile.", systemImage: "laptopcomputer")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                VStack(alignment: .leading, spacing: 8) {
                    Text("Fetches random public pages (Wikipedia, Hacker News, arXiv, BBC, GitHub Trending, and 50+ other public URLs) over isolated Tor circuits. Never sends chat text, keys, or personal data.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    ScrollView {
                        Text(
                            coverEntries.isEmpty
                                ? "No cover traffic logged yet. Turn Cover Traffic on while Cloak is running to see live requests."
                                : coverEntries.map(\.formattedLine).joined(separator: "\n")
                        )
                        .font(.system(.caption, design: .monospaced))
                        .foregroundStyle(coverEntries.isEmpty ? .secondary : .primary)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .defaultScrollAnchor(.bottom)
                    .frame(height: 140)
                    HStack(spacing: 8) {
                        Text(
                            coverEntries.isEmpty
                                ? "0 entries"
                                : "\(coverEntries.count) \(coverEntries.count == 1 ? "entry" : "entries") · \(coverLastHour) in last hour"
                        )
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                        Spacer(minLength: 4)
                        Button("Clear Last Hour") {
                            supervisor.coverLog.clearLastHour()
                        }
                        .controlSize(.small)
                        .disabled(coverLastHour == 0)
                        Button("Clear All", role: .destructive) {
                            supervisor.coverLog.clearAll()
                        }
                        .controlSize(.small)
                        .disabled(coverEntries.isEmpty)
                        if !coverEntries.isEmpty {
                            CopyButton("Copy Cover Log", side: 24, text: coverEntries.map(\.formattedLine).joined(separator: "\n"))
                        }
                    }
                }
            } header: {
                Text("Cover Traffic")
            }
            Section("Privacy & Memory") {
                SettingsMenuRow(
                    "Free memory", value: settings.freeMemory.title, selection: $settings.freeMemory,
                    note: "Unloads the local model after idle time to free RAM."
                ) {
                    ForEach(FreeMemory.allCases) { Text($0.title).tag($0) }
                }
                SettingsMenuRow(
                    "NEAR hardware check", value: settings.proofFreshness.title, selection: $settings.proofFreshness,
                    note: "How long a verified enclave proof stays valid before re-checking.",
                    enabled: settings.securityProfile.allowsNear
                ) {
                    ForEach(ProofFreshness.allCases) { Text($0.title).tag($0) }
                }
                Row("Show all Venice tiers", note: "Adds Venice Anonymous models (third-party providers) alongside Private and TEE models.") {
                    Switch("Show all Venice tiers", isOn: $settings.veniceAllTiers)
                        .disabled(!settings.securityProfile.allowsTokenInference)
                }
            }
            Section("Shortcut") {
                Row(
                    "Quick prompt",
                    note: "Global shortcut from any app. Opens a quick box to draft a new chat."
                ) {
                    ShortcutRecorder(shortcut: settings.shortcut, refusal: prompt.refusal, choose: prompt.choose)
                }
            }
            Section("Connected Apps") {
                PortRow(settings: settings, door: door)
            }
            Section("Commands") {
                if commands.isEmpty {
                    Text("Nothing has started yet.")
                        .foregroundStyle(.secondary)
                } else {
                    ScrollView(.horizontal) {
                        Text(commands)
                            .font(.system(.caption, design: .monospaced))
                            .textSelection(.enabled)
                            .fixedSize()
                            .padding(.vertical, 2)
                    }
                    HStack {
                        Spacer()
                        CopyButton("Copy Commands", side: 28, text: commands)
                    }
                }
            }
            Section("Log") {
                let lines = switch log {
                case .success(let lines)?: lines.isEmpty ? "Nothing logged yet." : lines.joined(separator: "\n")
                case .failure?: "Cloak couldn't read its log."
                case nil: ""
                }
                ScrollView {
                    Text(lines)
                        .font(.system(.caption, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .defaultScrollAnchor(.bottom)
                .frame(height: 180)
                HStack(spacing: 2) {
                    Spacer()
                    SymbolButton("Refresh", symbol: "arrow.clockwise") { Task { await read() } }
                    // Offered once there are lines read to copy.
                    if case .success(let logged)? = log, !logged.isEmpty {
                        CopyButton("Copy Log", side: 28, text: logged.joined(separator: "\n"))
                    }
                }
            }
            Section {
                let note = "Puts every setting in this window back. Your wallet, NEAR key, chats and downloaded models stay as they are."
                HStack(spacing: 2) {
                    Spacer()
                    Button("Restore Defaults…") { restoring = true }
                        .accessibilityHint(note)
                    InfoButton("About Restore Defaults", note: note)
                }
            }
        }
        .task { await read() }
        .alert("Restore defaults?", isPresented: $restoring) {
            Button("Restore Defaults", role: .destructive, action: restore)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(restored)
        }
    }

    /// What Restore Defaults does.
    private var restored: String {
        "Resets all preferences, shortcuts, and port back to defaults. Your wallets, keys, chats, and downloaded models stay intact."
    }

    private func read() async {
        do {
            log = .success(try await SessionLog.read())
        } catch {
            log = .failure(error)
        }
    }

    private func restore() {
        prompt.choose(nil)
        settings.restore()
        if LoginItem.stage != .off { _ = LoginItem.set(false) }
        updates.checksAutomatically = false
    }

    /// A command as a shell takes it, so it can be pasted into Terminal:
    /// each word in single quotes when it holds anything a shell reads
    /// specially.
    static func line(_ command: [String]) -> String {
        command.map { word in
            !word.isEmpty && word.allSatisfy { $0.isLetter || $0.isNumber || "-_./:=@%+,".contains($0) }
                ? word : "'" + word.replacing("'", with: #"'\''"#) + "'"
        }
        .joined(separator: " ")
    }
}

/// This session's lines of Cloak's log, oldest first: the time, the part
/// and the message.
enum SessionLog {
    @concurrent static func read() async throws -> [String] {
        let store = try OSLogStore(scope: .currentProcessIdentifier)
        return try store.getEntries(matching: NSPredicate(format: "subsystem == %@", "sh.regents.cloak.app"))
            .compactMap { $0 as? OSLogEntryLog }
            .map {
                let raw = "\($0.date.formatted(.dateTime.hour().minute().second())) \($0.category) \($0.composedMessage)"
                return DiagnosticReport.redact(raw)
            }
    }
}

/// Never reword's one control, in General and in the drop-down beside a
/// Chat card's Send: off, each Chat message is reworded first; on, it goes
/// as written (decision 11 in docs/plan.md). Turning it on turns Review off
/// (`AppSettings`).
struct NeverReword: View {
    static let title = "Skip prompt rewriting (lower privacy)"
    @Bindable var settings: AppSettings

    var body: some View {
        Toggle(Self.title, isOn: $settings.neverReword)
    }
}

/// A row's switch: the row has its name, so the switch draws none. On macOS
/// a switch whose label is hidden offers VoiceOver no press, so it was read
/// out and could not be switched (found 21 November, in every row here);
/// VoiceOver is therefore given a switch of its own in the same place,
/// with a title, which keeps the press, even an empty one, and the name.
private struct Switch: View {
    let name: String
    @Binding var isOn: Bool

    init(_ name: String, isOn: Binding<Bool>) {
        self.name = name
        _isOn = isOn
    }

    var body: some View {
        Toggle(name, isOn: $isOn)
            .labelsHidden()
            .toggleStyle(.switch)
            .accessibilityRepresentation {
                Toggle("", isOn: $isOn)
                    .toggleStyle(.switch)
                    .accessibilityLabel(name)
            }
    }
}

/// A setting's row: its name, with an `info.circle` at the name's right
/// holding the note that explains it, and its control at the end, which
/// reads that note as its hint.
private struct Row<Control: View>: View {
    let title: String
    /// The info button's name: "About" and this, the title unless it is
    /// long.
    let about: String
    let note: String
    let control: Control

    init(_ title: String, about: String? = nil, note: String, @ViewBuilder control: () -> Control) {
        self.title = title
        self.about = about ?? title
        self.note = note
        self.control = control()
    }

    var body: some View {
        LabeledContent {
            // Each control hides its own label; a switch has none (`Switch`).
            control
                .accessibilityHint(note)
        } label: {
            HStack(spacing: 2) {
                Text(title)
                InfoButton("About \(about)", note: note)
            }
        }
    }
}
