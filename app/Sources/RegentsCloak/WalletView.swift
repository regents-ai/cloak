import AppKit
import CloakChat
import CloakControl
import CloakSupervisor
import CoreImage.CIFilterBuiltins
import SwiftUI

struct WalletView: View {
    enum FundsTab: String, CaseIterable, Identifiable {
        case overview, boundless, near, surplus, venice, zkapi, arcBridge, activity
        var id: Self { self }
        var title: String {
            switch self {
            case .overview: "Overview"; case .boundless: "Boundless"; case .near: "NEAR AI"; case .surplus: "Surplus"
            case .venice: "Venice"; case .zkapi: "Anon Inference"; case .arcBridge: "Arc Bridge"; case .activity: "Activity"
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
                case .boundless, .boundlessKey: .boundless
                default: .overview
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
    let download: ModelDownload
    let kind: Chat.Kind
    let tokens: Tokens?
    let conversations: [Conversation]
    let spendReceipts: [SpendReceipt]
    let loadAllSpendReceipts: (() async -> [SpendReceipt])?
    let showDetails: () -> Void
    let showNearSettings: () -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private enum ActiveSheet: String, Identifiable {
        case crossRailBridge, terms, recovery
        #if CLOAK_DEV_PRIVATE_FUNDS
        case allowances
        #endif
        var id: Self { self }
    }

    @State private var tab: FundsTab
    @State private var activeSheet: ActiveSheet?
    @State private var refreshingTab = false
    @State private var lastRefreshedAt: Date?

    init(
        wallet: Wallet, veniceMode: VeniceMode, surplusMode: SurplusMode, arcMode: ArcMode, payer: Payer, settings: AppSettings, nearMode: NearMode,
        download: ModelDownload, kind: Chat.Kind, tokens: Tokens?, conversations: [Conversation] = [], spendReceipts: [SpendReceipt] = [],
        loadAllSpendReceipts: (() async -> [SpendReceipt])? = nil, initialTab: FundsTab? = nil,
        showDetails: @escaping () -> Void, showNearSettings: @escaping () -> Void
    ) {
        self.wallet = wallet; self.veniceMode = veniceMode; self.surplusMode = surplusMode; self.arcMode = arcMode; self.payer = payer
        self.settings = settings; self.nearMode = nearMode; self.download = download; self.kind = kind; self.tokens = tokens
        self.conversations = conversations; self.spendReceipts = spendReceipts; self.loadAllSpendReceipts = loadAllSpendReceipts
        self.showDetails = showDetails; self.showNearSettings = showNearSettings
        let allowed = FundsTab.visibleTabs(for: settings.effectiveSecurityProfile)
        _tab = State(initialValue: initialTab.flatMap { allowed.contains($0) ? $0 : nil } ?? FundsTab(kind: kind, payProvider: settings.payProvider, profile: settings.effectiveSecurityProfile))
    }

    var body: some View {
        let running = wallet.supervisor.phase == .running
        let tokenReady = !settings.tokenTor || running
        let visibleTabs = FundsTab.visibleTabs(for: settings.effectiveSecurityProfile)
        Group {
            if !settings.effectiveSecurityProfile.allowsAnyCloud {
                ActionSheetChrome(title: "Funds", width: 680) {
                    LocalOnlyDisabledPane(
                        title: "Wallets Off",
                        message: settings.offlineSessionEnforced
                            ? "Strict Offline Session is active — cloud wallet reads, crypto deposits, and cloud API keys are paused until you end the offline session."
                            : "\(settings.effectiveSecurityProfile.title) allows no cloud wallet reads, crypto deposits or cloud API keys. Choose \(SecurityProfile.anonCloud.title) or \(SecurityProfile.privateCloud.title) in Settings → General.",
                        profile: settings.effectiveSecurityProfile, showOffPill: false
                    ).formStyle(.grouped).scrollContentBackground(.hidden)
                } footer: {
                    Spacer(); Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
                }
            } else if !settings.walletTermsAccepted {
                WalletTermsGateView(settings: settings, onCancel: { dismiss() }).frame(minWidth: 320, idealWidth: 640, maxWidth: 680, minHeight: 420, idealHeight: 580)
            } else {
                fundsContent(running: running, tokenReady: tokenReady, visibleTabs: visibleTabs)
            }
        }
        .sheet(item: $activeSheet) { sheet in
            switch sheet {
            case .crossRailBridge:
                CrossRailBridgeSheet(
                    supervisor: wallet.supervisor, settings: settings, wallet: wallet, veniceMode: veniceMode, arcMode: arcMode, payer: payer,
                    openZkAPITab: { activeSheet = nil; tab = .zkapi }, onClose: { activeSheet = nil })
            case .terms:
                WalletTermsGateView(settings: settings, readOnly: true) { activeSheet = nil }.frame(minWidth: 320, idealWidth: 640, maxWidth: 680, minHeight: 420, idealHeight: 580)
            case .recovery:
                WalletRecoverySheet(wallet: wallet, veniceMode: veniceMode, surplusMode: surplusMode, arcMode: arcMode)
            #if CLOAK_DEV_PRIVATE_FUNDS
            case .allowances:
                WalletAllowanceView(wallet: .shared)
            #endif
            }
        }
        .dismissOnSheetRequest()
        .modalEditingGuard(
            wallet.presence == .creating || wallet.mutating
            || veniceMode.presence == .creating || veniceMode.adding
            || surplusMode.presence == .creating || surplusMode.approvingPermit2
            || arcMode.presence == .creating || arcMode.working
            || payer.review != nil || payer.withdrawalPreview != nil || payer.activity != nil
        )
    }

    private func fundsContent(running: Bool, tokenReady: Bool, visibleTabs: [FundsTab]) -> some View {
        VStack(spacing: 0) {
            VStack(spacing: 10) {
                HStack(spacing: 12) {
                    HStack(spacing: 6) { Text("Funds").font(.headline).fixedSize(); CalmStatusLabel("Beta", .attention, truncatable: false, sep: true) }.fixedSize()
                    Spacer(minLength: 10)
                    if visibleTabs.count == 1, let only = visibleTabs.first { Text(only.title).font(.subheadline.weight(.medium)).foregroundStyle(.secondary) }
                    if tab == .boundless {
                        BoundlessTourButton { track in
                            dismiss()
                            BoundlessTourController.shared.start(track)
                        }
                    } else {
                        WhyCryptoButton(tab: tab)
                    }
                }
                if visibleTabs.count > 1 {
                    let unresolved30d = CloudSpendAnalytics.summarize(conversations: conversations, spendReceipts: spendReceipts, timeframe: .thirtyDays).unresolvedCount
                    FundsTabBar(tabs: visibleTabs, selection: $tab, activityUnresolvedCount: unresolved30d)
                }
            }.padding(.horizontal, 24).padding(.vertical, 12)
            Divider()
            ScrollViewReader { proxy in
                Form {
                    if tab == .zkapi || (tab == .boundless && settings.boundlessRail != .key) || tab == .venice {
                        Section { BetaWalletNotice(includeZkAPILimit: tab == .zkapi) }
                    }
                    if (tab == .zkapi && !running) || ((tab == .boundless || tab == .venice || tab == .surplus) && !tokenReady) {
                        Section { StartRow(supervisor: wallet.supervisor, download: download) { dismiss(); showDetails() } }
                    }
                    tabBody(running: running, tokenReady: tokenReady)
                }
                .formStyle(.grouped).scrollContentBackground(.hidden)
                .onChange(of: payer.review) { _, r in if r != nil { DispatchQueue.main.async { withAnimation(reduceMotion ? nil : Motion.settle) { proxy.scrollTo("v-review-actions", anchor: .bottom) } } } }
                .onChange(of: payer.stop) { _, s in if s != nil { DispatchQueue.main.async { withAnimation(reduceMotion ? nil : Motion.settle) { proxy.scrollTo("v-stop-banner", anchor: .center) } } } }
            }
            .refreshable { await refreshActiveTab(running: running, tokenReady: tokenReady, ensureLoaded: false) }
            Divider()
            footerBar(running: running, tokenReady: tokenReady)
        }
        .frame(minWidth: 360, idealWidth: 760, maxWidth: 760).frame(maxHeight: 660).textSelection(.enabled)
        .onChange(of: kind) { _, next in tab = FundsTab(kind: next, payProvider: settings.payProvider, profile: settings.effectiveSecurityProfile) }
        .onChange(of: settings.effectiveSecurityProfile) { _, p in
            let allowed = FundsTab.visibleTabs(for: p)
            if !allowed.contains(tab), let fallback = allowed.first { tab = fallback }
        }
        .task(id: "\(settings.walletTermsAccepted)-\(tab.rawValue)-\(running)-\(tokenReady)") {
            guard settings.walletTermsAccepted else { return }
            await refreshActiveTab(running: running, tokenReady: tokenReady, ensureLoaded: true)
        }
    }

    @ViewBuilder private func tabBody(running: Bool, tokenReady: Bool) -> some View {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        let effWallet = BreakUIStore.shared.cloudBoundlessWallet(supervisor: wallet.supervisor, settings: settings) ?? wallet
        let effVenice = BreakUIStore.shared.cloudVeniceMode(supervisor: wallet.supervisor, settings: settings) ?? veniceMode
        let effSurplus = BreakUIStore.shared.cloudSurplusMode(supervisor: wallet.supervisor, settings: settings) ?? surplusMode
        let effArc = BreakUIStore.shared.cloudArcMode(supervisor: wallet.supervisor, settings: settings) ?? arcMode
        let effPayer = BreakUIStore.shared.cloudZkAPIPayer(queue: payer.queue) ?? payer
        let effNear = BreakUIStore.shared.cloudNearMode(near: nearMode.near, supervisor: wallet.supervisor, settings: settings) ?? nearMode
        let effUnified = BreakUIStore.shared.cloudUnifiedSummary
        let effReceipts = BreakUIStore.shared.cloudSpendReceipts ?? spendReceipts
        let effRunning = BreakUIStore.shared.isActive ? true : running
        #else
        let effWallet = wallet; let effVenice = veniceMode; let effSurplus = surplusMode; let effArc = arcMode; let effPayer = payer; let effNear = nearMode
        let effUnified: UnifiedBalanceSummary? = nil; let effReceipts = spendReceipts; let effRunning = running
        #endif
        switch tab {
        case .overview:
            let unified = effUnified ?? UnifiedBalanceBuilder.snapshot(settings: settings, wallet: effWallet, veniceMode: effVenice, surplusMode: effSurplus, arcMode: effArc, payer: effPayer, nearMode: effNear)
            UnifiedBalanceCard(
                summary: unified,
                primaryActionTitle: settings.effectiveSecurityProfile == .privateCloud ? "Bridge Funds…" : nil,
                primaryAction: settings.effectiveSecurityProfile == .privateCloud ? { activeSheet = .crossRailBridge } : nil)
            if settings.effectiveSecurityProfile.allowsTokenInference && settings.venicePays == .key && effVenice.hasKey == true {
                VeniceAccountCreditSection(
                    venice: effVenice, running: tokenReady, compact: true, onManage: { tab = .venice }, isVisible: tab == .overview
                )
            }
            let activity30d = CloudSpendAnalytics.summarize(conversations: conversations, spendReceipts: effReceipts, timeframe: .thirtyDays)
            if activity30d.totalRequests > 0 {
                Section("30-day usage") {
                    ResponsiveActionRow(vSpacing: 8) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(overviewActivityHeadline(activity30d)).font(.callout.weight(.medium)).monospacedDigit().fixedSize(horizontal: false, vertical: true)
                            Text("\(activity30d.totalRequests.formatted()) \(activity30d.totalRequests == 1 ? "request" : "requests") across Chat and External Apps").font(.caption).foregroundStyle(.secondary).monospacedDigit().fixedSize(horizontal: false, vertical: true)
                        }
                    } actions: {
                        HStack(spacing: 8) {
                            if activity30d.unresolvedCount > 0 { CalmStatusLabel("\(activity30d.unresolvedCount.formatted()) unknown", .attention, truncatable: false) }
                            Button("View Activity") { tab = .activity }.controlSize(.small).fixedSize()
                        }
                    }.padding(.vertical, 2)
                }
            }
            Section {
                ForEach(unified.providers) { row in
                    ResponsiveActionRow(minWidth: 140, idealWidth: 200) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(row.name).font(.callout.weight(.medium))
                            Text(row.privacyTag).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                    } actions: {
                        HStack(spacing: 8) {
                            CalmStatusLabel(row.statusText, row.isReady ? .ready : .off, truncatable: false)
                            Button("Manage") {
                                tab = switch row.id { case .boundless: .boundless; case .near: .near; case .surplus: .surplus; case .venice: .venice; case .zkapi: .zkapi }
                            }.controlSize(.small).fixedSize()
                        }
                    }.padding(.vertical, 2)
                }
            } header: { Text("Providers") } footer: { Text("Each is self-custodial or uses your own key. Back up all wallets with Encrypted Backup.") }
        case .boundless:
            Section {
                if let payments = AppDelegate.current?.boundless { BoundlessNetworks(payments: payments) }
                TokenTorToggleRow(settings: settings)
            }
            WalletSections(wallet: effWallet, running: tokenReady)
        case .near:
            NearPayment(mode: effNear, tokens: tokens) { dismiss(); showNearSettings() }
        case .surplus:
            Section { TokenTorToggleRow(settings: settings) }; SurplusFundsSections(surplus: effSurplus, settings: settings, running: tokenReady)
        case .venice:
            Section { TokenTorToggleRow(settings: settings) }
            VeniceFundsSections(venice: effVenice, settings: settings, running: tokenReady, isVisible: tab == .venice)
        case .zkapi:
            VWallet(payer: effPayer, settings: settings, running: effRunning)
        case .arcBridge:
            ArcFundsSections(arc: effArc, veniceAddress: effVenice.presence.address, settings: settings)
        case .activity:
            CloudActivityView(conversations: conversations, initialSpendReceipts: spendReceipts, loadAllSpendReceipts: loadAllSpendReceipts)
        }
    }

