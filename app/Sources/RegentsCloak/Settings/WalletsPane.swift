import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

struct WalletsPane: View {
    @Bindable var wallet: Wallet; let veniceMode: VeniceMode; let surplusMode: SurplusMode; let arcMode: ArcMode
    let payer: Payer; @Bindable var settings: AppSettings; let nearMode: NearMode; let supervisor: Supervisor; let download: ModelDownload
    let showFunds: () -> Void; let showGeneral: () -> Void; let showStatus: () -> Void
    let openCloudProvider: (SettingsView.CloudProviderTab) -> Void
    private enum ActiveSheet: Identifiable {
        case terms, recovery, crossRailBridge, externalURL(URL)
        var id: String {
            switch self {
            case .terms: "terms"
            case .recovery: "recovery"
            case .crossRailBridge: "cross-rail-bridge"
            case .externalURL(let url): "url-\(url.absoluteString)"
            }
        }
    }

    @State private var activeSheet: ActiveSheet?
    @State private var showInspectBridgeAndBackup = false
    @State private var refreshingAll = false; @State private var lastRefreshedAt: Date?
    @State private var compatKeys: [SettingsView.CloudProviderTab: Bool] = [:]
    @State private var hoveredProvider: SettingsView.CloudProviderTab?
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

    private var orbioStatus: OverviewStatus {
        let st = AppDelegate.current.orbioMode.status?.connection
        switch st?.state {
        case "connected":
            if let bal = st?.keyInfo?.balanceUsd { return .amount("\(bal.formatted(.currency(code: "USD"))) Orbio") }
            return .state("Connected", .ready)
        case "refreshUncertain": return .state("Reconnect", .attention)
        case "suspendedByProfile": return .state("Paused", .off)
        default: return .state("Not connected", .off)
        }
    }

    private static let compatKeychains: [(SettingsView.CloudProviderTab, ProviderKeychain)] = [
        (.chutes, .chutes), (.primeInference, .prime), (.openRouter, .openrouter),
        (.engy, .engy), (.deepInfra, .deepinfra), (.akashMl, .akashml),
    ]

    private func compatStatus(_ tab: SettingsView.CloudProviderTab) -> OverviewStatus {
        switch compatKeys[tab] {
        case true: .state("Key saved", .ready)
        case false: .state("Not set", .off)
        case nil: .state("Checking", .working)
        }
    }

