import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

struct WalletsPane: View {
    @Bindable var wallet: Wallet; let veniceMode: VeniceMode; let surplusMode: SurplusMode; let arcMode: ArcMode
    let payer: Payer; @Bindable var settings: AppSettings; let nearMode: NearMode; let supervisor: Supervisor; let download: ModelDownload
    let showFunds: () -> Void; let showGeneral: () -> Void; let showStatus: () -> Void
    let openCloudProvider: (SettingsView.CloudProviderTab) -> Void
    @State private var showingTerms = false; @State private var showingRecovery = false; @State private var showingCrossRailBridge = false
    @State private var showInspectBridgeAndBackup = false
    @State private var refreshingAll = false; @State private var lastRefreshedAt: Date?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @ScaledMetric(relativeTo: .body) private var providerSymbolWidth: CGFloat = 18

    private enum OverviewStatus { case amount(String), state(String, Tone) }

    private var boundlessStatus: OverviewStatus {
        if let d = wallet.look?.deposit, d.gone != true, d.left.units > 0 { return .amount("\(d.left.text) active") }
        if wallet.rootKeyRetired { return .state("Key retired", .attention) }
        if let b = wallet.look?.balance { return .amount("\(b.text) Tempo") }
        return wallet.readStop != nil ? .state("Check failed", .attention) : Self.walletState(wallet.presence)
    }

    private var nearStatus: OverviewStatus {
        switch nearMode.hasKey {
        case true: switch nearMode.keyVerification { case .verified: .state("Verified", .ready); case .rejected: .state("Key rejected", .blocked); case .unchecked: .state("Key saved", .off) }
        case false: .state("Key missing", .attention)
        case nil: .state("Checking", .working)
        }
    }

    private var surplusStatus: OverviewStatus {
        if settings.surplusPays == .key {
            if let usd = surplusMode.keyAccount?.usd { return .amount("API key · \(usd.formatted(.currency(code: "USD")))") }
            return surplusMode.hasKey == true ? .state("Key saved", .ready) : .state("Key missing", .attention)
        }
        return surplusMode.funds.map { .amount("\($0.text) Base") } ?? Self.walletState(surplusMode.presence)
    }

    private var veniceStatus: OverviewStatus {
        if settings.venicePays == .key {
            switch veniceMode.accountReadiness() {
            case .ready(let a):
                if let d = a.diem, d > 0 {
                    if let u = a.usd, u > 0 { return .amount("\(VeniceAccountCreditSection.formatDIEM(d)) DIEM · \(u.formatted(.currency(code: "USD")))") }
                    return .amount("\(VeniceAccountCreditSection.formatDIEM(d)) DIEM")
                }
                if let u = a.usd, u > 0 { return .amount("\(u.formatted(.currency(code: "USD"))) credit") }
                if let b = a.bundledCredits, b > 0 { return .amount("\(b.formatted(.currency(code: "USD"))) bundled") }
                return .state("Ready", .ready)
            case .zeroCredit: return .state("No credit", .attention)
            case .expired: return .state("Key expired", .blocked)
            case .accessDenied: return .state("Access denied", .blocked)
            case .checkFailed: return .state("Check failed", .attention)
            case .uncheckedSaved: return .state("Key saved", .off)
            case .noKey: return .state("Key missing", .attention)
            case .keychainUnreadable: return .state("Unavailable", .attention)
            }
        }
        if let usd = veniceMode.credit?.usd, usd > 0 { return .amount("\(usd.formatted(.currency(code: "USD"))) credit") }
        return veniceMode.funds.map { .amount("\($0.text) Base") } ?? Self.walletState(veniceMode.presence)
    }

    private var zkAPIStatus: OverviewStatus {
        if payer.state == .taken { return .state("Deposit closed", .attention) }
        if payer.band(at: .now) == .due { return .state("Deposit expired", .blocked) }
        if let b = payer.withdrawal?.privateBalance, b > 0 { return .amount("\(Ether.text(gwei: b)) deposit") }
        if let f = payer.funding, let eth = Ether.text(wei: f.ethBalance) { return .amount("\(eth) wallet") }
        if payer.readStop != nil { return .state("Check failed", .attention) }
        return supervisor.phase == .running ? .state("No deposit", .off) : .state("Stopped", .off)
    }

    private static func walletState(_ p: WalletPresence) -> OverviewStatus {
        switch p { case .held: .state("Ready", .ready); case .absent: .state("Not created", .off); case .creating: .state("Creating", .working); case .looking: .state("Checking", .working); case .unreadable: .state("Unavailable", .attention) }
    }