    private func footerBar(running: Bool, tokenReady: Bool) -> some View {
        let boundlessBusy = AppDelegate.current?.boundless.refreshing == true
            || AppDelegate.current?.boundless.busy == true
        let busy = refreshingTab
            || (tab == .boundless && (wallet.working > 0 || wallet.presence == .creating || boundlessBusy))
            || (tab == .venice && veniceMode.working > 0)
            || (tab == .surplus && surplusMode.working > 0)
            || (tab == .zkapi && payer.working > 0 && payer.activity == nil)
            || (tab == .arcBridge && arcMode.working)
        let hasBoundlessKey = AppDelegate.current?.madeChat?.compatIsReady(.boundlessKey) == true
        let canRefresh: Bool = switch tab {
        case .overview: true
        case .boundless:
            tokenReady && (
                settings.boundlessRail == .key
                    ? hasBoundlessKey
                    : (settings.boundlessRail != .tempo || wallet.presence.address != nil)
            )
        case .surplus, .venice: tokenReady
        case .zkapi: running
        case .arcBridge: arcMode.presence.address != nil
        case .near, .activity: false
        }
        let statusView = HStack(spacing: 6) {
            if busy { ProgressView().controlSize(.small) }
            else if let lastRefreshedAt {
                Text("Updated \(lastRefreshedAt.formatted(date: .omitted, time: .standard))").font(.caption2.monospacedDigit()).foregroundStyle(.secondary).lineLimit(1)
            }
        }
        let backupBtn = Button { activeSheet = .recovery } label: { Label("Encrypted Backup…", systemImage: "lock.shield") }
            .controlSize(.small).fixedSize().tip("Back up or restore your wallet keys with a password.")
        #if CLOAK_DEV_PRIVATE_FUNDS
        let allowBtn = Button { activeSheet = .allowances } label: { Label("Allowances…", systemImage: "hand.raised.shield") }
            .controlSize(.small).fixedSize().tip("Inspect and revoke active ERC-20 token approvals with Clear-Signing.")
        #endif
        let termsBtn = Button("Terms & Privacy") { activeSheet = .terms }.buttonStyle(.link).font(.callout).fixedSize()
        let primaryActions = HStack(spacing: 10) {
            if canRefresh {
                SymbolButton(tab == .overview ? "Refresh All" : "Refresh", symbol: "arrow.clockwise") {
                    Task { await refreshActiveTab(running: running, tokenReady: tokenReady, ensureLoaded: false) }
                }.disabled(busy).fixedSize()
            }
            Button("Done") { dismiss() }.keyboardShortcut(.defaultAction).fixedSize()
        }
        let compactMoreMenu = Menu {
            #if CLOAK_DEV_PRIVATE_FUNDS
            Button { activeSheet = .allowances } label: { Label("Allowances…", systemImage: "hand.raised.shield") }
            #endif
            Button { activeSheet = .recovery } label: { Label("Encrypted Backup…", systemImage: "lock.shield") }
            Button { activeSheet = .terms } label: { Label("Terms & Privacy", systemImage: "doc.text") }
        } label: {
            Label("More", systemImage: "ellipsis.circle").labelStyle(.iconOnly)
        }
        .menuStyle(.borderlessButton).fixedSize().accessibilityLabel("More wallet actions")

        return ViewThatFits(in: .horizontal) {
            HStack(spacing: 10) {
                statusView.fixedSize(horizontal: true, vertical: false)
                Spacer(minLength: 8)
                #if CLOAK_DEV_PRIVATE_FUNDS
                allowBtn
                #endif
                backupBtn
                termsBtn
                primaryActions
            }
            HStack(spacing: 8) {
                compactMoreMenu
                statusView.fixedSize(horizontal: true, vertical: false)
                Spacer(minLength: 6)
                primaryActions
            }
            VStack(alignment: .leading, spacing: 6) {
                if busy || lastRefreshedAt != nil { statusView }
                HStack(spacing: 8) { compactMoreMenu; Spacer(minLength: 6); primaryActions }
            }
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 14)
    }

    private func refreshActiveTab(running: Bool, tokenReady: Bool, ensureLoaded: Bool) async {
        refreshingTab = true; defer { refreshingTab = false; lastRefreshedAt = .now }
        switch tab {
        case .overview:
            if ensureLoaded { await wallet.ensureLoaded() }
            if tokenReady {
                await withTaskGroup(of: Void.self) { g in
                    g.addTask { await wallet.refresh() }
                    g.addTask { await AppDelegate.current?.boundless.refresh() }
                    g.addTask { await veniceMode.refresh() }
                    g.addTask { await surplusMode.refresh() }
                    g.addTask { await arcMode.refresh() }
                }
            } else {
                await arcMode.refresh()
            }
            if running { payer.follow() }
        case .boundless:
            if settings.boundlessRail == .key {
                if tokenReady, let chat = AppDelegate.current?.madeChat, chat.compatIsReady(.boundlessKey) {
                    await chat.loadCompatModels(for: .boundlessKey, force: !ensureLoaded)
                }
            } else if settings.boundlessRail.isBase {
                if !ensureLoaded { await AppDelegate.current?.boundless.refresh() }
            } else {
                if ensureLoaded { await wallet.ensureLoaded() }
                if tokenReady { await wallet.refresh() }
            }
        case .surplus: if tokenReady { await surplusMode.refresh() }
        case .venice: if tokenReady { await veniceMode.refresh() }
        case .zkapi: if running || ensureLoaded { payer.follow() }
        case .arcBridge: await arcMode.refresh()
        case .near, .activity: break
        }
    }

    private func overviewActivityHeadline(_ s: CloudSpendAnalytics.Summary) -> String {
        var parts: [String] = []
        if s.diemCreditsMicroUSD > 0 { parts.append("\(SpendReceipt.formatDIEM(microUnits: s.diemCreditsMicroUSD)) DIEM") }
        if s.accountCreditsUSDMicroUSD > 0 { parts.append("\(ArcUSDC(microUnits: s.accountCreditsUSDMicroUSD).formattedUSD) credits") }
        if s.walletStablecoinMicroUSD > 0 { parts.append("\(ArcUSDC(microUnits: s.walletStablecoinMicroUSD).formattedUSD) wallet") }
        if s.ethSpentGwei > 0 { parts.append(UnifiedBalanceSummary.formatETH(gwei: s.ethSpentGwei)) }
        if parts.isEmpty { return s.unresolvedCount > 0 ? "\(s.unresolvedCount.formatted()) unresolved \(s.unresolvedCount == 1 ? "request" : "requests")" : "Activity recorded" }
        return parts.joined(separator: " · ")
    }
}