    private func refreshCompatKeys() async {
        var next: [SettingsView.CloudProviderTab: Bool] = [:]
        for (tab, kc) in Self.compatKeychains { next[tab] = (try? await kc.has()) ?? false }
        compatKeys = next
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
                                Button("Open Connections…", action: showGeneral).buttonStyle(.cloakProminent).controlSize(.small)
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
                        if settings.securityProfile.allowsZkAPI { walletOverviewRow(provider: .zkapi, rail: "Pays in ETH with unlinkable ZK proofs over Tor", status: zkAPIStatus) }
                        if settings.securityProfile.allowsNear { walletOverviewRow(provider: .near, rail: "Hardware-verified TEE · API key", status: nearStatus) }
                        if settings.securityProfile.allowsTokenInference {
                            walletOverviewRow(provider: .boundless, rail: "Pays per message in USDC.e on Tempo", status: boundlessStatus)
                            walletOverviewRow(provider: .venice, rail: settings.venicePays == .key ? "Venice account — DIEM / credits" : "Pays in USDC on Base", status: veniceStatus)
                            walletOverviewRow(provider: .surplus, rail: settings.surplusPays == .key ? "Your Surplus API key" : "Pays per prompt in USDC on Base (x402)", status: surplusStatus)
                            walletOverviewRow(provider: .chutes, rail: "Attested ML-KEM-768 E2EE / HTTPS · API key", status: compatStatus(.chutes))
                            walletOverviewRow(provider: .orbio, rail: "Attested Incognito · 737-Model Gateway · Tools & Infra (OAuth)", status: orbioStatus)
                            walletOverviewRow(provider: .openGradient, rail: "Confidential OHTTP (no wallet) & Direct Base $OPG x402", status: AppDelegate.current.openGradientMode.isPrivateConfigured || AppDelegate.current.openGradientMode.walletAddress != nil ? .state("Configured", .ready) : .state("Not set up", .off))
                        }
                    } header: { Text("Private Cloud & zkAPI") }
                    if settings.securityProfile.allowsTokenInference {
                        Section {
                            walletOverviewRow(provider: .primeInference, rail: "Prime Hosted & Gateway · API key", status: compatStatus(.primeInference))
                            walletOverviewRow(provider: .openRouter, rail: "Hard allowlist & ZDR · API key", status: compatStatus(.openRouter))
                            walletOverviewRow(provider: .engy, rail: "Certified ZDR & TOPLOC · API key", status: compatStatus(.engy))
                            walletOverviewRow(provider: .deepInfra, rail: "Direct OpenAI-compatible host · API key", status: compatStatus(.deepInfra))
                            walletOverviewRow(provider: .akashMl, rail: "Direct AkashML host · API key", status: compatStatus(.akashMl))
                        } header: { Text("Other Cloud Providers") } footer: { Text("Hover a provider to configure it, or click ↗ to open its website in your default browser.").foregroundStyle(.secondary) }
                    }
                    Section {
                        let sb = SecretsBrokerService.shared
                        HStack(spacing: 10) {
                            Image(systemName: "key.viewfinder").font(.callout.weight(.medium)).foregroundStyle(.tint)
                                .frame(width: 28, height: 28).background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text("Secrets & SSH Broker").fontWeight(.medium)
                                    StatusPill(sb.tunnelState.isActive ? sb.tunnelState.badgeTitle : (sb.isRunning ? "Local Ready" : "Stopped"), sb.tunnelState.isActive ? sb.tunnelState.badgeTone : (sb.isRunning ? .ready : .off))
                                }
                                Text("Touch ID approval for 1Password secrets & hostbound SSH keys on remote Linux cloud VMs or local agents (credited to nearai/op-broker, MIT).")
                                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            }
                            Spacer(minLength: 8)
                            if sb.tunnelState.isActive {
                                Button("Stop Tunnel") { sb.stopTunnel() }.controlSize(.small)
                            } else if !sb.remoteHost.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                Button("Start Tunnel") { sb.startTunnel() }.controlSize(.small)
                            }
                            Button("Manage…") {
                                AppDelegate.current?.showLocalWorkspace(page: .secretsBroker, returnTo: CloakReturnLink(sphere: .cloudAndCredits, label: "Cloud AI"))
                            }.controlSize(.small)
                        }
                        .padding(.vertical, 2)
                    } header: { Text("Remote Cloud Host Credentials") }
                    Section {
                        DisclosureGroup(isExpanded: Binding(
                            get: { showInspectBridgeAndBackup },
                            set: { next in withAnimation(reduceMotion ? nil : Motion.settle) { showInspectBridgeAndBackup = next } }
                        )) {
                            BetaWalletNotice(includeZkAPILimit: true)
                            VStack(alignment: .leading, spacing: 8) {
                                Text("All Cloak wallets stay on this Mac only (never synced to iCloud).").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                TMFlowLayout(spacing: 8) {
                                    if settings.securityProfile == .privateCloud {
                                        Button { activeSheet = .crossRailBridge } label: { Label("Bridge…", systemImage: "arrow.left.arrow.right") }
                                            .buttonStyle(.cloakProminent).controlSize(.small)
                                            .tip("Move funds between Arc USDC, Venice Base USDC (gasless), Boundless Tempo USDC.e and Anon Inference ETH in 1–5 seconds through Relay.link.")
                                    }
                                    Button {
                                        let isAnon = settings.securityProfile == .anonCloud
                                        ShieldedWallet.shared.pendingPrivateFund = .init(network: isAnon ? .ethereum : .base, target: isAnon ? "zkapi" : "venice")
                                        AppDelegate.current?.showShieldedWallet()
                                    } label: { Label("Fund Privately…", systemImage: "lock.shield") }
                                        .controlSize(.small).tip("Top up Venice, Surplus, OpenGradient, or zkAPI from Privacy Pools v2 via a fresh zero-ETH ephemeral address over Tor.")
                                    Button { activeSheet = .recovery } label: { Label("Encrypted Backup…", systemImage: "lock.shield") }
                                        .controlSize(.small).tip("Export or restore a password-encrypted .cloakvault backup of your self-custodial EVM wallets.")
                                    Button("Terms & Privacy") { activeSheet = .terms }.controlSize(.small)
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
                .onHover { inside in if !inside { hoveredProvider = nil } }
                .onDisappear { hoveredProvider = nil }
            }
        }
        .sheet(item: $activeSheet) { sheet in
            switch sheet {
            case .terms:
                WalletTermsGateView(settings: settings, readOnly: true) { activeSheet = nil }.frame(width: 640, height: 580)
            case .recovery:
                WalletRecoverySheet(wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, arcMode: arcMode)
            case .crossRailBridge:
                CrossRailBridgeSheet(supervisor: supervisor, settings: settings, wallet: wallet, veniceMode: veniceMode, arcMode: arcMode, payer: payer,
                    openZkAPITab: { activeSheet = nil; openCloudProvider(.zkapi) }, onClose: { activeSheet = nil })
            case .externalURL(let url):
                ExternalBrowserConfirmSheet(url: url, onConfirm: { NSWorkspace.shared.open(url) }, onClose: { activeSheet = nil })
            }
        }
        .task(id: "\(settings.walletTermsAccepted)-\(settings.securityProfile.rawValue)-\(running)-\(tokenReady)") { await refreshOnActive(running: running, tokenReady: tokenReady) }
        .onReturn { Task { await refreshOnActive(running: running, tokenReady: tokenReady) } }
    }

    private func refreshOnActive(running: Bool, tokenReady: Bool) async {
        guard settings.securityProfile.allowsAnyCloud, settings.walletTermsAccepted else { return }
        await refreshCompatKeys()
        AppDelegate.current.orbioMode.refreshStatus()
        if settings.securityProfile.allowsTokenInference { await wallet.ensureLoaded() }
        if running || tokenReady { await refreshAll() }
    }

    private func walletOverviewRow(provider: SettingsView.CloudProviderTab, rail: String, status: OverviewStatus) -> some View {
        CloudProviderOverviewRow(
            provider: provider,
            rail: rail,
            statusAmount: { if case .amount(let a) = status { return a }; return nil }(),
            statusPill: { if case .state(let w, let t) = status { return (w, t) }; return nil }(),
            isHovered: hoveredProvider == provider,
            onHoverChange: { inside in
                if inside { hoveredProvider = provider }
                else if hoveredProvider == provider { hoveredProvider = nil }
            },
            onConfigure: { openCloudProvider(provider) },
            onOpenWebsite: { if let url = provider.websiteURL { activeSheet = .externalURL(url) } }
        )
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
        await refreshCompatKeys()
    }
}

