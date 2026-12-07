import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

/// Unified Wallets settings pane focused strictly on balances, self-custodial
/// funding status, encrypted `.cloakvault` backup, and the Arc / Circle USDC bridge.
/// Provider-specific setup (keys, models, Tor toggles) lives on equal footing in
/// Settings → Cloud.
struct WalletsPane: View {
    @Bindable var wallet: Wallet
    let veniceMode: VeniceMode
    let surplusMode: SurplusMode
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
    @State private var showInspectBridgeAndBackup = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// A provider's symbol column, which grows with its name.
    @ScaledMetric(relativeTo: .body) private var providerSymbolWidth: CGFloat = 18

    /// A provider's line in the overview: what it holds, or a state word.
    private enum OverviewStatus {
        case amount(String)
        case state(String, Tone)
    }

    private var boundlessStatus: OverviewStatus {
        if let deposit = wallet.look?.deposit, deposit.gone != true, deposit.left.units > 0 {
            return .amount("\(deposit.left.text) active")
        }
        if let balance = wallet.look?.balance {
            return .amount("\(balance.text) Tempo")
        }
        if wallet.readStop != nil {
            return .state("Check failed", .attention)
        }
        return Self.walletState(wallet.presence)
    }

    private var nearStatus: OverviewStatus {
        switch nearMode.hasKey {
        case true:
            switch nearMode.keyVerification {
            case .verified: .state("Verified", .ready)
            case .rejected: .state("Key rejected", .blocked)
            case .unchecked: .state("Key saved", .off)
            }
        case false: .state("Key missing", .attention)
        case nil: .state("Checking", .working)
        }
    }

    private var surplusStatus: OverviewStatus {
        if settings.surplusPays == .key {
            if let usd = surplusMode.keyAccount?.usd {
                return .amount("API key · \(usd.formatted(.currency(code: "USD")))")
            }
            return surplusMode.hasKey == true ? .state("Key saved", .ready) : .state("Key missing", .attention)
        }
        if let funds = surplusMode.funds {
            return .amount("\(funds.text) Base")
        }
        return Self.walletState(surplusMode.presence)
    }

    private var veniceStatus: OverviewStatus {
        if settings.venicePays == .key {
            switch veniceMode.accountReadiness() {
            case .ready(let account):
                if let diem = account.diem, diem > 0 {
                    if let usd = account.usd, usd > 0 {
                        return .amount("\(VeniceAccountCreditSection.formatDIEM(diem)) DIEM · \(usd.formatted(.currency(code: "USD")))")
                    }
                    return .amount("\(VeniceAccountCreditSection.formatDIEM(diem)) DIEM")
                }
                if let usd = account.usd, usd > 0 {
                    return .amount("\(usd.formatted(.currency(code: "USD"))) credit")
                }
                if let bundled = account.bundledCredits, bundled > 0 {
                    return .amount("\(bundled.formatted(.currency(code: "USD"))) bundled")
                }
                return .state("Ready", .ready)
            case .zeroCredit:
                return .state("No credit", .attention)
            case .expired:
                return .state("Key expired", .blocked)
            case .accessDenied:
                return .state("Access denied", .blocked)
            case .checkFailed:
                return .state("Check failed", .attention)
            case .uncheckedSaved:
                return .state("Key saved", .off)
            case .noKey:
                return .state("Key missing", .attention)
            case .keychainUnreadable:
                return .state("Unavailable", .attention)
            }
        }
        if let usd = veniceMode.credit?.usd, usd > 0 {
            return .amount("\(usd.formatted(.currency(code: "USD"))) credit")
        }
        if let funds = veniceMode.funds {
            return .amount("\(funds.text) Base")
        }
        return Self.walletState(veniceMode.presence)
    }

    private var zkAPIStatus: OverviewStatus {
        if payer.state == .taken {
            return .state("Deposit closed", .attention)
        }
        if payer.band(at: .now) == .due {
            return .state("Deposit expired", .blocked)
        }
        if let balance = payer.withdrawal?.privateBalance, balance > 0 {
            return .amount("\(Ether.text(gwei: balance)) deposit")
        }
        if let funding = payer.funding, let eth = Ether.text(wei: funding.ethBalance) {
            return .amount("\(eth) wallet")
        }
        if payer.readStop != nil {
            return .state("Check failed", .attention)
        }
        return supervisor.phase == .running ? .state("No deposit", .off) : .state("Stopped", .off)
    }

