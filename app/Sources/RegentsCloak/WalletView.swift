import AppKit
import CloakChat
import CloakSupervisor
import CoreImage.CIFilterBuiltins
import LocalAuthentication
import SwiftUI

/// How the conversation in front is paid for. In a V chat, Agent on or off,
/// V's wallet (`VWallet`): the deposit each request is paid from with a new
/// key. In a Private Cloud chat, Agent on or off, its one wallet: made
/// here on Create, its address to add funds to, its balance, the deposit
/// chats are paid from, and the model they go to. While Cloak is not
/// running, nothing reaches the guest: Cloak's state and Start
/// (`StartRow`) lead the sheet, and the buttons that need the guest are not
/// shown. A button that reaches the network is off only where its request
/// is certain to stop: no deposit, as the network last showed the wallet;
/// or, for Withdraw, the network's waiting time still running, with why
/// beside it. Never for a press under way. In a NEAR Private AI chat, the
/// owner's NEAR key, whether one is saved, the way to Settings' NEAR pane,
/// and the tokens NEAR counted for the chat; in a Local Llama chat, nothing
/// to pay. The wallet is read each time this opens on a chat it pays for.
struct WalletView: View {
    enum FundsTab: String, CaseIterable, Identifiable {
        case overview
        case boundless
        case near
        case surplus
        case venice
        case zkapi
        case arcBridge
        case activity

        var id: Self { self }

        var title: String {
            switch self {
            case .overview: "Overview"
            case .boundless: "Boundless"
            case .near: "NEAR AI"
            case .surplus: "Surplus"
            case .venice: "Venice"
            case .zkapi: "Anon Inference"
            case .arcBridge: "Arc Bridge"
            case .activity: "Activity"
            }
        }

        static func visibleTabs(for profile: SecurityProfile) -> [FundsTab] {
            switch profile {
            case .localOnly: []
            case .anonCloud: [.zkapi, .activity]
            case .privateCloud: [.overview, .boundless, .near, .surplus, .venice, .zkapi, .arcBridge, .activity]
            }
        }

        init(kind: Chat.Kind, payProvider: PayProvider = .boundless, profile: SecurityProfile = .privateCloud) {
            let preferred: FundsTab = switch kind {
            case .token:
                switch payProvider {
                case .venice: .venice
                case .surplus: .surplus
                case .boundless: .boundless
                }
            case .near: .near
            case .v: .zkapi
            case .llama: .overview
            }
            let allowed = Self.visibleTabs(for: profile)
            self = allowed.contains(preferred) ? preferred : (allowed.first ?? .zkapi)
        }
    }

    @Bindable var wallet: Wallet
    let veniceMode: VeniceMode
    let surplusMode: SurplusMode
    let arcMode: ArcMode
    let payer: Payer
    @Bindable var settings: AppSettings
    let nearMode: NearMode
    /// The download of the model that rewords, for the Start row's fix.
    let download: ModelDownload
    /// The conversation in front's mode, used to pick the initial tab.
    let kind: Chat.Kind
    /// The tokens NEAR counted for the conversation in front's answers,
    /// added up; nil while none has counts, as in every other mode.
    let tokens: Tokens?
    /// Saved conversations on this Mac (metadata-only usage receipts read for Activity).
    let conversations: [Conversation]
    /// Recent Connected Apps spend receipts available immediately on open.
    let spendReceipts: [SpendReceipt]
    /// Optional async loader returning the full persisted SpendLedger receipt list.
    let loadAllSpendReceipts: (() async -> [SpendReceipt])?
    let showDetails: () -> Void
    let showNearSettings: () -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var tab: FundsTab
    @State private var showingTerms = false
    @State private var showingRecovery = false
    @State private var showingCrossRailBridge = false

    init(
        wallet: Wallet, veniceMode: VeniceMode, surplusMode: SurplusMode, arcMode: ArcMode, payer: Payer, settings: AppSettings, nearMode: NearMode,
        download: ModelDownload, kind: Chat.Kind, tokens: Tokens?,
        conversations: [Conversation] = [],
        spendReceipts: [SpendReceipt] = [],
        loadAllSpendReceipts: (() async -> [SpendReceipt])? = nil,
        initialTab: FundsTab? = nil,
        showDetails: @escaping () -> Void, showNearSettings: @escaping () -> Void
    ) {
        self.wallet = wallet
        self.veniceMode = veniceMode
        self.surplusMode = surplusMode
        self.arcMode = arcMode
        self.payer = payer
        self.settings = settings
        self.nearMode = nearMode
        self.download = download
        self.kind = kind
        self.tokens = tokens
        self.conversations = conversations
        self.spendReceipts = spendReceipts
        self.loadAllSpendReceipts = loadAllSpendReceipts
        self.showDetails = showDetails
        self.showNearSettings = showNearSettings
        let allowed = FundsTab.visibleTabs(for: settings.securityProfile)
        if let initialTab, allowed.contains(initialTab) {
            _tab = State(initialValue: initialTab)
        } else {
            _tab = State(initialValue: FundsTab(kind: kind, payProvider: settings.payProvider, profile: settings.securityProfile))
        }
    }