private struct FundsTabBar: View {
    private struct ScrollEdges: Equatable { var leading = false; var trailing = false }
    let tabs: [WalletView.FundsTab]; @Binding var selection: WalletView.FundsTab; let activityUnresolvedCount: Int
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var scrollEdges = ScrollEdges()
    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 4) {
                ForEach(tabs) { item in
                    FundsTabPill(title: item.title, selected: selection == item, badgeCount: item == .activity ? activityUnresolvedCount : 0, highContrast: contrast == .increased) {
                        withAnimation(reduceMotion ? nil : Motion.quick) { selection = item }
                    }.fixedSize(horizontal: true, vertical: false)
                }
            }.padding(3)
        }
        .onScrollGeometryChange(for: ScrollEdges.self) { geo in
            let overflows = geo.contentSize.width > geo.containerSize.width + 2
            return ScrollEdges(
                leading: overflows && geo.visibleRect.minX > 2,
                trailing: overflows && geo.visibleRect.maxX < geo.contentSize.width - 2
            )
        } action: { _, next in scrollEdges = next }
        .mask {
            HStack(spacing: 0) {
                if scrollEdges.leading { LinearGradient(colors: [.clear, .black], startPoint: .leading, endPoint: .trailing).frame(width: 18) }
                Color.black
                if scrollEdges.trailing { LinearGradient(colors: [.black, .clear], startPoint: .leading, endPoint: .trailing).frame(width: 24) }
            }
        }
        .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
    }
}

private struct FundsTabPill: View {
    let title: String; let selected: Bool; let badgeCount: Int; let highContrast: Bool; let action: () -> Void
    @State private var hovering = false
    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 6.5, style: .continuous)
        Button(action: action) {
            HStack(spacing: 4) {
                Text(title).font(.callout.weight(selected ? .semibold : .regular)).foregroundStyle(selected ? .primary : .secondary).lineLimit(1)
                if badgeCount > 0 {
                    Text(badgeCount > 999 ? "999+" : badgeCount.formatted()).font(.caption2.weight(.semibold)).monospacedDigit().foregroundStyle(.orange)
                }
            }.padding(.horizontal, 10).padding(.vertical, 4)
                .background(selected ? Color(nsColor: .controlBackgroundColor) : (hovering ? Color.primary.opacity(0.05) : .clear), in: shape)
                .overlay(shape.strokeBorder(selected ? Color.primary.opacity(highContrast ? 0.35 : 0.12) : .clear, lineWidth: 1))
                .shadow(color: selected ? Color.black.opacity(0.07) : .clear, radius: 1.5, y: 0.5).contentShape(shape)
        }.buttonStyle(.plain).accessibilityAddTraits(selected ? .isSelected : []).onHover { hovering = $0 }
    }
}

struct WalletPresenceGate<Held: View>: View {
    let presence: WalletPresence; let readingLabel, unreadableLabel: String; let absentHeader: String?
    let absentDescription, createButtonLabel: String; let canCreate: Bool
    let retry: () -> Void; let create: () -> Void; var onUseExisting: (() -> Void)? = nil; @ViewBuilder let held: (String) -> Held
    var body: some View {
        switch presence {
        case .looking:
            Section { HStack(spacing: 10) { ProgressView().controlSize(.small); Text(readingLabel).font(.callout).foregroundStyle(.secondary) }.padding(.vertical, 2) }
        case .unreadable:
            Section { Text(unreadableLabel).foregroundStyle(.secondary); HStack { Spacer(); Button("Try Again", action: retry) } }
        case .absent, .creating:
            Section {
                Text(absentDescription).foregroundStyle(.secondary)
                if canCreate {
                    HStack(spacing: 8) {
                        Spacer()
                        if let onUseExisting { Button("Use Existing…", action: onUseExisting).disabled(presence == .creating) }
                        Button(createButtonLabel, action: create).buttonStyle(.cloakProminent).disabled(presence == .creating)
                    }
                }
            } header: { if let absentHeader { Text(absentHeader) } }
        case .held(let address): held(address)
        }
    }
}

struct ExistingWalletSheet: View {
    let targetName: String; let excludeSlot: String
    let onImportHex: (String) async throws -> Void; let onImportData: (Data) async throws -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var found: [(slot: String, address: String, loadKey: @Sendable () throws -> Data)] = []
    @State private var loadingFound = true
    @State private var hexInput = ""; @State private var busy = false; @State private var errorMessage: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Text(verbatim: "Use Existing Wallet for \(targetName)").font(.headline).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).disabled(busy).fixedSize()
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if loadingFound {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.mini)
                            Text("Checking Cloak wallets…").font(.caption).foregroundStyle(.secondary)
                        }.padding(.vertical, 4)
                        Divider()
                    } else if !found.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("Reuse a Cloak EVM Wallet").font(.subheadline.weight(.medium))
                            Text("Copies the key into \(targetName)'s Keychain slot offline. Note: reusing an address links on-chain activity across providers.")
                                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            ForEach(found, id: \.slot) { item in
                                HStack(spacing: 8) {
                                    VStack(alignment: .leading, spacing: 1) {
                                        Text(item.slot).font(.callout.weight(.medium))
                                        Text(item.address).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(item.address)
                                    }.frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                                    Button("Use") {
                                        busy = true; errorMessage = nil
                                        Task {
                                            defer { busy = false }
                                            do {
                                                var data = try await Task.detached(priority: .userInitiated) { try item.loadKey() }.value
                                                defer { Places.zeroize(&data) }
                                                try await onImportData(data); dismiss()
                                            } catch { errorMessage = error.localizedDescription }
                                        }
                                    }.controlSize(.small).fixedSize().disabled(busy)
                                }.padding(.vertical, 3)
                            }
                        }
                        Divider()
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Import EVM Private Key").font(.subheadline.weight(.medium))
                        Text("Paste a 64-character hex private key (with or without 0x). Derived and stored 100% offline in macOS Keychain.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        HStack(spacing: 8) {
                            SecureField("EVM private key", text: $hexInput, prompt: Text("0x… 64-hex private key")).labelsHidden().accessibilityLabel("EVM private key").textFieldStyle(.roundedBorder).disabled(busy)
                            Button(busy ? "Importing…" : "Import") {
                                busy = true; errorMessage = nil; let raw = hexInput
                                Task {
                                    defer { busy = false }
                                    do { try await onImportHex(raw); hexInput = ""; dismiss() }
                                    catch { errorMessage = error.localizedDescription }
                                }
                            }.buttonStyle(.cloakProminent).fixedSize().disabled(busy || hexInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        }
                    }
                    if let errorMessage { Text(errorMessage).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
                }
            }.frame(maxHeight: 420)
        }.padding(18).frame(minWidth: 320, idealWidth: 470, maxWidth: 470)
            .dismissOnSheetRequest { if !busy { dismiss() } }
            .modalEditingGuard(busy || !hexInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            .onDisappear { hexInput = "" }
            .task {
                let candidates: [(String, () async throws -> String?, @Sendable () throws -> Data)] = [
                    ("Boundless", { try await WalletKeychain.address() }, { try WalletKeychain.key() }),
                    ("Venice", { try await VeniceWalletKeychain.address() }, { try VeniceWalletKeychain.key() }),
                    ("Surplus", { try await SurplusWalletKeychain.address() }, { try SurplusWalletKeychain.key() }),
                    ("Arc", { try await ArcWalletKeychain.address() }, { try ArcWalletKeychain.key() }),
                    ("OpenGradient", { try await OpenGradientWalletKeychain.address() }, { try OpenGradientWalletKeychain.key() }),
                    ("Taskmarket", { try await TaskmarketWalletKeychain.address() }, { try TaskmarketWalletKeychain.key() }),
                    ("Arkhai", { try await ArkhaiWalletKeychain.address() }, { try ArkhaiWalletKeychain.key() }),
                ]
                var results: [(slot: String, address: String, loadKey: @Sendable () throws -> Data)] = []
                for (slot, addrFn, keyFn) in candidates where slot != excludeSlot {
                    if let addr = try? await addrFn() { results.append((slot, addr, keyFn)) }
                }
                found = results; loadingFound = false
            }
    }
}

struct WalletAddressRow: View {
    let address, qrWarning: String
    var body: some View {
        LabeledContent("Address") {
            HStack(spacing: 4) {
                Text(address).font(.body.monospaced()).lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(address)
                CopyButton(text: address); CodeButton(address: address, only: qrWarning)
            }
        }
    }
}

private struct WhyCryptoButton: View {
    let tab: WalletView.FundsTab
    var body: some View {
        let note: String = switch tab {
        case .overview: "Cloak aggregates your spendable self-custodial on-chain USD balances across Boundless, Venice (Base USDC x402), and Arc without custodial lock-in, keeping Venice account recurring DIEM credits, Anon Inference ETH, and NEAR AI keys clearly separated on this Mac."
        case .boundless: "Base and Tempo use a wallet. API keys use prepaid credits."
        case .near: "Runs in hardware-attested Intel TDX + NVIDIA GPU enclaves using a standard NEAR AI Cloud API key — no crypto required."
        case .surplus: "Order-book inference across 500+ models with Surplus model checks, paid per prompt via gasless Base USDC (x402) or your own Surplus API key."
        case .venice: "Zero-data-retention inference funded either by your Venice account (daily DIEM credits from staked DIEM or account credits via an Inference API key) or by a separate local Base USDC wallet (x402 prepaid credit, no account)."
        case .zkapi: "Anon Inference uses zero-knowledge proofs (zkAPI) so each request is paid with a fresh one-time key — unlinkable to your ETH deposit or other threads. Within a thread, prompt content, history, and timing can still correlate turns."
        case .arcBridge: "Arc (chainID 5042) uses native USDC for gas with ~0.5s finality. It is a public ledger (not anonymous) — use Circle Gateway or CCTP V2 to move USDC into Base to fund Venice AI."
        case .activity: "Unified local accounting view across Cloak Chat and Connected Apps. Recurring DIEM credits, account credits, on-chain stablecoins, and zkAPI ETH are always tracked separately; exports include metadata only."
        }
        InfoButton("Payments", note: note)
    }
}

