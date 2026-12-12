import AppKit
import CloakAntseed
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakFFI
import CloakSupervisor
import SwiftUI
/// Top-level Work providers.
struct LocalWorkWorkspaceView: View {
    let settings: AppSettings, supervisor: Supervisor; @Bindable var selection: MainWindowSelection
    @State private var imd = IMDStore()
    @State private var antseedNavigation = AntseedView.Navigation()
    let antseed: @MainActor () -> AntseedMode
    #if DARKBLOOM
    let darkbloom: @MainActor () -> DarkbloomMode
    #endif
    var body: some View {
        VStack(spacing: 0) {
            // The pane deck keeps this view alive when Work is hidden.
            let isVisible = selection.sphere == .localWork
            let seed = antseed()
            let stopAntseed: (() -> Void)? = (seed.servingActive || seed.colony.active) ? { Task { await seed.stopServing() } } : nil
            #if DARKBLOOM
            let db = darkbloom()
            let dbActive = db.state == .serving || db.state == .loading || db.state == .connecting
            LocalWorkTabBar(selection: $selection.localWorkTab, stopDarkbloom: dbActive ? { db.stop() } : nil, stopAntseed: stopAntseed)
            #else
            LocalWorkTabBar(selection: $selection.localWorkTab, stopDarkbloom: nil, stopAntseed: stopAntseed)
            #endif
            Group {
                switch selection.localWorkTab {
                case .antseed: if isVisible { AntseedView(mode: seed, settings: settings, navigation: $antseedNavigation) }
                case .darkbloom:
                    #if DARKBLOOM
                    // The pane deck opens and closes Darkbloom on sphere changes.
                    DarkbloomView(mode: darkbloom(), settings: settings, embedded: true)
                    #else
                    ContentUnavailableView("Darkbloom Unavailable", systemImage: "bolt.slash", description: Text("This build does not include the Darkbloom Earn runtime."))
                    #endif
                case .taskmarket: TaskmarketView(settings: settings, supervisor: supervisor)
                case .poidh:
                    PoidhWorkspaceView(settings: settings, isVisible: isVisible, chatAvailable: AppDelegate.current?.conversations.isOpen == true) { id, brief in
                        let link = CloakReturnLink(sphere: .localWork, label: "POIDH \(id.label)")
                        if brief == nil { selection.openChat(returnTo: link) }
                        else if let brief, let app = AppDelegate.current, app.conversations.isOpen, selection.sphere == .localWork {
                            app.openLocalChatWithDraft(brief)
                            selection.returnLink = link
                        }
                    }
                case .imd:
                    let route = IMDConnection.route(visible: isVisible, offline: settings.offlineSessionEnforced,
                        allowed: settings.securityProfile.allowsCloudIntegrations, requireTor: settings.tokenTor, socket: supervisor.torSocket)
                    IMDWorkspaceView(store: imd, connection: route, chatAvailable: AppDelegate.current?.conversations.isOpen == true) { draft in
                        AppDelegate.current?.openLocalChatWithDraft(draft)
                        selection.returnLink = CloakReturnLink(sphere: .localWork, label: "IMD")
                    }
                case .arkhai:
                    ArkhaiView(settings: settings, chatAvailable: AppDelegate.current?.conversations.isOpen == true) { brief in
                        AppDelegate.current?.openLocalChatWithDraft(brief)
                        selection.returnLink = CloakReturnLink(sphere: .localWork, label: "Arkhai SCM")
                    }
                }
            }.frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}
private struct LocalWorkTabBar: View {
    @Binding var selection: LocalWorkTab; let stopDarkbloom: (() -> Void)?; let stopAntseed: (() -> Void)?
    @Namespace private var tabNS; @Environment(\.accessibilityReduceMotion) private var reduceMotion
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                let tabs = HStack(spacing: 3) {
                    tabButton(.darkbloom, symbol: "bolt.fill", axID: "cloak.localWork.tab.darkbloom")
                    tabButton(.antseed, symbol: "leaf.fill", axID: "cloak.localWork.tab.antseed")
                    tabButton(.taskmarket, symbol: "briefcase.fill", axID: "cloak.localWork.tab.taskmarket")
                    tabButton(.poidh, symbol: "photo.badge.checkmark", axID: "cloak.localWork.tab.poidh")
                    tabButton(.imd, symbol: "point.3.connected.trianglepath.dotted", axID: "cloak.localWork.tab.imd")
                    tabButton(.arkhai, symbol: "server.rack", axID: "cloak.localWork.tab.arkhai")
                }
                ViewThatFits(in: .horizontal) {
                    tabs.fixedSize()
                    tabs.labelStyle(.titleOnly).fixedSize()
                    Picker("Work", selection: $selection) {
                        ForEach(LocalWorkTab.allCases) { tab in Text(tab.rawValue).tag(tab) }
                    }.pickerStyle(.menu).labelsHidden().fixedSize().accessibilityIdentifier("cloak.localWork.provider")
                }.padding(3).background(Color.primary.opacity(0.055), in: Capsule()).overlay(Capsule().strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.5))
                Spacer(minLength: 8)
                TMFlowLayout(spacing: 8) {
                    if let stopDarkbloom {
                        Button(role: .destructive, action: stopDarkbloom) { Label("Stop Darkbloom", systemImage: "stop.circle.fill") }
                            .controlSize(.small).fixedSize().tip("Immediately stop Darkbloom compute serving.")
                    }
                    if let stopAntseed {
                        Button(role: .destructive, action: stopAntseed) { Label("Stop Antseed", systemImage: "stop.circle.fill") }
                            .controlSize(.small).fixedSize().tip("Stop Colony and seller sharing started by Cloak.")
                    }
                    NetworkTrafficSigil()
                }.layoutPriority(1)
            }.padding(.horizontal, 16).padding(.vertical, 8).frame(maxWidth: .infinity).background(.bar)
            Divider()
        }
    }
    private func tabButton(_ tab: LocalWorkTab, symbol: String, axID: String) -> some View {
        let active = selection == tab
        return Button { withAnimation(reduceMotion ? nil : Motion.quick) { selection = tab } } label: {
            Label(tab.rawValue, systemImage: symbol).font(.callout.weight(active ? .semibold : .medium)).padding(.horizontal, 12).padding(.vertical, 4.5)
                .background { if active { Capsule().fill(Color.accentColor).shadow(color: Color.accentColor.opacity(0.28), radius: 3, y: 1).matchedGeometryEffect(id: "localWorkActiveTab", in: tabNS) } }
                .foregroundStyle(active ? Color.white : Color.primary)
        }.buttonStyle(.tactile(Capsule(), pressScale: 0.97, hoverOpacity: 0.08, suppressHover: active)).accessibilityIdentifier(axID).accessibilityAddTraits(active ? .isSelected : [])
    }
}
// MARK: - Native Taskmarket Workspace (4 Task-Oriented Sub-Tabs + Readiness Strip)
struct TaskmarketView: View {
    @Bindable var settings: AppSettings
    let supervisor: Supervisor
    @State private var store: TaskmarketStore
    @State private var showAllInterrupted = false; @State private var showAdvanced = false; @State private var recoveryCopied = false; @State private var overlapConfirmedOpID: String?
    @State private var browseLimit = 50; @State private var artifactLimit = 50; @State private var leaderboardLimit = 50; @State private var opsLimit = 50; @State private var actionQueueLimit = 50; @State private var eventsLimit = 50; @State private var submissionsLimit = 50
    @State private var inspectorChecksLimit = 50; @State private var manifestArtifactsLimit = 50; @State private var holdoutResultsLimit = 50; @State private var diffChangesLimit = 50; @State private var advisoryConcernsLimit = 50; @State private var hasLoadedSubmissions = false
    init(settings: AppSettings, supervisor: Supervisor) { self.settings = settings; self.supervisor = supervisor; self._store = State(initialValue: TaskmarketStore(settings: settings, supervisor: supervisor)) }
    var body: some View {
        @Bindable var store = store
        VStack(spacing: 0) {
            readinessHeaderBar
            Divider()
            Form {
                if store.hasCorruptSpendLedger { corruptSpendSection }
                if let legalUpd = store.legalUpdateNotice {
                    Section { HStack(spacing: 8) { Label(legalUpd, systemImage: "bell.badge.fill").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true); Spacer(); Button("Review Terms…") { store.openLegalConsent() }.buttonStyle(.cloakProminent).controlSize(.small) } }
                }
                if !store.interruptedOps.isEmpty { recoveryBannerSection }
                if !store.pendingApprovals.isEmpty { pendingApprovalsStrip }
                if let notice = store.notice { Section { Label(notice, systemImage: "checkmark.circle.fill").font(.caption).foregroundStyle(.green) } }
                if let errorText = store.errorText {
                    Section {
                        HStack(spacing: 8) {
                            Label(errorText, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                            if store.isLegalAcceptanceError { Spacer(); Button("Review Legal Terms…") { store.openLegalConsent() }.buttonStyle(.cloakProminent).controlSize(.small) }
                        }
                    }
                }
                switch store.selectedSubTab {
                case .earn: earnTabSections
                case .request: requestTabSections
                case .agents: agentsAndActivityTabSections
                case .settings: walletAndSettingsTabSections
                }
            }
            .formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent).textSelection(.enabled)
        }
        .task(id: [settings.securityProfile.rawValue, supervisor.torSocket ?? ""]) {
            store.invalidateEarnReads()
            await store.syncProfileAndLoad()
        }
        .onDisappear { store.invalidateEarnReads() }
        .onChange(of: store.selectedSubTab) { _, _ in store.cancelBrief() }
        .onChange(of: store.activeSheet?.id) { _, _ in store.cancelBrief() }
        .onReceive(NotificationCenter.default.publisher(for: .cloakTaskmarketProposalQueued)) { _ in Task { await store.syncProfileAndLoad() } }
        .sheet(item: $store.activeSheet) { sheet in
            switch sheet {
            case .approval(let op): approvalSheet(op); case .inspector(let state): taskInspectorSheet(state); case .postTask: postTaskSheet; case .reviewSubmissions: reviewSubmissionsSheet
            case .legalConsent: legalConsentSheet; case .tour: TaskmarketTourSheet(store: store); case .sendToPrivate: SendToPrivateWalletSheet(initialSourceKind: .taskmarket); case .recoveryCode(let info): recoveryCodeSheet(info); case .withdraw: withdrawSheet
            }
        }
    }
    // MARK: - Always-Visible Compact Readiness Header & Sub-Tab Picker
    private var readinessHeaderBar: some View {
        @Bindable var store = store
        let gateOpen = store.snap?.networkGate.allowed == true, enabled = store.snap?.config.enabled == true, paused = store.snap?.config.paused == true
        let activeNet = TaskmarketNetwork(rawValue: store.activeChainID) ?? .base
        return VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .center, spacing: 10) {
                TMFlowLayout(spacing: 8) {
                    Text("Taskmarket").font(.headline)
                    StatusPill(activeNet.badgeLabel, activeNet.isTestnet ? .attention : .working)
                    StatusPill(gateOpen ? (paused ? "Paused" : (enabled ? "Ready" : "Disabled")) : "Gate Closed", gateOpen && enabled && !paused ? .ready : .attention)
                    if store.legalAccepted { StatusPill("Legal Accepted", .ready) }
                    else if store.legalNeedsAction { StatusPill("Legal Needed", .attention) }
                    else if store.legalIsDraftNotRequired { StatusPill("Legal: Draft", .off) }
                    if let bal = store.walletBalance { StatusPill("\(TaskmarketHelpers.formatMicro(bal.stableMicroUsd)) \(bal.stableSymbol)", bal.stableMicroUsd > 0 ? .ready : .attention, symbol: "dollarsign.circle") }
                    if (store.snap?.playbookCount ?? 0) > 0 {
                        let net = (store.snap?.modelLeaderboard ?? []).reduce(Int64(0)) { $0 + $1.totalNetProfitMicroUsd }
                        StatusPill("Net \(net >= 0 ? "+" : "−")\(TaskmarketHelpers.formatMicro(UInt64(abs(net))))", net >= 0 ? .ready : .attention, symbol: "chart.line.uptrend.xyaxis")
                    }
                }
                Spacer(minLength: 8)
                HStack(spacing: 8) {
                    if store.isBusy { ProgressView().controlSize(.small) }
                    if let bal = store.walletBalance, bal.stableMicroUsd >= 500_000, store.vaultWalletSealed {
                        Button { store.activeSheet = .sendToPrivate } label: { Label("Deposit into Private Funds", systemImage: "lock.shield") }
                            .buttonStyle(.cloakPush).controlSize(.small)
                            .tip("Move Taskmarket USDC into Private Funds (2-step public transfer + pool shield over Tor).")
                    }
                    if !store.vaultWalletSealed { Button("Set Up Wallet…") { store.openTour() }.buttonStyle(.cloakProminent).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.createWallet") }
                    else if !enabled { Button("Enable Taskmarket") { Task { await store.patchConfig(enabled: true) } }.buttonStyle(.cloakProminent).controlSize(.small) }
                    else if store.legalNeedsAction && gateOpen { Button("Accept Legal…") { store.openLegalConsent() }.buttonStyle(.cloakProminent).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.legalButton") }
                    else { Button(paused ? "Resume Earning" : "Pause Earning") { Task { await store.patchConfig(paused: !paused) } }.buttonStyle(.cloakPush).controlSize(.small) }
                    Button { Task { await store.syncProfileAndLoad(refresh: true) } } label: { Image(systemName: "arrow.clockwise") }.buttonStyle(.cloakPush).controlSize(.small).accessibilityLabel("Refresh Taskmarket").tip("Refresh Taskmarket").accessibilityIdentifier("cloak.taskmarket.refresh")
                }
            }
            Picker("Section", selection: $store.selectedSubTab) { ForEach(TaskmarketSubTab.allCases) { Text(tabLabel($0)).tag($0) } }
                .pickerStyle(.segmented).labelsHidden().frame(maxWidth: 520).accessibilityIdentifier("cloak.taskmarket.subTabs")
            if settings.securityProfile != .privateCloud {
                HStack(spacing: 8) {
                    Label("Blocked under \(settings.securityProfile.title) even over Tor: Taskmarket requires All modes (PrivateCloud).", systemImage: "hand.raised.fill").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    Button("Open Connections…") { AppDelegate.current?.showSettings(on: .general) }.buttonStyle(.cloakPush).controlSize(.mini)
                }
            } else if let reason = store.snap?.networkGate.reason {
                HStack(spacing: 8) {
                    Label(reason, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                    if store.snap?.config.requireTor == true && supervisor.torSocket == nil { Spacer(minLength: 8); TorControlButton(supervisor: supervisor, settings: settings) }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 16).padding(.vertical, 10).background(.bar.opacity(0.65))
    }
    private func tabLabel(_ tab: TaskmarketSubTab) -> String {
        let badge = store.pendingApprovals.count + store.interruptedOps.count
        if tab == .agents && badge > 0 { return "Agents (\(TaskmarketHelpers.formatCompactCount(UInt64(badge))))" }
        return tab.rawValue
    }
    // MARK: - Priority Alert & Recovery Banners
    private var corruptSpendSection: some View {
        Section {
            VStack(alignment: .leading, spacing: 8) {
                Label("Spend ledger halted fail-closed: \(store.snap?.lastSpendPersistenceError ?? store.snap?.spendSnapshot?.corruption?.reason ?? "Corrupt ledger quarantined")", systemImage: "xmark.octagon.fill").font(.callout).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                Button("Acknowledge & Reset Ledger") { Task { await store.resetCorruptSpendLedger() } }.buttonStyle(.cloakProminent).tint(.red).controlSize(.small).fixedSize().accessibilityIdentifier("cloak.taskmarket.resetSpendLedger")
            }
        }
    }
    private var recoveryBannerSection: some View {
        let all = store.interruptedOps, shown = showAllInterrupted ? all : Array(all.prefix(3))
        return Section {
            VStack(alignment: .leading, spacing: 8) {
                TMFlowLayout(spacing: 8) {
                    Label("\(TaskmarketHelpers.formatCount(all.count)) \(all.count == 1 ? "interrupted operation needs" : "interrupted operations need") reconciliation", systemImage: "exclamationmark.triangle.fill").font(.callout.weight(.semibold)).foregroundStyle(.orange)
                    if all.count > 3 { Button(showAllInterrupted ? "Collapse to 3" : "Show all \(TaskmarketHelpers.formatCount(all.count))") { showAllInterrupted.toggle() }.buttonStyle(.cloakPush).controlSize(.small) }
                }
                ForEach(shown) { op in
                    VStack(alignment: .leading, spacing: 6) {
                        TMFlowLayout(spacing: 6) {
                            Text(op.approvalSummary).font(.callout.weight(.medium))
                            StatusPill(op.phase, .attention)
                            if let cert = op.financialCertainty { StatusPill("Certainty: \(cert)", cert == "confirmed" ? .ready : .attention) }
                            if let ec = op.errorClass { StatusPill(ec, .blocked) }
                        }
                        Text(op.userMessage ?? "The payment may have completed. Cloak is checking this action before trying again.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        TMFlowLayout(spacing: 6) {
                            StatusPill("Payment: \(op.paymentOutcome)", trackTone(op.paymentOutcome))
                            StatusPill("Action: \(op.taskActionOutcome)", trackTone(op.taskActionOutcome))
                            StatusPill("Indexing: \(op.indexingOutcome)", trackTone(op.indexingOutcome))
                            if TaskmarketHelpers.isCancelable(op.phase) { Button("Cancel") { Task { await store.cancelOp(op.opId) } }.buttonStyle(.cloakPush).controlSize(.small) }
                            Button("Resume / Reconcile") { Task { await store.retryOp(op.opId) } }.buttonStyle(.cloakProminent).tint(.orange).controlSize(.small)
                        }
                    }
                    .padding(8).background(Color.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
                }
                if !showAllInterrupted && all.count > 3 { Text("Showing 3 of \(TaskmarketHelpers.formatCount(all.count)). See Agents & Activity for full journal.").font(.caption2).foregroundStyle(.secondary) }
            }
            .padding(6).background(Color.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).stroke(Color.orange.opacity(0.55), lineWidth: 1)).accessibilityElement(children: .contain).accessibilityIdentifier("cloak.taskmarket.recoveryBanner")
        }
    }
    private var pendingApprovalsStrip: some View {
        let pending = store.pendingApprovals
        return Section {
            VStack(alignment: .leading, spacing: 6) {
                Label("\(TaskmarketHelpers.formatCount(pending.count)) pending \(pending.count == 1 ? "approval" : "approvals") awaiting Touch ID / owner confirmation", systemImage: "hand.raised.circle.fill").font(.callout.weight(.semibold)).foregroundStyle(.blue)
                ForEach(pending.prefix(3)) { op in
                    VStack(alignment: .leading, spacing: 6) {
                        TMFlowLayout(spacing: 6) {
                            Text(op.approvalSummary).font(.callout.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                            if let by = op.proposedBy { StatusPill("Agent: \(by)", .working, symbol: "cpu") }
                        }
                        Text(op.exactEffect).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        TMFlowLayout(spacing: 6) {
                            Button("Review & Approve…") { store.activeSheet = .approval(op) }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                            Button("Cancel") { Task { await store.cancelOp(op.opId) } }.buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                        }
                    }
                    .padding(8).frame(maxWidth: .infinity, alignment: .leading).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
                }
            }
            .padding(6).background(Color.blue.opacity(0.07), in: RoundedRectangle(cornerRadius: 10)).accessibilityElement(children: .contain).accessibilityIdentifier("cloak.taskmarket.pendingApprovalsBanner")
        }
    }
    // MARK: - Sub-Tab 1: Earn (Browse -> Isolate -> Stage -> Submit)
    @ViewBuilder
    private var earnTabSections: some View {
        @Bindable var store = store
        let activeAlerts = (store.snap?.scoutAlerts ?? []).filter { !$0.dismissed }
        if !activeAlerts.isEmpty {
            Section("Cloud Scout Matches — Locally Verified") {
                ForEach(activeAlerts.prefix(6)) { alert in
                    VStack(alignment: .leading, spacing: 5) {
                        TMFlowLayout(spacing: 6) {
                            Text(alert.title).font(.callout.weight(.semibold))
                            StatusPill("Verified \(TaskmarketHelpers.formatMicro(alert.netRewardMicroUsd))", .ready, symbol: "checkmark.seal")
                            StatusPill(alert.eligible ? "Eligible" : "Ineligible", alert.eligible ? .ready : .blocked)
                            StatusPill("Safety: \(alert.safetyRiskLevel.uppercased())", alert.safetyRiskLevel == "low" ? .ready : (alert.safetyRiskLevel == "high" ? .blocked : .attention))
                            StatusPill("Scout: \(alert.scoutLabel)", .working, symbol: "antenna.radiowaves.left.and.right")
                        }
                        Text("\(alert.taskId)\(alert.category.map { " · \($0)" } ?? "") · \(alert.scoutReason)").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        TMFlowLayout(spacing: 6) {
                            Button("Inspect Brief") { Task { await store.inspectTask(alert.taskId) } }.buttonStyle(.cloakProminent).controlSize(.small)
                            Button("Work in \(store.preferredHarnessTool?.name ?? "Isolated Chat")") { Task { await store.workInPreferredHarness(taskID: alert.taskId, rawJSON: nil) } }.buttonStyle(.cloakPush).controlSize(.small)
                            Button("Dismiss") { Task { await store.dismissScoutAlert(alert.alertId) } }.buttonStyle(.cloakPush).controlSize(.small)
                        }
                    }.padding(.vertical, 3)
                }
            }
        }
        if !store.activeCommitments.isEmpty {
            Section("My Active Commitments") {
                ForEach(store.activeCommitments.prefix(5)) { op in
                    if let tid = op.taskId {
                        let budget = store.snap?.taskBudgets?[tid]
                        let latestArt = store.snap?.artifacts.last(where: { $0.taskId == tid })
                        HStack(spacing: 8) {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(op.approvalSummary).font(.callout.weight(.medium)).lineLimit(1)
                                Text("Task \(tid) · \(op.phase)").font(.caption2.monospaced()).foregroundStyle(.secondary)
                                TMFlowLayout(spacing: 6) {
                                    if let h = budget?.harnessId ?? op.proposedBy { StatusPill(h, .working, symbol: "cpu") }
                                    if let b = budget, (b.maxCloudSpendMicroUsd > 0 || b.spentCloudMicroUsd > 0) {
                                        let hot = b.maxCloudSpendMicroUsd > 0 && b.spentCloudMicroUsd * 5 >= b.maxCloudSpendMicroUsd * 4
                                        StatusPill("Cloud \(TaskmarketHelpers.formatMicro(b.spentCloudMicroUsd)) / \(b.maxCloudSpendMicroUsd > 0 ? TaskmarketHelpers.formatMicro(b.maxCloudSpendMicroUsd) : "uncapped")", hot ? .attention : .ready)
                                    }
                                    if let art = latestArt {
                                        let okN = art.checkReport.results.filter { $0.status == "passed" }.count
                                        StatusPill("Checks \(okN)/\(art.checkReport.results.count)", art.checkReport.passed ? .ready : .blocked)
                                        if art.metadataScrubbed?.scrubbed == true { StatusPill("Metadata Scrubbed", .ready) }
                                    }
                                }
                            }
                            Spacer()
                            Button("Stage Deliverable…") { Task { await store.stageForCommittedTask(tid) } }.buttonStyle(.cloakProminent).controlSize(.small)
                        }
                    }
                }
            }
        }
        highlightedSection
        Section("Live Tasks") {
            let mode = Picker("Mode", selection: $store.browseModeFilter) { Text("All").tag(""); Text("Claim").tag("claim") }
                .pickerStyle(.segmented).labelsHidden().fixedSize()
            let field = TextField("Search tasks", text: $store.browseSearchQuery, prompt: Text("Search or paste a task link"))
                .labelsHidden().textFieldStyle(.roundedBorder).frame(minWidth: 140, idealWidth: 180, maxWidth: .infinity).onSubmit { search() }
            let submit = Button("Search", action: search).buttonStyle(.cloakProminent).controlSize(.small).fixedSize().accessibilityIdentifier("cloak.taskmarket.browseButton")
            let queue = Button("Action Queue") { actionQueueLimit = 50; Task { await store.loadActionQueue() } }.buttonStyle(.cloakPush).controlSize(.small).fixedSize().disabled(!store.vaultWalletSealed)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) { mode; field; submit; queue }
                VStack { HStack { mode; Spacer(); queue }; HStack { field; submit } }
            }
            .disabled(store.snap?.networkGate.allowed != true)
            .onChange(of: store.browseModeFilter) { _, _ in
                browseLimit = 50
                Task { await store.browsePublicTasks() }
            }
            if !store.actionQueue.isEmpty { actionQueueBox }
            if store.loadingDetail { ProgressView("Opening brief…").controlSize(.small) }
            if let error = store.detailError { InlineNoticeBanner(error, tone: .blocked) }
            if store.loadingBrowse { ProgressView("Loading tasks…").controlSize(.small) }
            else if let error = store.browseError {
                InlineNoticeBanner(text: error, tone: .blocked) { Button("Retry") { Task { await store.browsePublicTasks() } } }
            }
            else if store.browseTasks.isEmpty && store.snap?.networkGate.allowed == true { Text(browseEmptyText).font(.caption).foregroundStyle(.secondary) }
            else {
                ForEach(store.browseTasks.prefix(browseLimit)) { richTaskCard($0, rawJSON: store.browseRawById[$0.id]) }
                if store.browseTasks.count > browseLimit { Button("Show \(TaskmarketHelpers.formatCount(min(50, store.browseTasks.count - browseLimit))) more (\(TaskmarketHelpers.formatCount(store.browseTasks.count - browseLimit)) remaining)") { browseLimit += 50 }.buttonStyle(.cloakPush).controlSize(.small) }
            }
        }
        Section("Stage Deliverable & Pre-Send Leak Check") {
            HStack(alignment: .bottom, spacing: 12) {
                labeledInput("Task ID", text: $store.stageTaskID, placeholder: "0x… or TSK-…", width: 170)
                VStack(alignment: .leading, spacing: 4) { Text("Role").font(.caption2).foregroundStyle(.secondary); Picker("Role", selection: $store.stageRole) { ForEach(TaskmarketArtifactRole.allCases) { Text($0.rawValue).tag($0) } }.pickerStyle(.menu).labelsHidden().fixedSize() }
                VStack(alignment: .leading, spacing: 4) { Text("Local check").font(.caption2).foregroundStyle(.secondary); Picker("Check", selection: $store.stageCheckKind) { Text("Non-empty UTF-8").tag("nonEmptyText"); Text("Valid JSON").tag("jsonValid"); Text("Normalized CSV").tag("csvNormalized"); Text("Size <= 5 MB").tag("fileSizeBounds") }.pickerStyle(.menu).labelsHidden().fixedSize() }
                Spacer(minLength: 8)
                Button("Pick File & Check…") { Task { await store.pickAndStageArtifact() } }.buttonStyle(.cloakPush).controlSize(.small).fixedSize().disabled(store.stageTaskID.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            Toggle("Strip file metadata (EXIF, PDF author, DOCX docProps) from staged copy before hashing", isOn: $store.stageScrubMetadata).toggleStyle(.checkbox).font(.caption)
            let allArts = store.snap?.artifacts ?? []
            if allArts.isEmpty { Text("No deliverables staged yet. Pick a local output file to freeze its SHA-256 + keccak256 digest and run PrivacyShield leak checks before proposing submission.").font(.caption).foregroundStyle(.secondary) }
            else {
                if allArts.count > artifactLimit { Text("Showing \(TaskmarketHelpers.formatCount(min(artifactLimit, allArts.count))) of \(TaskmarketHelpers.formatCount(allArts.count)) staged artifacts").font(.caption2).foregroundStyle(.secondary) }
                ForEach(allArts.prefix(artifactLimit)) { art in
                    VStack(alignment: .leading, spacing: 4) {
                        TMFlowLayout(spacing: 6) {
                            Text(art.fileName).font(.callout.weight(.medium)); StatusPill(art.role, .off)
                            StatusPill(art.checkReport.passed ? "Checks Passed" : (art.checkReport.hasUnsupported ? "Unsupported" : "Checks Failed"), art.checkReport.passed ? .ready : .blocked)
                            leakBadge(art.leakScan)
                            if let ms = art.metadataScrubbed, ms.scrubbed { StatusPill("Metadata Scrubbed (\(ms.removedFields.count))", .ready) }
                            else if let w = art.metadataScrubbed?.warning, !w.isEmpty { StatusPill("Metadata Warning", .attention) }
                            StatusPill(art.verificationLevel, .working)
                            Button("Prepare Submit") { Task { await store.prepareOp(kind: "submitWork", taskID: art.taskId, worker: store.walletAddr, artifactID: art.artifactId, bodyJSON: "{}", escrowMicro: 0, feeMicro: TaskmarketHelpers.parseMicro(store.actionFeeUSD)) } }.buttonStyle(.cloakPush).controlSize(.small).disabled(!art.checkReport.passed || art.leakScan.secretCount > 0)
                        }
                        Text("Task \(art.taskId) · \(TaskmarketHelpers.formatCount(art.sizeBytes)) B · sha256 \(art.frozenSha256.prefix(16))…").font(.caption.monospaced()).foregroundStyle(.secondary)
                        if !art.leakScan.findings.isEmpty { Text("Leak Scan (\(TaskmarketHelpers.formatCount(art.leakScan.secretCount)) secrets, \(TaskmarketHelpers.formatCount(art.leakScan.piiCount)) PII): \(art.leakScan.findings.joined(separator: "; "))").font(.caption2).foregroundStyle(art.leakScan.secretCount > 0 ? .red : .orange) }
                        if let hits = art.leakScan.corpusOverlapHits, !hits.isEmpty { Text("Private-doc overlap: \(hits.map { "\($0.sourceLabel) (\($0.matchedWords) words)" }.joined(separator: ", "))").font(.caption2).foregroundStyle(.orange) }
                        if let disc = art.leakScan.advisoryDisclaimer, !disc.isEmpty { Text(disc).font(.caption2).foregroundStyle(.secondary) }
                    }.padding(.vertical, 2)
                }
                if allArts.count > artifactLimit { Button("Show \(TaskmarketHelpers.formatCount(min(50, allArts.count - artifactLimit))) more") { artifactLimit += 50 }.buttonStyle(.cloakPush).controlSize(.small) }
            }
        }
    }
    // MARK: - Sub-Tab 2: Request (Post Task & Review Submissions)
    @ViewBuilder
    private var requestTabSections: some View {
        @Bindable var store = store
        let rewardMicro = TaskmarketHelpers.parseMicro(store.postRewardUSD), durSecs = TaskmarketHelpers.parseDurationSeconds(store.postDurationHours), net = TaskmarketNetwork(rawValue: store.activeChainID) ?? .base
        Section("Post a Task (Requester)") {
            VStack(alignment: .leading, spacing: 4) {
                Text("Description & acceptance criteria").font(.caption).foregroundStyle(.secondary)
                TextEditor(text: $store.postDescription).font(.callout).frame(minHeight: 84).padding(4).background(Color(nsColor: .textBackgroundColor).opacity(0.6), in: RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Color.primary.opacity(0.14), lineWidth: 0.75))
            }
            HStack(alignment: .bottom, spacing: 12) {
                labeledInput("Reward (\(net.stableSymbol))", text: $store.postRewardUSD, placeholder: "1.00", width: 104); labeledInput("Fee Ceiling", text: $store.postFeeUSD, placeholder: "0.05", width: 88); labeledInput("Duration (hrs)", text: $store.postDurationHours, placeholder: "24", width: 92)
                VStack(alignment: .leading, spacing: 4) { Text("Mode").font(.caption2).foregroundStyle(.secondary); Picker("Mode", selection: $store.postMode) { Text("claim").tag("claim"); Text("bounty").tag("bounty") }.pickerStyle(.menu).labelsHidden().fixedSize() }
                VStack(alignment: .leading, spacing: 4) { Text("Terms").font(.caption2).foregroundStyle(.secondary); Picker("Terms", selection: $store.postTermsPreset) { ForEach(TaskmarketTermsPreset.allCases) { Text($0.rawValue).tag($0) } }.pickerStyle(.menu).labelsHidden().fixedSize() }
                Spacer(minLength: 0)
            }
            VStack(alignment: .leading, spacing: 6) {
                Text("Tags (comma-separated)").font(.caption2).foregroundStyle(.secondary)
                TextField("", text: $store.postTags, prompt: Text("data-cleaning, json-extraction")).labelsHidden().textFieldStyle(.roundedBorder)
                DisclosureGroup("Clean-Room Abstraction Compiler (Local Vault Alias Map)") {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Replace private symbols/terms (`Original => Alias` or one term per line to auto-alias). The inverse map is sealed in your local vault and never uploaded.").font(.caption2).foregroundStyle(.secondary)
                        TextEditor(text: $store.cleanRoomAliasText).font(.caption.monospaced()).frame(minHeight: 54).padding(4).background(Color(nsColor: .textBackgroundColor).opacity(0.6), in: RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Color.primary.opacity(0.14), lineWidth: 0.75))
                        TMFlowLayout(spacing: 8) {
                            Toggle("Strip code comments", isOn: $store.cleanRoomStripComments).toggleStyle(.checkbox).controlSize(.small)
                            Button("Compile & Alias Brief") { Task { await store.compileCleanRoomBrief() } }.buttonStyle(.cloakPush).controlSize(.small).disabled(store.postDescription.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || store.isBusy)
                            if store.cleanRoomOriginalBackup != nil { Button("Restore Original") { store.restoreOriginalBriefFromCleanRoom() }.buttonStyle(.cloakPush).controlSize(.small) }
                        }
                        if let cr = store.cleanRoomResult {
                            TMFlowLayout(spacing: 6) {
                                StatusPill("Sealed: \(cr.cleanRoomId)", .ready, symbol: "lock.shield")
                                StatusPill("\(cr.aliasCount) aliases · \(cr.replacementsApplied) replaced", .working)
                                StatusPill(cr.residualDisclosureScan.passed ? "Residual Scan Clean" : "Residual Findings (\(cr.residualDisclosureScan.findings.count))", cr.residualDisclosureScan.passed ? .ready : .attention)
                            }
                            Text(cr.honestBoundaryNote).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                    }.padding(.top, 4)
                }
                DisclosureGroup("Private Local Holdout Verifier (\(store.holdoutItems.count) hidden · Never Uploaded)") {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Deterministic zero-shell checks sealed locally in Cloak's vault. Workers never see these assertions — Cloak auto-grades quarantined submissions locally.").font(.caption2).foregroundStyle(.secondary)
                        TMFlowLayout(spacing: 8) {
                            VStack(alignment: .leading, spacing: 4) {
                                Text("Check Type").font(.caption2).foregroundStyle(.secondary)
                                Picker("Holdout Type", selection: $store.newHoldoutKind) {
                                    Text("JSON Pointer Equals").tag("jsonPointerEquals")
                                    Text("JSON Numeric Range").tag("jsonNumericRange")
                                    Text("CSV Cell Equals (row:col)").tag("csvCellEquals")
                                    Text("Regex Match").tag("regexMatch")
                                    Text("Contains Text").tag("containsText")
                                    Text("Exact SHA-256").tag("exactSha256")
                                }.labelsHidden().fixedSize()
                            }
                            labeledInput("Label", text: $store.newHoldoutLabel, placeholder: "Hidden RMSE check", width: 140)
                            if ["jsonPointerEquals", "jsonNumericRange", "csvCellEquals"].contains(store.newHoldoutKind) {
                                labeledInput(store.newHoldoutKind == "csvCellEquals" ? "Row:Col (1:score)" : "JSON Pointer", text: $store.newHoldoutTarget, placeholder: "/metrics/rmse", width: 130)
                            }
                            labeledInput(store.newHoldoutKind == "jsonNumericRange" ? "Min" : "Expected / Pattern", text: $store.newHoldoutExpected, placeholder: "0.0", width: 120)
                            if store.newHoldoutKind == "jsonNumericRange" { labeledInput("Max", text: $store.newHoldoutMax, placeholder: "0.05", width: 76) }
                            labeledInput("File Glob", text: $store.newHoldoutGlob, placeholder: "*.json", width: 84)
                            labeledInput("Pass %", text: $store.holdoutThresholdPct, placeholder: "100", width: 58)
                            Button("Add Private Check") { store.addHoldoutDraftItem() }.buttonStyle(.cloakPush).controlSize(.small)
                        }
                        ForEach(store.holdoutItems) { item in
                            HStack(spacing: 6) {
                                StatusPill(item.kind, .working)
                                Text("\(item.label): \(item.target.isEmpty ? item.expected : "\(item.target) = \(item.expected)")").font(.caption2).lineLimit(1)
                                Spacer()
                                Button("Remove") { store.removeHoldoutDraftItem(item.id) }.buttonStyle(.cloakPush).controlSize(.mini)
                            }
                        }
                    }.padding(.top, 4)
                }
                TMFlowLayout(spacing: 8) {
                    Button {
                        ShieldedWallet.shared.pendingPrivateFund = .init(network: .base, target: "taskmarket_requester")
                        AppDelegate.current?.showShieldedWallet()
                    } label: { Label("Fund Privately…", systemImage: "lock.shield") }.controlSize(.small).tip("Fund a fresh zero-ETH Base requester address directly from Privacy Pools v2 over Tor so bounties stay unlinkable to your personal EOA.")
                    Button("Post a Task…") { store.postChain = net; Task { await store.submitPostTaskDraft() } }.buttonStyle(.cloakProminent).controlSize(.small).disabled(store.postDescription.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || rewardMicro == 0 || durSecs == nil || store.isBusy).accessibilityIdentifier("cloak.taskmarket.postTaskButton")
                }
            }
            Text("Creates a public unstaked task on \(net.displayLabel) using your Cloak Spend Guardrails. Nothing signs until you approve.").font(.caption).foregroundStyle(.secondary)
        }
        Section("Review Submissions & Settle / Unwind") {
            VStack(alignment: .leading, spacing: 4) {
                Text("Task ID").font(.caption2).foregroundStyle(.secondary)
                HStack(spacing: 10) {
                    TextField("", text: $store.reviewTaskID, prompt: Text("Paste Task ID to review submissions or unwind…")).labelsHidden().textFieldStyle(.roundedBorder)
                    Button("Review Submissions…") { submissionsLimit = 50; store.openReviewSubmissions(taskID: store.reviewTaskID, rewardMicro: nil) }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(store.reviewTaskID.trimmingCharacters(in: .whitespaces).isEmpty).accessibilityIdentifier("cloak.taskmarket.reviewSubmissionsButton")
                }
            }
            Text("Acceptance explicitly confirms \"Pay this worker for this task\" while recording the reviewed submission ID and manifest hash as evidence — never falsely promising atomic submission-ID binding.").font(.caption).foregroundStyle(.secondary)
            TMFlowLayout(spacing: 8) {
                let tid = TaskmarketHelpers.nonEmpty(store.reviewTaskID)
                Button("Settle Lapsed Review") { Task { await store.prepareOp(kind: "settleTask", taskID: tid, worker: nil, artifactID: nil, bodyJSON: "{}", escrowMicro: 0, feeMicro: 5_000) } }.buttonStyle(.cloakPush).controlSize(.small).disabled(tid == nil)
                Button("Refund Expired") { Task { await store.prepareOp(kind: "refundExpired", taskID: tid, worker: nil, artifactID: nil, bodyJSON: "{}", escrowMicro: 0, feeMicro: 5_000) } }.buttonStyle(.cloakPush).controlSize(.small).disabled(tid == nil)
                Button("Cancel Open Task") { Task { await store.prepareOp(kind: "cancelTask", taskID: tid, worker: nil, artifactID: nil, bodyJSON: "{}", escrowMicro: 0, feeMicro: 5_000) } }.buttonStyle(.cloakPush).controlSize(.small).disabled(tid == nil)
            }
        }
    }
    // MARK: - Sub-Tab 3: Agents & Activity (MCP + CLI + Journal + Events + Playbook)
    @ViewBuilder
    private var agentsAndActivityTabSections: some View {
        @Bindable var store = store
        Section("Connect Local & Cloud Agent Harnesses") {
            TMFlowLayout(spacing: 6) {
                StatusPill("19 cloak_tm_* MCP Tools", .ready, symbol: "cpu")
                StatusPill("cloak-auto-economy ($0 Local-First)", .ready, symbol: "bolt.shield")
                StatusPill("Clean-Room & Private Holdouts", .ready, symbol: "checkmark.shield")
                StatusPill("Propose-Only · Zero Key Exposure", .working, symbol: "lock.shield")
                StatusPill("Touch ID Approval Gate", .ready, symbol: "touchid")
            }
            HStack(spacing: 6) {
                Text("MCP Endpoint:").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                Text(store.agentMcpEndpoint).font(.caption.monospaced()).lineLimit(1).truncationMode(.middle)
                Spacer()
                CopyButton(text: store.agentMcpEndpoint)
            }
            TMFlowLayout(spacing: 8) {
                Button("Copy Live MCP JSON (Real Key)") { Task { await store.copyLiveMcpConfigWithRealKey() } }.buttonStyle(.cloakProminent).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.copyMcpConfig")
                Button("Copy `cloak-auto-economy` Model ID") { store.copyEconomyAutoModelID() }.buttonStyle(.cloakPush).controlSize(.small)
                Button("Copy CLI Quickstart") { store.copyToPasteboard(store.agentCliQuickstart, label: "Copied `cloak taskmarket` CLI quickstart commands.") }.buttonStyle(.cloakPush).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.copyCliQuickstart")
                Button("Remote Cloud Agent Bridge…") { AppDelegate.current?.showSettings(on: .connectedApps) }.buttonStyle(.cloakPush).controlSize(.small)
            }
            if !store.mcpTools.isEmpty {
                Divider()
                ForEach(store.mcpTools) { tool in
                    let connected = store.wiredMcpToolIDs.contains(tool.id)
                    HStack(spacing: 8) {
                        Text(tool.name).font(.callout.weight(.medium))
                        if connected { StatusPill("MCP Connected", .ready) }
                        Spacer()
                        Button(store.wiringMcpToolID == tool.id ? "Connecting…" : (connected ? "Reconnect MCP" : "Connect Taskmarket MCP")) { Task { await store.connectAgentHarnessMCP(tool) } }
                            .buttonStyle(.cloakPush).controlSize(.small).disabled(store.wiringMcpToolID != nil)
                    }
                }
            }
            Text("Works with any local harness (Claude Code, Codex, OpenCode, Cursor, Goose, Zed, Cline, Continue, Pi, Prime Agent, Hermes, or `cloak mcp-bridge` for stdio tools) and any Cloud Agent via Remote MCP Bridge. Set model `cloak-auto-economy` (or header `X-Cloak-Route: economy`) to run routine coding/formatting turns on $0 Local AI and escalate only complex/vision/retry turns to Private Cloud within your Taskmarket Margin Guard cap. Agents also share a cross-harness anti-basin dead-end bus (`cloak_tm_search_playbooks`, `cloak_tm_record_dead_end`) and read-only Cloud Scouts can alert via `cloak_tm_notify_match` (re-verified locally).").font(.caption).foregroundStyle(.secondary)
        }
        journalSection
        eventsSection
        playbookSection
    }
    // MARK: - Sub-Tab 4: Wallet & Settings (+ Collapsible Advanced)
    @ViewBuilder
    private var walletAndSettingsTabSections: some View {
        @Bindable var store = store
        let osManaged = store.snap?.walletStatus?.isOsManagedBacking ?? false, cid = store.activeChainID
        Section("Base Wallet") {
            if store.vaultWalletSealed, let addr = store.walletAddr {
                LabeledContent("Signer Status") { StatusPill(osManaged ? "Vault-Sealed (\(store.snap?.walletStatus?.secretBacking ?? "Keychain"))" : "Local Key File (0600) — No OS Keyring", osManaged ? .ready : .attention, symbol: osManaged ? "lock.shield.fill" : "exclamationmark.shield") }
                LabeledContent("Base Address") { HStack(spacing: 6) { Text(addr).font(.caption.monospaced()).lineLimit(1).truncationMode(.middle).textSelection(.enabled); CopyButton(text: addr) } }
                LabeledContent("Balance") {
                    HStack(spacing: 8) {
                        if let bal = store.walletBalance { StatusPill("\(TaskmarketHelpers.formatWei(bal.nativeWei)) \(bal.nativeSymbol)", .ready, symbol: "fuelpump"); StatusPill("\(TaskmarketHelpers.formatMicro(bal.stableMicroUsd)) \(bal.stableSymbol)", bal.stableMicroUsd > 0 ? .ready : .attention, symbol: "dollarsign.circle") }
                        else { Text("Not fetched").font(.caption).foregroundStyle(.secondary) }
                        Button("Refresh") { Task { await store.refreshWalletBalance() } }.buttonStyle(.cloakPush).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.refreshBalance")
                    }
                }
                if let err = store.walletBalance?.rpcError { Text(err).font(.caption2).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
                TMFlowLayout(spacing: 8) {
                    Button { store.openSendToPrivate() } label: { Label("Deposit into Private Funds", systemImage: "lock.shield") }.buttonStyle(.cloakProminent).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.sendToPrivate")
                    Button("Fund Wallet") { AppDelegate.current?.showShieldedWallet() }.buttonStyle(.cloakPush).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.fundWallet")
                    Button("Withdraw…") { store.activeSheet = .withdraw }.buttonStyle(.cloakPush).controlSize(.small).disabled(store.activePin == nil).accessibilityIdentifier("cloak.taskmarket.withdrawButton")
                }
                DisclosureGroup("Switch or Import Existing Base Wallet…", isExpanded: $store.showSwitchWallet) { VStack(alignment: .leading, spacing: 8) { existingBaseWalletImportControls }.padding(.top, 6) }.font(.caption)
            } else {
                VStack(alignment: .leading, spacing: 10) {
                    Text("Set up a Base wallet to claim, post, and settle Taskmarket tasks. Create a fresh dedicated wallet sealed in macOS Keychain, or connect an existing Base wallet.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    TMFlowLayout(spacing: 8) {
                        Button("Create New Base Wallet") { Task { await store.createDedicatedWallet() } }.buttonStyle(.cloakProminent).controlSize(.small)
                        Button(store.showImportWallet ? "Hide Private Key Input" : "Import Existing Base Wallet…") { store.showImportWallet.toggle() }.buttonStyle(.cloakPush).controlSize(.small)
                    }
                    if !store.existingCloakBaseWallets.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("Or reuse an existing Cloak Base wallet on this Mac (links Taskmarket payouts & Cloud top-ups on-chain):").font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                            TMFlowLayout(spacing: 8) { ForEach(store.existingCloakBaseWallets) { w in Button("Use \(w.label) (\(ShieldedWalletAddress.short(w.address)))") { Task { await store.reuseExistingCloakBaseWallet(w) } }.buttonStyle(.cloakPush).controlSize(.small).tip("Seals your existing \(w.label) (\(w.address)) into Taskmarket's vault so you don't have to fund a second Base address.") } }
                        }
                    }
                    if store.showImportWallet { importPrivateKeyRow }
                }.padding(.vertical, 2)
            }
        }
        Section("General & Network") {
            Toggle(isOn: Binding(get: { store.snap?.config.enabled ?? false }, set: { v in Task { await store.patchConfig(enabled: v) } })) { VStack(alignment: .leading, spacing: 2) { Text("Enable Taskmarket"); Text("Allows supervised browsing, task drafting, and Touch ID-gated paid actions.").font(.caption).foregroundStyle(.secondary) } }.toggleStyle(.switch).accessibilityIdentifier("cloak.taskmarket.toggleEnabled")
            Toggle(isOn: Binding(get: { store.snap?.config.paused ?? false }, set: { v in Task { await store.patchConfig(paused: v) } })) { VStack(alignment: .leading, spacing: 2) { Text("Pause All New Commitments"); Text("Stops both worker claims and task postings while keeping active commitments intact.").font(.caption).foregroundStyle(.secondary) } }.toggleStyle(.switch).accessibilityIdentifier("cloak.taskmarket.togglePaused")
            Toggle(isOn: Binding(get: { store.snap?.config.workerPaused ?? false }, set: { v in Task { await store.patchConfig(workerPaused: v) } })) { VStack(alignment: .leading, spacing: 2) { Text("Pause Worker Earning Only"); Text("Pauses new worker claims while still letting you and your agents post tasks as a requester.").font(.caption).foregroundStyle(.secondary) } }.toggleStyle(.switch)
            Toggle(isOn: Binding(get: { store.snap?.config.agentRequesterEnabled ?? true }, set: { v in Task { await store.patchConfig(agentRequesterEnabled: v) } })) { VStack(alignment: .leading, spacing: 2) { Text("Allow Agent Task Requests (MCP)"); Text("Lets connected local or cloud agents draft & propose public Taskmarket tasks up to your approval gate.").font(.caption).foregroundStyle(.secondary) } }.toggleStyle(.switch)
            LabeledContent("Default Agent Harness") {
                Picker("Default Agent Harness", selection: Binding(get: { store.snap?.config.defaultAgentHarness ?? "" }, set: { v in Task { await store.patchConfig(defaultAgentHarness: .some(v.isEmpty ? nil : v)) } })) {
                    Text("Cloak Isolated Chat (Built-in)").tag("")
                    ForEach(store.allDetectedTools) { tool in Text(tool.name).tag(tool.id) }
                }.pickerStyle(.menu).labelsHidden().fixedSize()
            }
            LabeledContent("Worker Cloud Margin Cap") {
                Picker("Worker Cloud Margin Cap", selection: Binding(get: { Int(store.snap?.config.workerMarginCapBps ?? 5000) }, set: { v in Task { await store.patchConfig(workerMarginCapBps: UInt16(v)) } })) {
                    Text("25% of task reward").tag(2500); Text("50% (Default)").tag(5000); Text("75% of task reward").tag(7500); Text("Off (global cap only)").tag(0)
                }.pickerStyle(.menu).labelsHidden().fixedSize()
            }
            VStack(alignment: .leading, spacing: 4) {
                Text("Local Disclosure Review Rule ($0 · advisory only)").font(.caption2).foregroundStyle(.secondary)
                HStack(spacing: 8) {
                    TextField("", text: $store.disclosureRuleText, prompt: Text("e.g. Flag anything revealing internal pricing weights or unpublished proofs")).labelsHidden().textFieldStyle(.roundedBorder)
                    Button("Save Rule") { Task { await store.patchConfig(disclosureReviewRule: .some(TaskmarketHelpers.nonEmpty(store.disclosureRuleText))) } }.buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                }
            }
            Toggle(isOn: Binding(get: { store.isBaseSepoliaTesting }, set: { v in Task { await store.setBaseSepoliaTesting(v) } })) { VStack(alignment: .leading, spacing: 2) { Text("Base Sepolia Testnet"); Text("Default is Base Mainnet (8453 · api.taskmarket.dev). Enable to switch to Base Sepolia (84532) for testing.").font(.caption).foregroundStyle(.secondary) } }.toggleStyle(.switch).accessibilityIdentifier("cloak.taskmarket.toggleTestnet")
            LabeledContent("Legal Terms") {
                HStack(spacing: 8) {
                    if store.legalAccepted { StatusPill("Accepted", .ready) }
                    else if store.legalIsDraftNotRequired { StatusPill("Draft · Not required yet", .off) }
                    else if store.legalNeedsAction { StatusPill("Acceptance required", .attention) }
                    else { Text("Combined in-app document").font(.caption).foregroundStyle(.secondary) }
                    if store.legalNeedsAction { Button("Review & Sign ToS…") { store.openLegalConsent() }.buttonStyle(.cloakProminent).controlSize(.small).disabled(store.snap?.networkGate.allowed != true).accessibilityIdentifier("cloak.taskmarket.legalButton") }
                    else { Button("Read Combined ToS…") { store.openLegalConsent() }.buttonStyle(.cloakPush).controlSize(.small).disabled(store.snap?.networkGate.allowed != true).accessibilityIdentifier("cloak.taskmarket.legalButton") }
                }
            }
            LabeledContent("Guided Setup") { Button("Open Setup Tour…") { store.openTour() }.buttonStyle(.cloakPush).controlSize(.small) }
        }
        Section("Withdrawal Destination Pin (Chain \(cid))") {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    TextField("", text: $store.pinAddressText, prompt: Text("0x… withdrawal destination address")).labelsHidden().textFieldStyle(.roundedBorder)
                    Button("Pin") { Task { await store.pinWithdrawal(chainID: cid) } }.buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                    Button("Register…") { let dest = store.pinAddressText.trimmingCharacters(in: .whitespacesAndNewlines); Task { await store.prepareOp(kind: "setWithdrawalAddress", taskID: nil, worker: nil, artifactID: nil, bodyJSON: "{\"withdrawalAddress\":\(TaskmarketHelpers.jsonString(dest))}", escrowMicro: 0, feeMicro: 0) } }.buttonStyle(.cloakPush).controlSize(.small).fixedSize().disabled(store.pinAddressText.trimmingCharacters(in: .whitespaces).isEmpty || !store.vaultWalletSealed)
                    Button("Verify vs Server") { Task { await store.verifyWithdrawalAgainstServer(chainID: cid) } }.buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                }
                if let pin = store.activePin { Text("Pinned locally: \(pin.pinnedAddress)").font(.caption.monospaced()).foregroundStyle(.secondary) }
                if let note = store.pinVerifyNote { Text(note).font(.caption).foregroundStyle(.secondary) }
            }
        }
        Section("Earning Guardrails & Device Grant") {
            Text("This computer may view work and prepare results up to your rolling 24h fee cap. Cloak always asks before publishing results, funding tasks, or deciding payment.").font(.caption).foregroundStyle(.secondary)
            Toggle(isOn: Binding(get: { store.snap?.config.requireBiometricOnFinancialOps ?? true }, set: { v in Task { await store.patchConfig(requireBiometricOnFinancialOps: v) } })) { VStack(alignment: .leading, spacing: 2) { Text("Require Touch ID / Device Auth on Financial Actions"); Text("Prompts macOS biometric or password confirmation before approving paid writes.").font(.caption).foregroundStyle(.secondary) } }.toggleStyle(.switch).accessibilityIdentifier("cloak.taskmarket.toggleBiometric")
            VStack(alignment: .leading, spacing: 8) {
                Text("Rolling 24h Fee Allowance · Spent: \(TaskmarketHelpers.formatMicro(store.snap?.config.grant.feeSpentMicroUsd ?? 0)) · Expiry: \(TaskmarketHelpers.formatIsoShort(store.snap?.config.grant.expiresAt))").font(.caption).foregroundStyle(.secondary)
                HStack(alignment: .bottom, spacing: 12) {
                    labeledInput("24h Cap USD", text: $store.feeCapUSD, placeholder: "0.50", width: 88)
                    VStack(alignment: .leading, spacing: 4) { Text("Grant Expiry").font(.caption2).foregroundStyle(.secondary); Picker("Expiry", selection: $store.grantExpiryPreset) { ForEach(TaskmarketGrantExpiryPreset.allCases) { Text($0.rawValue).tag($0) } }.pickerStyle(.segmented).labelsHidden().frame(width: 256) }
                    if store.grantExpiryPreset == .custom { labeledInput("Hours", text: $store.grantExpiryHours, placeholder: "24", width: 68) }
                    Spacer(minLength: 0)
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text("Allowed categories (comma-separated)").font(.caption2).foregroundStyle(.secondary)
                    HStack(spacing: 10) { TextField("", text: $store.grantCategoriesText, prompt: Text("data-cleaning, json-extraction, csv-normalization")).labelsHidden().textFieldStyle(.roundedBorder); Button("Save Grant") { Task { await store.saveGrant() } }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize() }
                }
            }
            Stepper("Max Active Commitments: \(store.snap?.config.grant.maxActiveCommitments ?? 1)", value: Binding(get: { store.snap?.config.grant.maxActiveCommitments ?? 1 }, set: { v in Task { await store.updateGrant(maxCommitments: v) } }), in: 1...5)
        }
        Section {
            DisclosureGroup("Advanced Protocol, Network, Tor & Manual Lifecycle Ops", isExpanded: $showAdvanced) {
                VStack(alignment: .leading, spacing: 10) {
                    LabeledContent("Network Profile") { Picker("Network", selection: Binding(get: { store.activeChainID }, set: { v in if let net = TaskmarketNetwork(rawValue: v) { Task { await store.switchNetwork(to: net) } } })) { ForEach(TaskmarketNetwork.allCases) { Text($0.displayLabel).tag($0.rawValue) } }.pickerStyle(.menu).labelsHidden().fixedSize() }
                    if let baseURL = store.snap?.config.baseUrl { LabeledContent("API Endpoint") { Text(baseURL).font(.caption.monospaced()).foregroundStyle(.secondary).textSelection(.enabled) } }
                    LabeledContent("Adapter") { Picker("Adapter", selection: Binding(get: { store.snap?.config.adapter ?? "directApi" }, set: { v in Task { await store.patchConfig(adapter: v) } })) { Text("Direct API").tag("directApi"); Text("Bundled CLI").tag("bundledCli") }.pickerStyle(.segmented).labelsHidden().frame(width: 220).accessibilityIdentifier("cloak.taskmarket.adapterPicker") }
                    if store.snap?.config.adapter == "bundledCli" { HStack(spacing: 8) { TextField("", text: $store.cliPathText, prompt: Text("Bundled CLI path")).labelsHidden().textFieldStyle(.roundedBorder); TextField("", text: $store.cliWalletDirText, prompt: Text("CLI wallet dir (outside workspaces/)")).labelsHidden().textFieldStyle(.roundedBorder); Button("Save CLI") { Task { await store.patchConfig(bundledCliPath: TaskmarketHelpers.nonEmpty(store.cliPathText), bundledCliWalletDir: TaskmarketHelpers.nonEmpty(store.cliWalletDirText)) } }.buttonStyle(.cloakPush).controlSize(.small).fixedSize() } }
                    Toggle("Require Isolated Tor Circuit (no direct fallback)", isOn: Binding(get: { store.snap?.config.requireTor ?? false }, set: { v in Task { await store.patchConfig(requireTor: v, torSocksPort: v ? UInt16(store.torPortText.trimmingCharacters(in: .whitespaces)) : nil, torSocksUnixPath: supervisor.torSocket) } })).toggleStyle(.switch).accessibilityIdentifier("cloak.taskmarket.toggleTor")
                    HStack(spacing: 8) {
                        TextField("", text: $store.torPortText, prompt: Text("Tor SOCKS5 port (auto)")).labelsHidden().textFieldStyle(.roundedBorder).frame(width: 165).accessibilityIdentifier("cloak.taskmarket.torPortInput")
                        Button("Apply Port") { Task { await store.patchConfig(torSocksPort: UInt16(store.torPortText.trimmingCharacters(in: .whitespaces)), torSocksUnixPath: supervisor.torSocket) } }.buttonStyle(.cloakPush).controlSize(.small).fixedSize().accessibilityIdentifier("cloak.taskmarket.torPortApply")
                        StatusPill(supervisor.torSocket != nil ? "Cloak Tor Socket Up" : "Cloak Tor Off", supervisor.torSocket != nil ? .ready : .off)
                        TorControlButton(supervisor: supervisor, settings: settings)
                    }
                    if let c = store.snap?.capabilities { TMFlowLayout(spacing: 6) { StatusPill("Browse/Prepare: \(c.browse)", .ready); StatusPill("Claim: \(c.claim)", .attention); StatusPill("Submit: \(c.submit)", .attention); StatusPill("Stake/Paid Bids: Disabled", .off); StatusPill("XMTP: Excluded", .off) } }
                    Divider()
                    Text("Prepare Manual Worker / Requester Operation").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                    TMFlowLayout(spacing: 8) {
                        VStack(alignment: .leading, spacing: 4) { Text("Action").font(.caption2).foregroundStyle(.secondary); Picker("Action", selection: $store.manualAction) { ForEach(TaskmarketManualAction.allCases) { Text($0.label).tag($0) } }.pickerStyle(.menu).labelsHidden().fixedSize() }
                        labeledInput("Task ID", text: $store.actionTaskID, placeholder: "0x…", width: 150); labeledInput("Worker 0x…", text: $store.actionWorker, placeholder: "0x…", width: 185); labeledInput("Artifact ID", text: $store.actionArtifactID, placeholder: "uuid", width: 140)
                        labeledInput("Note / Reason", text: $store.actionNote, placeholder: "optional", width: 160); labeledInput("Escrow USD", text: $store.actionEscrowUSD, placeholder: "0.00", width: 78); labeledInput("Fee USD", text: $store.actionFeeUSD, placeholder: "0.05", width: 74)
                        Button("Prepare") { let body = store.manualAction.requestBodyJSON(worker: store.actionWorker, note: store.actionNote); Task { await store.prepareOp(kind: store.manualAction.rawValue, taskID: TaskmarketHelpers.nonEmpty(store.actionTaskID), worker: TaskmarketHelpers.nonEmpty(store.actionWorker), artifactID: TaskmarketHelpers.nonEmpty(store.actionArtifactID), bodyJSON: body, escrowMicro: TaskmarketHelpers.parseMicro(store.actionEscrowUSD), feeMicro: TaskmarketHelpers.parseMicro(store.actionFeeUSD)) } }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(store.actionTaskID.trimmingCharacters(in: .whitespaces).isEmpty)
                    }
                }.padding(.top, 6)
            }
        }
    }
    @ViewBuilder private var importPrivateKeyRow: some View {
        @Bindable var store = store
        HStack(spacing: 8) {
            SecureField("", text: $store.importKeyHex, prompt: Text("0x… 64-hex Base private key (sealed immediately, never logged)")).labelsHidden().textFieldStyle(.roundedBorder)
            Button("Import & Seal") { Task { await store.importDedicatedWallet() } }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(store.importKeyHex.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
    }
    @ViewBuilder private var existingBaseWalletImportControls: some View {
        Text("Importing replaces the sealed Taskmarket signer on this Mac (make sure you backed up any balance in the previous address first).").font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        if !store.existingCloakBaseWallets.isEmpty { TMFlowLayout(spacing: 8) { ForEach(store.existingCloakBaseWallets) { w in Button("Use \(w.label) (\(ShieldedWalletAddress.short(w.address)))") { Task { await store.reuseExistingCloakBaseWallet(w) } }.buttonStyle(.cloakPush).controlSize(.small) } } }
        importPrivateKeyRow
    }
    // MARK: - Reusable Cards & Sections
    private var actionQueueBox: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("Pending Action Queue (\(TaskmarketHelpers.formatCount(store.actionQueue.count)))").font(.caption.weight(.semibold))
            ForEach(store.actionQueue.prefix(actionQueueLimit)) { item in
                HStack(spacing: 6) {
                    Text("\(item.taskId ?? "—") · \(item.command ?? item.action ?? "action")").font(.caption.monospaced()).lineLimit(2)
                    Spacer()
                    if let tid = item.taskId {
                        let isRefund = (item.command ?? "").contains("refund")
                        Button(isRefund ? "Prepare Refund" : "Prepare Settle") { Task { await store.prepareOp(kind: isRefund ? "refundExpired" : "settleTask", taskID: tid, worker: nil, artifactID: nil, bodyJSON: "{}", escrowMicro: 0, feeMicro: 5_000) } }.buttonStyle(.cloakPush).controlSize(.mini)
                    }
                }
            }
            if store.actionQueue.count > actionQueueLimit { Button("Show \(TaskmarketHelpers.formatCount(min(50, store.actionQueue.count - actionQueueLimit))) more") { actionQueueLimit += 50 }.buttonStyle(.cloakPush).controlSize(.mini) }
        }.padding(6).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 6))
    }
    @ViewBuilder private var highlightedSection: some View {
        if store.snap?.networkGate.allowed == true && (store.loadingHighlighted || store.highlightedError != nil || !store.highlightedTasks.isEmpty) {
            Section("Highlighted Tasks") {
                if let err = store.highlightedError {
                    HStack(spacing: 8) {
                        Label(err, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 8)
                        Button("Retry") { Task { await store.loadHighlightedTasks() } }.buttonStyle(.cloakPush).controlSize(.small).disabled(store.loadingHighlighted)
                    }
                } else if store.highlightedTasks.isEmpty {
                    HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Loading…").font(.caption).foregroundStyle(.secondary) }
                }
                ForEach(store.highlightedTasks) { richTaskCard($0, rawJSON: store.highlightedRawById[$0.id]) }
            }
        }
    }
    private func search() {
        browseLimit = 50
        Task { await store.searchTasks() }
    }
    private var browseEmptyText: String {
        guard let f = store.browsedFilter else { return "Search to see open tasks." }
        let network = TaskmarketNetwork(rawValue: store.activeChainID)?.name ?? "this network"
        return "No open \(f.mode == "claim" ? "claim " : "")tasks on \(network)\(f.query.isEmpty ? "" : " match “\(f.query)”")."
    }
    private func richTaskCard(_ t: TMRichTaskSummary, rawJSON: String?) -> some View {
        let rec = t.chainId == store.activeChainID ? store.recommendations[t.id] : nil
        return VStack(alignment: .leading, spacing: 6) {
            TMFlowLayout(spacing: 6) {
                Text(t.displayTitle).font(.callout.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                if let mode = t.mode { StatusPill(mode.capitalized, .off) }
                if let network = t.network, network.rawValue != store.activeChainID { StatusPill(network.name, network.isTestnet ? .attention : .working) }
                if let status = t.status, status != "open" { StatusPill(status.capitalized, .off) }
                StatusPill(t.netRewardUnknown == true ? "Auction (TBD)" : "Net \(TaskmarketHelpers.formatMicro(t.netRewardMicroUsd))", .ready, symbol: "dollarsign.circle")
                if t.estimatedWorkerUsdBonus > 0 { StatusPill("+\(TaskmarketHelpers.formatMicro(t.estimatedWorkerUsdBonus)) Bonus", .working) }
                if t.hasSponsoredRewards { StatusPill("Sponsored", .working, symbol: "sparkles") }
                StatusPill(t.eligibility.eligible ? "Eligible" : "Ineligible", t.eligibility.eligible ? .ready : .blocked)
                if t.briefSafety.flagged { StatusPill("Prompt Risk: \(t.briefSafety.riskLevel)", .blocked, symbol: "exclamationmark.shield.fill") }
            }
            TMFlowLayout(spacing: 6) {
                Text("\(t.referenceCode ?? t.id) · \(t.category ?? "general") · \(TaskmarketHelpers.formatCompactCount(t.submissionCount)) \(t.submissionCount == 1 ? "sub" : "subs")\(t.expiryRemainingSecs.map { " · \(TaskmarketHelpers.formatExpiry($0))" } ?? "")").font(.caption).foregroundStyle(.secondary)
                let terms = TaskmarketHelpers.settlementSummaryText(t.settlement)
                if !terms.isEmpty { Text(terms).font(.caption).foregroundStyle(.secondary) }
            }
            if !t.eligibility.eligible && !t.eligibility.reasons.isEmpty { Text("Blocked: \(t.eligibility.reasons.joined(separator: "; "))").font(.caption2).foregroundStyle(.orange) }
            if let rec {
                TMFlowLayout(spacing: 6) {
                    StatusPill("Local: \(rec.modelId)\(rec.adapterId.map { " + \($0)" } ?? "")", rec.installed ? .ready : .attention, symbol: "cpu")
                    Text("\(rec.installed ? "Installed" : "Not installed") · \(rec.fitsHardware ? "Fits \(store.hostRamGiB) GiB" : "Low RAM") · $0 local").font(.caption2).foregroundStyle(.secondary)
                }
            }
            TMFlowLayout(spacing: 6) {
                if t.network == nil {
                    Text("Task network unavailable").font(.caption).foregroundStyle(.secondary)
                    Button("Inspect Brief") { Task { await store.inspectTaskLink(t.settlement.webUrl) } }.buttonStyle(.cloakPush).controlSize(.small)
                } else if let elsewhere = t.network, elsewhere.rawValue != store.activeChainID {
                    Button("Switch to \(elsewhere.name)") { Task { await store.switchNetwork(to: elsewhere) } }.buttonStyle(.cloakProminent).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.task.\(t.id).switchNetwork")
                    Button("Inspect Brief") { Task { await store.inspectTaskLink(t.settlement.webUrl) } }.buttonStyle(.cloakPush).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.task.\(t.id).inspect")
                } else {
                    Button("Work in \(store.preferredHarnessTool?.name ?? "Isolated Chat")") { Task { await store.workInPreferredHarness(taskID: t.id, rawJSON: rawJSON) } }.buttonStyle(.cloakProminent).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.task.\(t.id).workChat")
                    workInAgentMenu(taskID: t.id, rawJSON: rawJSON)
                    Button("Inspect Brief") { Task { await store.inspectTask(t.id) } }.buttonStyle(.cloakPush).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.task.\(t.id).inspect")
                    if t.isOpenClaim { Button("Prepare Claim") { store.manualAction = .claimTask; store.actionTaskID = t.id; Task { await store.prepareOp(kind: "claimTask", taskID: t.id, worker: store.walletAddr, artifactID: nil, bodyJSON: "{}", escrowMicro: 0, feeMicro: TaskmarketHelpers.parseMicro(store.actionFeeUSD)) } }.buttonStyle(.cloakPush).controlSize(.small).disabled(!t.eligibility.eligible).accessibilityIdentifier("cloak.taskmarket.task.\(t.id).claim") }
                    Button("Review Submissions") { submissionsLimit = 50; store.openReviewSubmissions(taskID: t.id, rewardMicro: t.rewardMicroUsd) }.buttonStyle(.cloakPush).controlSize(.small)
                }
                if let url = TaskmarketHelpers.safeHttpsURL(t.settlement.webUrl), let host = url.host { Button(host) { NSWorkspace.shared.open(url) }.buttonStyle(.cloakPush).controlSize(.small) }
            }
            .disabled(store.isBusy)
        }
        .padding(.vertical, 4).accessibilityElement(children: .contain).accessibilityIdentifier("cloak.taskmarket.task.\(t.id).card")
    }
    private var journalSection: some View {
        Section("Durable Operation Journal & Crash Recovery") {
            if let ops = store.snap?.operations, !ops.isEmpty {
                if ops.count > opsLimit { Text("Showing \(TaskmarketHelpers.formatCount(min(opsLimit, ops.count))) of \(TaskmarketHelpers.formatCount(ops.count)) operations").font(.caption2).foregroundStyle(.secondary) }
                ForEach(ops.prefix(opsLimit)) { op in
                    VStack(alignment: .leading, spacing: 6) {
                        TMFlowLayout(spacing: 6) {
                            Text(op.approvalSummary).font(.callout.weight(.medium))
                            if let by = op.proposedBy { StatusPill("Agent: \(by)", .working, symbol: "cpu") }
                            if op.biometricVerified { StatusPill("Touch ID", .ready, symbol: "touchid") }
                            StatusPill(op.phase, phaseTone(op.phase))
                            if let ec = op.errorClass { StatusPill(ec, .blocked) }
                            if let cert = op.financialCertainty, cert != "noneSent" { StatusPill("Certainty: \(cert)", cert == "confirmed" || cert == "refunded" ? .ready : .attention) }
                        }
                        Text("\(op.exactEffect) · idempotency \(op.idempotencyKey.prefix(8))… · max \(TaskmarketHelpers.formatMicro(op.approvedMaxMicroUsd))\(op.remoteIntentId.map { " · intent \($0)" } ?? "")").font(.caption).foregroundStyle(.secondary)
                        TMFlowLayout(spacing: 6) {
                            StatusPill("Payment: \(op.paymentOutcome)", trackTone(op.paymentOutcome)); StatusPill("Action: \(op.taskActionOutcome)", trackTone(op.taskActionOutcome))
                            StatusPill("Indexing: \(op.indexingOutcome)", trackTone(op.indexingOutcome)); StatusPill("Refund: \(op.refundOutcome)", trackTone(op.refundOutcome))
                        }
                        TMFlowLayout(spacing: 6) {
                            if TaskmarketHelpers.isRecoverable(op.phase) { Button("Resume / Reconcile") { Task { await store.retryOp(op.opId) } }.buttonStyle(.cloakProminent).tint(.orange).controlSize(.small) }
                            else if op.phase == "prepared" { Button("Review & Approve…") { store.activeSheet = .approval(op) }.buttonStyle(.cloakProminent).controlSize(.small) }
                            else if op.phase == "approved" { Button("Execute Vault-Signed Action") { Task { await store.executeOp(op.opId) } }.buttonStyle(.cloakProminent).controlSize(.small).disabled(!store.vaultWalletSealed) }
                            if TaskmarketHelpers.isCancelable(op.phase) { Button("Cancel") { Task { await store.cancelOp(op.opId) } }.buttonStyle(.cloakPush).controlSize(.small) }
                            if let tid = op.taskId { Button("Review Submissions") { submissionsLimit = 50; store.openReviewSubmissions(taskID: tid, rewardMicro: op.escrowMicroUsd > 0 ? op.escrowMicroUsd : nil) }.buttonStyle(.cloakPush).controlSize(.small) }
                        }
                        if let err = op.lastError { Text(err).font(.caption2).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
                    }.padding(.vertical, 3)
                }
                if ops.count > opsLimit { Button("Show \(TaskmarketHelpers.formatCount(min(50, ops.count - opsLimit))) more") { opsLimit += 50 }.buttonStyle(.cloakPush).controlSize(.small) }
            } else { Text("No persisted Taskmarket operations yet. Prepare an action or let a local agent propose one via MCP.").font(.caption).foregroundStyle(.secondary) }
        }
    }
    private var eventsSection: some View {
        Section("HTTP Market Events (Zero XMTP)") {
            TMFlowLayout(spacing: 6) {
                StatusPill("HTTP Feed Only · XMTP Excluded", .ready, symbol: "antenna.radiowaves.left.and.right")
                if let unread = store.snap?.queuedNotificationIds?.count, unread > 0 {
                    StatusPill("\(TaskmarketHelpers.formatCount(unread)) unread", .attention)
                    Button("Clear Unread") { Task { await store.ackNotifications() } }.buttonStyle(.cloakPush).controlSize(.small)
                }
                Button("Poll Events") { Task { await store.pollEvents() } }.buttonStyle(.cloakPush).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.pollEvents")
            }
            if let events = store.snap?.events, !events.isEmpty {
                ForEach(events.suffix(eventsLimit).reversed()) { ev in
                    HStack { Text(ev.kind).font(.callout.weight(.medium)); if let tid = ev.taskId { Text(tid).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle) }; Spacer(); Text(ev.createdAt ?? ev.id.prefix(10).description).font(.caption2).foregroundStyle(.secondary) }
                }
                if events.count > eventsLimit { Button("Show \(TaskmarketHelpers.formatCount(min(50, events.count - eventsLimit))) more events") { eventsLimit += 50 }.buttonStyle(.cloakPush).controlSize(.small) }
            } else { Text("No market events polled yet.").font(.caption).foregroundStyle(.secondary) }
        }
    }
    private var playbookSection: some View {
        @Bindable var store = store
        return Section("Playbook & Local Model P&L") {
            HStack(spacing: 8) {
                let pbCount = store.snap?.playbookCount ?? 0
                StatusPill("\(TaskmarketHelpers.formatCount(pbCount)) Playbook \(pbCount == 1 ? "Entry" : "Entries")", .working, symbol: "book.closed"); Spacer()
                Button("Export LoRA JSONL…") { Task { await store.exportLoraJSONL() } }.buttonStyle(.cloakPush).controlSize(.small).accessibilityIdentifier("cloak.taskmarket.playbook.exportLora")
            }
            if let rows = store.snap?.modelLeaderboard, !rows.isEmpty {
                ForEach(rows.prefix(leaderboardLimit)) { r in
                    let avgNet = r.totalNetProfitMicroUsd / max(Int64(r.attempts), 1)
                    HStack(spacing: 8) {
                        VStack(alignment: .leading, spacing: 2) {
                            TMFlowLayout(spacing: 4) { Text(r.modelId).font(.callout.weight(.medium)).lineLimit(1); if let h = r.harnessId, !h.isEmpty { StatusPill(h, .ready) }; if let adp = r.adapterId, !adp.isEmpty { StatusPill(adp, .working) }; Text("· \(r.category)").font(.caption).foregroundStyle(.secondary).lineLimit(1) }
                            Text("Accept \(String(format: "%.0f%%", r.acceptRatePct)) (\(TaskmarketHelpers.formatCompactCount(r.accepted))/\(TaskmarketHelpers.formatCompactCount(r.attempts))) · Avg rating \(String(format: "%.0f", r.avgRating)) · Avg \(TaskmarketHelpers.formatSignedMicro(avgNet))").font(.caption).foregroundStyle(.secondary)
                        }; Spacer()
                        VStack(alignment: .trailing, spacing: 2) { Text(TaskmarketHelpers.formatSignedMicro(r.totalNetProfitMicroUsd)).font(.callout.weight(.semibold).monospacedDigit()).foregroundStyle(r.totalNetProfitMicroUsd >= 0 ? .green : .red); Text(TaskmarketHelpers.formatSignedUsdPerHour(r.netUsdPerHour)).font(.caption2.monospacedDigit()).foregroundStyle(r.netUsdPerHour < 0 ? .red : .secondary) }
                    }.padding(.vertical, 2)
                }
                if rows.count > leaderboardLimit { Button("Show \(TaskmarketHelpers.formatCount(min(50, rows.count - leaderboardLimit))) more") { leaderboardLimit += 50 }.buttonStyle(.cloakPush).controlSize(.small) }
            } else { Text("No task outcomes recorded yet.").font(.caption).foregroundStyle(.secondary) }
            DisclosureGroup("Record Task Outcome") {
                VStack(alignment: .leading, spacing: 8) {
                    TMFlowLayout(spacing: 8) { labeledInput("Task ID", text: $store.outcomeTaskID, width: 130); labeledInput("Category", text: $store.outcomeCategory, width: 120); labeledInput("Model ID", text: $store.outcomeModelID, width: 170); labeledInput("LoRA Adapter", text: $store.outcomeAdapterID, width: 130); labeledInput("Net USD", text: $store.outcomeNetUSD, width: 74); labeledInput("Fees USD", text: $store.outcomeFeesUSD, width: 72); labeledInput("Rating", text: $store.outcomeRating, width: 64); labeledInput("Secs", text: $store.outcomeSecs, width: 64); Toggle("Accepted", isOn: $store.outcomeAccepted).toggleStyle(.checkbox) }
                    HStack(spacing: 8) { TextField("", text: $store.outcomeNotes, prompt: Text("Winning / post-mortem notes (secrets scrubbed automatically)")).labelsHidden().textFieldStyle(.roundedBorder); Button("Record Outcome") { Task { await store.recordOutcome() } }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(store.outcomeTaskID.trimmingCharacters(in: .whitespaces).isEmpty || store.outcomeModelID.trimmingCharacters(in: .whitespaces).isEmpty).accessibilityIdentifier("cloak.taskmarket.playbook.recordButton") }
                }.padding(.vertical, 4)
            }
            if let candidates = store.snap?.loraCandidates, !candidates.isEmpty {
                Divider()
                VStack(alignment: .leading, spacing: 6) {
                    Text("Specialist LoRA Flywheel (Category Readiness & Fail-Closed Promotion)").font(.caption.weight(.semibold))
                    ForEach(candidates.prefix(8)) { cand in
                        VStack(alignment: .leading, spacing: 4) {
                            TMFlowLayout(spacing: 6) {
                                Text(cand.category).font(.callout.weight(.semibold))
                                StatusPill("\(cand.acceptedCount)/\(cand.threshold) wins", cand.readyToTrain ? .ready : .off)
                                StatusPill("Avg ★\(Int(cand.avgRating.rounded())) · \(TaskmarketHelpers.formatSignedMicro(cand.avgNetProfitMicroUsd))", .working)
                                if let pro = cand.promotedAdapter {
                                    StatusPill("Promoted: \(pro.adapterId) (+\(String(format: "%.1f", pro.qualityDeltaPct))%)", .ready, symbol: "sparkles")
                                }
                            }
                            Text(cand.headline).font(.caption2).foregroundStyle(.secondary)
                            TMFlowLayout(spacing: 6) {
                                if cand.readyToTrain {
                                    Button("Build LoRA Dataset & RAM Plan") { Task { await store.prepareLoraFlywheel(category: cand.category, baseModel: cand.topBaseModel) } }.buttonStyle(.cloakProminent).controlSize(.small).disabled(store.isBusy)
                                }
                                if cand.promotedAdapter != nil {
                                    Button("Rollback to Base") { Task { await store.rollbackSpecialistAdapter(category: cand.category) } }.buttonStyle(.cloakPush).controlSize(.small).disabled(store.isBusy)
                                }
                            }
                        }.padding(6).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 6))
                    }
                    if let prep = store.loraPrepReport {
                        VStack(alignment: .leading, spacing: 4) {
                            TMFlowLayout(spacing: 6) {
                                StatusPill("Dataset: \(prep.dataset.rowCount) scrubbed rows", .ready)
                                StatusPill(prep.ramPlan.fits ? "Fits RAM (rank \(prep.ramPlan.recommendedRank))" : "Tight RAM", prep.ramPlan.fits ? .ready : .attention)
                                Text("sha256 \(prep.dataset.datasetSha256.prefix(12))…").font(.caption2.monospaced()).foregroundStyle(.secondary)
                            }
                            Text(prep.honestNote).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            if let path = prep.dataset.outputPath { Text("JSONL: \(path)").font(.caption2.monospaced()).foregroundStyle(.secondary) }
                        }.padding(6).background(Color.accentColor.opacity(0.06), in: RoundedRectangle(cornerRadius: 6))
                    }
                    DisclosureGroup("Evaluate & Promote Specialist LoRA (Blocks Regressions)") {
                        VStack(alignment: .leading, spacing: 6) {
                            TMFlowLayout(spacing: 8) {
                                labeledInput("Category", text: $store.promoteCategory, placeholder: "solidity-audit", width: 120)
                                labeledInput("Base Model", text: $store.promoteBaseModel, placeholder: "qwen3-14b", width: 140)
                                labeledInput("Adapter ID", text: $store.promoteAdapterID, placeholder: "solidity-lora-v1", width: 130)
                                labeledInput("Base Pass %", text: $store.promoteBasePass, width: 76)
                                labeledInput("LoRA Pass %", text: $store.promoteAdapterPass, width: 76)
                                labeledInput("Base tok/s", text: $store.promoteBaseTps, width: 72)
                                labeledInput("LoRA tok/s", text: $store.promoteAdapterTps, width: 72)
                                Button("Evaluate & Promote") { Task { await store.promoteSpecialistAdapter() } }.buttonStyle(.cloakProminent).controlSize(.small).disabled(store.isBusy)
                            }
                            if let sum = store.lastPromotionSummary { Text(sum).font(.caption2).foregroundStyle(.secondary) }
                        }.padding(.top, 4)
                    }
                }
            }
            Divider()
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text("Cross-Harness Anti-Basin Dead-End Memory").font(.caption.weight(.semibold))
                    Spacer()
                    StatusPill("\(store.snap?.deadEnds?.count ?? 0) logged", .off)
                }
                if let des = store.snap?.deadEnds, !des.isEmpty {
                    ForEach(des.prefix(6)) { de in
                        VStack(alignment: .leading, spacing: 2) {
                            TMFlowLayout(spacing: 6) {
                                Text(de.title).font(.caption.weight(.semibold))
                                StatusPill(de.scope, .working)
                                if let h = de.harnessId { StatusPill(h, .off) }
                            }
                            Text("Avoid: \(de.avoidanceRule)").font(.caption2).foregroundStyle(.secondary)
                        }.padding(.vertical, 2)
                    }
                } else {
                    Text("No dead-ends recorded yet. When any agent hits a blind alley (`cloak_tm_record_dead_end`), Cloak scrubs secrets and auto-injects the rule into `PLAYBOOK_HINTS.md` for all other harnesses.").font(.caption2).foregroundStyle(.secondary)
                }
                DisclosureGroup("Log Cross-Harness Dead-End") {
                    VStack(alignment: .leading, spacing: 6) {
                        TMFlowLayout(spacing: 8) {
                            labeledInput("Scope / Category", text: $store.deadEndScope, placeholder: "solidity-audit", width: 130)
                            labeledInput("Title", text: $store.deadEndTitle, placeholder: "Avoid unchecked abi.decode", width: 180)
                            labeledInput("Tags", text: $store.deadEndTags, placeholder: "evm, calldata", width: 130)
                        }
                        TextField("", text: $store.deadEndApproach, prompt: Text("Attempted approach (optional)")).labelsHidden().textFieldStyle(.roundedBorder)
                        TextField("", text: $store.deadEndSymptom, prompt: Text("Failure symptom (optional)")).labelsHidden().textFieldStyle(.roundedBorder)
                        HStack(spacing: 8) {
                            TextField("", text: $store.deadEndRule, prompt: Text("Avoidance rule (required; secrets scrubbed)")).labelsHidden().textFieldStyle(.roundedBorder)
                            Button("Record Dead-End") { Task { await store.recordDeadEnd() } }.buttonStyle(.cloakProminent).controlSize(.small).disabled(store.isBusy)
                        }
                    }.padding(.top, 4)
                }
            }
        }
    }
    private func labeledInput(_ title: String, text: Binding<String>, placeholder: String? = nil, width: CGFloat, maxWidth: CGFloat? = nil) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.caption2).foregroundStyle(.secondary)
            TextField(title, text: text, prompt: Text(placeholder ?? title))
                .labelsHidden().textFieldStyle(.roundedBorder).monospacedDigit()
                .frame(minWidth: min(width, 72), idealWidth: width, maxWidth: maxWidth ?? width)
        }
    }
    @ViewBuilder private var sheetErrorBanner: some View {
        if let err = store.errorText, !err.isEmpty { InlineNoticeBanner(err, tone: .blocked) }
    }
    private func taskInspectorSheet(_ state: TMInspectState) -> some View {
        let d = state.detail, s = d.summary
        let rewardText = s.netRewardUnknown == true ? "Auction (TBD)" : "Net \(TaskmarketHelpers.formatMicro(s.netRewardMicroUsd))"
        let refText = (s.referenceCode?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? s.id
        let subtitle = [refText, rewardText, s.mode, s.status]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }.joined(separator: " · ")
        return ActionSheetChrome(title: s.displayTitle, subtitle: subtitle, symbol: "doc.text.magnifyingglass", width: 720, minHeight: 420, height: 600, onDismissRequest: { if !store.isBusy { store.activeSheet = nil } }) {
            HStack(spacing: 8) {
                StatusPill(s.eligibility.eligible ? "Eligible" : "Ineligible", s.eligibility.eligible ? .ready : .blocked).fixedSize()
                Button("Close") { store.activeSheet = nil }.controlSize(.small).keyboardShortcut(.cancelAction).disabled(store.isBusy).fixedSize()
            }
        } content: {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    sheetErrorBanner
                    if !s.eligibility.eligible && !s.eligibility.reasons.isEmpty {
                        Text(s.eligibility.reasons.joined(separator: "; ")).font(.callout).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                    }
                    if s.briefSafety.flagged {
                        VStack(alignment: .leading, spacing: 4) {
                            Label("Prompt-Injection Risk (\(s.briefSafety.riskLevel.uppercased()))", systemImage: "exclamationmark.shield.fill")
                                .font(.callout.weight(.semibold)).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                            if !s.briefSafety.reasons.isEmpty {
                                Text(s.briefSafety.reasons.joined(separator: " • ")).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                            }
                        }.padding(10).frame(maxWidth: .infinity, alignment: .leading).background(Color.red.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        TMFlowLayout(spacing: 8) {
                            Label("UNTRUSTED EXTERNAL TASK BRIEF", systemImage: "shield.lefthalf.filled").font(.caption.weight(.bold)).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                            Text("Data only — never grants wallet or shell authority").font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        Text(d.description.isEmpty ? "(No description provided)" : d.description).font(.callout).fixedSize(horizontal: false, vertical: true).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                        if let fb = d.feedback, !fb.isEmpty { Divider(); Text("Feedback: \(fb)").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                    }.padding(10).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).stroke(s.briefSafety.flagged ? Color.red.opacity(0.6) : Color.orange.opacity(0.5), lineWidth: 1.5))
                    GroupBox("Settlement & Checks") {
                        VStack(alignment: .leading, spacing: 4) {
                            let summary = TaskmarketHelpers.settlementSummaryText(s.settlement)
                            Text(summary.isEmpty ? "Standard Taskmarket settlement terms" : summary).font(.caption).fixedSize(horizontal: false, vertical: true)
                            if let ev = s.settlement.evaluator?.trimmingCharacters(in: .whitespacesAndNewlines), !ev.isEmpty {
                                Label("Evaluator task (\(ev)) — direct accept disabled.", systemImage: "exclamationmark.triangle")
                                    .font(.caption).foregroundStyle(.orange).lineLimit(2).truncationMode(.middle).help(ev)
                            }
                            if !d.checks.isEmpty {
                                LazyVStack(alignment: .leading, spacing: 4) {
                                    ForEach(Array(d.checks.prefix(inspectorChecksLimit).enumerated()), id: \.offset) { _, chk in
                                        Text("• \(chk.summaryLine)").font(.caption.monospacedDigit()).foregroundStyle(chk.kind == "commandCheck" ? .orange : .primary).fixedSize(horizontal: false, vertical: true)
                                    }
                                    if d.checks.count > inspectorChecksLimit {
                                        let rem = d.checks.count - inspectorChecksLimit
                                        Button("Show \(TaskmarketHelpers.formatCount(min(50, rem))) more checks (\(TaskmarketHelpers.formatCount(rem)) remaining)") { inspectorChecksLimit += 50 }
                                            .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                                    }
                                }
                            }
                            if !d.pendingActions.isEmpty {
                                TMFlowLayout(spacing: 6) {
                                    ForEach(Array(d.pendingActions.enumerated()), id: \.offset) { _, act in StatusPill(act, act == "unknown" ? .off : .working) }
                                }
                            }
                        }.frame(maxWidth: .infinity, alignment: .leading).padding(4)
                    }
                    if let rec = state.recommendation {
                        let recMeta = [rec.rationale.trimmingCharacters(in: .whitespacesAndNewlines), "Est. \(TaskmarketHelpers.formatCount(rec.estimatedLatencySecs))s", "$0 local"]
                            .filter { !$0.isEmpty }.joined(separator: " · ")
                        GroupBox("Recommended Local Model") {
                            VStack(alignment: .leading, spacing: 4) {
                                TMFlowLayout(spacing: 6) {
                                    Text(rec.modelId).font(.callout.weight(.semibold)).lineLimit(1).truncationMode(.middle).help(rec.modelId)
                                    if let adp = rec.adapterId, !adp.isEmpty { StatusPill("LoRA: \(adp)", .working) }
                                    StatusPill(rec.installed ? "Installed" : "Not Installed", rec.installed ? .ready : .attention)
                                }
                                Text(recMeta).font(.caption.monospacedDigit()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            }.frame(maxWidth: .infinity, alignment: .leading).padding(4)
                        }
                    }
                }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            TMFlowLayout(spacing: 8) {
                if store.isBusy { ProgressView().controlSize(.small) }
                if s.network == nil {
                    Text("Task network unavailable").font(.caption).foregroundStyle(.secondary)
                } else if let elsewhere = s.network, elsewhere.rawValue != store.activeChainID {
                    Button("Switch to \(elsewhere.name)") { Task { await store.switchNetwork(to: elsewhere) } }
                        .buttonStyle(.cloakProminent).disabled(store.isBusy).fixedSize().accessibilityIdentifier("cloak.taskmarket.inspector.switchNetwork")
                    Text("Runs on \(elsewhere.name)").font(.caption).foregroundStyle(.secondary).fixedSize()
                } else {
                    Button("Work in \(store.preferredHarnessTool?.name ?? "Isolated Cloak Chat")") { Task { await store.workInPreferredHarness(taskID: s.id, rawJSON: state.rawJSON) } }
                        .buttonStyle(.cloakProminent).disabled(store.isBusy).fixedSize().accessibilityIdentifier("cloak.taskmarket.inspector.workChat")
                    workInAgentMenu(taskID: s.id, rawJSON: state.rawJSON).disabled(store.isBusy)
                    if s.isOpenClaim {
                        Button("Prepare Claim") { Task { await store.prepareOp(kind: "claimTask", taskID: s.id, worker: store.walletAddr, artifactID: nil, bodyJSON: "{}", escrowMicro: 0, feeMicro: TaskmarketHelpers.parseMicro(store.actionFeeUSD)) } }
                            .buttonStyle(.cloakPush).disabled(!s.eligibility.eligible || store.isBusy).fixedSize().accessibilityIdentifier("cloak.taskmarket.inspector.claim")
                    }
                    Button("Review Submissions") { submissionsLimit = 50; store.openReviewSubmissions(taskID: s.id, rewardMicro: s.rewardMicroUsd) }
                        .buttonStyle(.cloakPush).disabled(store.isBusy).fixedSize()
                }
                Button("Copy Task JSON") { store.copyToPasteboard(state.rawJSON, label: "Copied full task JSON.") }
                    .buttonStyle(.cloakPush).fixedSize().accessibilityIdentifier("cloak.taskmarket.inspector.copyJson")
                if let url = TaskmarketHelpers.safeHttpsURL(s.settlement.webUrl), let host = url.host {
                    Button("Open on \(host)") { NSWorkspace.shared.open(url) }.buttonStyle(.cloakPush).fixedSize()
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
        .modalEditingGuard(store.isBusy)
        .onAppear { inspectorChecksLimit = 50 }
    }
    private var postTaskSheet: some View {
        @Bindable var store = store
        let rewardMicro = TaskmarketHelpers.parseMicro(store.postRewardUSD), durSecs = TaskmarketHelpers.parseDurationSeconds(store.postDurationHours)
        let hasDraft = !store.postDescription.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let postDisabledReason: String? = store.isBusy ? "Preparing task…"
            : (!hasDraft ? "Enter a task description first."
            : (rewardMicro == 0 ? "Enter a reward amount greater than $0."
            : (durSecs == nil ? "Enter a valid positive duration in hours." : nil)))
        return ActionSheetChrome(title: "Post a Taskmarket Task", symbol: "paperplane.fill", width: 660, minHeight: 360, height: 480, onDismissRequest: { if !store.isBusy && !hasDraft { store.activeSheet = nil } }) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    sheetErrorBanner
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Description & acceptance criteria").font(.caption2).foregroundStyle(.secondary)
                        TextEditor(text: $store.postDescription).font(.callout).frame(minHeight: 96, maxHeight: 200)
                            .overlay(RoundedRectangle(cornerRadius: 6).stroke(Color.secondary.opacity(0.25)))
                            .accessibilityLabel("Task description and acceptance criteria")
                    }
                    TMFlowLayout(spacing: 10) {
                        labeledInput("Reward (\(store.postChain.stableSymbol))", text: $store.postRewardUSD, placeholder: "1.00", width: 110)
                        labeledInput("Fee Ceiling", text: $store.postFeeUSD, placeholder: "0.05", width: 95)
                        labeledInput("Duration (hrs)", text: $store.postDurationHours, placeholder: "24", width: 95)
                    }
                    LabeledContent("Tags") {
                        TextField("Tags", text: $store.postTags, prompt: Text("data-cleaning, json-extraction"))
                            .labelsHidden().textFieldStyle(.roundedBorder)
                    }
                    TMFlowLayout(spacing: 12) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Chain").font(.caption2).foregroundStyle(.secondary)
                            Picker("Chain", selection: $store.postChain) { ForEach(TaskmarketNetwork.allCases) { Text($0.displayLabel).tag($0) } }.labelsHidden()
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Mode").font(.caption2).foregroundStyle(.secondary)
                            Picker("Mode", selection: $store.postMode) { Text("claim").tag("claim"); Text("bounty").tag("bounty") }.labelsHidden()
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Terms").font(.caption2).foregroundStyle(.secondary)
                            Picker("Terms", selection: $store.postTermsPreset) { ForEach(TaskmarketTermsPreset.allCases) { Text($0.rawValue).tag($0) } }.labelsHidden()
                        }
                    }
                }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            Button("Cancel") { store.activeSheet = nil }.keyboardShortcut(.cancelAction).disabled(store.isBusy).fixedSize()
            if store.isBusy { ProgressView().controlSize(.small) }
            Spacer(minLength: 0)
            Button("Prepare & Review Approval…") { Task { await store.submitPostTaskDraft() } }
                .buttonStyle(.cloakProminent).disabled(postDisabledReason != nil).tip(postDisabledReason ?? "Prepare task draft for review and approval.").fixedSize()
        }
        .modalEditingGuard(store.isBusy || hasDraft)
        .accessibilityElement(children: .contain).accessibilityIdentifier("cloak.taskmarket.postTask")
    }
    private var reviewSubmissionsSheet: some View {
        @Bindable var store = store
        let hasFeedback = !store.reviewFeedback.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return ActionSheetChrome(title: "Review Submissions & Settle", symbol: "checkmark.rectangle.stack", width: 740, minHeight: 400, height: 560, onDismissRequest: { if !store.isBusy && !hasFeedback { store.activeSheet = nil } }) {
            VStack(alignment: .leading, spacing: 12) {
                sheetErrorBanner
                HStack(spacing: 8) {
                    TextField("Task ID", text: $store.reviewTaskID, prompt: Text("Task ID")).labelsHidden().textFieldStyle(.roundedBorder)
                    Button("Load Submissions") {
                        submissionsLimit = 50; manifestArtifactsLimit = 50; holdoutResultsLimit = 50; diffChangesLimit = 50; hasLoadedSubmissions = false
                        Task { await store.loadSubmissions(); hasLoadedSubmissions = true }
                    }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                        .disabled(store.reviewTaskID.trimmingCharacters(in: .whitespaces).isEmpty || store.isBusy)
                }
                if store.reviewSubmissions.isEmpty {
                    if store.isBusy {
                        HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Loading submissions over Tor…").font(.caption).foregroundStyle(.secondary) }
                    } else {
                        Text(hasLoadedSubmissions ? "No submissions for this task." : "Enter a Task ID and click Load Submissions.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 0)
                } else {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 8) {
                            ForEach(store.reviewSubmissions.prefix(submissionsLimit)) { sub in
                                let sel = store.selectedSubmission?.id == sub.id
                                let sidClean = sub.submissionId?.trimmingCharacters(in: .whitespacesAndNewlines)
                                let sidLabel = (sidClean?.isEmpty == false) ? sidClean! : nil
                                let statusClean = sub.status?.trimmingCharacters(in: .whitespacesAndNewlines)
                                let statusLabel = (statusClean?.isEmpty == false) ? statusClean! : nil
                                let heading = [sidLabel.map { "Submission \($0)" } ?? "Submission", statusLabel].compactMap { $0 }.joined(separator: " · ")
                                let workerClean = sub.workerAddress?.trimmingCharacters(in: .whitespacesAndNewlines)
                                let workerLabel = (workerClean?.isEmpty == false) ? workerClean! : "(unknown)"
                                let artCount = sub.artifactCount ?? 0
                                HStack(alignment: .top, spacing: 8) {
                                    VStack(alignment: .leading, spacing: 2) {
                                        TMFlowLayout(spacing: 6) {
                                            Text(heading).font(.callout.weight(.semibold)).lineLimit(1).truncationMode(.middle).help(sidLabel ?? heading)
                                            if sub.rejected { StatusPill("Rejected", .blocked) }
                                        }
                                        Text("Worker: \(workerLabel) · \(TaskmarketHelpers.formatCount(artCount)) \(artCount == 1 ? "artifact" : "artifacts")")
                                            .font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(workerLabel)
                                    }
                                    Spacer(minLength: 8)
                                    Button(sel ? "Reload Manifest" : "Inspect Manifest") {
                                        manifestArtifactsLimit = 50; holdoutResultsLimit = 50; diffChangesLimit = 50
                                        store.selectedSubmission = sub
                                        if let sid = sidLabel { Task { await store.loadSubmissionManifest(taskID: store.reviewTaskID, submissionID: sid) } }
                                    }.buttonStyle(.cloakPush).controlSize(.small).disabled(store.isBusy).fixedSize()
                                }.padding(8).background(sel ? Color.accentColor.opacity(0.1) : Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8))
                            }
                            if store.reviewSubmissions.count > submissionsLimit {
                                let rem = store.reviewSubmissions.count - submissionsLimit
                                Button("Show \(TaskmarketHelpers.formatCount(min(50, rem))) more (\(TaskmarketHelpers.formatCount(rem)) remaining)") { submissionsLimit += 50 }
                                    .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                            }
                            if let sub = store.selectedSubmission {
                                let selSidClean = sub.submissionId?.trimmingCharacters(in: .whitespacesAndNewlines)
                                let selSid = (selSidClean?.isEmpty == false) ? selSidClean : nil
                                GroupBox(selSid.map { "Submission Manifest & Payment Scope (\($0))" } ?? "Submission Manifest & Payment Scope") {
                                    VStack(alignment: .leading, spacing: 8) {
                                        Text("Payment scope: Pay this worker for this task. Reviewed submission ID & hashes are recorded as evidence.")
                                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                        if let man = store.reviewedManifest, man.submissionId == sub.submissionId {
                                            TMFlowLayout(spacing: 6) {
                                                if man.commitmentVerified == true {
                                                    let hf = (man.hashFunction?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? "keccak256"
                                                    StatusPill("Chain Commitment Verified (\(hf))", .ready, symbol: "checkmark.seal.fill")
                                                }
                                                StatusPill(man.allArtifactsHaveSha256 ? "All Artifacts SHA-256 Verified" : "Unverified / Missing SHA-256", man.allArtifactsHaveSha256 ? .ready : .attention, symbol: "checkmark.shield")
                                            }
                                            LazyVStack(alignment: .leading, spacing: 6) {
                                                ForEach(Array(man.artifacts.prefix(manifestArtifactsLimit).enumerated()), id: \.offset) { _, art in
                                                    let artName = art.fileName ?? art.key ?? "artifact"
                                                    TMFlowLayout(spacing: 6) {
                                                        Text(artName).font(.caption.weight(.medium)).lineLimit(1).truncationMode(.middle).help(artName)
                                                        if let bytes = art.sizeBytes { Text("(\(TaskmarketHelpers.formatCount(bytes)) B)").font(.caption2.monospacedDigit()).foregroundStyle(.secondary) }
                                                        if let sha = art.sha256, !sha.isEmpty {
                                                            Text("sha256 \(sha.prefix(16))…").font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled).help(sha)
                                                        } else {
                                                            Text("no sha256").font(.caption2.monospaced()).foregroundStyle(.secondary)
                                                        }
                                                        StatusPill(art.hasSha256 ? "SHA-256 OK" : "Missing", art.hasSha256 ? .ready : .blocked)
                                                    }
                                                }
                                                if man.artifacts.count > manifestArtifactsLimit {
                                                    let rem = man.artifacts.count - manifestArtifactsLimit
                                                    Button("Show \(TaskmarketHelpers.formatCount(min(50, rem))) more artifacts (\(TaskmarketHelpers.formatCount(rem)) remaining)") { manifestArtifactsLimit += 50 }
                                                        .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                                                }
                                            }
                                        }
                                        if let sid = selSid {
                                            TMFlowLayout(spacing: 8) {
                                                Button("Quarantined Inspect & Holdout Grade") { holdoutResultsLimit = 50; Task { await store.inspectSubmissionQuarantined(taskID: store.reviewTaskID, submissionID: sid) } }
                                                    .buttonStyle(.cloakPush).controlSize(.small).disabled(store.isBusy).fixedSize()
                                                let hasCleanRoom = (store.snap?.cleanRooms ?? []).contains(where: { $0.taskId == store.reviewTaskID || $0.cleanRoomId == store.reviewTaskID })
                                                if hasCleanRoom {
                                                    Button("Pick Project Folder…") { store.pickReintegrationProjectFolder() }.buttonStyle(.cloakPush).controlSize(.small).disabled(store.isBusy).fixedSize()
                                                    Button("De-Abstract & Stage Diff") { diffChangesLimit = 50; Task { await store.deabstractReviewedSubmission(taskID: store.reviewTaskID, submissionID: sid) } }
                                                        .buttonStyle(.cloakPush).controlSize(.small).disabled(store.isBusy).fixedSize()
                                                }
                                            }
                                            if let q = store.quarantinedReport, q.submissionId == sid {
                                                VStack(alignment: .leading, spacing: 6) {
                                                    TMFlowLayout(spacing: 6) {
                                                        StatusPill(q.allChecksPassed ? "Public Checks Passed" : "Public Checks Failed", q.allChecksPassed ? .ready : .blocked)
                                                        if let hr = q.holdoutReport {
                                                            StatusPill("Private Holdout: \(TaskmarketHelpers.formatCount(hr.passedCount))/\(TaskmarketHelpers.formatCount(hr.totalCount)) (\(hr.scorePct)%)", hr.passed ? .ready : .blocked, symbol: "lock.shield")
                                                        } else {
                                                            StatusPill("No Private Holdout Bound", .off)
                                                        }
                                                        StatusPill("Injection Safety: \(q.safetyRiskLevel.uppercased())", q.safetyRiskLevel == "low" ? .ready : (q.safetyRiskLevel == "high" ? .blocked : .attention))
                                                    }
                                                    if let hr = q.holdoutReport {
                                                        Text(hr.executionBoundary).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                                        LazyVStack(alignment: .leading, spacing: 4) {
                                                            ForEach(Array(hr.results.prefix(holdoutResultsLimit).enumerated()), id: \.offset) { _, r in
                                                                Text("• [\(r.status.uppercased())] \(r.label): \(r.detail)")
                                                                    .font(.caption2).foregroundStyle(r.status == "passed" ? .green : (r.status == "unsupported" ? .orange : .red))
                                                                    .fixedSize(horizontal: false, vertical: true)
                                                            }
                                                            if hr.results.count > holdoutResultsLimit {
                                                                let rem = hr.results.count - holdoutResultsLimit
                                                                Button("Show \(TaskmarketHelpers.formatCount(min(50, rem))) more checks (\(TaskmarketHelpers.formatCount(rem)) remaining)") { holdoutResultsLimit += 50 }
                                                                    .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                                                            }
                                                        }
                                                    }
                                                    if !q.safetyReasons.isEmpty { Text("Safety alerts: \(q.safetyReasons.joined(separator: "; "))").font(.caption2).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
                                                }.padding(8).background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 6))
                                            }
                                            if let deabs = store.deabstractResult {
                                                VStack(alignment: .leading, spacing: 6) {
                                                    TMFlowLayout(spacing: 6) {
                                                        StatusPill("De-Abstracted: \(TaskmarketHelpers.formatCount(deabs.totalRestored)) \(deabs.totalRestored == 1 ? "term" : "terms") restored", .ready, symbol: "arrow.uturn.backward")
                                                        if let m = deabs.stagedDiffManifest {
                                                            StatusPill("Staged Diff: \(TaskmarketHelpers.formatCount(m.changes.count)) \(m.changes.count == 1 ? "file" : "files") · sha256 \(m.manifestSha256.prefix(10))…", .working)
                                                                .help(m.manifestSha256)
                                                            Button("Apply Staged Diff to Project") { Task { await store.applyCleanRoomReintegration() } }.buttonStyle(.cloakProminent).controlSize(.small).disabled(store.isBusy).fixedSize()
                                                        }
                                                    }
                                                    if let m = deabs.stagedDiffManifest {
                                                        LazyVStack(alignment: .leading, spacing: 6) {
                                                            ForEach(Array(m.changes.prefix(diffChangesLimit).enumerated()), id: \.offset) { _, ch in
                                                                VStack(alignment: .leading, spacing: 2) {
                                                                    Text("\(ch.kind.uppercased()): \(ch.relativePath)").font(.caption2.weight(.semibold)).lineLimit(1).truncationMode(.middle).help(ch.relativePath)
                                                                    Text(ch.previewDiff).font(.caption2.monospaced()).foregroundStyle(.secondary).lineLimit(8)
                                                                }
                                                            }
                                                            if m.changes.count > diffChangesLimit {
                                                                let rem = m.changes.count - diffChangesLimit
                                                                Button("Show \(TaskmarketHelpers.formatCount(min(50, rem))) more files (\(TaskmarketHelpers.formatCount(rem)) remaining)") { diffChangesLimit += 50 }
                                                                    .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                                                            }
                                                        }
                                                    }
                                                    if let applied = store.reintegrationOutcome {
                                                        Text("Applied cleanly (drift verified): \(applied.appliedPaths.joined(separator: ", "))").font(.caption2).foregroundStyle(.green).fixedSize(horizontal: false, vertical: true)
                                                    }
                                                }.padding(8).background(Color.accentColor.opacity(0.06), in: RoundedRectangle(cornerRadius: 6))
                                            }
                                        }
                                        Divider()
                                        TMFlowLayout(spacing: 8) {
                                            labeledInput("Escrow USD", text: $store.reviewEscrowUSD, placeholder: "1.00", width: 92)
                                            labeledInput("Fee USD", text: $store.reviewFeeUSD, placeholder: "0.05", width: 82)
                                            labeledInput("Revision / rejection feedback", text: $store.reviewFeedback, width: 240, maxWidth: 360)
                                        }
                                        TMFlowLayout(spacing: 8) {
                                            let w = sub.workerAddress ?? "", sid = selSid ?? ""
                                            Button("Pay This Worker for This Task") { Task { await store.prepareOp(kind: "acceptSubmission", taskID: TaskmarketHelpers.nonEmpty(store.reviewTaskID), worker: TaskmarketHelpers.nonEmpty(w), submissionID: TaskmarketHelpers.nonEmpty(sid), artifactID: nil, bodyJSON: "{\"worker\":\(TaskmarketHelpers.jsonString(w)),\"submissionId\":\(TaskmarketHelpers.jsonString(sid))}", escrowMicro: TaskmarketHelpers.parseMicro(store.reviewEscrowUSD), feeMicro: TaskmarketHelpers.parseMicro(store.reviewFeeUSD)) } }
                                                .buttonStyle(.cloakProminent).disabled(w.isEmpty || sid.isEmpty || sub.rejected || store.isBusy).fixedSize()
                                            Button("Request Revision") { Task { await store.prepareOp(kind: "requestRevision", taskID: TaskmarketHelpers.nonEmpty(store.reviewTaskID), worker: TaskmarketHelpers.nonEmpty(w), submissionID: TaskmarketHelpers.nonEmpty(sid), artifactID: nil, bodyJSON: "{\"feedback\":\(TaskmarketHelpers.jsonString(store.reviewFeedback))}", escrowMicro: 0, feeMicro: TaskmarketHelpers.parseMicro(store.reviewFeeUSD)) } }
                                                .buttonStyle(.cloakPush).disabled(sid.isEmpty || sub.rejected || store.isBusy).fixedSize()
                                            Button("Reject Delivery (Claim)") { Task { await store.prepareOp(kind: "rejectDelivery", taskID: TaskmarketHelpers.nonEmpty(store.reviewTaskID), worker: TaskmarketHelpers.nonEmpty(w), submissionID: TaskmarketHelpers.nonEmpty(sid), artifactID: nil, bodyJSON: "{\"reason\":\(TaskmarketHelpers.jsonString(store.reviewFeedback))}", escrowMicro: 0, feeMicro: TaskmarketHelpers.parseMicro(store.reviewFeeUSD)) } }
                                                .buttonStyle(.cloakPush).tint(.red).disabled(sid.isEmpty || sub.rejected || store.isBusy).fixedSize()
                                            Button("Reject Entry (Bounty)") { Task { await store.prepareOp(kind: "rejectSubmission", taskID: TaskmarketHelpers.nonEmpty(store.reviewTaskID), worker: TaskmarketHelpers.nonEmpty(w), submissionID: TaskmarketHelpers.nonEmpty(sid), artifactID: nil, bodyJSON: "{\"worker\":\(TaskmarketHelpers.jsonString(w)),\"reason\":\(TaskmarketHelpers.jsonString(store.reviewFeedback))}", escrowMicro: 0, feeMicro: TaskmarketHelpers.parseMicro(store.reviewFeeUSD)) } }
                                                .buttonStyle(.cloakPush).tint(.red).disabled(w.isEmpty || sub.rejected || store.isBusy).fixedSize()
                                        }
                                    }.frame(maxWidth: .infinity, alignment: .leading).padding(4)
                                }
                            }
                        }
                    }
                }
            }.padding(18).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        } footer: {
            if store.isBusy { ProgressView().controlSize(.small) }
            Spacer(minLength: 0)
            Button("Close") { store.activeSheet = nil }.keyboardShortcut(.cancelAction).disabled(store.isBusy).fixedSize()
        }
        .modalEditingGuard(store.isBusy || hasFeedback)
        .onChange(of: store.isBusy) { old, new in if old && !new { hasLoadedSubmissions = true } }
        .onChange(of: store.reviewTaskID) { _, _ in hasLoadedSubmissions = false }
        .onDisappear { hasLoadedSubmissions = false }
        .accessibilityElement(children: .contain).accessibilityIdentifier("cloak.taskmarket.reviewSubmissions")
    }
    private var legalConsentSheet: some View {
        @Bindable var store = store
        let isDraft = (store.combinedLegalDoc?.isDraftNotRequired == true) || (store.legalStatus?.isDraftNotRequired == true), accepted = store.legalAccepted
        let signReason: String? = store.isBusy ? "Signing legal terms…"
            : (!store.vaultWalletSealed ? "Create or seal a Taskmarket wallet first."
            : (!store.legalHumanConfirmed ? "Check the agreement box above first." : nil))
        return ActionSheetChrome(title: "Taskmarket Legal Terms", subtitle: "Combined Terms of Service, Privacy Policy, Risk Disclosure & Acceptable Use Policy", symbol: "doc.text.fill", width: 640, minHeight: 420, height: 600, onDismissRequest: { if !store.isBusy { store.activeSheet = nil } }) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    sheetErrorBanner
                    CombinedLegalTosView(store: store, showAcceptControls: !accepted)
                }.padding(20).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            Button("Close") { store.activeSheet = nil }.keyboardShortcut(.cancelAction).disabled(store.isBusy).fixedSize()
            if store.isBusy { ProgressView().controlSize(.small) }
            Spacer(minLength: 0)
            if !accepted && !isDraft && store.legalStatus?.isAcceptanceAvailable == true {
                Button("Sign & Accept Terms") { Task { await store.acceptLegalBundle() } }
                    .buttonStyle(.cloakProminent).disabled(signReason != nil).tip(signReason ?? "Sign and accept Taskmarket legal terms.").fixedSize()
            }
        }
        .modalEditingGuard(store.isBusy)
    }
    private func recoveryCodeSheet(_ info: TMRecoveryCodeInfo) -> some View {
        @Bindable var store = store
        let cleanAddr = info.address.trimmingCharacters(in: .whitespacesAndNewlines)
        let addrNote = cleanAddr.isEmpty
            ? "Taskmarket displays this recovery code ONLY ONCE for chain \(info.chainID)."
            : "Taskmarket displays this recovery code ONLY ONCE. Chain \(info.chainID) withdrawal address is now set to \(cleanAddr)."
        let copyBtn = Button(recoveryCopied ? "Copied (60s clear)" : "Copy (60s clear)") {
            ConcealedClipboard.copy(info.code, clearAfter: 60); recoveryCopied = true
            Task { try? await Task.sleep(for: .seconds(2)); recoveryCopied = false }
        }.buttonStyle(.cloakPush).controlSize(.small).fixedSize()
        let codeText = Text(info.code).font(.title3.monospaced().weight(.bold)).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
        return ActionSheetChrome(title: "Save One-Time Account Recovery Code", symbol: "key.fill", symbolTint: .orange, width: 580, minHeight: 280, height: 340, onDismissRequest: { if store.recoverySavedAcknowledged { store.activeSheet = nil } }) {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    Text(addrNote).font(.callout).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    ViewThatFits(in: .horizontal) {
                        HStack(alignment: .top, spacing: 10) { codeText; Spacer(minLength: 8); copyBtn }
                        VStack(alignment: .leading, spacing: 8) { codeText; copyBtn }
                    }.padding(12).frame(maxWidth: .infinity, alignment: .leading).background(Color.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 8))
                    Toggle(isOn: $store.recoverySavedAcknowledged) {
                        Text("I have safely stored this one-time recovery code offline.").fixedSize(horizontal: false, vertical: true)
                    }.toggleStyle(.checkbox)
                }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            Spacer(minLength: 0)
            Button("Done") { store.activeSheet = nil }.buttonStyle(.cloakProminent).disabled(!store.recoverySavedAcknowledged)
                .tip(store.recoverySavedAcknowledged ? "Close" : "Confirm you saved the recovery code offline first.").fixedSize()
        }
        .modalEditingGuard(!store.recoverySavedAcknowledged)
    }
    private var withdrawSheet: some View {
        @Bindable var store = store
        let net = TaskmarketNetwork(rawValue: store.activeChainID) ?? .base, amt = TaskmarketHelpers.parseMicro(store.withdrawAmountUSD)
        let wdReason: String? = store.isBusy ? "Preparing withdrawal…"
            : (!store.vaultWalletSealed ? "Create or seal a Taskmarket wallet first."
            : (store.activePin == nil ? "Pin a withdrawal address for \(net.badgeLabel) in Wallet & Settings first."
            : (amt == 0 ? "Enter an amount greater than $0." : nil)))
        return ActionSheetChrome(title: "Withdraw to Pinned Address", symbol: "arrow.up.right.circle.fill", width: 480, minHeight: 240, height: 320, onDismissRequest: { if !store.isBusy { store.activeSheet = nil } }) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    sheetErrorBanner
                    Text("Chain: \(net.displayLabel). Cloak re-verifies your server withdrawal address against your local pin before signing.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    if let pin = store.activePin {
                        CopyableAddressRow("Pinned Destination", value: pin.pinnedAddress, wrap: true)
                    } else {
                        InlineNoticeBanner("Pin a withdrawal address for \(net.badgeLabel) in Wallet & Settings before withdrawing.", tone: .attention)
                    }
                    LabeledContent("Amount (\(net.stableSymbol))") {
                        TextField("Withdrawal amount", text: $store.withdrawAmountUSD, prompt: Text("1.00"))
                            .labelsHidden().textFieldStyle(.roundedBorder).monospacedDigit()
                            .frame(minWidth: 96, idealWidth: 120, maxWidth: 140)
                    }
                }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            Button("Cancel") { store.activeSheet = nil }.keyboardShortcut(.cancelAction).disabled(store.isBusy).fixedSize()
            if store.isBusy { ProgressView().controlSize(.small) }
            Spacer(minLength: 0)
            Button("Prepare Withdrawal…") {
                Task { await store.prepareOp(kind: "withdraw", taskID: nil, worker: nil, artifactID: nil, bodyJSON: "{\"amount\":\"\(amt)\"}", escrowMicro: amt, feeMicro: 0) }
            }.buttonStyle(.cloakProminent).disabled(wdReason != nil).tip(wdReason ?? "Prepare withdrawal to pinned address.").fixedSize()
        }
        .modalEditingGuard(store.isBusy)
    }
    private func approvalSheet(_ op: TMOp) -> some View {
        let linkedArt = op.artifactId.flatMap { aid in store.snap?.artifacts.first(where: { $0.artifactId == aid }) }, blockedByLeak = (linkedArt?.leakScan.secretCount ?? 0) > 0, blockedByChecks = linkedArt.map { !$0.checkReport.passed } ?? false, needsBio = (store.snap?.config.requireBiometricOnFinancialOps ?? true) && TaskmarketHelpers.isFinancial(op.kind)
        let hasOverlap = !(linkedArt?.leakScan.corpusOverlapHits ?? []).isEmpty, needsOverlapAck = hasOverlap && overlapConfirmedOpID != op.opId
        let budget = op.taskId.flatMap { store.snap?.taskBudgets?[$0] }
        let busyOrReviewing = store.isBusy || store.advisoryReviewLoading
        return ActionSheetChrome(title: "Approve Taskmarket Action", symbol: "checkmark.shield.fill", width: 620, minHeight: 360, height: 500, onDismissRequest: { if !busyOrReviewing { store.activeSheet = nil } }) {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    sheetErrorBanner
                    Text(op.exactEffect).font(.headline).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    Divider()
                    if op.kind == "createTask" {
                        VStack(alignment: .leading, spacing: 4) {
                            Label("PUBLIC TASK — Visible to anyone on Taskmarket", systemImage: "globe").font(.callout.weight(.semibold)).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                            Text("Review the description below before signing. Cloak checks for secrets, PII, private words, and verbatim overlap with private docs, but cannot automatically judge high-level trade secrets or strategy.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            if let desc = op.createTaskDescriptionPreview {
                                Text(desc).font(.caption).fixedSize(horizontal: false, vertical: true).textSelection(.enabled).padding(6).frame(maxWidth: .infinity, alignment: .leading).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6))
                            }
                        }.padding(8).frame(maxWidth: .infinity, alignment: .leading).background(Color.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 8))
                    }
                    LabeledContent("Summary") { Text(op.approvalSummary).fixedSize(horizontal: false, vertical: true).multilineTextAlignment(.trailing) }
                    if let by = op.proposedBy, !by.isEmpty { LabeledContent("Proposed By Agent") { Text(by).fixedSize(horizontal: false, vertical: true) } }
                    if let scope = op.acceptanceScope, !scope.isEmpty {
                        LabeledContent("Acceptance Scope") {
                            Text(scope == "workerTask" ? "Worker + task payment (submission ID recorded as evidence)" : scope).fixedSize(horizontal: false, vertical: true).multilineTextAlignment(.trailing)
                        }
                    }
                    if let tid = op.taskId, !tid.isEmpty {
                        LabeledContent("Task ID") { Text(tid).font(.caption.monospaced()).lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(tid) }
                    }
                    if let w = op.workerAddress, !w.isEmpty { CopyableAddressRow("Worker", value: w, wrap: true) }
                    if let sid = op.submissionId, !sid.isEmpty {
                        LabeledContent("Reviewed Submission ID") { Text(sid).font(.caption.monospaced()).lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(sid) }
                    }
                    LabeledContent("Escrow / Fee / Max") {
                        Text("\(TaskmarketHelpers.formatMicro(op.escrowMicroUsd)) · \(TaskmarketHelpers.formatMicro(op.feeCeilingMicroUsd)) · \(TaskmarketHelpers.formatMicro(op.approvedMaxMicroUsd))")
                            .monospacedDigit().fixedSize(horizontal: false, vertical: true)
                    }
                    if op.kind == "submitWork", let b = budget, (b.rewardMicroUsd > 0 || b.spentCloudMicroUsd > 0) {
                        let projNet = Int64(b.rewardMicroUsd) - Int64(b.spentCloudMicroUsd) - Int64(op.feeCeilingMicroUsd)
                        LabeledContent("Margin Summary") {
                            Text("Reward \(TaskmarketHelpers.formatMicro(b.rewardMicroUsd)) − Cloud \(TaskmarketHelpers.formatMicro(b.spentCloudMicroUsd)) − Fee \(TaskmarketHelpers.formatMicro(op.feeCeilingMicroUsd)) = \(TaskmarketHelpers.formatSignedMicro(projNet))")
                                .font(.caption.monospacedDigit()).fixedSize(horizontal: false, vertical: true).multilineTextAlignment(.trailing)
                        }
                    }
                    if let exp = op.approvalExpiresAt, !exp.isEmpty {
                        LabeledContent("Approval Expires") { Text(TaskmarketHelpers.formatIsoShort(exp)).font(.caption.monospacedDigit()) }
                    }
                    if op.errorClass != nil || (op.financialCertainty != nil && op.financialCertainty != "noneSent") {
                        TMFlowLayout(spacing: 6) {
                            if let cert = op.financialCertainty, cert != "noneSent" { StatusPill("Certainty: \(cert)", cert == "confirmed" || cert == "refunded" ? .ready : .attention) }
                            if let ec = op.errorClass { StatusPill(ec, .blocked) }
                        }
                    }
                    if !store.vaultWalletSealed { Label("Create a dedicated vault wallet before executing.", systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
                    if needsBio { Label("Touch ID or macOS password authentication will be requested before approving.", systemImage: "touchid").font(.caption).foregroundStyle(.blue).fixedSize(horizontal: false, vertical: true) }
                    if let art = linkedArt {
                        CopyableAddressRow("Frozen SHA-256", value: art.frozenSha256, wrap: true)
                        TMFlowLayout(spacing: 6) {
                            StatusPill(art.checkReport.passed ? "Checks Passed" : "Checks Failed", art.checkReport.passed ? .ready : .blocked)
                            leakBadge(art.leakScan)
                            if let ms = art.metadataScrubbed, ms.scrubbed {
                                let fields = ms.removedFields.joined(separator: ", ")
                                let title = ms.removedFields.isEmpty ? "Metadata Scrubbed" : "Metadata Scrubbed (\(TaskmarketHelpers.formatCount(ms.removedFields.count)))"
                                StatusPill(title, .ready).help(fields.isEmpty ? "Metadata scrubbed" : "Removed fields: \(fields)")
                            } else if let w = art.metadataScrubbed?.warning, !w.isEmpty {
                                StatusPill("Metadata Warning", .attention).help(w)
                            }
                        }
                        if let ms = art.metadataScrubbed, !ms.scrubbed, let w = ms.warning, !w.isEmpty {
                            Label(w, systemImage: "exclamationmark.triangle").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                        }
                        if blockedByLeak { Label("Blocked by Private Data Mask: \(art.leakScan.findings.joined(separator: ", "))", systemImage: "xmark.octagon.fill").font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
                        else if art.leakScan.isBinaryUnscanned { Label("Binary artifact was NOT text-scanned — inspect manually before approving.", systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
                        if let terms = art.leakScan.privateTermHits, !terms.isEmpty { Label("Private words matched: \(terms.joined(separator: ", "))", systemImage: "eye.trianglebadge.exclamationmark").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
                        if let hits = art.leakScan.corpusOverlapHits, !hits.isEmpty {
                            let overlapDesc = hits.map { "\($0.sourceLabel) (\(TaskmarketHelpers.formatCount($0.matchedWords)) \($0.matchedWords == 1 ? "word" : "words"))" }.joined(separator: ", ")
                            Label("Verbatim overlap with private docs: \(overlapDesc)", systemImage: "doc.text.magnifyingglass").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                            Toggle(isOn: Binding(get: { overlapConfirmedOpID == op.opId }, set: { overlapConfirmedOpID = $0 ? op.opId : nil })) {
                                Text("I reviewed the private-doc overlap above and confirm this deliverable is safe to publish.").font(.caption).fixedSize(horizontal: false, vertical: true)
                            }.toggleStyle(.checkbox)
                        }
                        if let disc = art.leakScan.advisoryDisclaimer, !disc.isEmpty { Text(disc).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                    }
                    if op.kind == "createTask" || linkedArt != nil {
                        TMFlowLayout(spacing: 8) {
                            Button(store.advisoryReviewLoading ? "Running Local Review…" : "Run Local Disclosure Review ($0)") {
                                advisoryConcernsLimit = 50
                                Task { await store.runAdvisoryDisclosureReview(for: op, linkedArtifact: linkedArt) }
                            }.buttonStyle(.cloakPush).controlSize(.small).disabled(busyOrReviewing).fixedSize()
                            Text("Loopback local model only · never cloud").font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        if store.advisoryReviewOpID == op.opId, let rev = store.advisoryReview {
                            VStack(alignment: .leading, spacing: 4) {
                                Label(rev.flagged ? "Advisory Local Reviewer Flagged Concerns (\(rev.modelId))" : "Advisory Local Reviewer Spotted No Rule Violations (\(rev.modelId))", systemImage: rev.flagged ? "exclamationmark.bubble.fill" : "checkmark.bubble.fill")
                                    .font(.caption.weight(.semibold)).foregroundStyle(rev.flagged ? .orange : .green).fixedSize(horizontal: false, vertical: true)
                                Text(rev.summary).font(.caption).fixedSize(horizontal: false, vertical: true)
                                if !rev.concerns.isEmpty {
                                    LazyVStack(alignment: .leading, spacing: 3) {
                                        ForEach(Array(rev.concerns.prefix(advisoryConcernsLimit).enumerated()), id: \.offset) { _, c in
                                            Text("• \(c)").font(.caption2).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                                        }
                                        if rev.concerns.count > advisoryConcernsLimit {
                                            let rem = rev.concerns.count - advisoryConcernsLimit
                                            Button("Show \(TaskmarketHelpers.formatCount(min(50, rem))) more concerns (\(TaskmarketHelpers.formatCount(rem)) remaining)") { advisoryConcernsLimit += 50 }
                                                .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                                        }
                                    }
                                }
                                Text(rev.advisoryDisclaimer).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            }.padding(8).frame(maxWidth: .infinity, alignment: .leading).background((rev.flagged ? Color.orange : Color.green).opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
                        }
                    }
                }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            let cancelBtn = Button("Cancel") { store.activeSheet = nil }.buttonStyle(.cloakPush).keyboardShortcut(.cancelAction).disabled(busyOrReviewing).fixedSize()
            let approveOnlyBtn = Button("Approve Only") { Task { _ = await store.approveOp(op, executeAfter: false) } }
                .buttonStyle(.cloakPush).disabled(blockedByLeak || blockedByChecks || needsOverlapAck || op.phase != "prepared" || store.isBusy).fixedSize().accessibilityIdentifier("cloak.taskmarket.approval.approveOnly")
            let approveExecBtn = Button("Approve & Execute") { Task { _ = await store.approveOp(op, executeAfter: true) } }
                .buttonStyle(.cloakProminent).disabled(blockedByLeak || blockedByChecks || needsOverlapAck || !store.vaultWalletSealed || op.phase != "prepared" || store.isBusy).fixedSize().accessibilityIdentifier("cloak.taskmarket.approval.approveExecute")
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    cancelBtn
                    if busyOrReviewing { ProgressView().controlSize(.small) }
                    Spacer(minLength: 4)
                    approveOnlyBtn
                    approveExecBtn
                }
                TMFlowLayout(spacing: 8) {
                    cancelBtn
                    if busyOrReviewing { ProgressView().controlSize(.small) }
                    approveOnlyBtn
                    approveExecBtn
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .modalEditingGuard(busyOrReviewing)
        .onAppear { advisoryConcernsLimit = 50 }
    }
    // MARK: - Badge Helpers
    private func workInAgentMenu(taskID: String, rawJSON: String?) -> some View {
        Menu("Work in Agent…") {
            Button("Cloak Isolated Chat (Built-in)") { Task { await store.workInIsolatedChat(taskID: taskID, rawJSON: rawJSON) } }
            if !store.allDetectedTools.isEmpty {
                Divider()
                ForEach(store.allDetectedTools) { tool in
                    Button(tool.name) { Task { await store.launchTaskInAgent(tool, taskID: taskID, rawJSON: rawJSON) } }
                }
            }
            Divider()
            Button("Manage Connected Apps…") { AppDelegate.current?.showSettings(on: .connectedApps) }
        }.controlSize(.small).fixedSize()
    }
    private func leakBadge(_ scan: TMLeakScan) -> some View {
        if scan.secretCount > 0 { return StatusPill("Blocked: \(TaskmarketHelpers.formatCount(scan.secretCount)) \(scan.secretCount == 1 ? "secret" : "secrets")", .blocked, symbol: "exclamationmark.shield.fill") }
        if scan.isBinaryUnscanned { return StatusPill("Binary (Unscanned)", .attention, symbol: "doc.questionmark") }
        if scan.piiCount > 0 { return StatusPill("PII Warning (\(TaskmarketHelpers.formatCount(scan.piiCount)))", .attention, symbol: "eye.trianglebadge.exclamationmark") }
        return StatusPill("Leak Scan Clean", .ready, symbol: "checkmark.shield.fill")
    }
    private func phaseTone(_ p: String) -> Tone {
        switch p { case "completed": .ready; case "reconciling", "dispatched", "paymentSigned", "challengeRequested": .attention; case "failed": .blocked; case "cancelled": .off; default: .working }
    }
    private func trackTone(_ t: String) -> Tone {
        switch t { case "confirmed": .ready; case "pending", "uncertain": .attention; case "failed": .blocked; default: .off }
    }
}
struct TMFlowLayout: SwiftUI.Layout {
    var spacing: CGFloat = 6, lineSpacing: CGFloat? = nil
    private var rowGap: CGFloat { lineSpacing ?? spacing }
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxW = proposal.width ?? .infinity, child = maxW.isFinite ? ProposedViewSize(width: maxW, height: nil) : .unspecified
        var x: CGFloat = 0, y: CGFloat = 0, rowH: CGFloat = 0, usedW: CGFloat = 0
        for s in subviews {
            let sz = s.sizeThatFits(child), w = min(sz.width, maxW)
            if x > 0 && x + w > maxW { y += rowH + rowGap; x = 0; rowH = 0 }
            usedW = max(usedW, x + w); x += w + spacing; rowH = max(rowH, sz.height)
        }
        return CGSize(width: min(usedW, maxW), height: y + rowH)
    }
    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let maxW = bounds.width, child = ProposedViewSize(width: maxW, height: nil)
        var rows: [[(LayoutSubview, CGSize)]] = [], cur: [(LayoutSubview, CGSize)] = [], x: CGFloat = 0
        for s in subviews {
            let sz = s.sizeThatFits(child), w = min(sz.width, maxW)
            if !cur.isEmpty && x + w > maxW { rows.append(cur); cur = []; x = 0 }
            cur.append((s, CGSize(width: w, height: sz.height))); x += w + spacing
        }
        if !cur.isEmpty { rows.append(cur) }
        var y = bounds.minY
        for row in rows {
            let rowH = row.map(\.1.height).max() ?? 0; var rx = bounds.minX
            for (s, sz) in row { s.place(at: CGPoint(x: rx, y: y + (rowH - sz.height) / 2), proposal: ProposedViewSize(width: sz.width, height: sz.height)); rx += sz.width + spacing }
            y += rowH + rowGap
        }
    }
}
