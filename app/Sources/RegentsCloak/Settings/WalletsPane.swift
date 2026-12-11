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
        var id: String { switch self { case .terms: "terms"; case .recovery: "recovery"; case .crossRailBridge: "cross-rail-bridge"; case .externalURL(let url): "url-\(url.absoluteString)" } }
    }
    @State private var activeSheet: ActiveSheet?; @State private var showInspectBridgeAndBackup = false
    @State private var refreshingAll = false; @State private var lastRefreshedAt: Date?
    @State private var compatKeys: [SettingsView.CloudProviderTab: Bool] = [:]
    @State private var hoveredProvider: SettingsView.CloudProviderTab?; @State private var selectedTypes: Set<SettingsView.CloudPrivacyTag> = []
    var previewHoveredProvider: SettingsView.CloudProviderTab? = nil; var previewSelectedTypes: Set<SettingsView.CloudPrivacyTag>? = nil; var previewBypassTerms = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion; @Environment(\.colorScheme) private var colorScheme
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
        case false: .state("Key missing", .attention); case nil: .state("Checking", .working)
        }
    }
    private var surplusStatus: OverviewStatus {
        if settings.surplusPays == .key {
            if let usd = surplusMode.keyAccount?.usd { return .amount("API key · \(usd.formatted(.currency(code: "USD")))") }
            return surplusMode.hasKey == true ? .state("Key saved", .ready) : .state("Key missing", .attention)
        }
        return surplusMode.funds.map { .amount("\($0.usdcText) Base") } ?? Self.walletState(surplusMode.presence)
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
            case .zeroCredit: return .state("No credit", .attention); case .expired: return .state("Key expired", .blocked)
            case .accessDenied: return .state("Access denied", .blocked); case .checkFailed: return .state("Check failed", .attention)
            case .uncheckedSaved: return .state("Key saved", .off); case .noKey: return .state("Key missing", .attention); case .keychainUnreadable: return .state("Unavailable", .attention)
            }
        }
        if let usd = veniceMode.credit?.usd, usd > 0 { return .amount("\(usd.formatted(.currency(code: "USD"))) credit") }
        return veniceMode.funds.map { .amount("\($0.usdcText) Base") } ?? Self.walletState(veniceMode.presence)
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
        let st = AppDelegate.current?.orbioMode.status?.connection
        switch st?.state {
        case "connected": return st?.keyInfo?.balanceUsd.map { .amount("\($0.formatted(.currency(code: "USD"))) Orbio") } ?? .state("Connected", .ready)
        case "refreshUncertain": return .state("Reconnect", .attention); case "suspendedByProfile": return .state("Paused", .off)
        default: return .state("Not connected", .off)
        }
    }
    private static let compatKeychains: [(SettingsView.CloudProviderTab, ProviderKeychain)] = [(.chutes, .chutes), (.primeInference, .prime), (.openRouter, .openrouter), (.engy, .engy), (.deepInfra, .deepinfra), (.akashMl, .akashml), (.phala, .phala)]
    private func compatStatus(_ tab: SettingsView.CloudProviderTab) -> OverviewStatus { switch compatKeys[tab] { case true: .state("Key saved", .ready); case false: .state("Not set", .off); case nil: .state("Checking", .working) } }
    private func refreshCompatKeys() async { var next: [SettingsView.CloudProviderTab: Bool] = [:]; for (tab, kc) in Self.compatKeychains { next[tab] = (try? await kc.has()) ?? false }; compatKeys = next }
    private static func walletState(_ p: WalletPresence) -> OverviewStatus { switch p { case .held: .state("Ready", .ready); case .absent: .state("Not created", .off); case .creating: .state("Creating", .working); case .looking: .state("Checking", .working); case .unreadable: .state("Unavailable", .attention) } }

    var body: some View {
        let running = supervisor.phase == .running, tokenReady = !settings.tokenTor || running
        Group {
            if !settings.securityProfile.allowsAnyCloud {
                Form {
                    Section {
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: settings.securityProfile.symbol).font(.title2).foregroundStyle(.orange).accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 6) {
                                HStack(spacing: 8) { Text("Wallets").font(.headline); StatusPill("Off", .off).fixedSize() }
                                Text("\(settings.securityProfile.title) turns off wallets and cloud keys. Choose \(SecurityProfile.anonCloud.title) or \(SecurityProfile.privateCloud.title) to use them.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                Button("Open Connections…", action: showGeneral).buttonStyle(.cloakProminent).controlSize(.small).arrivalPulse(.cloudAndFundsOverview, cornerRadius: 7)
                            }
                        }.padding(.vertical, 4)
                    }
                }
            } else if !settings.walletTermsAccepted && !previewBypassTerms && !breakUIBypassTerms {
                WalletTermsGateView(settings: settings, embeddedInForm: true)
            } else {
                let unified = breakUIUnified ?? UnifiedBalanceBuilder.snapshot(settings: settings, wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, arcMode: arcMode, payer: payer, nearMode: nearMode)
                let activeFilter = previewSelectedTypes ?? selectedTypes
                let taxonomy = SettingsView.CloudPrivacyTaxonomy.evaluate(settings: settings, torRunning: running)
                let allowedProviders = SettingsView.CloudProviderTab.allProviders.filter { $0.isAllowed(in: settings.securityProfile) }
                let visibleProviders = activeFilter.isEmpty ? allowedProviders : allowedProviders.filter { taxonomy.matches(provider: $0, selected: activeFilter) }
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        UnifiedBalanceCard(summary: unified, primaryActionTitle: (running || tokenReady) ? "Refresh All" : nil, primaryActionBusy: refreshingAll, lastRefreshedAt: lastRefreshedAt, arrivalTarget: .cloudAndFundsOverview, primaryAction: (running || tokenReady) ? { Task { await refreshAll() } } : nil, embeddedInForm: false)
                        if let breakVenice = breakUIVeniceMode {
                            VeniceAccountCreditSection(venice: breakVenice, running: tokenReady, compact: true, onManage: { openCloudProvider(.venice) }, embeddedInForm: false)
                        } else if settings.securityProfile.allowsTokenInference && settings.venicePays == .key && veniceMode.hasKey == true {
                            VeniceAccountCreditSection(venice: veniceMode, running: tokenReady, compact: true, onManage: { openCloudProvider(.venice) }, embeddedInForm: false)
                        }
                        if !running { StartRow(supervisor: supervisor, download: download, showDetails: showStatus).cloudOverviewSurface() }
                        providersGallerySection(allowed: allowedProviders, visible: visibleProviders, activeFilter: activeFilter, taxonomy: taxonomy, torRunning: running)
                        secretsBrokerCard
                        inspectBridgeAndBackupCard
                        if settings.securityProfile == .anonCloud {
                            HStack(spacing: 8) {
                                Image(systemName: "theatermasks").foregroundStyle(.secondary).accessibilityHidden(true)
                                Text("Other cloud providers are hidden under \(SecurityProfile.anonCloud.title).").font(.caption).foregroundStyle(.secondary)
                                Spacer(); Button("Change…", action: showGeneral).controlSize(.small)
                            }.cloudOverviewSurface()
                        }
                    }.frame(maxWidth: 960).padding(.horizontal, 24).padding(.vertical, 16).frame(maxWidth: .infinity)
                }
                .onHover { inside in if !inside { hoveredProvider = nil } }.onDisappear { hoveredProvider = nil }
            }
        }
        .sheet(item: $activeSheet) { sheet in
            switch sheet {
            case .terms: WalletTermsGateView(settings: settings, readOnly: true) { activeSheet = nil }.frame(minWidth: 320, idealWidth: 640, maxWidth: 680, minHeight: 420, idealHeight: 580)
            case .recovery: WalletRecoverySheet(wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, arcMode: arcMode)
            case .crossRailBridge: CrossRailBridgeSheet(supervisor: supervisor, settings: settings, wallet: wallet, veniceMode: veniceMode, arcMode: arcMode, payer: payer, openZkAPITab: { activeSheet = nil; openCloudProvider(.zkapi) }, onClose: { activeSheet = nil })
            case .externalURL(let url): ExternalBrowserConfirmSheet(url: url, onConfirm: { NSWorkspace.shared.open(url) }, onClose: { activeSheet = nil })
            }
        }
        .task(id: "\(settings.walletTermsAccepted)-\(settings.securityProfile.rawValue)-\(running)-\(tokenReady)") { await refreshOnActive(running: running, tokenReady: tokenReady) }
        .onReturn { Task { await refreshOnActive(running: running, tokenReady: tokenReady) } }
    }

    private func refreshOnActive(running: Bool, tokenReady: Bool) async {
        guard settings.securityProfile.allowsAnyCloud, settings.walletTermsAccepted else { return }
        await refreshCompatKeys(); AppDelegate.current?.orbioMode.refreshStatus()
        if settings.securityProfile.allowsTokenInference { await wallet.ensureLoaded() }
        if running || tokenReady { await refreshAll() }
    }

    private static let galleryColumns = [GridItem(.adaptive(minimum: 190, maximum: 260), spacing: 10, alignment: .top)]

    @ViewBuilder
    private func providersGallerySection(allowed: [SettingsView.CloudProviderTab], visible: [SettingsView.CloudProviderTab], activeFilter: Set<SettingsView.CloudPrivacyTag>, taxonomy: SettingsView.CloudPrivacyTaxonomy.Snapshot, torRunning: Bool) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text("Cloud Providers").font(.subheadline.weight(.semibold))
                Text(activeFilter.isEmpty ? "\(allowed.count)" : "\(visible.count) of \(allowed.count)")
                    .font(.caption2.weight(.semibold).monospacedDigit()).foregroundStyle(.secondary)
                    .padding(.horizontal, 6).padding(.vertical, 1.5).background(Color.primary.opacity(0.07), in: Capsule())
                Spacer(minLength: 8)
                if !activeFilter.isEmpty { Button("Clear filters") { withAnimation(reduceMotion ? nil : Motion.quick) { selectedTypes.removeAll() } }.buttonStyle(.borderless).font(.caption) }
            }
            TMFlowLayout(spacing: 6) {
                Text("Filter by type").font(.caption.weight(.medium)).foregroundStyle(.secondary).padding(.trailing, 4).padding(.vertical, 4)
                ForEach(SettingsView.CloudPrivacyTag.allCases) { kind in
                    let isOn = activeFilter.contains(kind), tint = kind.color(for: colorScheme)
                    Button {
                        withAnimation(reduceMotion ? nil : Motion.quick) { if selectedTypes.contains(kind) { selectedTypes.remove(kind) } else { selectedTypes.insert(kind) } }
                    } label: {
                        HStack(spacing: 5) {
                            Image(systemName: isOn ? "checkmark.square.fill" : "square").font(.caption).foregroundStyle(isOn ? tint : .secondary)
                            Capsule().fill(tint).frame(width: 11, height: 5).accessibilityHidden(true)
                            Text(kind.title).font(.caption.weight(isOn ? .semibold : .medium)).foregroundStyle(isOn ? .primary : .secondary)
                        }
                        .padding(.horizontal, 8).padding(.vertical, 4)
                        .background(isOn ? tint.opacity(0.16) : Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous).strokeBorder(isOn ? tint.opacity(0.5) : Color.primary.opacity(0.09), lineWidth: 0.75))
                    }.buttonStyle(.plain).tip(kind.summary).accessibilityLabel("Filter by \(kind.title)").accessibilityAddTraits(isOn ? .isSelected : [])
                }
            }
            if activeFilter.contains(.anonNet) && !torRunning && settings.securityProfile != .localOnly {
                InlineStartTorBanner(message: "Tor is stopped — start Tor to include Tor-routed providers under Anon Net.", supervisor: supervisor, settings: settings).cloudOverviewSurface()
            }
            let canUnlockZDR = activeFilter.contains(.zdr) && settings.securityProfile == .privateCloud && (!settings.openrouterRequireZDR || !settings.engyRequireZDR || !settings.surplusRequireZDR)
            if canUnlockZDR {
                HStack(spacing: 8) {
                    Label("ZDR enforcement is off for some providers (OpenRouter, Engy, or Surplus).", systemImage: "slider.horizontal.3").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    Button("Enable ZDR") { settings.openrouterRequireZDR = true; settings.engyRequireZDR = true; settings.surplusRequireZDR = true }.controlSize(.small).buttonStyle(.cloakProminent).fixedSize()
                }.cloudOverviewSurface()
            }
            if visible.isEmpty {
                HStack(spacing: 8) {
                    Text(settings.securityProfile != .privateCloud
                         ? "No provider matches these tags under \(settings.securityProfile.title). Switch to All modes or clear filters."
                         : "No provider has a single runnable mode enforcing all selected properties.")
                        .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    if settings.securityProfile != .privateCloud {
                        Button("Switch to All modes") { settings.securityProfile = .privateCloud }.controlSize(.small).buttonStyle(.cloakProminent).fixedSize()
                    }
                    Button("Show All") { withAnimation(reduceMotion ? nil : Motion.quick) { selectedTypes.removeAll() } }.controlSize(.small).fixedSize()
                }.cloudOverviewSurface()
            } else {
                LazyVGrid(columns: Self.galleryColumns, spacing: 10) { ForEach(visible) { providerCard(for: $0, activeFilter: activeFilter, taxonomy: taxonomy) } }
                    .animation(reduceMotion ? nil : Motion.quick, value: activeFilter)
            }
        }
    }

    private var secretsBrokerCard: some View {
        let sb = SecretsBrokerService.shared
        let actions = HStack(spacing: 8) {
            if sb.tunnelState.isActive { Button("Stop Tunnel") { sb.stopTunnel() }.controlSize(.small).fixedSize() }
            else if !sb.remoteHost.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { Button("Start Tunnel") { sb.startTunnel() }.controlSize(.small).fixedSize() }
            Button("Manage…") { AppDelegate.current?.showLocalWorkspace(page: .secretsBroker, returnTo: CloakReturnLink(sphere: .cloudAndCredits, label: "Cloud AI")) }.controlSize(.small).fixedSize()
        }
        let header = HStack(alignment: .top, spacing: 10) {
            Image(systemName: "key.viewfinder").font(.callout.weight(.medium)).foregroundStyle(.tint)
                .frame(width: 28, height: 28).background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text("Secrets & SSH Broker").fontWeight(.medium)
                    StatusPill(sb.tunnelState.isActive ? sb.tunnelState.badgeTitle : (sb.isRunning ? "Local Ready" : "Stopped"), sb.tunnelState.isActive ? sb.tunnelState.badgeTone : (sb.isRunning ? .ready : .off)).fixedSize()
                }
                Text("Touch ID approval for 1Password secrets & hostbound SSH keys on remote Linux cloud VMs or local agents (credited to nearai/op-broker, MIT).")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        return VStack(alignment: .leading, spacing: 8) {
            Text("Remote Cloud Host Credentials").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) { header; Spacer(minLength: 8); actions }
                VStack(alignment: .leading, spacing: 8) { header; HStack { Spacer(minLength: 0); actions } }
            }
        }.cloudOverviewSurface()
    }

    private var inspectBridgeAndBackupCard: some View {
        DisclosureGroup(isExpanded: Binding(get: { showInspectBridgeAndBackup }, set: { next in withAnimation(reduceMotion ? nil : Motion.settle) { showInspectBridgeAndBackup = next } })) {
            VStack(alignment: .leading, spacing: 10) {
                BetaWalletNotice(includeZkAPILimit: true)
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
                        .controlSize(.small).tip("Top up Venice, Surplus, OpenGradient, or zkAPI from Privacy Pools Wallet via a fresh zero-ETH ephemeral address over Tor.")
                    Button { activeSheet = .recovery } label: { Label("Encrypted Backup…", systemImage: "lock.shield") }
                        .controlSize(.small).tip("Export or restore a password-encrypted .cloakvault backup of your self-custodial EVM wallets.")
                    Button("Terms & Privacy") { activeSheet = .terms }.controlSize(.small)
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
            }.padding(.top, 10)
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "arrow.left.arrow.right.circle").foregroundStyle(.secondary)
                Text("Inspect, Bridge & Backup").fontWeight(.medium); Spacer()
                Text("Arc · Cross-Rail · .cloakvault").font(.caption).foregroundStyle(.secondary)
            }
        }.cloudOverviewSurface()
    }

    private func providerRail(for provider: SettingsView.CloudProviderTab) -> String {
        switch provider {
        case .wallets: ""; case .zkapi: "Unlinkable ZK ETH proofs over Tor"; case .near: "Hardware-verified TEE · API key"; case .phala: "Verified TEE · API key"
        case .boundless: "Pay per message · Tempo USDC.e"
        case .venice: settings.venicePays == .key ? "DIEM / credits · Private ZDR" : "Base USDC · Private ZDR"
        case .surplus: settings.surplusPays == .key ? "500+ models · Surplus API key" : "500+ models · Base USDC x402"
        case .chutes: "Standard HTTPS · API key"; case .orbio: "Attested Incognito & Gateway"
        case .openGradient: "OHTTP Relay & Base $OPG x402"; case .primeInference: "Prime Hosted & Gateway · API key"
        case .openRouter: settings.openrouterRequireZDR ? "ZDR pinned · API key" : "Multi-host router · API key"
        case .engy: settings.engyRequireZDR ? "Certified ZDR · API key" : "Worker pool · API key"
        case .deepInfra: "Direct OpenAI-compatible host"; case .akashMl: "Direct AkashML host · API key"
        }
    }

    private func providerStatus(for provider: SettingsView.CloudProviderTab) -> OverviewStatus {
        switch provider {
        case .wallets: .state("", .off); case .zkapi: zkAPIStatus; case .near: nearStatus; case .boundless: boundlessStatus
        case .venice: veniceStatus; case .surplus: surplusStatus; case .orbio: orbioStatus
        case .openGradient: (AppDelegate.current?.openGradientMode.isPrivateConfigured == true || AppDelegate.current?.openGradientMode.walletAddress != nil) ? .state("Configured", .ready) : .state("Not set up", .off)
        case .chutes, .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .phala: compatStatus(provider)
        }
    }

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    private var breakUIBypassTerms: Bool { BreakUIStore.shared.isActive }
    private var breakUIUnified: UnifiedBalanceSummary? { BreakUIStore.shared.cloudUnifiedSummary }
    private var breakUIVeniceMode: VeniceMode? { BreakUIStore.shared.cloudVeniceMode(supervisor: supervisor, settings: settings) }
    #else
    private var breakUIBypassTerms: Bool { false }; private var breakUIUnified: UnifiedBalanceSummary? { nil }; private var breakUIVeniceMode: VeniceMode? { nil }
    #endif

    private func providerCard(for provider: SettingsView.CloudProviderTab, activeFilter: Set<SettingsView.CloudPrivacyTag>, taxonomy: SettingsView.CloudPrivacyTaxonomy.Snapshot) -> some View {
        let status = providerStatus(for: provider); var rail = providerRail(for: provider)
        var amount: String? = { if case .amount(let a) = status { return a }; return nil }()
        var pill: (String, Tone)? = { if case .state(let w, let t) = status { return (w, t) }; return nil }()
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if let ov = BreakUIStore.shared.cloudCardOverride(for: provider) { rail = ov.rail; amount = ov.amount; pill = ov.pill }
        #endif
        let mode = taxonomy.displayMode(for: provider, selected: activeFilter)
        let multiMode = taxonomy.modes(for: provider).filter(\.runnable).count > 1
        return CloudProviderGalleryCard(
            provider: provider, rail: rail, displayMode: mode, showModeLabel: multiMode && !activeFilter.isEmpty,
            statusAmount: amount, statusPill: pill, activeFilter: activeFilter,
            isHovered: (previewHoveredProvider ?? hoveredProvider) == provider,
            onHoverChange: { if $0 { hoveredProvider = provider } else if hoveredProvider == provider { hoveredProvider = nil } },
            onConfigure: { openCloudProvider(provider) },
            onOpenWebsite: { if let url = provider.websiteURL { activeSheet = .externalURL(url) } })
    }

    private func refreshAll() async {
        guard settings.securityProfile.allowsAnyCloud, settings.walletTermsAccepted, !refreshingAll else { return }
        refreshingAll = true; defer { refreshingAll = false }
        if supervisor.phase == .running && settings.securityProfile.allowsZkAPI { payer.follow() }
        if settings.securityProfile.allowsTokenInference, !settings.tokenTor || supervisor.phase == .running {
            await withTaskGroup(of: Void.self) { group in
                group.addTask { await veniceMode.refresh() }; group.addTask { await surplusMode.refresh() }; group.addTask { await wallet.refresh() }
                if settings.securityProfile == .privateCloud { group.addTask { await arcMode.refresh() } }
            }
        } else if settings.securityProfile == .privateCloud { await arcMode.refresh() }
        lastRefreshedAt = .now; await refreshCompatKeys()
    }
}