private struct CloudProviderOverviewRow: View {
    let provider: SettingsView.CloudProviderTab
    let rail: String
    let statusAmount: String?
    let statusPill: (String, Tone)?
    let isHovered: Bool
    let onHoverChange: (Bool) -> Void
    let onConfigure: () -> Void
    let onOpenWebsite: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        HStack(spacing: 10) {
            CloudProviderLogo(provider: provider, size: 17)
                .frame(width: 28, height: 28)
                .background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            VStack(alignment: .leading, spacing: 2) {
                Text(provider.title).fontWeight(.medium)
                Text(rail).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer(minLength: 8)
            if let statusAmount {
                Text(statusAmount).font(.callout).monospacedDigit()
            } else if let statusPill {
                StatusPill(statusPill.0, statusPill.1)
            }
            ZStack(alignment: .trailing) {
                Color.clear.frame(width: 82, height: 22)
                if isHovered {
                    Button("Configure…", action: onConfigure)
                        .controlSize(.small)
                        .transition(.opacity)
                }
            }
            if provider.websiteURL != nil {
                Button(action: onOpenWebsite) {
                    Image(systemName: "arrow.up.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(isHovered ? Color.primary : Color.secondary)
                        .frame(width: 24, height: 24)
                        .background(Color.primary.opacity(isHovered ? 0.09 : 0.04), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
                .buttonStyle(.plain)
                .tip("Open \(provider.websiteURL?.host() ?? provider.title) in default browser…")
                .accessibilityLabel("Open \(provider.title) website")
                .accessibilityIdentifier("cloak.cloud.openSite.\(provider.rawValue)")
            }
        }
        .padding(.horizontal, 6).padding(.vertical, 4)
        .background(Color.primary.opacity(isHovered ? 0.055 : 0), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .contentShape(Rectangle())
        .onTapGesture { onConfigure() }
        .onHover(perform: onHoverChange)
        .animation(reduceMotion ? nil : .easeOut(duration: 0.12), value: isHovered)
    }
}