    private static func walletState(_ presence: WalletPresence) -> OverviewStatus {
        switch presence {
        case .held: .state("Ready", .ready)
        case .absent: .state("Not created", .off)
        case .creating: .state("Creating", .working)
        case .looking: .state("Checking", .working)
        case .unreadable: .state("Unavailable", .attention)
        }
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
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 6) {
                                HStack(spacing: 8) {
                                    Text("Wallets")
                                        .font(.headline)
                                    StatusPill("Off", .off)
                                }
                                Text("\(settings.securityProfile.title) turns off wallets and cloud keys. Choose \(SecurityProfile.anonCloud.title) or \(SecurityProfile.privateCloud.title) to use them.")
                                    .font(.callout)
                                    .foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                                Button("Open Connections…", action: showGeneral)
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
                    surplusMode: surplusMode,
                    arcMode: arcMode,
                    payer: payer,
                    nearMode: nearMode
                )
                Form {
                    UnifiedBalanceCard(
                        summary: unified,
                        primaryActionTitle: (running || tokenReady) ? "Refresh All" : nil,
                        primaryAction: (running || tokenReady) ? { refreshAll() } : nil
                    )

                    if settings.securityProfile.allowsTokenInference && settings.venicePays == .key && veniceMode.hasKey == true {
                        VeniceAccountCreditSection(
                            venice: veniceMode,
                            running: tokenReady,
                            compact: true
                        ) {
                            openCloudProvider(.venice)
                        }
                    }

                    if !running {
                        Section {
                            StartRow(supervisor: supervisor, download: download, showDetails: showStatus)
                        }
                    }

                    // One row for each of the five cloud providers.
                    Section {
                        if settings.securityProfile.allowsTokenInference {
                            walletOverviewRow(
                                provider: .boundless,
                                rail: "Pays per message in USDC on Tempo",
                                status: boundlessStatus
                            )
                        }
                        if settings.securityProfile.allowsNear {
                            walletOverviewRow(
                                provider: .near,
                                rail: "Your NEAR AI key",
                                status: nearStatus
                            )
                        }
                        if settings.securityProfile.allowsTokenInference {
                            walletOverviewRow(
                                provider: .surplus,
                                rail: settings.surplusPays == .key ? "Your Surplus API key" : "Pays per prompt in USDC on Base (x402)",
                                status: surplusStatus
                            )
                        }
                        if settings.securityProfile.allowsTokenInference {
                            walletOverviewRow(
                                provider: .venice,
                                rail: settings.venicePays == .key ? "Venice account — DIEM / credits" : "Pays in USDC on Base",
                                status: veniceStatus
                            )
                        }
                        if settings.securityProfile.allowsZkAPI {
                            walletOverviewRow(
                                provider: .zkapi,
                                rail: "Pays in ETH with unlinkable proofs",
                                status: zkAPIStatus
                            )
                        }
                    } header: {
                        Text("Providers")
                    } footer: {
                        Text("Keys, balances, models, and Tor routing live together inside each provider's tab.")
                            .foregroundStyle(.secondary)
                    }

                    // Two-tier progressive disclosure: Arc Bridge, Cross-Rail Bridge,
                    // encrypted .cloakvault backup, and terms stay one click deeper.
                    Section {
                        DisclosureGroup(
                            isExpanded: Binding(
                                get: { showInspectBridgeAndBackup },
                                set: { next in
                                    withAnimation(reduceMotion ? nil : Motion.settle) {
                                        showInspectBridgeAndBackup = next
                                    }
                                }
                            )
                        ) {
                            BetaWalletNotice(includeZkAPILimit: true)
                            VStack(alignment: .leading, spacing: 8) {
                                Text("All Cloak wallets stay on this Mac only (never synced to iCloud).")
                                    .font(.callout)
                                    .foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                                HStack(spacing: 8) {
                                    if settings.securityProfile == .privateCloud {
                                        Button {
                                            showingCrossRailBridge = true
                                        } label: {
                                            Label("Bridge…", systemImage: "arrow.left.arrow.right")
                                        }
                                        .buttonStyle(.borderedProminent)
                                        .controlSize(.small)
                                        .tip("Move funds between Arc USDC, Venice Base USDC (gasless), Boundless Tempo USDC.e and Anon Inference ETH in 1–5 seconds through Relay.link.")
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
                                    Spacer(minLength: 0)
                                }
                            }
                            if settings.securityProfile == .privateCloud {
                                Divider()
                                WalletGroupHeader(
                                    symbol: "arrow.triangle.2.circlepath.circle",
                                    title: "Arc",
                                    subtitle: "A USDC wallet on Arc, with a quick bridge to Base. Arc is a public ledger.")
                                ArcFundsSections(arc: arcMode, veniceAddress: veniceMode.presence.address, settings: settings)
                            }
                        } label: {
                            HStack(spacing: 6) {
                                Image(systemName: "arrow.left.arrow.right.circle")
                                    .foregroundStyle(.secondary)
                                Text("Inspect, Bridge & Backup")
                                    .fontWeight(.medium)
                                Spacer()
                                Text("Arc · Cross-Rail · .cloakvault")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }

                    if settings.securityProfile == .anonCloud {
                        Section {
                            HStack(spacing: 8) {
                                Image(systemName: "theatermasks")
                                    .foregroundStyle(.secondary)
                                    .accessibilityHidden(true)
                                Text("Boundless, NEAR AI and Venice are hidden under \(SecurityProfile.anonCloud.title).")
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
            WalletRecoverySheet(wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, arcMode: arcMode)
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
        status: OverviewStatus
    ) -> some View {
        LabeledContent {
            HStack(spacing: 10) {
                switch status {
                case .amount(let amount):
                    Text(amount)
                        .font(.callout)
                        .monospacedDigit()
                case .state(let word, let tone):
                    StatusPill(word, tone)
                }
                Button("Configure…") {
                    openCloudProvider(provider)
                }
                .controlSize(.small)
            }
        } label: {
            HStack(spacing: 8) {
                Image(systemName: provider.symbol)
                    .foregroundStyle(.secondary)
                    .frame(width: providerSymbolWidth)
                    .accessibilityHidden(true)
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
            Task { await surplusMode.refresh() }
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
    /// The symbol's column, which grows with the symbol.
    @ScaledMetric(relativeTo: .title3) private var symbolWidth: CGFloat = 24

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: symbol)
                .font(.title3)
                .foregroundStyle(.tint)
                .frame(width: symbolWidth)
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