struct StartupProgressView: View {
    let supervisor: Supervisor
    @ScaledMetric(relativeTo: .callout) private var markSide: CGFloat = 16
    var body: some View {
        let current = supervisor.startStep ?? .checking, cover = supervisor.cover ?? supervisor.coverPreferred
        let frac = Float(current.rawValue + 1) / Float(max(1, Supervisor.StartStep.allCases.count))
        HStack(alignment: .top, spacing: 10) {
            CrownStageLoaderBadge(progress: frac, posture: 1)
            VStack(alignment: .leading, spacing: 7) {
                ForEach(Supervisor.StartStep.allCases) { step in
                    let isDone = step.rawValue < current.rawValue, isActive = step.rawValue == current.rawValue
                    HStack(alignment: .center, spacing: 8) {
                        ZStack {
                            if isDone { Image(systemName: "checkmark.circle.fill").font(.body).foregroundStyle(.green) }
                            else if isActive { ProgressView().controlSize(.mini) }
                            else { Image(systemName: "circle").font(.callout).foregroundStyle(.tertiary) }
                        }.frame(width: markSide, height: markSide).accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(stepLabel(step, cover: cover)).font(.callout).fontWeight(isActive ? .medium : .regular).monospacedDigit()
                                .foregroundStyle(isActive ? .primary : (isDone ? .secondary : .tertiary)).fixedSize(horizontal: false, vertical: true)
                                .accessibilityValue(isDone ? "Done" : (isActive ? "In progress" : ""))
                            if isActive && step == .checking, case .downloading(let done, let total) = supervisor.runtimePacks.state(for: .linuxVM), total > 0 {
                                HStack(spacing: 8) {
                                    ProgressView(value: Double(min(max(0, done), total)), total: Double(total)).controlSize(.small).accessibilityLabel("Download")
                                    Button("Cancel") { supervisor.send(.stop) }.buttonStyle(.borderless).font(.caption2.weight(.medium)).foregroundStyle(.secondary).fixedSize()
                                }
                                if let pack = supervisor.manifest.pack(.linuxVM) { DownloadSourceLink(url: pack.archiveURL) }
                            }
                        }
                    }
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
    }
    private func stepLabel(_ step: Supervisor.StartStep, cover: Bool) -> String {
        if step == .checking {
            switch supervisor.runtimePacks.state(for: .linuxVM) {
            case .downloading(let d, let t):
                return "Downloading the sandbox (\(CloakByteFormat.string(d)) / \(CloakByteFormat.string(t)))…"
            case .extracting: return "Checking the sandbox…"
            default: break
            }
        }
        return step.detail(cover: cover)
    }
}

struct LocalRewriterHelpButton: View {
    let download: ModelDownload
    var body: some View {
        let model = download.model.label
        let size = download.total > 0 ? DownloadSection.text(download.total) : nil
        let lead = size.map { "Local Prompt Rewriter · \(model) (\($0))" } ?? "Local Prompt Rewriter · \(model)"
        InfoButton("About the local rewriter", hint: "Explains what the \(model) local rewriter does.", mark: {
            Image(systemName: "questionmark.circle").font(.callout)
        }) {
            BulletNote(lead, bullets: [
                "Rewords prompts on this Mac when rewriting is on.",
                "Works alongside Tor, which routes network traffic.",
                "Unloads from memory when idle.",
            ])
        }
    }
}

struct StartRow: View {
    let supervisor: Supervisor; let download: ModelDownload; let showDetails: () -> Void
    var body: some View {
        let phase = supervisor.phase, fix = phase.reason.flatMap { Fix(for: $0, download: download) }
        let needsRewriter = (phase == .paused || phase == .ready) && download.state != .installed
        if download.isUnderWay && (needsRewriter || fix == .download(underWay: true)) {
            ModelActivity(download: download, showDetails: showDetails)
        } else if phase.state == .preparing {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Text("Starting Tor & Privacy Engine").font(.subheadline.weight(.semibold)); Spacer()
                    Text("Step \((supervisor.startStep?.rawValue ?? 0) + 1) of \(Supervisor.StartStep.allCases.count)").font(.caption).foregroundStyle(.secondary).monospacedDigit()
                }
                StartupProgressView(supervisor: supervisor)
            }.padding(.vertical, 2)
        } else {
            let leadingInfo = Group {
                if needsRewriter {
                    let model = download.model.label
                    let size = download.total > 0 ? DownloadSection.text(download.total) : nil
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 2) {
                            Text("Local rewriter")
                                .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            LocalRewriterHelpButton(download: download)
                        }
                        Text(size.map { "\(model) · \($0) · runs alongside Tor" } ?? "\(model) · runs alongside Tor")
                            .font(.caption).foregroundStyle(.secondary).monospacedDigit()
                            .fixedSize(horizontal: false, vertical: true)
                    }
                } else {
                    Text(words(phase, fix: fix)).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
            let trailingAction = Group {
                if needsRewriter {
                    Button("Download Model…", action: showDetails).buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                } else {
                    switch phase {
                    case .needsAttention:
                        switch fix {
                        case .start?: Button(Fix.start.title) { supervisor.send(.start) }.fixedSize()
                        case .download(let u)?: Button(Fix.download(underWay: u).title, action: showDetails).fixedSize()
                        case .repair?: Button(Fix.repair.title) { download.repair() }.fixedSize()
                        case .showModel?: Button(Fix.showModel.title, action: Fix.showModel).fixedSize()
                        case nil: EmptyView()
                        }
                    case .paused, .ready: Button("Start Tor") { supervisor.send(.start) }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(AppSettings.standard.effectiveSecurityProfile == .localOnly)
                    case .preparing, .stopping, .running: ProgressView().controlSize(.small)
                    }
                }
            }
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: 8, leadingMinWidth: 150, trailingWrap: .trailing) {
                leadingInfo
            } trailing: {
                trailingAction
            }
        }
    }
    private func words(_ phase: Phase, fix: Fix?) -> String {
        switch phase {
        case .paused: "Tor privacy engine is paused."; case .ready: "Tor privacy engine isn't running."; case .preparing: "Starting Tor privacy engine."
        case .stopping(.restart): "Tor privacy engine is restarting."; case .stopping: "Tor privacy engine is stopping."; case .running: "Tor privacy engine is running."
        case .needsAttention(let r): switch fix { case .start?, .download?, .repair?: r.title(with: fix); case .showModel?, nil: "\(r.title) \(r.remedy)" }
        }
    }
}

struct VeniceFundsSections: View {
    let venice: VeniceMode
    @Bindable var settings: AppSettings
    let running: Bool
    var isVisible = true
    @State private var onRampTarget: CardOnRamp.Target?
    @State private var topUpText = "5"
    @State private var topUpError: String?
    @State private var pendingTopUp: Amount?
    @State private var apiKeyInput = ""
    @State private var keyBusy = false
    @State private var keyError: String?
    @State private var confirmingRemoveKey = false
    @State private var showExistingWallet = false
    @State private var confirmExternalURL: URL?
    private static let onlyBaseUSDC = "Send USDC on Base only — other assets can't be recovered."

    var body: some View {
        Section {
            AdaptiveSegmentedPicker(title: "Pay with", selection: $settings.venicePays, labelsHidden: false, fixedSegmented: false) {
                Text("Base USDC").tag(VeniceChat.Pays.wallet)
                Text("Venice Account").tag(VeniceChat.Pays.key)
            }
        } footer: {
            Text(settings.venicePays == .key ? "Uses daily DIEM credits or account credits on your Venice Inference API key. No Base USDC wallet needed." : "Separate wallet-funded x402 prepaid credit from Base USDC on this Mac (does not use Venice account DIEM credits).").foregroundStyle(.secondary)
        }
        if settings.venicePays == .wallet {
            if settings.walletTermsAccepted { walletSections } else {
                Section { Text("Accept Beta Wallet Terms in Cloud AI → Overview to create or spend from a Base USDC wallet.").font(.callout).foregroundStyle(.secondary) }
            }
        } else { keySection }
        modelsSection
            .onChange(of: settings.venicePays) { _, next in
                if next == .key, running, venice.hasKey == true, venice.keyAccount == nil { Task { await venice.refreshKeyAccount() } }
            }
            .sheet(item: $onRampTarget) { target in CardOnRampSheet(target: target) { Task { await venice.refreshBalances() } } }
            .sheet(isPresented: $showExistingWallet) {
                ExistingWalletSheet(targetName: "Venice", excludeSlot: "Venice", onImportHex: { try await venice.importWallet(privateKeyHex: $0) }, onImportData: { try await venice.importWallet(keyData: $0) })
            }
            .cloakExternalBrowserSheet($confirmExternalURL)
    }

    @ViewBuilder private var walletSections: some View {
        if let stop = venice.walletStop {
            Section { StopRow(stop: stop, viaTor: settings.tokenTor, retry: venice.presence == .absent ? { Task { await venice.createWallet() } } : nil, dismiss: { venice.dismissWalletStop() }) }
        }
        WalletPresenceGate(
            presence: venice.presence, readingLabel: "Reading Venice Base wallet…", unreadableLabel: "Cloak couldn't read the Venice wallet from Keychain.",
            absentHeader: "Venice Wallet", absentDescription: "Creates a local Base USDC wallet on this Mac offline — pay per prompt with no Venice account.",
            createButtonLabel: "Create Venice Wallet", canCreate: true,
            retry: { Task { await venice.findWallet() } }, create: { Task { await venice.createWallet() } }, onUseExisting: { showExistingWallet = true }
        ) { address in
            Section {
                WalletAddressRow(address: address, qrWarning: Self.onlyBaseUSDC)
                LabeledContent("Network", value: "Base (USDC)")
                Only(words: Self.onlyBaseUSDC)
                LabeledContent("Wallet USDC") {
                    if let funds = venice.funds { Text("\(funds.dollars.formatted(.currency(code: "USD"))) USDC").monospacedDigit() }
                    else if venice.fundsFailed {
                        HStack(spacing: 6) {
                            Text(settings.tokenTor ? "Couldn't read over Tor" : "Couldn't read balance").foregroundStyle(.secondary)
                            if running { Button(venice.working > 0 ? "Checking…" : "Try Again") { Task { await venice.refreshBalances() } }.controlSize(.small).disabled(venice.working > 0) }
                        }
                    } else { Unread(running: running, what: "Base USDC balance") }
                }
                HStack(spacing: 8) {
                    ExportPrivateKeyButton(title: "Venice Wallet", address: address, loadKey: { try VeniceWalletKeychain.key() })
                    Spacer(minLength: 0)
                    if CardOnRamp.canOffer(for: settings) {
                        Button { onRampTarget = .baseUSDC(address: address) } label: { Label("Add Funds", systemImage: "creditcard") }.buttonStyle(.cloakProminent)
                    }
                }
            } header: { Text("Venice Wallet") } footer: {
                VStack(alignment: .leading, spacing: 4) {
                    Text(
                        "Beta: keep working balances small. Venice top-ups are gasless; moving unspent Base USDC "
                            + "out via an external wallet requires a small amount of Base ETH for gas. "
                            + "Stored in this Mac's Keychain (not synced to iCloud)."
                    )
                    .foregroundStyle(.secondary)
                    CloakExternalLink(
                        "Wallet security & recovery",
                        url: URL(string: "https://regents.sh/docs/cloak/wallets")!
                    )
                    .buttonStyle(.link)
                }
            }
            creditSection
        }
    }