    var body: some View {
        let running = supervisor.phase == .running, tokenReady = !settings.tokenTor || running
        Group {
            if !settings.securityProfile.allowsAnyCloud {
                Form {
                    Section {
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: settings.securityProfile.symbol).font(.title2).foregroundStyle(.orange).accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 6) {
                                HStack(spacing: 8) { Text("Wallets").font(.headline); StatusPill("Off", .off) }
                                Text("\(settings.securityProfile.title) turns off wallets and cloud keys. Choose \(SecurityProfile.anonCloud.title) or \(SecurityProfile.privateCloud.title) to use them.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                Button("Open Connections…", action: showGeneral).buttonStyle(.borderedProminent).controlSize(.small)
                                    .arrivalPulse(.cloudAndFundsOverview, cornerRadius: 7)
                            }
                        }.padding(.vertical, 4)
                    }
                }
            } else if !settings.walletTermsAccepted {
                WalletTermsGateView(settings: settings, embeddedInForm: true)
            } else {
                let unified = UnifiedBalanceBuilder.snapshot(settings: settings, wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, arcMode: arcMode, payer: payer, nearMode: nearMode)
                Form {
                    UnifiedBalanceCard(
                        summary: unified,
                        primaryActionTitle: (running || tokenReady) ? "Refresh All" : nil,
                        primaryActionBusy: refreshingAll,
                        lastRefreshedAt: lastRefreshedAt,
                        arrivalTarget: .cloudAndFundsOverview,
                        primaryAction: (running || tokenReady) ? { Task { await refreshAll() } } : nil)
                    if settings.securityProfile.allowsTokenInference && settings.venicePays == .key && veniceMode.hasKey == true {
                        VeniceAccountCreditSection(venice: veniceMode, running: tokenReady, compact: true) { openCloudProvider(.venice) }
                    }
                    if !running { Section { StartRow(supervisor: supervisor, download: download, showDetails: showStatus) } }
                    Section {
                        if settings.securityProfile.allowsTokenInference { walletOverviewRow(provider: .boundless, rail: "Pays per message in USDC on Tempo", status: boundlessStatus) }
                        if settings.securityProfile.allowsNear { walletOverviewRow(provider: .near, rail: "Your NEAR AI key", status: nearStatus) }
                        if settings.securityProfile.allowsTokenInference {
                            walletOverviewRow(provider: .surplus, rail: settings.surplusPays == .key ? "Your Surplus API key" : "Pays per prompt in USDC on Base (x402)", status: surplusStatus)
                            walletOverviewRow(provider: .venice, rail: settings.venicePays == .key ? "Venice account — DIEM / credits" : "Pays in USDC on Base", status: veniceStatus)
                        }
                        if settings.securityProfile.allowsZkAPI { walletOverviewRow(provider: .zkapi, rail: "Pays in ETH with unlinkable proofs", status: zkAPIStatus) }
                    } header: { Text("Providers") } footer: { Text("Keys, balances, models, and Tor routing live together inside each provider's tab.").foregroundStyle(.secondary) }
                    Section {
                        DisclosureGroup(isExpanded: Binding(
                            get: { showInspectBridgeAndBackup },
                            set: { next in withAnimation(reduceMotion ? nil : Motion.settle) { showInspectBridgeAndBackup = next } }
                        )) {
                            BetaWalletNotice(includeZkAPILimit: true)
                            VStack(alignment: .leading, spacing: 8) {
                                Text("All Cloak wallets stay on this Mac only (never synced to iCloud).").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                HStack(spacing: 8) {
                                    if settings.securityProfile == .privateCloud {
                                        Button { showingCrossRailBridge = true } label: { Label("Bridge…", systemImage: "arrow.left.arrow.right") }
                                            .buttonStyle(.borderedProminent).controlSize(.small)
                                            .tip("Move funds between Arc USDC, Venice Base USDC (gasless), Boundless Tempo USDC.e and Anon Inference ETH in 1–5 seconds through Relay.link.")
                                    }
                                    Button { showingRecovery = true } label: { Label("Encrypted Backup…", systemImage: "lock.shield") }
                                        .controlSize(.small).tip("Export or restore a password-encrypted .cloakvault backup of your self-custodial EVM wallets.")
                                    Button("Terms & Privacy") { showingTerms = true }.controlSize(.small)
                                    Spacer(minLength: 0)
                                }
                            }
                            if settings.securityProfile == .privateCloud {
                                Divider()
                                HStack(alignment: .top, spacing: 10) {
                                    Image(systemName: "arrow.triangle.2.circlepath.circle").font(.title3).foregroundStyle(.tint).frame(width: 24).padding(.top, 1).accessibilityHidden(true)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text("Arc").font(.headline)
                                        Text("A USDC wallet on Arc, with a quick bridge to Base. Arc is a public ledger.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                    }
                                }.padding(.vertical, 2)
                                ArcFundsSections(arc: arcMode, veniceAddress: veniceMode.presence.address, settings: settings)
                            }
                        } label: {
                            HStack(spacing: 6) {
                                Image(systemName: "arrow.left.arrow.right.circle").foregroundStyle(.secondary)
                                Text("Inspect, Bridge & Backup").fontWeight(.medium)
                                Spacer()
                                Text("Arc · Cross-Rail · .cloakvault").font(.caption).foregroundStyle(.secondary)
                            }
                        }
                    }
                    if settings.securityProfile == .anonCloud {
                        Section {
                            HStack(spacing: 8) {
                                Image(systemName: "theatermasks").foregroundStyle(.secondary).accessibilityHidden(true)
                                Text("Boundless, NEAR AI and Venice are hidden under \(SecurityProfile.anonCloud.title).").font(.caption).foregroundStyle(.secondary)
                                Spacer(); Button("Change…", action: showGeneral).controlSize(.small)
                            }
                        }
                    }
                }
            }
        }
        .sheet(isPresented: $showingTerms) { WalletTermsGateView(settings: settings, readOnly: true) { showingTerms = false }.frame(width: 640, height: 580) }
        .sheet(isPresented: $showingRecovery) { WalletRecoverySheet(wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, arcMode: arcMode) }
        .sheet(isPresented: $showingCrossRailBridge) {
            CrossRailBridgeSheet(supervisor: supervisor, settings: settings, wallet: wallet, veniceMode: veniceMode, arcMode: arcMode, payer: payer,
                openZkAPITab: { showingCrossRailBridge = false; openCloudProvider(.zkapi) }, onClose: { showingCrossRailBridge = false })
        }
        .task(id: "\(settings.walletTermsAccepted)-\(settings.securityProfile.rawValue)-\(running)-\(tokenReady)") { await refreshOnActive(running: running, tokenReady: tokenReady) }
        .onReturn { Task { await refreshOnActive(running: running, tokenReady: tokenReady) } }
    }

    private func refreshOnActive(running: Bool, tokenReady: Bool) async {
        guard settings.securityProfile.allowsAnyCloud, settings.walletTermsAccepted else { return }
        if settings.securityProfile.allowsTokenInference { await wallet.ensureLoaded() }
        if running || tokenReady { await refreshAll() }
    }

    private func walletOverviewRow(provider: SettingsView.CloudProviderTab, rail: String, status: OverviewStatus) -> some View {
        LabeledContent {
            HStack(spacing: 10) {
                switch status {
                case .amount(let a): Text(a).font(.callout).monospacedDigit()
                case .state(let w, let t): StatusPill(w, t)
                }
                Button("Configure…") { openCloudProvider(provider) }.controlSize(.small)
            }
        } label: {
            HStack(spacing: 8) {
                Image(systemName: provider.symbol).foregroundStyle(.secondary).frame(width: providerSymbolWidth).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) { Text(provider.title).fontWeight(.medium); Text(rail).font(.caption).foregroundStyle(.secondary) }
            }
        }
    }

    private func refreshAll() async {
        guard settings.securityProfile.allowsAnyCloud, settings.walletTermsAccepted, !refreshingAll else { return }
        refreshingAll = true; defer { refreshingAll = false }
        if supervisor.phase == .running && settings.securityProfile.allowsZkAPI { payer.follow() }
        if settings.securityProfile.allowsTokenInference, !settings.tokenTor || supervisor.phase == .running {
            await withTaskGroup(of: Void.self) { group in
                group.addTask { await veniceMode.refresh() }
                group.addTask { await surplusMode.refresh() }
                group.addTask { await wallet.refresh() }
                if settings.securityProfile == .privateCloud { group.addTask { await arcMode.refresh() } }
            }
        } else if settings.securityProfile == .privateCloud {
            await arcMode.refresh()
        }
        lastRefreshedAt = .now
    }
}