private struct CloudProviderGalleryCard: View {
    let provider: SettingsView.CloudProviderTab; let rail: String; let displayMode: SettingsView.CloudPrivacyTaxonomy.Mode?; let showModeLabel: Bool
    let statusAmount: String?; let statusPill: (String, Tone)?
    let activeFilter: Set<SettingsView.CloudPrivacyTag>; let isHovered: Bool
    let onHoverChange: (Bool) -> Void; let onConfigure: () -> Void; let onOpenWebsite: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion; @Environment(\.colorScheme) private var colorScheme; @FocusState private var isFocused: Bool

    var body: some View {
        let active = isHovered || isFocused, tags = displayMode?.enforcedTags ?? [.standard]
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 6) {
                CloudProviderLogo(provider: provider, size: 19).frame(width: 32, height: 32).background(Color.primary.opacity(0.065), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                Spacer(minLength: 4)
                HStack(spacing: 3) {
                    ForEach(tags) { kind in
                        let dim = !activeFilter.isEmpty && !activeFilter.contains(kind)
                        let modeNote = displayMode.map { " (\($0.label))" } ?? ""
                        Capsule().fill(kind.color(for: colorScheme).opacity(dim ? 0.25 : 0.95)).frame(width: 12, height: 5).tip("\(kind.title)\(modeNote): \(kind.summary)").accessibilityLabel("\(kind.title)\(modeNote)")
                    }
                }.padding(.top, 3)
            }
            VStack(alignment: .leading, spacing: 3) {
                Text(provider.title).font(.callout.weight(.semibold)).foregroundStyle(.primary).lineLimit(1).truncationMode(.tail)
                ZStack(alignment: .topLeading) {
                    Text(showModeLabel && displayMode != nil ? "Via \(displayMode!.label)" : rail).font(.caption).foregroundStyle(.secondary).lineLimit(2).fixedSize(horizontal: false, vertical: true).opacity(active ? 0 : 1)
                    if active { Button("Configure…", action: onConfigure).buttonStyle(.cloakProminent).controlSize(.small).transition(.opacity).accessibilityIdentifier("cloak.cloud.configure.\(provider.rawValue)") }
                }.frame(minHeight: 30, alignment: .topLeading)
            }
            Spacer(minLength: 2)
            HStack(alignment: .bottom, spacing: 5) {
                Spacer(minLength: 0)
                if let statusAmount { Text(statusAmount).font(.caption.weight(.medium)).monospacedDigit().foregroundStyle(.secondary).multilineTextAlignment(.trailing).fixedSize(horizontal: false, vertical: true) }
                else if let statusPill { StatusPill(statusPill.0, statusPill.1).fixedSize(horizontal: true, vertical: false) }
                if provider.websiteURL != nil {
                    Button(action: onOpenWebsite) {
                        Image(systemName: "arrow.up.right").flipsForRightToLeftLayoutDirection(true).font(.caption2.weight(.semibold)).foregroundStyle(active ? Color.primary : Color.secondary)
                            .frame(width: 22, height: 22).background(Color.primary.opacity(active ? 0.11 : 0.055), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                    }.buttonStyle(.plain).tip("Open \(provider.websiteURL?.host() ?? provider.title) in default browser…").accessibilityLabel("Open \(provider.title) website").accessibilityIdentifier("cloak.cloud.openSite.\(provider.rawValue)")
                }
            }
        }
        .padding(12).frame(maxWidth: .infinity, minHeight: 146, alignment: .topLeading)
        .background(Color.primary.opacity(active ? 0.075 : 0.045), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(active ? Color.accentColor.opacity(0.45) : Color.primary.opacity(0.085), lineWidth: active ? 1 : 0.75))
        .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .focusable().focused($isFocused).onKeyPress(.return) { onConfigure(); return .handled }.onTapGesture { onConfigure() }.onHover(perform: onHoverChange)
        .accessibilityElement(children: .contain).accessibilityAction(named: "Configure") { onConfigure() }.animation(reduceMotion ? nil : .easeOut(duration: 0.14), value: active)
    }
}

private extension View {
    func cloudOverviewSurface() -> some View {
        self.padding(14).frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75))
    }
}