    private var creditSection: some View {
        Section("Venice Credit") {
            LabeledContent("Credit Balance") {
                if let usd = venice.credit?.usd { Text(usd.formatted(.currency(code: "USD"))).font(.title3.weight(.semibold)).monospacedDigit() }
                else if let stop = venice.accountStop { Text(stop.kind.title).foregroundStyle(.secondary) }
                else { Unread(running: running, what: "Venice credit") }
            }
            if running {
                let presetButtons = ForEach(["5", "10", "20"], id: \.self) { p in
                    Button("$\(p)") { topUpText = p; topUpError = nil }.controlSize(.small).buttonStyle(.cloakPush).fixedSize().tint(topUpText == p ? .accentColor : nil)
                }
                let amountAndSubmit = HStack(spacing: 6) {
                    Text("$").foregroundStyle(.secondary)
                    TextField("Amount", text: $topUpText, prompt: Text("5")).labelsHidden().textFieldStyle(.roundedBorder).font(.body.monospacedDigit())
                        .accessibilityLabel("Top-up amount in US dollars").frame(minWidth: 68, maxWidth: 100).onChange(of: topUpText) { topUpError = nil }
                    Button(venice.adding ? "Topping Up…" : "Top Up") { prepareTopUp() }
                        .fixedSize().disabled(venice.adding || venice.topUpUncertain)
                }
                ViewThatFits(in: .horizontal) {
                    LabeledContent("Add Credit") { HStack(spacing: 6) { presetButtons; amountAndSubmit } }
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Add Credit")
                        TMFlowLayout(spacing: 6) { presetButtons }
                        HStack { Spacer(minLength: 0); amountAndSubmit }
                    }
                }
                .confirmationDialog(pendingTopUp.map { "Top Up \($0.dollars.formatted(.currency(code: "USD"))) to Venice Credit?" } ?? "Top Up Venice Credit?",
                    isPresented: Binding(get: { pendingTopUp != nil }, set: { if !$0 { pendingTopUp = nil } }), titleVisibility: .visible) {
                    if let amount = pendingTopUp { Button("Top Up \(amount.dollars.formatted(.currency(code: "USD")))") { pendingTopUp = nil; Task { await venice.topUp(amount) } } }
                    Button("Cancel", role: .cancel) { pendingTopUp = nil }
                } message: { Text("Signs a gasless Base USDC transfer to Venice Credit. Top-ups are irreversible and non-refundable.") }
                if let least = venice.terms?.least { Text("Minimum top-up: \(least.dollars.formatted(.currency(code: "USD"))) USDC on Base.").font(.caption).monospacedDigit().foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                Text("Beta: Base USDC top-ups are irreversible on-chain transfers. Move only what you expect to spend.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                if let topUpError { Text(topUpError).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
                if let added = venice.added { Label("Added \(added.credited.formatted(.currency(code: "USD"))) credit.", systemImage: "checkmark.circle.fill").monospacedDigit().foregroundStyle(.green).fixedSize(horizontal: false, vertical: true) }
                else if let settled = venice.topUpSettledNotice {
                    Label(settled, systemImage: "info.circle").foregroundStyle(.secondary).fixedSize(
                        horizontal: false, vertical: true)
                }
                if let pending = venice.uncertainTopUp {
                    TimelineView(.periodic(from: .now, by: 1)) { ctx in
                        let rem = max(1, Int(pending.expiresAt.timeIntervalSince(ctx.date).rounded(.up)))
                        let message: String = if ctx.date >= pending.expiresAt {
                            "The earlier top-up authorization expired. Verify its status before trying again."
                        } else if pending.checkedUnchanged {
                            "This payment may still settle. Approval expires in \(String(format: "%d:%02d", rem / 60, rem % 60))."
                        } else {
                            "A top-up was signed and may still settle on Base. Verify its status before trying again."
                        }
                        let msgView = Label(message, systemImage: "exclamationmark.triangle.fill").symbolRenderingMode(.multicolor).font(.callout).monospacedDigit().fixedSize(horizontal: false, vertical: true)
                        if running {
                            ResponsiveActionRow(alignment: .top, idealWidth: 240, hSpacing: 8) { msgView } actions: {
                                Button(venice.working > 0 ? "Verifying…" : "Verify Balances") { Task { await venice.refreshBalances() } }.controlSize(.small).fixedSize().disabled(venice.working > 0)
                            }
                        } else { msgView }
                    }
                } else if let stop = venice.topUpStop {
                    Label("\(stop.kind.title): \(stop.kind.words)", systemImage: "exclamationmark.triangle.fill").symbolRenderingMode(.multicolor).font(.callout).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    @ViewBuilder private var keySection: some View {
        if venice.hasKey == true {
            VeniceAccountCreditSection(
                venice: venice, running: running, activeModelID: venice.effectiveChoice?.id, isVisible: isVisible
            )
        }
        Section {
            if venice.hasKey == true {
                LabeledContent("Inference API Key") {
                    HStack(spacing: 8) {
                        CalmStatusLabel("Saved", .ready, truncatable: false)
                        Button("Remove", role: .destructive) { confirmingRemoveKey = true }.fixedSize().disabled(keyBusy)
                    }
                }
                .confirmationDialog("Remove Venice API Key?", isPresented: $confirmingRemoveKey) {
                    Button("Remove", role: .destructive) {
                        keyBusy = true; keyError = nil
                        Task { do { try await venice.removeKey() } catch { keyError = "Couldn't remove key." }; keyBusy = false }
                    }
                    Button("Cancel", role: .cancel) {}
                } message: { Text("Venice account DIEM and credit billing stop until you save a key again or switch to Base USDC wallet.") }
            } else if venice.hasKey == nil {
                HStack(spacing: 8) {
                    Text("Couldn't check Venice API key in Keychain.").foregroundStyle(.secondary); Spacer()
                    Button(keyBusy ? "Checking…" : "Try Again") {
                        keyBusy = true
                        Task { await venice.findKey(); keyBusy = false }
                    }.controlSize(.small).disabled(keyBusy)
                }
            } else {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Use recurring daily DIEM credits (or Venice account credits) with a standard Inference API key — no Base USDC wallet needed.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    VStack(alignment: .leading, spacing: 3) {
                        Text("1. Stake VVV to get sVVV, then lock sVVV to mint and stake DIEM on Venice for daily API credit.")
                        Text("2. Create an Inference API key (not an Admin key) on venice.ai/settings/api.")
                        Text("3. Optional: set a $0 USD spending limit on that key to keep spending on DIEM credits only.")
                    }.font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    VeniceExternalLinksBar(confirmURL: $confirmExternalURL, keyActionTitle: "Create Inference key")
                }.padding(.vertical, 2)
                HStack(spacing: 8) {
                    SecureField("Venice Inference API key", text: $apiKeyInput, prompt: Text("Paste Venice Inference key")).labelsHidden().textFieldStyle(.roundedBorder).multilineTextAlignment(.leading).accessibilityLabel("Venice Inference API key")
                    Button("Save") {
                        let trimmed = apiKeyInput.trimmingCharacters(in: .whitespacesAndNewlines); guard !trimmed.isEmpty else { return }
                        keyBusy = true; keyError = nil
                        Task {
                            do { try await venice.saveKey(trimmed); apiKeyInput = "" } catch { keyError = "Couldn't save key to Keychain." }
                            keyBusy = false
                        }
                    }.buttonStyle(.cloakProminent).fixedSize().disabled(keyBusy || apiKeyInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            if let keyError { Text(verbatim: keyError).font(.caption).foregroundStyle(.red) }
        } header: { Text(venice.hasKey == true ? "API Key" : "Connect Venice Account (DIEM / Credits)") } footer: {
            if venice.hasKey == true { Text("Stored in this Mac's Keychain only (never synced to iCloud). Use an Inference-only key, not an Admin key.").foregroundStyle(.secondary) }
        }
    }

    @ViewBuilder private var modelsSection: some View {
        Section {
            let offered = venice.offered
            if !offered.isEmpty {
                let selectedID = Binding<String>(
                    get: { venice.effectiveChoice?.id ?? offered[0].id },
                    set: { id in if let m = offered.first(where: { $0.id == id }) { settings.veniceModel = VeniceChoice(id: m.id, name: m.name, tier: m.tier) } })
                let label: (VeniceModel) -> String = { m in
                    let isNew = CloudModelFreshnessStore.shared.badge(provider: "venice", modelID: m.id, inlineCreatedAt: m.createdAt) != nil
                    let prefix = isNew ? "[New] " : ""
                    return "\(prefix)\(m.name) [\(m.tier.name)] · \(Money.price(m.input)) | \(Money.price(m.output))"
                }
                SettingsMenuRow("Model", value: offered.first { $0.id == selectedID.wrappedValue }.map(label) ?? selectedID.wrappedValue, selection: selectedID) {
                    ForEach(offered) { m in Text(verbatim: label(m)).tag(m.id) }
                }.tip("Prices per million tokens (in | out). Only Private and TEE models are listed by default.")
                if let active = offered.first(where: { $0.id == selectedID.wrappedValue }) {
                    let freshness = CloudModelFreshnessStore.shared.badge(provider: "venice", modelID: active.id, inlineCreatedAt: active.createdAt)
                    let matches = CloudModelServingPlanner.findPrivateMatches(
                        for: active.id,
                        excludingProviderID: "venice",
                        candidates: CloudPickerProvider.privateRoutePoolForCurrentApp()
                    )
                    let privacy = CloudModelServingPlanner.privacyBadge(for: CloudModelServingPlanner.Context(
                        providerID: "venice",
                        providerTitle: "Venice",
                        modelID: active.id,
                        modelName: active.name,
                        veniceTier: active.tier,
                        torEnabled: settings.tokenTor,
                        privateMatches: matches
                    ))
                    let capTags = [
                        active.capabilities.reasoning ? "Reasoning" : nil,
                        active.capabilities.functionCalling ? "Tools" : nil,
                        active.capabilities.code ? "Code" : nil,
                        active.capabilities.vision ? "Vision" : nil,
                    ].compactMap { $0 }
                    if freshness != nil || privacy != nil || !capTags.isEmpty {
                        TMFlowLayout(spacing: 6) {
                            if let freshness { CloudModelNewBadge(badge: freshness) }
                            if let privacy { CloudModelPrivacyPill(badge: privacy) }
                            ForEach(capTags, id: \.self) { tag in
                                Text(tag)
                                    .font(.caption2.weight(.medium))
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(Color.primary.opacity(0.06), in: Capsule())
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                }
            } else if let stop = venice.listStop {
                HStack { Text("Couldn't load Venice models (\(stop.kind.title)).").foregroundStyle(.secondary); Spacer(); Button(venice.working > 0 ? "Retrying…" : "Try Again") { Task { await venice.refreshModels() } }.disabled(venice.working > 0) }
            } else if running {
                LabeledContent("Model") { ProgressView().controlSize(.small) }
            } else { Text("Start Tor (or turn off Tor) to load Venice models.").foregroundStyle(.secondary) }
        } header: { Text("Model") } footer: {
            TMFlowLayout(spacing: 6) {
                Text("Powered by").foregroundStyle(.secondary)
                CloakExternalLink("Venice AI", url: URL(string: "https://venice.ai")!).buttonStyle(.link)
                Text("·").foregroundStyle(.secondary)
                CloakExternalLink("Docs", url: URL(string: "https://docs.venice.ai")!).buttonStyle(.link)
                Text("·").foregroundStyle(.secondary)
                CloakExternalLink("GitHub", url: URL(string: "https://github.com/veniceai")!).buttonStyle(.link)
            }
        }
    }

    private func prepareTopUp() {
        guard let amount = Amount(dollars: topUpText) else { topUpError = "Enter a valid dollar amount (e.g. 5)."; return }
        if let least = venice.terms?.least, amount < least { topUpError = "Minimum top-up is \(least.dollars.formatted(.currency(code: "USD"))) USDC on Base."; return }
        if let funds = venice.funds, amount > funds { topUpError = "Not enough Base USDC in this wallet (\(funds.dollars.formatted(.currency(code: "USD"))) available)."; return }
        topUpError = nil; pendingTopUp = amount
    }
}

struct BoundlessNetworks: View {
    let payments: BoundlessMode
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        ViewThatFits(in: .horizontal) {
            choices(compact: false)
            choices(compact: true)
        }
    }

    private func choices(compact: Bool) -> some View {
        let dark = colorScheme == .dark
        let blue = Color(.sRGB, red: 0, green: 0, blue: 1)
        let baseOutline = dark ? Color(.sRGB, red: 70 / 255, green: 132 / 255, blue: 1) : blue
        let tempoOutline = dark ? Color.white.opacity(0.82) : Color.black.opacity(0.5)
        let shape = RoundedRectangle(cornerRadius: 8, style: .continuous)
        let rails = BoundlessRail.options
        return HStack(spacing: compact ? 6 : 9) {
            ForEach(rails, id: \.self) { rail in
                let selected = payments.rail == rail
                let tempo = rail == .tempo
                let key = rail == .key
                let fill = tempo ? Color.white : key ? Color.accentColor : blue
                let ink = tempo ? Color.black : Color.white
                if rail != rails.first { Divider().frame(height: 18).accessibilityHidden(true) }
                Button {
                    payments.select(rail)
                    if !selected, tempo, payments.settings.walletTermsAccepted {
                        Task { await AppDelegate.current?.conversations.wallet.ensureLoaded() }
                    }
                } label: {
                    HStack(spacing: 5) {
                        if tempo {
                            BrandLogoView(asset: .tempoWordmark, size: 12, width: 54)
                        } else if key {
                            Image(systemName: "key.fill").accessibilityHidden(true)
                            if !compact { Text(rail.label).fontWeight(.semibold) }
                        } else {
                            BrandLogoView(asset: .base, size: 14)
                            Text(rail.label).fontWeight(.semibold)
                        }
                        if selected { Image(systemName: "checkmark").font(.caption.bold()) }
                    }
                    .foregroundStyle(selected ? ink : Color.primary)
                    .padding(.horizontal, compact ? 7 : 10).frame(minWidth: compact ? 34 : 94, minHeight: 32)
                    .background(selected ? fill : Color.clear, in: shape)
                    .overlay { shape.strokeBorder(rail.isBase ? baseOutline : tempoOutline, lineWidth: 1.25) }
                }
                .buttonStyle(.tactile).fixedSize()
                .disabled(payments.busy).opacity(payments.busy ? 0.55 : 1)
                .accessibilityLabel(rail.label).accessibilityAddTraits(selected ? .isSelected : [])
                .help(
                    key
                        ? "API key · Use prepaid credits"
                        : tempo
                            ? "Deposit USDC.e for multiple requests"
                            : "Pay per request in \(rail.token)"
                )
            }
            Spacer(minLength: 2)
            InfoButton("About payment methods", hint: "Compare Base, Tempo and API key") {
                BulletNote(bullets: [
                    "Base · Pay per request in USDC\nSeparate refunds ≥ 0.0005 USDC",
                    "Tempo · USDC.e deposit\nClose to reclaim unused funds",
                    "API key · Prepaid credits"
                ])
            }
        }
    }
}

struct WalletSections: View {
    let wallet: Wallet; let running: Bool
    @State private var showExistingWallet = false
    var body: some View {
        if wallet.settings.boundlessRail == .key {
            BoundlessKeySection(settings: wallet.settings, running: running)
        } else if let payments = AppDelegate.current?.boundless, payments.rail.isBase {
            if payments.walletMissing, !payments.refreshing, payments.refusal == nil {
                account(base: true).task { await wallet.find() }
            }
            BoundlessFunds(payments: payments)
                .id(payments.rail)
                .task(id: "\(payments.rail.rawValue)-\(running)-\(wallet.settings.tokenTor)-\(wallet.presence.address ?? "")") {
                    await payments.refresh()
                }
        } else {
            account(base: false)
            BoundlessAttributionSection(settings: wallet.settings)
        }
    }

    @ViewBuilder private func account(base: Bool) -> some View {
        if let stop = wallet.stop ?? (base ? nil : wallet.readStop) {
            let canRetryRead = wallet.stop == nil && running && wallet.presence.address != nil
            Section { StopRow(stop: stop, viaTor: wallet.settings.tokenTor, retry: canRetryRead ? { Task { await wallet.refresh() } } : nil, dismiss: { wallet.dismiss() }) }
        }
        WalletPresenceGate(
            presence: wallet.presence, readingLabel: "Reading Boundless wallet…", unreadableLabel: "Cloak couldn't read the wallet.",
            absentHeader: nil, absentDescription: "One wallet for Base and Tempo. Separate balances.",
            createButtonLabel: "Create Wallet", canCreate: true, retry: { Task { await wallet.find() } }, create: { Task { await wallet.create() } }, onUseExisting: { showExistingWallet = true }
        ) { address in
            if !base {
                Account(wallet: wallet, address: address, running: running)
                Holding(wallet: wallet, running: running)
                Models(wallet: wallet)
            }
        }
        .sheet(isPresented: $showExistingWallet) {
            ExistingWalletSheet(targetName: "Boundless", excludeSlot: "Boundless", onImportHex: { try await wallet.importWallet(privateKeyHex: $0) }, onImportData: { try await wallet.importWallet(keyData: $0) })
        }
    }
}

private struct BoundlessAttributionSection: View {
    @Bindable var settings: AppSettings
    var body: some View {
        let allowed = settings.effectiveSecurityProfile.allowsBoundlessAttribution
        Section {
            Toggle(isOn: $settings.boundlessAttribution) {
                HStack(spacing: 2) {
                    Text("Credit Cloak")
                    InfoButton("About attribution", note: "Adds User-Agent: Cloak to Boundless chats for community discounts. "
                        + "It adds no user ID. Off by default.")
                }
            }.disabled(!allowed)
            if !allowed { Label("\(settings.effectiveSecurityProfile.title) turns this off.", systemImage: "lock.fill").font(.caption) }
        }
    }
}

private struct Unread: View {
    let running: Bool; let what: String
    var body: some View {
        let why = running ? "Not read yet." : "Start Tor (or turn off Tor) to load the \(what)."
        Text("—").frame(maxWidth: .infinity, alignment: .trailing).contentShape(.rect).tip(why).accessibilityLabel(why)
    }
}

struct NearPayment: View {
    let mode: NearMode; let tokens: Tokens?; let openSettings: () -> Void
    @State private var unread = false; @State private var reading = false
    var body: some View {
        Section {
            LabeledContent("Key") {
                HStack(spacing: 6) {
                    CalmStatusLabel(key.word, key.tone, truncatable: false)
                    if reading { ProgressView().controlSize(.mini) }
                    else if unread { SymbolButton("Try Again", symbol: "arrow.clockwise") { Task { await read() } }.overhanging() }
                    if mode.hasKey == false { Button("Set Up Key…", action: openSettings).controlSize(.small).fixedSize() }
                    else { SymbolButton("Open Settings", symbol: "gearshape", action: openSettings).overhanging() }
                }
            }
            LabeledContent { Text(verbatim: mode.selectedModel.name).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).help(mode.selectedModel.name) } label: {
                HStack(spacing: 2) {
                    Text("Model")
                    InfoButton("About Model", note: "Hardware attestation verifies the enclave server and its Ed25519 key, not the model weights. Switch NEAR AI models in NEAR AI settings or the Chat Run on menu.")
                }
            }
            if let tokens {
                LabeledContent("Tokens") { Text("\(tokens.input.formatted()) in, \(tokens.output.formatted()) out").monospacedDigit() }
                if let inR = mode.selectedModel.inputPricePerMillion, let outR = mode.selectedModel.outputPricePerMillion,
                   let micro = CloudUsageReceipt.forNearCompletion(promptTokens: tokens.input, answerTokens: tokens.output, inputPerMillionUSD: Decimal(inR), outputPerMillionUSD: Decimal(outR)).computeValueMicroUSD {
                    let estUSD = (Decimal(micro) / 1_000_000).formatted(.currency(code: "USD").precision(.fractionLength(2...4)))
                    LabeledContent("Estimated Usage") { Text("~\(estUSD) (account)").monospacedDigit().foregroundStyle(.secondary) }
                }
            }
        } footer: {
            TMFlowLayout(spacing: 6) {
                Text("Paid with your key from").foregroundStyle(.secondary)
                CloakExternalLink("NEAR AI Cloud", url: URL(string: "https://cloud.near.ai")!).buttonStyle(.link)
                Text("·").foregroundStyle(.secondary)
                CloakExternalLink("NEAR AI Gateway", url: URL(string: "https://gateway.near.ai")!).buttonStyle(.link)
                Text("·").foregroundStyle(.secondary)
                CloakExternalLink(
                    "Trace Commons",
                    url: URL(string: "https://github.com/TraceCommons/trace-commons")!
                )
                .buttonStyle(.link)
            }
        }.task { await read() }
    }
    private func read() async { reading = true; defer { reading = false }; unread = false; do { try await mode.find() } catch { unread = true } }
    private var key: (word: String, tone: Tone) {
        if unread { return ("Couldn't check", .attention) }
        return switch mode.hasKey {
        case true?: switch mode.keyVerification { case .verified: ("Verified", .ready); case .rejected: ("Key rejected", .blocked); case .unchecked: ("Saved", .off) }
        case false?: ("Not saved", .attention)
        case nil: ("Checking", .working)
        }
    }
}

private struct Account: View {
    let wallet: Wallet; let address: String; let running: Bool
    @State private var onRampTarget: CardOnRamp.Target?; @State private var ownersLimit = 50
    private static let only = "Send USDC.e on Tempo only — other assets can't be recovered."
    var body: some View {
        Section {
            WalletAddressRow(address: address, qrWarning: Self.only)
            LabeledContent("Asset") { HStack(spacing: 4) { Text("USDC.e · Tempo"); BoundlessTempoButton() } }
            Only(words: Self.only)
            if let look = wallet.look {
                if let cfg = look.accountConfig, cfg.rootKeyRetired {
                    VStack(alignment: .leading, spacing: 4) {
                        Label("Original Tempo key retired (T14 configurable account)", systemImage: "exclamationmark.triangle.fill")
                            .symbolRenderingMode(.multicolor).font(.caption.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                        Text(verbatim: "This address was upgraded on Tempo T14 (\(cfg.commitment.prefix(12))…). Direct single-key sends, bridges, and new channels are disabled; existing pre-upgrade channel deposits can still settle or close.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        if let owners = cfg.owners, !owners.isEmpty {
                            let hdr = [cfg.version.map { "v\($0)" }, cfg.threshold.map { "threshold \($0)" }].compactMap { $0 }.joined(separator: " · ")
                            let shown = Array(owners.prefix(ownersLimit))
                            Text(verbatim: "Active on-chain approvers\(hdr.isEmpty ? "" : " (\(hdr))"):").font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                            VStack(alignment: .leading, spacing: 3) {
                                ForEach(shown) { o in
                                    let line = "\(o.owner) (weight \(o.weight.formatted()))"
                                    Text(verbatim: line).font(.caption2.monospaced()).monospacedDigit().foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(line)
                                }
                            }
                            PagedListFooter(total: owners.count, visible: $ownersLimit, style: .push)
                        }
                    }.padding(.vertical, 2)
                }
                if look.providerUnreachable == true {
                    Label("Boundless unavailable", systemImage: "exclamationmark.triangle.fill")
                        .symbolRenderingMode(.multicolor).font(.caption)
                } else if !look.setup {
                    Label("The provider no longer names USDC.e on Tempo. Don't add funds.", systemImage: "exclamationmark.triangle.fill").symbolRenderingMode(.multicolor).fixedSize(horizontal: false, vertical: true)
                }
                LabeledContent("Balance") {
                    HStack(spacing: 8) {
                        let amountText = Text(look.balance.text).monospacedDigit().lineLimit(1)
                        if let checkedAt = wallet.checkedAt {
                            TimelineView(.everyMinute) { ctx in
                                let fresh = Text(VeniceAccountCreditSection.freshnessText(checkedAt: checkedAt, now: ctx.date))
                                    .font(.caption).foregroundStyle(.secondary).lineLimit(1)
                                ViewThatFits(in: .horizontal) {
                                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                                        amountText.fixedSize()
                                        fresh.fixedSize()
                                    }
                                    VStack(alignment: .trailing, spacing: 2) {
                                        amountText
                                        fresh
                                    }
                                }
                            }
                        } else { amountText }
                        if wallet.working > 0 { ProgressView().controlSize(.small) }
                        Button("Refresh", systemImage: "arrow.clockwise") { Task { await wallet.refresh() } }
                            .labelStyle(.iconOnly).buttonStyle(.borderless)
                            .disabled(!running || wallet.working > 0)
                            .help("Refresh Tempo balance and models")
                    }
                }
                .boundlessTourAnchor(.tempoChannelBalance)
                if wallet.lacksFunds { Text("Add at least \(look.least.text) plus a small buffer (e.g. 1.05 USDC.e) — Tempo uses USDC.e for gas fees.").foregroundStyle(.secondary).font(.caption).fixedSize(horizontal: false, vertical: true) }
            } else {
                LabeledContent("Balance") {
                    HStack(spacing: 8) {
                        Unread(running: running, what: "wallet balance")
                        if wallet.working > 0 { ProgressView().controlSize(.small) }
                        Button("Refresh", systemImage: "arrow.clockwise") { Task { await wallet.refresh() } }
                            .labelStyle(.iconOnly).buttonStyle(.borderless)
                            .disabled(!running || wallet.working > 0)
                            .help("Refresh Tempo balance and models")
                    }
                }
                    .boundlessTourAnchor(.tempoChannelBalance)
            }
            HStack(spacing: 8) {
                ExportPrivateKeyButton(title: "Boundless Wallet", address: address, loadKey: { try WalletKeychain.key() })
                Spacer(minLength: 0)
                if CardOnRamp.canOffer(for: wallet.settings) { Button { onRampTarget = .tempoUSDCe(address: address) } label: { Label("Add Funds", systemImage: "creditcard") }.buttonStyle(.cloakProminent) }
            }
        } header: { Text("Wallet") } footer: {
            HStack(spacing: 4) {
                Text("Keep balances small.")
                CloakExternalLink(
                    "Wallet backup and recovery",
                    url: URL(string: "https://regents.sh/docs/cloak/wallets")!
                )
                .buttonStyle(.link)
            }
        }.sheet(item: $onRampTarget) { target in CardOnRampSheet(target: target) { Task { await wallet.refresh() } } }
    }
}

struct BetaWalletNotice: View {
    var includeZkAPILimit: Bool = false
    private static var versionLabel: String { "Cloak v\((Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "0.8.0")" }
    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange).padding(.top, 1).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) { Text("Wallet Notice").font(.callout.weight(.semibold)); CalmStatusLabel("Beta", .attention, truncatable: false, sep: true) }
                let detail = includeZkAPILimit
                    ? "Keep balances small, back up or withdraw funds before wiping your Mac, and note the 30-day protocol limit on untouched Anon Inference deposits."
                    : "Keep balances small — wallet keys stay on this Mac only (never synced to iCloud), so wiping or losing this Mac without a backup permanently loses funds."
                Text("\(Self.versionLabel) is beta software and has not been independently audited. \(detail)")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                CloakExternalLink(
                    "Wallet security & recovery guide",
                    url: URL(string: "https://regents.sh/docs/cloak/wallets")!
                )
                .font(.caption)
                .buttonStyle(.link)
            }
        }.padding(.vertical, 2)
    }
}

struct ExportPrivateKeyButton: View {
    let title, address: String; let loadKey: @Sendable () throws -> Data
    @State private var revealedHex: String?; @State private var errorMessage: String?; @State private var authenticating = false

    var body: some View {
        HStack(spacing: 8) {
            Button { authenticateAndReveal() } label: { Label("Export Private Key…", systemImage: "key") }.controlSize(.small).disabled(authenticating)
            if let errorMessage { Text(verbatim: errorMessage).font(.caption).foregroundStyle(.orange) }
        }
        .popover(isPresented: Binding(get: { revealedHex != nil }, set: { if !$0 { revealedHex = nil } }), arrowEdge: .bottom) {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 6) {
                    Image(systemName: "exclamationmark.shield.fill").foregroundStyle(.orange).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 1) { Text("Private Key").font(.headline); Text(title).font(.caption).foregroundStyle(.secondary) }
                }
                Text("Anyone with this key can spend funds at \(address). Store it in a password manager or offline backup — never share it or paste it into any chat.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                if let hex = revealedHex {
                    Text(hex).font(.system(.caption, design: .monospaced)).fixedSize(horizontal: false, vertical: true).textSelection(.enabled).padding(8).frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
                }
                HStack {
                    if let hex = revealedHex {
                        CopyActionButton("Copy Private Key", copiedTitle: "Copied (clears in 60s)", text: hex, concealedClearAfter: 60)
                            .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                    }
                    Spacer()
                    Button("Hide") { revealedHex = nil }.controlSize(.small).fixedSize()
                }
            }.padding(14).frame(minWidth: 300, idealWidth: 390, maxWidth: 420)
        }
        .onDisappear { revealedHex = nil }
    }