    var body: some View {
        let running = wallet.supervisor.phase == .running
        let tokenReady = !settings.tokenTor || running
        let visibleTabs = FundsTab.visibleTabs(for: settings.securityProfile)
        Group {
            if !settings.securityProfile.allowsAnyCloud {
                VStack(spacing: 0) {
                    HStack {
                        Text("Funds")
                            .font(.headline)
                        StatusPill("Beta", .attention)
                        Spacer()
                    }
                    .padding(.horizontal, 24)
                    .padding(.vertical, 14)
                    Divider()
                    Form {
                        Section {
                            HStack(alignment: .top, spacing: 10) {
                                Image(systemName: settings.securityProfile.symbol)
                                    .font(.title2)
                                    .foregroundStyle(.orange)
                                    .accessibilityHidden(true)
                                VStack(alignment: .leading, spacing: 6) {
                                    Text("Wallets Off")
                                        .font(.headline)
                                    Text("\(settings.securityProfile.title) allows no cloud wallet reads, crypto deposits or cloud API keys. Choose \(SecurityProfile.anonCloud.title) or \(SecurityProfile.privateCloud.title) in Settings → General.")
                                        .font(.callout)
                                        .foregroundStyle(.secondary)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                            }
                            .padding(.vertical, 4)
                        }
                    }
                    .formStyle(.grouped)
                    .scrollContentBackground(.hidden)
                    Divider()
                    HStack {
                        Spacer()
                        Button("Done") { dismiss() }
                            .keyboardShortcut(.defaultAction)
                    }
                    .padding(.horizontal, 20)
                    .padding(.vertical, 16)
                }
                .frame(width: 680)
            } else if !settings.walletTermsAccepted {
                WalletTermsGateView(settings: settings, onCancel: { dismiss() })
                    .frame(width: 680, height: 620)
            } else {
                VStack(spacing: 0) {
            VStack(spacing: 10) {
                HStack(spacing: 12) {
                    HStack(spacing: 6) {
                        Text("Funds")
                            .font(.headline)
                            .fixedSize()
                        StatusPill("Beta", .attention)
                    }
                    .fixedSize()
                    Spacer(minLength: 10)
                    if visibleTabs.count == 1, let only = visibleTabs.first {
                        Text(only.title)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(.secondary)
                    }
                    WhyCryptoButton(tab: tab)
                }
                if visibleTabs.count > 1 {
                    let unresolved30d = CloudSpendAnalytics.summarize(
                        conversations: conversations,
                        spendReceipts: spendReceipts,
                        timeframe: .thirtyDays
                    ).unresolvedCount
                    FundsTabBar(
                        tabs: visibleTabs,
                        selection: $tab,
                        activityUnresolvedCount: unresolved30d)
                }
            }
            .padding(.horizontal, 24)
            .padding(.vertical, 12)
            Divider()
            ScrollViewReader { proxy in
                Form {
                    if tab == .zkapi || tab == .boundless || tab == .venice {
                        Section {
                            BetaWalletNotice(includeZkAPILimit: tab == .zkapi)
                        }
                    }
                    if (tab == .zkapi && !running) || ((tab == .boundless || tab == .venice || tab == .surplus) && !tokenReady) {
                        Section {
                            StartRow(supervisor: wallet.supervisor, download: download) {
                                dismiss()
                                showDetails()
                            }
                        }
                    }
                    switch tab {
                    case .overview:
                        let unified = UnifiedBalanceBuilder.snapshot(
                            settings: settings,
                            wallet: wallet,
                            veniceMode: veniceMode,
                            surplusMode: surplusMode,
                            arcMode: arcMode,
                            payer: payer,
                            nearMode: nearMode
                        )
                        UnifiedBalanceCard(
                            summary: unified,
                            primaryActionTitle: settings.securityProfile == .privateCloud ? "Bridge Funds…" : nil,
                            primaryAction: settings.securityProfile == .privateCloud
                                ? { showingCrossRailBridge = true }
                                : nil
                        )
                        if settings.securityProfile.allowsTokenInference && settings.venicePays == .key && veniceMode.hasKey == true {
                            VeniceAccountCreditSection(
                                venice: veniceMode,
                                running: tokenReady,
                                compact: true
                            ) {
                                tab = .venice
                            }
                        }
                        let activity30d = CloudSpendAnalytics.summarize(
                            conversations: conversations,
                            spendReceipts: spendReceipts,
                            timeframe: .thirtyDays)
                        if activity30d.totalRequests > 0 {
                            Section {
                                HStack(spacing: 10) {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(overviewActivityHeadline(activity30d))
                                            .font(.callout.weight(.medium))
                                            .monospacedDigit()
                                        Text("\(activity30d.totalRequests) \(activity30d.totalRequests == 1 ? "request" : "requests") across Chat and Connected Apps")
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                            .monospacedDigit()
                                    }
                                    Spacer(minLength: 8)
                                    if activity30d.unresolvedCount > 0 {
                                        StatusPill("\(activity30d.unresolvedCount) unknown", .attention)
                                    }
                                    Button("View Activity") {
                                        tab = .activity
                                    }
                                    .controlSize(.small)
                                }
                                .padding(.vertical, 2)
                            } header: {
                                Text("30-day usage")
                            }
                        }
                        Section {
                            ForEach(unified.providers) { row in
                                HStack(spacing: 10) {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(row.name)
                                            .font(.callout.weight(.medium))
                                        Text(row.privacyTag)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                    }
                                    Spacer(minLength: 8)
                                    StatusPill(row.statusText, row.isReady ? .ready : .off)
                                    Button("Manage") {
                                        switch row.id {
                                        case .boundless: tab = .boundless
                                        case .near: tab = .near
                                        case .surplus: tab = .surplus
                                        case .venice: tab = .venice
                                        case .zkapi: tab = .zkapi
                                        }
                                    }
                                    .controlSize(.small)
                                }
                                .padding(.vertical, 2)
                            }
                        } header: {
                            Text("Providers")
                        } footer: {
                            Text("Each is self-custodial or uses your own key. Back up all wallets with Encrypted Backup.")
                        }
                    case .boundless:
                        Section {
                            TokenTorToggleRow(settings: settings)
                        }
                        WalletSections(wallet: wallet, running: tokenReady)
                    case .near:
                        NearPayment(mode: nearMode, tokens: tokens) {
                            dismiss()
                            showNearSettings()
                        }
                    case .surplus:
                        Section {
                            TokenTorToggleRow(settings: settings)
                        }
                        SurplusFundsSections(surplus: surplusMode, settings: settings, running: tokenReady)
                    case .venice:
                        Section {
                            TokenTorToggleRow(settings: settings)
                        }
                        VeniceFundsSections(venice: veniceMode, settings: settings, running: tokenReady)
                    case .zkapi:
                        VWallet(payer: payer, settings: settings, running: running)
                    case .arcBridge:
                        ArcFundsSections(arc: arcMode, veniceAddress: veniceMode.presence.address, settings: settings)
                    case .activity:
                        CloudActivityView(
                            conversations: conversations,
                            initialSpendReceipts: spendReceipts,
                            loadAllSpendReceipts: loadAllSpendReceipts)
                    }
                }
                .formStyle(.grouped)
                .scrollContentBackground(.hidden)
                .onChange(of: payer.review) { _, review in
                    guard review != nil else { return }
                    DispatchQueue.main.async {
                        withAnimation(reduceMotion ? nil : Motion.settle) {
                            proxy.scrollTo("v-review-actions", anchor: .bottom)
                        }
                    }
                }
                .onChange(of: payer.stop) { _, stop in
                    guard stop != nil else { return }
                    DispatchQueue.main.async {
                        withAnimation(reduceMotion ? nil : Motion.settle) {
                            proxy.scrollTo("v-stop-banner", anchor: .center)
                        }
                    }
                }
            }
            .refreshable {
                switch tab {
                case .overview:
                    if tokenReady {
                        await wallet.refresh()
                        await veniceMode.refresh()
                        await surplusMode.refresh()
                    }
                    await arcMode.refresh()
                    if running { payer.follow() }
                case .boundless:
                    guard tokenReady else { return }
                    await wallet.refresh()
                case .near:
                    break
                case .surplus:
                    guard tokenReady else { return }
                    await surplusMode.refresh()
                case .venice:
                    guard tokenReady else { return }
                    await veniceMode.refresh()
                case .zkapi:
                    guard running else { return }
                    payer.follow()
                case .arcBridge:
                    await arcMode.refresh()
                case .activity:
                    break
                }
            }
            Divider()
            HStack(spacing: 10) {
                if tab == .boundless, wallet.working > 0 || wallet.presence == .creating {
                    ProgressView()
                        .controlSize(.small)
                }
                if tab == .venice, veniceMode.working > 0 {
                    ProgressView()
                        .controlSize(.small)
                }
                if tab == .surplus, surplusMode.working > 0 {
                    ProgressView()
                        .controlSize(.small)
                }
                if tab == .zkapi, payer.working > 0, payer.activity == nil {
                    ProgressView()
                        .controlSize(.small)
                }
                if tab == .arcBridge, arcMode.working {
                    ProgressView()
                        .controlSize(.small)
                }
                Spacer()
                Button {
                    showingRecovery = true
                } label: {
                    Label("Encrypted Backup…", systemImage: "lock.shield")
                }
                .controlSize(.small)
                .tip("Back up or restore your wallet keys with a password.")
                Button("Terms & Privacy") {
                    showingTerms = true
                }
                .buttonStyle(.link)
                .font(.callout)
                // Only while there is something to read again.
                switch tab {
                case .overview:
                    SymbolButton("Refresh All", symbol: "arrow.clockwise") {
                        Task {
                            if tokenReady {
                                await wallet.refresh()
                                await veniceMode.refresh()
                                await surplusMode.refresh()
                            }
                            await arcMode.refresh()
                            if running { payer.follow() }
                        }
                    }
                case .boundless where tokenReady && wallet.presence.address != nil:
                    SymbolButton("Refresh", symbol: "arrow.clockwise") { Task { await wallet.refresh() } }
                case .surplus where tokenReady:
                    SymbolButton("Refresh", symbol: "arrow.clockwise") { Task { await surplusMode.refresh() } }
                case .venice where tokenReady:
                    SymbolButton("Refresh", symbol: "arrow.clockwise") { Task { await veniceMode.refresh() } }
                case .zkapi where running:
                    SymbolButton("Refresh", symbol: "arrow.clockwise") { payer.follow() }
                case .arcBridge where arcMode.presence.address != nil:
                    SymbolButton("Refresh", symbol: "arrow.clockwise") { Task { await arcMode.refresh() } }
                case .boundless, .near, .surplus, .venice, .zkapi, .arcBridge, .activity:
                    EmptyView()
                }
                Button("Done") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            }
            // Level with the form's boxes.
            .padding(.horizontal, 20)
            .padding(.vertical, 16)
        }
        // As tall as what it shows, up to 660 points; past that, the form scrolls.
        .frame(width: 760)
        .textSelection(.enabled)
        .onChange(of: kind) { _, newKind in
            tab = FundsTab(kind: newKind, payProvider: settings.payProvider, profile: settings.securityProfile)
        }
        .onChange(of: settings.securityProfile) { _, newProfile in
            let allowed = FundsTab.visibleTabs(for: newProfile)
            if !allowed.contains(tab), let fallback = allowed.first {
                tab = fallback
            }
        }
        .frame(maxHeight: 660)
        // As it opens, when tabs switch, and when Cloak or Tor changes under it.
        .task(id: "\(settings.walletTermsAccepted)-\(tab.rawValue)-\(running)-\(tokenReady)") {
            guard settings.walletTermsAccepted else { return }
            switch tab {
            case .overview:
                await wallet.ensureLoaded()
                if tokenReady {
                    await wallet.refresh()
                    await veniceMode.refresh()
                    await surplusMode.refresh()
                }
                await arcMode.refresh()
                if running { payer.follow() }
            case .boundless:
                await wallet.ensureLoaded()
                if tokenReady { await wallet.refresh() }
            case .near:
                break
            case .surplus:
                if tokenReady { await surplusMode.refresh() }
            case .venice:
                if tokenReady { await veniceMode.refresh() }
            case .zkapi:
                payer.follow()
            case .arcBridge:
                await arcMode.refresh()
            case .activity:
                break
            }
        }
            }
        }
        .sheet(isPresented: $showingCrossRailBridge) {
            CrossRailBridgeSheet(
                supervisor: wallet.supervisor,
                settings: settings,
                wallet: wallet,
                veniceMode: veniceMode,
                arcMode: arcMode,
                payer: payer,
                openZkAPITab: {
                    showingCrossRailBridge = false
                    tab = .zkapi
                },
                onClose: { showingCrossRailBridge = false }
            )
        }
        .sheet(isPresented: $showingTerms) {
            WalletTermsGateView(settings: settings, readOnly: true) {
                showingTerms = false
            }
            .frame(width: 640, height: 580)
        }
        .sheet(isPresented: $showingRecovery) {
            WalletRecoverySheet(wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, arcMode: arcMode)
        }
    }

    private func overviewActivityHeadline(_ summary: CloudSpendAnalytics.Summary) -> String {
        var parts: [String] = []
        if summary.diemCreditsMicroUSD > 0 {
            parts.append("\(SpendReceipt.formatDIEM(microUnits: summary.diemCreditsMicroUSD)) DIEM")
        }
        if summary.accountCreditsUSDMicroUSD > 0 {
            parts.append("\(ArcUSDC(microUnits: summary.accountCreditsUSDMicroUSD).formattedUSD) credits")
        }
        if summary.walletStablecoinMicroUSD > 0 {
            parts.append("\(ArcUSDC(microUnits: summary.walletStablecoinMicroUSD).formattedUSD) wallet")
        }
        if summary.ethSpentGwei > 0 {
            parts.append(UnifiedBalanceSummary.formatETH(gwei: summary.ethSpentGwei))
        }
        if parts.isEmpty {
            return summary.unresolvedCount > 0
                ? "\(summary.unresolvedCount) unresolved \(summary.unresolvedCount == 1 ? "request" : "requests")"
                : "Activity recorded"
        }
        return parts.joined(separator: " · ")
    }
}