    private func authenticateAndReveal() {
        authenticating = true; errorMessage = nil
        let reason = "Authenticate to export your \(title) private key.", readKey = loadKey
        Task {
            defer { authenticating = false }
            do {
                try await OwnerAuth.authenticateForSigning(reason: reason, bypassGrace: true)
                var data = try await Task.detached(priority: .userInitiated) { try readKey() }.value
                defer { Places.zeroize(&data) }
                revealedHex = "0x" + data.cloakHexString
            } catch OwnerAuth.Failure.cancelled {
            } catch OwnerAuth.Failure.unavailable { errorMessage = "Device authentication unavailable." }
            catch { errorMessage = "Couldn't read wallet key." }
        }
    }
}

struct Only: View {
    let words: String
    var body: some View { Label(words, systemImage: "exclamationmark.triangle.fill").symbolRenderingMode(.multicolor).fixedSize(horizontal: false, vertical: true) }
}

struct CodeButton: View {
    let address, only: String; @State private var open = false; @ScaledMetric(relativeTo: .body) private var buttonSide: CGFloat = 24
    var body: some View {
        Button { open.toggle() } label: {
            Label("Show QR Code", systemImage: "qrcode").labelStyle(.iconOnly).frame(width: buttonSide, height: buttonSide).contentShape(.rect)
        }.buttonStyle(.borderless).hover(Circle()).tip("Show QR Code").popover(isPresented: $open, arrowEdge: .bottom) {
            if let code = QRCode.image(for: address) {
                let side = CGFloat(code.width) * QRCode.point
                VStack(spacing: 10) {
                    Image(code, scale: 1, label: Text("QR code of the address")).interpolation(.none).resizable().frame(width: side, height: side).clipShape(.rect(cornerRadius: 6))
                    Text(address).font(.caption.monospaced()).foregroundStyle(.secondary).multilineTextAlignment(.center).textSelection(.enabled).fixedSize(horizontal: false, vertical: true).frame(maxWidth: max(side, 260))
                    Only(words: only).font(.caption).frame(maxWidth: max(side, 260))
                }.padding(16)
            }
        }
    }
}

enum QRCode {
    static let point: CGFloat = 5
    private static let ciContext = CIContext(options: [.useSoftwareRenderer: false])
    private nonisolated(unsafe) static let cache: NSCache<NSString, CGImage> = {
        let store = NSCache<NSString, CGImage>()
        store.countLimit = 32
        return store
    }()

    static func image(for text: String) -> CGImage? {
        let key = text as NSString
        if let cached = cache.object(forKey: key) {
            return cached
        }
        let f = CIFilter.qrCodeGenerator()
        f.message = Data(text.utf8)
        f.correctionLevel = "M"
        guard let out = f.outputImage, let code = ciContext.createCGImage(out, from: out.extent) else {
            return nil
        }
        let quiet = 4
        let side = code.width + 2 * quiet
        guard let ctx = CGContext(
            data: nil,
            width: side,
            height: side,
            bitsPerComponent: 8,
            bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceGray(),
            bitmapInfo: CGImageAlphaInfo.none.rawValue
        ) else {
            return nil
        }
        ctx.setFillColor(gray: 1, alpha: 1)
        ctx.fill(CGRect(x: 0, y: 0, width: side, height: side))
        ctx.interpolationQuality = .none
        ctx.draw(code, in: CGRect(x: quiet, y: quiet, width: code.width, height: code.height))
        guard let rendered = ctx.makeImage() else {
            return nil
        }
        cache.setObject(rendered, forKey: key)
        return rendered
    }
}