/// Naturally-sized capsule tab strip for the Funds sheet so all 7 tabs
/// (`Overview`, `Boundless`, `NEAR AI`, `Venice`, `Anon Inference`, `Arc Bridge`, `Activity`)
/// fit without truncation or uniform segment bloat.
private struct FundsTabBar: View {
    let tabs: [WalletView.FundsTab]
    @Binding var selection: WalletView.FundsTab
    let activityUnresolvedCount: Int
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 4) {
                ForEach(tabs) { item in
                    FundsTabPill(
                        title: item.title,
                        selected: selection == item,
                        badgeCount: item == .activity ? activityUnresolvedCount : 0,
                        highContrast: contrast == .increased
                    ) {
                        withAnimation(reduceMotion ? nil : Motion.quick) {
                            selection = item
                        }
                    }
                    .fixedSize(horizontal: true, vertical: false)
                }
            }
            .padding(3)
        }
        .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
    }
}

private struct FundsTabPill: View {
    let title: String
    let selected: Bool
    let badgeCount: Int
    let highContrast: Bool
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 4) {
                Text(title)
                    .font(.callout.weight(selected ? .semibold : .regular))
                    .foregroundStyle(selected ? .primary : .secondary)
                    .lineLimit(1)
                if badgeCount > 0 {
                    Text("\(badgeCount)")
                        .font(.caption2.weight(.semibold))
                        .monospacedDigit()
                        .foregroundStyle(.orange)
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(Color.orange.opacity(0.16), in: Capsule())
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 4)
            .background(
                selected
                    ? Color(nsColor: .controlBackgroundColor)
                    : (hovering ? Color.primary.opacity(0.05) : Color.clear),
                in: RoundedRectangle(cornerRadius: 6.5, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 6.5, style: .continuous)
                    .strokeBorder(
                        selected ? Color.primary.opacity(highContrast ? 0.35 : 0.12) : Color.clear,
                        lineWidth: 1)
            )
            .shadow(color: selected ? Color.black.opacity(0.07) : .clear, radius: 1.5, y: 0.5)
            .contentShape(RoundedRectangle(cornerRadius: 6.5, style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .onHover { hovering = $0 }
    }
}

/// Shared wallet-presence gate (`.looking` / `.unreadable` / `.absent` + `.creating` / `.held`)
/// used across Venice Base, Boundless Tempo, and Arc Mainnet wallets.
struct WalletPresenceGate<Held: View>: View {
    let presence: WalletPresence
    let readingLabel: String
    let unreadableLabel: String
    let absentHeader: String?
    let absentDescription: String
    let createButtonLabel: String
    let canCreate: Bool
    let retry: () -> Void
    let create: () -> Void
    @ViewBuilder let held: (String) -> Held

    var body: some View {
        switch presence {
        case .looking:
            Section {
                HStack(spacing: 10) {
                    ProgressView()
                        .controlSize(.small)
                    Text(readingLabel)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                .padding(.vertical, 2)
            }
        case .unreadable:
            Section {
                Text(unreadableLabel)
                    .foregroundStyle(.secondary)
                HStack {
                    Spacer()
                    Button("Try Again", action: retry)
                }
            }
        case .absent, .creating:
            Section {
                Text(absentDescription)
                    .foregroundStyle(.secondary)
                if canCreate {
                    HStack {
                        Spacer()
                        Button(createButtonLabel, action: create)
                            .buttonStyle(.borderedProminent)
                            .disabled(presence == .creating)
                    }
                }
            } header: {
                if let absentHeader { Text(absentHeader) }
            }
        case .held(let address):
            held(address)
        }
    }
}

/// Shared copyable EVM wallet address row with QR code popover.
struct WalletAddressRow: View {
    let address: String
    let qrWarning: String

    var body: some View {
        LabeledContent("Address") {
            HStack(spacing: 4) {
                Text(address)
                    .font(.body.monospaced())
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .textSelection(.enabled)
                CopyButton(text: address)
                CodeButton(address: address, only: qrWarning)
            }
        }
    }
}

/// Shared Tor routing toggle for pay-per-prompt HTTPS providers (Boundless and Venice).
struct TokenTorToggleRow: View {
    @Bindable var settings: AppSettings

    var body: some View {
        Toggle(isOn: $settings.tokenTor) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Route through Tor")
                Text(
                    settings.tokenTor
                        ? "Hides your IP from Boundless and Venice (slower, requires Cloak running)."
                        : "Direct: faster and works while Cloak is paused, but the provider sees your IP."
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }
        }
    }
}

/// A plain-English note on how each funding mode pays (Decision N4).
private struct WhyCryptoButton: View {
    let tab: WalletView.FundsTab

    var body: some View {
        let note: String = switch tab {
        case .overview:
            "Cloak aggregates your spendable self-custodial on-chain USD balances across Boundless, Venice (Base USDC x402), and Arc without custodial lock-in, keeping Venice account recurring DIEM credits, Anon Inference ETH, and NEAR AI keys clearly separated on this Mac."
        case .boundless:
            "Credit cards tie prompts to your name. A local Tempo USDC.e wallet pays Boundless per prompt over HTTP 402 MPP sessions with no account."
        case .near:
            "Runs in hardware-attested Intel TDX + NVIDIA GPU enclaves using a standard NEAR AI Cloud API key — no crypto required."
        case .surplus:
            "Order-book inference across 500+ models with Surplus model checks, paid per prompt via gasless Base USDC (x402) or your own Surplus API key."
        case .venice:
            "Zero-data-retention inference funded either by your Venice account (daily DIEM credits from staked DIEM or account credits via an Inference API key) or by a separate local Base USDC wallet (x402 prepaid credit, no account)."
        case .zkapi:
            "Anon Inference uses zero-knowledge proofs (zkAPI) so each request is paid with a fresh one-time key — unlinkable to your ETH deposit or other threads. Within a thread, prompt content, history, and timing can still correlate turns."
        case .arcBridge:
            "Arc (chainID 5042) uses native USDC for gas with ~0.5s finality. It is a public ledger (not anonymous) — use Circle Gateway or CCTP V2 to move USDC into Base to fund Venice AI."
        case .activity:
            "Unified local accounting view across Cloak Chat and Connected Apps. Recurring DIEM credits, account credits, on-chain stablecoins, and zkAPI ETH are always tracked separately; exports include metadata only."
        }
        InfoButton("Payments", note: note)
    }
}

/// Live checklist of `Supervisor.StartStep` shown across app windows while
/// Cloak is starting (`phase == .preparing`).
struct StartupProgressView: View {
    let supervisor: Supervisor
    /// Each step's mark, which grows with the step's words.
    @ScaledMetric(relativeTo: .callout) private var markSide: CGFloat = 16

    var body: some View {
        let current = supervisor.startStep ?? .checking
        let cover = supervisor.cover ?? supervisor.coverPreferred
        VStack(alignment: .leading, spacing: 7) {
            ForEach(Supervisor.StartStep.allCases) { step in
                let isDone = step.rawValue < current.rawValue
                let isActive = step.rawValue == current.rawValue
                HStack(alignment: .center, spacing: 8) {
                    ZStack {
                        if isDone {
                            Image(systemName: "checkmark.circle.fill")
                                .font(.body)
                                .foregroundStyle(.green)
                        } else if isActive {
                            ProgressView()
                                .controlSize(.mini)
                        } else {
                            Image(systemName: "circle")
                                .font(.callout)
                                .foregroundStyle(.tertiary)
                        }
                    }
                    .frame(width: markSide, height: markSide)
                    .accessibilityHidden(true)

                    VStack(alignment: .leading, spacing: 2) {
                        Text(stepLabel(step, cover: cover))
                            .font(.callout)
                            .fontWeight(isActive ? .medium : .regular)
                            .foregroundStyle(isActive ? .primary : (isDone ? .secondary : .tertiary))
                            .lineLimit(2)
                            .accessibilityValue(isDone ? "Done" : (isActive ? "In progress" : ""))
                        if isActive && step == .checking,
                           case .downloading(let done, let total) = supervisor.runtimePacks.state(for: .linuxVM),
                           total > 0 {
                            HStack(spacing: 8) {
                                ProgressView(value: Double(done), total: Double(total))
                                    .controlSize(.small)
                                    .accessibilityLabel("Download")
                                Button("Cancel") {
                                    supervisor.send(.stop)
                                }
                                .buttonStyle(.borderless)
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(.secondary)
                            }
                        }
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func stepLabel(_ step: Supervisor.StartStep, cover: Bool) -> String {
        if step == .checking {
            switch supervisor.runtimePacks.state(for: .linuxVM) {
            case .downloading(let done, let total):
                let doneText = ByteCountFormatter.string(fromByteCount: done, countStyle: .file)
                let totalText = ByteCountFormatter.string(fromByteCount: total, countStyle: .file)
                return "Downloading the sandbox (\(doneText) / \(totalText))…"
            case .extracting:
                return "Checking the sandbox…"
            default:
                break
            }
        }
        return step.detail(cover: cover)
    }
}

/// In a wallet while Cloak is not running: Cloak's state in words and the
/// way on beside it. Start while paused or ready; a failure's fix (`Fix`),
/// or, with none, its remedy in words; a live step-by-step startup checklist
/// while Cloak starts, or a spinner while it stops.
struct StartRow: View {
    let supervisor: Supervisor
    /// The download of the model that rewords.
    let download: ModelDownload
    let showDetails: () -> Void

    var body: some View {
        let phase = supervisor.phase
        let fix = phase.reason.flatMap { Fix(for: $0, download: download) }
        if phase.state == .preparing {
            let stepIndex = (supervisor.startStep?.rawValue ?? 0) + 1
            let stepTotal = Supervisor.StartStep.allCases.count
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Text("Starting Cloak")
                        .font(.subheadline.weight(.semibold))
                    Spacer()
                    Text("Step \(stepIndex) of \(stepTotal)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                }
                StartupProgressView(supervisor: supervisor)
            }
            .padding(.vertical, 2)
        } else {
            let needsRewriter = (phase == .paused || phase == .ready) && download.state != .installed
            HStack(spacing: 8) {
                Text(needsRewriter ? (download.isUnderWay ? "Downloading the local rewriter…" : "Download the local rewriter to start.") : words(phase, fix: fix))
                    .foregroundStyle(.secondary)
                Spacer()
                if needsRewriter {
                    Button(download.isUnderWay ? "Downloading…" : "Download Model…", action: showDetails)
                        .buttonStyle(.borderedProminent)
                } else {
                    switch phase {
                    case .needsAttention:
                        switch fix {
                        case .start?: Button(Fix.start.title) { supervisor.send(.start) }
                        case .download(let underWay)?: Button(Fix.download(underWay: underWay).title, action: showDetails)
                        case .repair?: Button(Fix.repair.title) { download.repair() }
                        case .showModel?: Button(Fix.showModel.title, action: Fix.showModel)
                        case nil: EmptyView()
                        }
                    case .paused, .ready:
                        Button("Start") { supervisor.send(.start) }
                    case .preparing, .stopping, .running:
                        ProgressView()
                            .controlSize(.small)
                    }
                }
            }
        }
    }

    private func words(_ phase: Phase, fix: Fix?) -> String {
        switch phase {
        case .paused: "Cloak is paused."
        case .ready: "Cloak isn't running."
        case .preparing: "Cloak is starting."
        case .stopping(.restart): "Cloak is restarting."
        case .stopping: "Cloak is stopping."
        case .needsAttention(let reason):
            switch fix {
            case .start?, .download?, .repair?: reason.title(with: fix)
            // No button does it all, so the words say what to do.
            case .showModel?, nil: "\(reason.title) \(reason.remedy)"
            }
        case .running: "Cloak is running."
        }
    }
}

/// Pay-Per-Prompt's Venice provider sections (Decisions N5.1b, R5b, N1a):
/// dedicated Base USDC wallet (separate Keychain key from Tempo), Card / Apple
/// Pay funding straight to that local address, x402 credit top-up, optional
/// Venice API key, and Private/TEE model picker.
struct VeniceFundsSections: View {
    let venice: VeniceMode
    @Bindable var settings: AppSettings
    let running: Bool
    @State private var onRampTarget: CardOnRamp.Target?
    @State private var topUpText = "5"
    @State private var topUpError: String?
    @State private var pendingTopUp: Amount?
    @State private var apiKeyInput = ""
    @State private var keyBusy = false
    @State private var keyError: String?

    private static let onlyBaseUSDC =
        "Send USDC on Base only — other assets can't be recovered."

    var body: some View {
        Section {
            Picker("Pay with", selection: $settings.venicePays) {
                Text("Base USDC Wallet").tag(VeniceChat.Pays.wallet)
                Text("Venice account — DIEM / credits").tag(VeniceChat.Pays.key)
            }
            .pickerStyle(.segmented)
        } footer: {
            Text(
                settings.venicePays == .key
                    ? "Uses daily DIEM credits or account credits on your Venice Inference API key. No Base USDC wallet needed."
                    : "Separate wallet-funded x402 prepaid credit from Base USDC on this Mac (does not use Venice account DIEM credits)."
            )
            .foregroundStyle(.secondary)
        }

        if settings.venicePays == .wallet {
            walletSections
        } else {
            keySection
        }

        modelsSection
            .onChange(of: settings.venicePays) { _, next in
                if next == .key, running, venice.hasKey == true, venice.keyAccount == nil {
                    Task { await venice.refreshKeyAccount() }
                }
            }
            .sheet(item: $onRampTarget) { target in
                CardOnRampSheet(target: target) {
                    Task { await venice.refreshBalances() }
                }
            }
    }

    @ViewBuilder private var walletSections: some View {
        if let stop = venice.walletStop {
            Section {
                StopRow(
                    stop: stop,
                    viaTor: settings.tokenTor,
                    retry: running && venice.presence == .absent ? { Task { await venice.createWallet() } } : nil,
                    dismiss: { venice.dismissWalletStop() }
                )
            }
        }
        WalletPresenceGate(
            presence: venice.presence,
            readingLabel: "Reading Venice Base wallet…",
            unreadableLabel: "Cloak couldn't read the Venice wallet from Keychain.",
            absentHeader: "Venice Wallet",
            absentDescription: "Creates a local Base USDC wallet on this Mac — pay per prompt with no Venice account.",
            createButtonLabel: "Create Venice Wallet",
            canCreate: running,
            retry: { Task { await venice.findWallet() } },
            create: { Task { await venice.createWallet() } }
        ) { address in
            Section {
                WalletAddressRow(address: address, qrWarning: Self.onlyBaseUSDC)
                LabeledContent("Network", value: "Base (USDC)")
                Only(words: Self.onlyBaseUSDC)
                LabeledContent("Wallet USDC") {
                    if let funds = venice.funds {
                        Text("\(funds.dollars.formatted(.currency(code: "USD"))) USDC")
                            .monospacedDigit()
                    } else if venice.fundsFailed {
                        HStack(spacing: 6) {
                            Text("Couldn't read over Tor")
                                .foregroundStyle(.secondary)
                            if running {
                                Button("Try Again") { Task { await venice.refreshBalances() } }
                                    .controlSize(.small)
                            }
                        }
                    } else {
                        Unread(running: running, what: "Base USDC balance")
                    }
                }
                HStack(spacing: 8) {
                    ExportPrivateKeyButton(
                        title: "Venice Wallet",
                        address: address,
                        loadKey: { try VeniceWalletKeychain.key() })
                    Spacer(minLength: 0)
                    if CardOnRamp.isConfigured {
                        Button {
                            onRampTarget = .baseUSDC(address: address)
                        } label: {
                            Label("Add Funds", systemImage: "creditcard")
                        }
                        .buttonStyle(.borderedProminent)
                    }
                }
            } header: {
                Text("Venice Wallet")
            } footer: {
                Text("Beta: keep working balances small. Venice top-ups are gasless; moving unspent Base USDC out via an external wallet requires a small amount of Base ETH for gas. Stored in this Mac's Keychain (not synced to iCloud). [Wallet security & recovery](https://regents.sh/docs/cloak/wallets).")
                    .foregroundStyle(.secondary)
            }

            Section {
                LabeledContent("Credit Balance") {
                    if let usd = venice.credit?.usd {
                        Text(usd.formatted(.currency(code: "USD")))
                            .font(.title3.weight(.semibold))
                            .monospacedDigit()
                    } else if let stop = venice.accountStop {
                        Text(stop.kind.title)
                            .foregroundStyle(.secondary)
                    } else {
                        Unread(running: running, what: "Venice credit")
                    }
                }
                if running {
                    LabeledContent("Add Credit") {
                        HStack(spacing: 6) {
                            ForEach(["5", "10", "20"], id: \.self) { preset in
                                Button("$\(preset)") {
                                    topUpText = preset
                                    topUpError = nil
                                }
                                .controlSize(.small)
                                .buttonStyle(.bordered)
                                .tint(topUpText == preset ? .accentColor : nil)
                            }
                            Text("$").foregroundStyle(.secondary)
                            TextField("Amount", text: $topUpText, prompt: Text("5"))
                                .labelsHidden()
                                .font(.body.monospacedDigit())
                                .accessibilityLabel("Top-up amount in US dollars")
                                .frame(minWidth: 78, maxWidth: 110)
                                .onChange(of: topUpText) { topUpError = nil }
                            Button(venice.adding ? "Topping Up…" : "Top Up") { prepareTopUp() }
                                .disabled(venice.adding || venice.topUpUncertain)
                                .confirmationDialog(
                                    pendingTopUp.map { "Top Up \($0.dollars.formatted(.currency(code: "USD"))) to Venice Credit?" } ?? "Top Up Venice Credit?",
                                    isPresented: Binding(
                                        get: { pendingTopUp != nil },
                                        set: { if !$0 { pendingTopUp = nil } }
                                    ),
                                    titleVisibility: .visible
                                ) {
                                    if let amount = pendingTopUp {
                                        Button("Top Up \(amount.dollars.formatted(.currency(code: "USD")))") {
                                            pendingTopUp = nil
                                            Task { await venice.topUp(amount) }
                                        }
                                    }
                                    Button("Cancel", role: .cancel) { pendingTopUp = nil }
                                } message: {
                                    Text("Signs a gasless Base USDC transfer to Venice Credit. Top-ups are irreversible and non-refundable.")
                                }
                        }
                    }
                    if let least = venice.terms?.least {
                        Text("Minimum top-up: \(least.dollars.formatted(.currency(code: "USD"))) USDC on Base.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Text("Beta: Base USDC top-ups are irreversible on-chain transfers. Move only what you expect to spend.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    if let topUpError {
                        Text(topUpError)
                            .font(.caption)
                            .foregroundStyle(.red)
                    }
                    if let added = venice.added {
                        Label("Added \(added.credited.formatted(.currency(code: "USD"))) credit.", systemImage: "checkmark.circle.fill")
                            .foregroundStyle(.green)
                    } else if let settled = venice.topUpSettledNotice {
                        Label(settled, systemImage: "checkmark.circle.fill")
                            .foregroundStyle(.green)
                    }
                    if let pending = venice.uncertainTopUp {
                        TimelineView(.periodic(from: .now, by: 1)) { context in
                            let expired = context.date >= pending.expiresAt
                            let message: String = {
                                if expired {
                                    return "The earlier top-up authorization expired without changing balances. Verify live balances to unlock Top Up."
                                }
                                if pending.checkedUnchanged {
                                    let remaining = max(1, Int(pending.expiresAt.timeIntervalSince(context.date).rounded(.up)))
                                    let mins = remaining / 60
                                    let secs = remaining % 60
                                    let countdown = String(format: "%d:%02d", mins, secs)
                                    return "Balances haven't changed yet — your signed transfer may still settle on Base (authorization expires in \(countdown)). Verify again before retrying."
                                }
                                return "Top-up was submitted over Tor and may still settle on Base. Verify live balances before trying again."
                            }()
                            HStack(alignment: .top, spacing: 8) {
                                Label(message, systemImage: "exclamationmark.triangle.fill")
                                    .symbolRenderingMode(.multicolor)
                                    .font(.callout)
                                    .fixedSize(horizontal: false, vertical: true)
                                if running {
                                    Spacer(minLength: 4)
                                    Button("Verify Balances") { Task { await venice.refreshBalances() } }
                                        .controlSize(.small)
                                }
                            }
                        }
                    } else if let stop = venice.topUpStop {
                        Label("\(stop.kind.title): \(stop.kind.words)", systemImage: "exclamationmark.triangle.fill")
                            .symbolRenderingMode(.multicolor)
                            .font(.callout)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            } header: {
                Text("Venice Credit")
            }
        }
    }

    @ViewBuilder private var keySection: some View {
        if venice.hasKey == true {
            VeniceAccountCreditSection(
                venice: venice,
                running: running,
                activeModelID: venice.effectiveChoice?.id)
        }

        Section {
            if venice.hasKey == true {
                LabeledContent("Inference API Key") {
                    HStack(spacing: 8) {
                        StatusPill("Saved", .ready)
                        Button("Remove", role: .destructive) {
                            keyBusy = true
                            keyError = nil
                            Task {
                                do { try await venice.removeKey() } catch { keyError = "Couldn't remove key." }
                                keyBusy = false
                            }
                        }
                        .disabled(keyBusy)
                    }
                }
            } else if venice.hasKey == nil {
                HStack(spacing: 8) {
                    Text("Couldn't check Venice API key in Keychain.")
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button("Try Again") { Task { await venice.findKey() } }
                        .controlSize(.small)
                }
            } else {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Use recurring daily DIEM credits (or Venice account credits) with a standard Inference API key — no Base USDC wallet needed.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    VStack(alignment: .leading, spacing: 3) {
                        Text("1. Stake VVV to get sVVV, then lock sVVV to mint and stake DIEM on Venice for daily API credit.")
                        Text("2. Create an Inference API key (not an Admin key) on venice.ai/settings/api.")
                        Text("3. Optional: set a $0 USD spending limit on that key to keep spending on DIEM credits only.")
                    }
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    HStack(spacing: 14) {
                        Link("Manage staking", destination: VeniceAccountLinks.staking)
                        Link("Create Inference key", destination: VeniceAccountLinks.apiKeys)
                        Link("DIEM calculator", destination: VeniceAccountLinks.diemCalculator)
                    }
                    .font(.caption)
                }
                .padding(.vertical, 2)

                HStack(spacing: 8) {
                    SecureField("Venice Inference API key", text: $apiKeyInput, prompt: Text("Paste Venice Inference key"))
                        .labelsHidden()
                        .accessibilityLabel("Venice Inference API key")
                    Button("Save") {
                        let trimmed = apiKeyInput.trimmingCharacters(in: .whitespacesAndNewlines)
                        guard !trimmed.isEmpty else { return }
                        keyBusy = true
                        keyError = nil
                        Task {
                            do {
                                try await venice.saveKey(trimmed)
                                apiKeyInput = ""
                            } catch {
                                keyError = "Couldn't save key to Keychain."
                            }
                            keyBusy = false
                        }
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(keyBusy || apiKeyInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            if let keyError {
                Text(keyError)
                    .font(.caption)
                    .foregroundStyle(.red)
            }
        } header: {
            Text(venice.hasKey == true ? "API Key" : "Connect Venice Account (DIEM / Credits)")
        } footer: {
            if venice.hasKey == true {
                Text("Stored in this Mac's Keychain only (never synced to iCloud). Use an Inference-only key, not an Admin key.")
                    .foregroundStyle(.secondary)
            }
        }
    }

    @ViewBuilder private var modelsSection: some View {
        Section {
            let offered = venice.offered
            if !offered.isEmpty {
                let selectedID = Binding<String>(
                    get: { venice.effectiveChoice?.id ?? offered[0].id },
                    set: { id in
                        if let model = offered.first(where: { $0.id == id }) {
                            settings.veniceModel = VeniceChoice(id: model.id, name: model.name, tier: model.tier)
                        }
                    })
                let selectedLabel = offered.first { $0.id == selectedID.wrappedValue }.map(modelLabel)
                SettingsMenuRow("Model", value: selectedLabel ?? selectedID.wrappedValue, selection: selectedID) {
                    ForEach(offered) { model in
                        Text(modelLabel(model))
                            .tag(model.id)
                    }
                }
                .tip("Prices per million tokens (in | out). Only Private and TEE models are listed by default.")
            } else if let stop = venice.listStop {
                HStack {
                    Text("Couldn't load Venice models (\(stop.kind.title)).")
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button("Try Again") { Task { await venice.refreshModels() } }
                }
            } else if running {
                LabeledContent("Model") {
                    ProgressView()
                        .controlSize(.small)
                }
            } else {
                Text("Start Cloak to load Venice models.")
                    .foregroundStyle(.secondary)
            }
        } header: {
            Text("Model")
        } footer: {
            Text("Powered by [Venice AI](https://venice.ai) ([Docs](https://docs.venice.ai) · [GitHub](https://github.com/veniceai)).")
                .foregroundStyle(.secondary)
        }
    }

    private func modelLabel(_ model: VeniceModel) -> String {
        let inPrice = Money.price(model.input)
        let outPrice = Money.price(model.output)
        return "\(model.name) [\(model.tier.name)] · \(inPrice) | \(outPrice)"
    }

    private func prepareTopUp() {
        guard let amount = Amount(dollars: topUpText) else {
            topUpError = "Enter a valid dollar amount (e.g. 5)."
            return
        }
        if let least = venice.terms?.least, amount < least {
            topUpError = "Minimum top-up is \(least.dollars.formatted(.currency(code: "USD"))) USDC on Base."
            return
        }
        if let funds = venice.funds, amount > funds {
            topUpError = "Not enough Base USDC in this wallet (\(funds.dollars.formatted(.currency(code: "USD"))) available)."
            return
        }
        topUpError = nil
        pendingTopUp = amount
    }
}

/// The wallet that pays for Private Cloud chats through Boundless, Agent on or off.
struct WalletSections: View {
    let wallet: Wallet
    let running: Bool

    var body: some View {
        if let stop = wallet.stop ?? wallet.readStop {
            let canRetryRead = wallet.stop == nil && running && wallet.presence.address != nil
            Section {
                StopRow(
                    stop: stop,
                    viaTor: wallet.settings.tokenTor,
                    retry: canRetryRead ? { Task { await wallet.refresh() } } : nil,
                    dismiss: { wallet.dismiss() }
                )
            }
        }
        WalletPresenceGate(
            presence: wallet.presence,
            readingLabel: "Reading Boundless wallet…",
            unreadableLabel: "Cloak couldn't read the wallet.",
            absentHeader: nil,
            absentDescription: "Cloak makes one wallet on this Mac. You add funds to it, and it pays for each chat you send.",
            createButtonLabel: "Create Wallet",
            canCreate: running,
            retry: { Task { await wallet.find() } },
            create: { Task { await wallet.create() } }
        ) { address in
            Account(wallet: wallet, address: address, running: running)
            Holding(wallet: wallet, running: running)
            Models(wallet: wallet)
        }
        BoundlessAttributionSection(settings: wallet.settings)
    }
}

/// Explicit opt-in Boundless HTTP `User-Agent: Cloak` attribution setting.
/// Off by default; hard-blocked and disabled outside `.privateCloud`.
private struct BoundlessAttributionSection: View {
    @Bindable var settings: AppSettings

    var body: some View {
        let allowed = settings.securityProfile.allowsBoundlessAttribution
        Section {
            Toggle(isOn: $settings.boundlessAttribution) {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 2) {
                        Text("Credit Cloak")
                        InfoButton(
                            "About Attribution",
                            note: "Adds the header User-Agent: Cloak to Boundless chat requests only, never to Anon Inference, NEAR, Venice or wallet reads. Local only and Anon only turn it off."
                        )
                    }
                    Text("Lets Boundless count Cloak's total spend toward community discounts. No user ID or prompts are logged.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .disabled(!allowed)
            if !allowed {
                Label(
                    "\(settings.securityProfile.title) turns this off.",
                    systemImage: "lock.fill"
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }
        } header: {
            Text("Attribution")
        } footer: {
            Text("Off by default. Only Boundless chat requests carry it.")
                .foregroundStyle(.secondary)
        }
    }
}

/// In place of an amount the network hasn't shown since Cloak opened: a
/// dash, with why as its help, anywhere on the row's value side. The wallet
/// is read only while Cloak runs, so nothing leaves this Mac for it while
/// Cloak is paused.
private struct Unread: View {
    let running: Bool
    /// What would be here: "wallet balance" or "deposit".
    let what: String

    var body: some View {
        let why = running ? "Not read yet." : "Start Cloak to load the \(what)."
        Text("—")
            .frame(maxWidth: .infinity, alignment: .trailing)
            .contentShape(.rect)
            .tip(why)
            .accessibilityLabel(why)
    }
}

/// How a NEAR Private AI chat is paid for: the owner's own key from NEAR AI
/// Cloud, whether one is saved, asked of the keychain as the NEAR pane asks
/// it (never the key itself), with the way to that pane beside it; and,
/// once NEAR has counted any of its answers, the chat's tokens in and out,
/// added up. Counts only, never a price.
struct NearPayment: View {
    let mode: NearMode
    /// The chat's, added up; nil while no answer has counts.
    let tokens: Tokens?
    let openSettings: () -> Void
    /// This row's own read of whether a key is kept stopped.
    @State private var unread = false

    var body: some View {
        Section {
            LabeledContent("Key") {
                HStack(spacing: 6) {
                    StatusPill(key.word, key.tone)
                    if unread {
                        SymbolButton("Try Again", symbol: "arrow.clockwise") { Task { await read() } }
                            .overhanging()
                    }
                    if mode.hasKey == false {
                        Button("Set Up Key…", action: openSettings)
                            .controlSize(.small)
                    } else {
                        SymbolButton("Open Settings", symbol: "gearshape", action: openSettings)
                            .overhanging()
                    }
                }
            }
            LabeledContent {
                Text(mode.selectedModel.name)
                    .foregroundStyle(.secondary)
            } label: {
                HStack(spacing: 2) {
                    Text("Model")
                    InfoButton(
                        "About Model",
                        note: "Hardware attestation verifies the enclave server and its Ed25519 key, not the model weights. Switch NEAR AI models in NEAR AI settings or the Chat Run on menu."
                    )
                }
            }
            if let tokens {
                LabeledContent("Tokens", value: String(localized: "\(tokens.input) in, \(tokens.output) out"))
                if let inRate = mode.selectedModel.inputPricePerMillion,
                   let outRate = mode.selectedModel.outputPricePerMillion
                {
                    let est = CloudUsageReceipt.forNearCompletion(
                        promptTokens: tokens.input,
                        answerTokens: tokens.output,
                        inputPerMillionUSD: Decimal(inRate),
                        outputPerMillionUSD: Decimal(outRate))
                    if let micro = est.computeValueMicroUSD {
                        LabeledContent("Estimated Usage") {
                            Text("~\(ArcUSDC(microUnits: micro).formattedUSD) (account)")
                                .monospacedDigit()
                                .foregroundStyle(.secondary)
                        }
                    }
                }
            }
        } footer: {
            Text("Paid with your key from [NEAR AI Cloud](https://cloud.near.ai) ([NEAR AI Gateway](https://gateway.near.ai) · [Trace Commons](https://github.com/TraceCommons/trace-commons)).")
                .foregroundStyle(.secondary)
        }
        .task { await read() }
    }

    private func read() async {
        unread = false
        do {
            try await mode.find()
        } catch {
            unread = true
        }
    }

    private var key: (word: String, tone: Tone) {
        if unread { return ("Couldn't check", .attention) }
        return switch mode.hasKey {
        case true?:
            switch mode.keyVerification {
            case .verified: ("Verified", .ready)
            case .rejected: ("Key rejected", .blocked)
            case .unchecked: ("Saved", .off)
            }
        case false?: ("Not saved", .attention)
        case nil: ("Checking", .working)
        }
    }
}

/// Where to add funds, with what alone may be sent there, and what is
/// there.
private struct Account: View {
    let wallet: Wallet
    let address: String
    let running: Bool
    @State private var onRampTarget: CardOnRamp.Target?
    /// The wallet pays in USDC.e on Tempo and sends nothing else.
    private static let only = "Send USDC.e on Tempo only — other assets can't be recovered."

    var body: some View {
        Section {
            WalletAddressRow(address: address, qrWarning: Self.only)
            LabeledContent("Asset") {
                HStack(spacing: 4) {
                    Text("USDC.e · Tempo")
                    BoundlessTempoButton()
                }
            }
            Only(words: Self.only)
            if let look = wallet.look {
                if look.providerUnreachable == true {
                    Label("Boundless API is unreachable over Tor. On-chain Tempo balance and emergency Withdraw are still available below.", systemImage: "exclamationmark.triangle.fill")
                        .symbolRenderingMode(.multicolor)
                        .font(.caption)
                } else if !look.setup {
                    Label("The provider no longer names USDC.e on Tempo. Don't add funds.", systemImage: "exclamationmark.triangle.fill")
                        .symbolRenderingMode(.multicolor)
                }
                LabeledContent("Balance") {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(look.balance.text)
                            .monospacedDigit()
                        if let checkedAt = wallet.checkedAt {
                            TimelineView(.everyMinute) { context in
                                Text(VeniceAccountCreditSection.freshnessText(checkedAt: checkedAt, now: context.date))
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                }
                if wallet.lacksFunds {
                    Text("Add at least \(look.least.text) plus a small buffer (e.g. 1.05 USDC.e) — Tempo uses USDC.e for gas fees.")
                        .foregroundStyle(.secondary)
                        .font(.caption)
                }
            } else {
                LabeledContent("Balance") { Unread(running: running, what: "wallet balance") }
            }
            HStack(spacing: 8) {
                ExportPrivateKeyButton(
                    title: "Boundless Wallet",
                    address: address,
                    loadKey: { try WalletKeychain.key() })
                Spacer(minLength: 0)
                if CardOnRamp.isConfigured {
                    Button {
                        onRampTarget = .tempoUSDCe(address: address)
                    } label: {
                        Label("Add Funds", systemImage: "creditcard")
                    }
                    .buttonStyle(.borderedProminent)
                }
            }
        } header: {
            Text("Wallet")
        } footer: {
            Text("Beta: keep working balances small. Private-key backup recovers wallet USDC.e only — close or withdraw any active channel before wiping or switching Macs (keys never sync to iCloud). [Wallet security & recovery](https://regents.sh/docs/cloak/wallets).")
                .foregroundStyle(.secondary)
        }
        .sheet(item: $onRampTarget) { target in
            CardOnRampSheet(target: target) {
                Task { await wallet.refresh() }
            }
        }
    }
}

/// Shared beta and self-custody notice displayed above wallet transfer and deposit flows.
struct BetaWalletNotice: View {
    var includeZkAPILimit: Bool = false

    private static var versionLabel: String {
        let version = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "0.5"
        return "Cloak v\(version)"
    }

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(.orange)
                .padding(.top, 1)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Text("Wallet Notice")
                        .font(.callout.weight(.semibold))
                    StatusPill("Beta", .attention)
                }
                Text(
                    includeZkAPILimit
                        ? "\(Self.versionLabel) is beta software and has not been independently audited. Keep balances small, back up or withdraw funds before wiping your Mac, and note the 30-day protocol limit on untouched Anon Inference deposits. [Wallet security & recovery guide](https://regents.sh/docs/cloak/wallets)."
                        : "\(Self.versionLabel) is beta software and has not been independently audited. Keep balances small — wallet keys stay on this Mac only (never synced to iCloud), so wiping or losing this Mac without a backup permanently loses funds. [Wallet security & recovery guide](https://regents.sh/docs/cloak/wallets)."
                )
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.vertical, 2)
    }
}

/// Touch ID / Mac-password-gated private key export for Cloak's local EVM
/// wallets (Venice Base & Boundless Tempo). Key bytes are read only after
/// `LAContext` authentication succeeds and cleared from memory on dismiss.
struct ExportPrivateKeyButton: View {
    let title: String
    let address: String
    let loadKey: @Sendable () throws -> Data

    @State private var revealedHex: String?
    @State private var errorMessage: String?
    @State private var authenticating = false
    @State private var copied = false

    var body: some View {
        HStack(spacing: 8) {
            Button {
                authenticateAndReveal()
            } label: {
                Label("Export Private Key…", systemImage: "key")
            }
            .controlSize(.small)
            .disabled(authenticating)
            if let errorMessage {
                Text(errorMessage)
                    .font(.caption)
                    .foregroundStyle(.orange)
            }
        }
        .popover(
            isPresented: Binding(
                get: { revealedHex != nil },
                set: { shown in
                    if !shown {
                        revealedHex = nil
                        copied = false
                    }
                }),
            arrowEdge: .bottom
        ) {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 6) {
                    Image(systemName: "exclamationmark.shield.fill")
                        .foregroundStyle(.orange)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 1) {
                        Text("Private Key")
                            .font(.headline)
                        Text(title)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                Text("Anyone with this key can spend funds at \(address). Store it in a password manager or offline backup — never share it or paste it into any chat.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)

                if let hex = revealedHex {
                    Text(hex)
                        .font(.system(.caption, design: .monospaced))
                        .textSelection(.enabled)
                        .padding(8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
                }

                HStack {
                    Button {
                        if let hex = revealedHex {
                            let pasteboard = NSPasteboard.general
                            pasteboard.prepareForNewContents(with: .currentHostOnly)
                            let item = NSPasteboardItem()
                            item.setString(hex, forType: .string)
                            item.setData(Data(), forType: NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType"))
                            item.setData(Data(), forType: NSPasteboard.PasteboardType("org.nspasteboard.TransientType"))
                            pasteboard.writeObjects([item])
                            let copiedChangeCount = pasteboard.changeCount
                            copied = true
                            Task {
                                try? await Task.sleep(for: .seconds(60))
                                if NSPasteboard.general.changeCount == copiedChangeCount {
                                    NSPasteboard.general.clearContents()
                                }
                            }
                        }
                    } label: {
                        Label(copied ? "Copied (clears in 60s)" : "Copy Private Key", systemImage: copied ? "checkmark" : "doc.on.doc")
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    Spacer()
                    Button("Hide") {
                        revealedHex = nil
                        copied = false
                    }
                    .controlSize(.small)
                }
            }
            .padding(14)
            .frame(width: 390)
        }
        .onDisappear {
            revealedHex = nil
            copied = false
        }
    }

    private func authenticateAndReveal() {
        authenticating = true
        errorMessage = nil
        let reason = "Authenticate to export your \(title) private key."
        let readKey = loadKey
        Task {
            let context = LAContext()
            var authError: NSError?
            let canAuth = context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &authError)
            guard canAuth else {
                authenticating = false
                errorMessage = "Device authentication unavailable."
                return
            }
            do {
                let passed = try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)
                guard passed else {
                    authenticating = false
                    return
                }
                let keyData = try await Task.detached(priority: .userInitiated) {
                    try readKey()
                }.value
                let hex = "0x" + keyData.map { String(format: "%02x", $0) }.joined()
                revealedHex = hex
            } catch let laError as LAError where laError.code == .userCancel || laError.code == .appCancel || laError.code == .systemCancel {
                // Silent cancel.
            } catch {
                errorMessage = "Couldn't read wallet key."
            }
            authenticating = false
        }
    }
}

/// What alone may be sent to a wallet's address, said where the address is
/// copied from: a wrong coin or a wrong network sent there is beyond the
/// app's reach.
struct Only: View {
    let words: String

    var body: some View {
        Label(words, systemImage: "exclamationmark.triangle.fill")
            .symbolRenderingMode(.multicolor)
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// The address as a QR code, for a phone's wallet to scan, in a popover
/// from the button beside Copy, with the address in full under it to check
/// against, and under that what alone may be sent to it. Shown only.
struct CodeButton: View {
    let address: String
    let only: String
    @State private var open = false
    /// The button's square, which grows with its symbol.
    @ScaledMetric(relativeTo: .body) private var buttonSide: CGFloat = 24

    var body: some View {
        Button {
            open.toggle()
        } label: {
            Label("Show QR Code", systemImage: "qrcode")
                .labelStyle(.iconOnly)
                .frame(width: buttonSide, height: buttonSide)
                .contentShape(.rect)
        }
        .buttonStyle(.borderless)
        .hover(Circle())
        .tip("Show QR Code")
        .popover(isPresented: $open, arrowEdge: .bottom) {
            if let code = QRCode.image(for: address) {
                let side = CGFloat(code.width) * QRCode.point
                VStack(spacing: 10) {
                    // A whole number of pixels per module at any display
                    // scale, and no smoothing, so each module's edge is sharp.
                    Image(code, scale: 1, label: Text("QR code of the address"))
                        .interpolation(.none)
                        .resizable()
                        .frame(width: side, height: side)
                        .clipShape(.rect(cornerRadius: 6))
                    Text(address)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: max(side, 260))
                    Only(words: only)
                        .font(.caption)
                        .frame(maxWidth: max(side, 260))
                }
                .padding(16)
            }
        }
    }
}

/// A QR code of exactly a text, one pixel per module, black on white inside
/// a white quiet zone at least four modules wide, white in light and dark
/// alike, since that is what a camera reads.
enum QRCode {
    /// The points each module takes on screen.
    static let point: CGFloat = 5

    static func image(for text: String) -> CGImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage, let code = CIContext().createCGImage(output, from: output.extent) else { return nil }
        // CoreImage leaves a margin of one module; four more make the quiet
        // zone.
        let quiet = 4
        let side = code.width + 2 * quiet
        guard let context = CGContext(
            data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue)
        else { return nil }
        context.setFillColor(gray: 1, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: side, height: side))
        context.interpolationQuality = .none
        context.draw(code, in: CGRect(x: quiet, y: quiet, width: code.width, height: code.height))
        return context.makeImage()
    }
}

/// The deposit chats are paid from, at the size the provider suggests: what
/// it holds, and, while Cloak runs, the two ways to end it, side by side at
/// the right. What each does is its help; why one is off is beside them.
private struct Holding: View {
    let wallet: Wallet
    let running: Bool

    var body: some View {
        let look = wallet.look
        // A deposit the network shows closed is already forgotten.
        let deposit = look?.deposit.flatMap { $0.gone == true ? nil : $0 }
        let none = look != nil && deposit == nil
        Section {
            LabeledContent("Amount") {
                if let deposit {
                    Text("\(deposit.deposit.text), \(deposit.spent.text) spent")
                } else if none {
                    Text("None")
                } else {
                    Unread(running: running, what: "deposit")
                }
            }
            if running {
                ending(deposit, unread: look == nil, none: none)
            }
        } header: {
            Text("Deposit")
        } footer: {
            Text("Beta: Boundless opens an on-chain Tempo USDC.e payment channel. Close or withdraw unspent funds before switching Macs. [Wallet security & recovery](https://regents.sh/docs/cloak/wallets).")
                .foregroundStyle(.secondary)
        }
    }

    /// Close and Withdraw, and why either is off.
    private func ending(_ deposit: Look.Deposit?, unread: Bool, none: Bool) -> some View {
        TimelineView(.everyMinute) { context in
            let wait = deposit?.withdrawAt.map { Date(timeIntervalSince1970: TimeInterval($0)) }
            let waiting = wait.map { context.date < $0 } ?? false
            let withdraw = wait == nil
                ? "Without the provider: asks the network to close it, then returns it to the wallet 15 minutes later."
                : "Returns it to the wallet now."
            HStack {
                if none {
                    Text("Nothing to refund.")
                        .foregroundStyle(.secondary)
                } else if waiting, let wait {
                    Text("Ready at \(wait.formatted(date: .omitted, time: .shortened)).")
                        .foregroundStyle(.secondary)
                }
                Spacer()
                let providerDown = wallet.look?.providerUnreachable == true
                Button(wallet.mutation == .closing ? "Closing…" : "Close") { Task { await wallet.close() } }
                    .disabled(unread || none || providerDown || wallet.mutating)
                    .tip(providerDown ? "Boundless API is unreachable over Tor. Use Withdraw instead." : "Refunds what's unspent.")
                    .accessibilityHint("Refunds what's unspent.")
                Button(wallet.mutation == .withdrawing ? "Submitting…" : "Withdraw") { Task { await wallet.withdraw() } }
                    .disabled(unread || none || waiting || wallet.mutating)
                    .tip(withdraw)
                    .accessibilityHint(withdraw)
            }
        }
    }
}

/// The model chats go to, with its price; which price is which is its help.
private struct Models: View {
    @Bindable var wallet: Wallet

    var body: some View {
        let models = (wallet.look?.models ?? []).sorted { $0.pricing.output < $1.pricing.output }
        let selectedLabel = models.first { $0.id == wallet.model }.map {
            "\($0.id): \(Money.price($0.pricing.input)) | \(Money.price($0.pricing.output))"
        }
        Section {
            SettingsMenuRow("Model", value: selectedLabel ?? wallet.model, selection: $wallet.model) {
                if selectedLabel == nil {
                    Text(wallet.model).tag(wallet.model)
                }
                ForEach(models) { model in
                    let input = Money.price(model.pricing.input), output = Money.price(model.pricing.output)
                    Text("\(model.id): \(input) | \(output)")
                        // Read aloud, a bar says nothing of which side is which.
                        .accessibilityLabel("\(model.id), \(input) in, \(output) out")
                        .tag(model.id)
                }
            }
            .tip("Prices per million tokens: in | out.")
            .accessibilityHint("Prices per million tokens, in and out.")
        } footer: {
            Text("Powered by [Boundless](https://boundless.network) on [Tempo](https://tempo.xyz) via [MPP](https://mpp.dev) ([GitHub](https://github.com/tempoxyz/mpp-rs)).")
                .foregroundStyle(.secondary)
        }
    }
}

/// Why a request stopped, in plain words. In a chat, one the wallet fixes
/// (no funds, or a model that can't be used) comes with the way there.
struct StopRow: View {
    let stop: RemoteStop
    var viaTor: Bool = true
    var showWallet: (() -> Void)?
    var retry: (() -> Void)?
    let dismiss: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "exclamationmark.circle.fill")
                .foregroundStyle(.orange)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(stop.title(viaTor: viaTor))
                    .fontWeight(.medium)
                Text(stop.words(viaTor: viaTor))
                    .foregroundStyle(.secondary)
            }
            Spacer()
            if stop.code == .noFunds || stop.code == .modelUnavailable, let showWallet {
                Button("Funds…", action: showWallet)
            }
            if let retry {
                Button("Try Again", action: retry)
            }
            Button("Dismiss", systemImage: "xmark", action: dismiss)
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
                .hover(Circle(), outset: 4)
                .tip("Dismiss")
        }
    }
}

extension RemoteStop {
    func title(viaTor: Bool) -> String {
        switch code {
        case .noFunds: "Insufficient funds"
        case .walletRefused: "Wallet declined"
        case .modelUnavailable: "Model unavailable"
        case .torDown: viaTor ? "Tor connection failed" : "Connection failed"
        case .torExitBlocked: viaTor ? "Tor exit blocked" : "Blocked by provider"
        case .answerRefused: "No answer"
        case .failed: viaTor ? "Failed over Tor" : "Request failed"
        case .unreachable: viaTor ? "Not running" : "Direct helper unavailable"
        }
    }

    func words(viaTor: Bool) -> String {
        switch code {
        case .noFunds: "Add USDC.e on Tempo to the wallet, then try again."
        case .walletRefused: "The provider declined this wallet."
        case .modelUnavailable: "This model can't be used now. Pick another in Funds."
        case .torDown:
            viaTor
                ? "Tor couldn't reach the network (slow or dropped Tor circuit). Try again for a fresh Tor exit."
                : "Couldn't reach the network over direct HTTPS. Check your internet connection and try again."
        case .torExitBlocked:
            viaTor
                ? "The provider's firewall blocked this Tor exit node. Try again to switch to a fresh Tor circuit."
                : "The provider's firewall rejected the request. Try again in a moment."
        case .answerRefused: "The model declined to answer."
        case .failed:
            viaTor
                ? "No complete response came back over Tor. Try again for a fresh Tor circuit."
                : "No complete response came back. Try again."
        case .unreachable:
            viaTor
                ? "Start Cloak, then try again."
                : "Couldn't reach Cloak's direct sender helper. Try again or enable Tor."
        }
    }
}

extension Amount {
    /// "1.00 USDC.e"
    var text: String {
        "\(dollars.formatted(.number.precision(.fractionLength(2...6)))) USDC.e"
    }
}