private struct Holding: View {
    let wallet: Wallet; let running: Bool
    var body: some View {
        if let deposit = wallet.look?.deposit, deposit.gone != true {
            Section {
                VStack(alignment: .leading, spacing: 7) {
                    LabeledContent("Remaining", value: deposit.left.text).fontWeight(.semibold)
                    if deposit.deposit.units > 0 {
                        ProgressView(value: Double(deposit.left.units), total: Double(deposit.deposit.units))
                            .accessibilityLabel("Deposit remaining")
                    }
                    LabeledContent("Spent", value: deposit.spent.text).font(.callout).foregroundStyle(.secondary)
                }.monospacedDigit()
                if running { ending(deposit) }
            } header: { Text("Tempo deposit") } footer: {
                Text("Close or withdraw before switching Macs. A wallet backup alone won’t recover your deposit.")
            }
        } else if wallet.look == nil {
            Section { LabeledContent("Tempo deposit") { Unread(running: running, what: "deposit") } }
        }
    }
    private func ending(_ deposit: Look.Deposit) -> some View {
        TimelineView(.everyMinute) { ctx in
            let wait = deposit.withdrawAt.map { Date(timeIntervalSince1970: TimeInterval($0)) }
            let waiting = wait.map { ctx.date < $0 } ?? false
            let withdraw = wait == nil ? "Without the provider: asks the network to close it, then returns it to the wallet 15 minutes later." : "Returns it to the wallet now."
            let providerDown = wallet.look?.providerUnreachable == true
            let closeHint = providerDown ? "Close requires a connection to Boundless." : "Returns unspent funds."
            HStack {
                if waiting, let wait { Text("Ready at \(wait.formatted(date: .omitted, time: .shortened)).").foregroundStyle(.secondary) }
                Spacer()
                Button(wallet.mutation == .closing ? "Closing…" : "Close") { Task { await wallet.close() } }
                    .fixedSize().disabled(providerDown || wallet.mutating)
                    .tip(closeHint).accessibilityHint(closeHint)
                Button(wallet.mutation == .withdrawing ? "Submitting…" : "Withdraw") { Task { await wallet.withdraw() } }
                    .fixedSize().disabled(waiting || wallet.mutating).tip(withdraw).accessibilityHint(withdraw)
            }
        }
    }
}

private struct Models: View {
    @Bindable var wallet: Wallet
    var body: some View {
        let models = (wallet.look?.models ?? []).sorted { $0.pricing.output < $1.pricing.output }
        let selectedModel = models.first { $0.id == wallet.model }
        Section {
            let catalog = models.map {
                BoundlessMode.Model(id: $0.id, pricing: .init(input: Decimal($0.pricing.input), output: Decimal($0.pricing.output)))
            }
            LabeledContent("Model") {
                BoundlessModelMenu(model: wallet.model, catalog: catalog) { wallet.model = $0 }
            }
            if let rate = catalog.first(where: { $0.id == wallet.model })?.rate {
                AdaptiveSplitRow {
                    Text(rate).font(.callout).foregroundStyle(.secondary).monospacedDigit()
                } trailing: {
                    BoundlessStartButtons(rail: .tempo, model: wallet.model)
                        .disabled(wallet.lacksFunds || (wallet.rootKeyRetired && !wallet.depositUsable))
                }
            }
            let freshness = CloudModelFreshnessStore.shared.badge(
                provider: "boundless", modelID: wallet.model, inlineCreatedAt: selectedModel?.createdAt)
            let matches = CloudModelServingPlanner.findPrivateMatches(
                for: wallet.model, excludingProviderID: "boundless", candidates: CloudPickerProvider.privateRoutePoolForCurrentApp())
            let privacy = CloudModelServingPlanner.privacyBadge(for: CloudModelServingPlanner.Context(
                providerID: "boundless", providerTitle: "Boundless", modelID: wallet.model,
                modelName: BoundlessMode.modelTitle(wallet.model), torEnabled: wallet.settings.tokenTor, privateMatches: matches))
            if freshness != nil || privacy != nil {
                HStack(spacing: 6) {
                    if let freshness { CloudModelNewBadge(badge: freshness) }
                    if let privacy { CloudModelPrivacyPill(badge: privacy) }
                    Spacer(minLength: 0)
                }
            }
        }
    }
}

struct StopRow: View {
    let stop: RemoteStop; var viaTor: Bool = true; var showWallet: (() -> Void)?; var retry: (() -> Void)?; let dismiss: () -> Void
    @State private var retrying = false
    var body: some View {
        AdaptiveSplitRow(alignment: .top, spacing: 10, verticalSpacing: 8, minSpacer: 8, leadingMinWidth: 160, trailingWrap: .trailing) {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: "exclamationmark.circle.fill").foregroundStyle(.orange).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: stop.title(viaTor: viaTor)).fontWeight(.medium).fixedSize(horizontal: false, vertical: true)
                    Text(verbatim: stop.words(viaTor: viaTor)).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
        } trailing: {
            HStack(spacing: 6) {
                if stop.code == .noFunds || stop.code == .modelUnavailable, let showWallet { Button("Funds…", action: showWallet).controlSize(.small).fixedSize() }
                if let retry, !stop.paymentUnconfirmed {
                    Button(retrying ? "Retrying…" : "Try Again") {
                        retrying = true; retry()
                        Task { try? await Task.sleep(for: .milliseconds(900)); retrying = false }
                    }.controlSize(.small).fixedSize().disabled(retrying)
                }
                Button("Dismiss", systemImage: "xmark", action: dismiss).labelStyle(.iconOnly).buttonStyle(.borderless).fixedSize().hover(Circle(), outset: 4).tip("Dismiss")
            }
        }
    }
}

extension RemoteStop {
    func title(viaTor: Bool) -> String {
        if paymentUnconfirmed { return "Tempo payment unconfirmed" }
        return switch code {
        case .noFunds: "Insufficient funds"; case .walletRefused: "Wallet declined"; case .rootKeyRetired: "Tempo key retired"; case .modelUnavailable: "Model unavailable"
        case .torDown: viaTor ? "Tor connection failed" : "Connection failed"; case .torExitBlocked: viaTor ? "Tor exit blocked" : "Blocked by provider"
        case .answerRefused: "No answer"; case .failed: viaTor ? "Failed over Tor" : "Request failed"; case .unreachable: viaTor ? "Not running" : "Direct helper unavailable"
        }
    }
    func words(viaTor: Bool) -> String {
        if paymentUnconfirmed { return "This request may have spent USDC.e. Check the Tempo deposit before retrying." }
        return switch code {
        case .noFunds: "Add USDC.e on Tempo to the wallet, then try again."
        case .walletRefused: "The provider declined this wallet."
        case .rootKeyRetired: "This Tempo address was upgraded to a T14 configurable account and its original key was retired. Manage it with its active weighted owners or create a new Tempo wallet."
        case .modelUnavailable: "This model can't be used now. Pick another in Funds."
        case .torDown: viaTor ? "Tor couldn't reach the network (slow or dropped Tor circuit). Try again for a fresh Tor exit." : "Couldn't reach the network over direct HTTPS. Check your internet connection and try again."
        case .torExitBlocked: viaTor ? "The provider's firewall blocked this Tor exit node. Try again to switch to a fresh Tor circuit." : "The provider's firewall rejected the request. Try again in a moment."
        case .answerRefused: "The model declined to answer."
        case .failed: viaTor ? "No complete response came back over Tor. Try again for a fresh Tor circuit." : "No complete response came back. Try again."
        case .unreachable: viaTor ? "Start Tor, then try again." : "Couldn't reach Cloak's direct sender helper. Try again or enable Tor."
        }
    }
}

extension Amount {
    var text: String { "\(dollars.formatted(.number.precision(.fractionLength(2...6)))) USDC.e" }
    var usdcText: String { "\(dollars.formatted(.currency(code: "USD"))) USDC" }
}
