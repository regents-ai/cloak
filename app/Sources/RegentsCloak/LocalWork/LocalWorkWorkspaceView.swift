import AppKit
import CloakAntseed
import CloakChat
import CloakControl
#if DARKBLOOM
import CloakDarkbloom
#endif
import CloakDoor
import CloakFFI
import CloakSupervisor
import SwiftUI
/// Top-level Work sphere: collapsible enabled-integrations sidebar + Catalog Gallery overview.
struct LocalWorkWorkspaceView: View {
    let settings: AppSettings, supervisor: Supervisor, door: Door; @Bindable var selection: MainWindowSelection
    @State private var visa = VisaWorkspace()
    @State private var imd = IMDStore()
    @State private var poidh: PoidhStore
    @State private var yukon = YukonStore()
    @State private var antseedNavByProject: [UUID?: AntseedView.Navigation] = [:]
    @State private var taskmarket: TaskmarketStore
    @State private var sidebarOpen = true
    @State private var confirmExternalURL: URL?
    @ScaledMetric(relativeTo: .body) private var sidebarWidth: CGFloat = 196
    let antseed: @MainActor () -> AntseedMode
    let openNotebook: @MainActor (String) -> Void
    #if DARKBLOOM
    let darkbloom: @MainActor () -> DarkbloomMode
    init(
        settings: AppSettings,
        supervisor: Supervisor,
        door: Door,
        selection: MainWindowSelection,
        antseed: @escaping @MainActor () -> AntseedMode,
        darkbloom: @escaping @MainActor () -> DarkbloomMode,
        openNotebook: @escaping @MainActor (String) -> Void = { _ in }
    ) {
        self.settings = settings
        self.supervisor = supervisor
        self.door = door
        self.selection = selection
        self.antseed = antseed
        self.darkbloom = darkbloom
        self.openNotebook = openNotebook
        _poidh = State(initialValue: PoidhStore(saves: selection.poidhSaves))
        _taskmarket = State(
            initialValue: AppDelegate.current?.taskmarketStore
                ?? TaskmarketStore(settings: settings, supervisor: supervisor)
        )
    }
    #else
    init(
        settings: AppSettings,
        supervisor: Supervisor,
        door: Door,
        selection: MainWindowSelection,
        antseed: @escaping @MainActor () -> AntseedMode,
        openNotebook: @escaping @MainActor (String) -> Void = { _ in }
    ) {
        self.settings = settings
        self.supervisor = supervisor
        self.door = door
        self.selection = selection
        self.antseed = antseed
        self.openNotebook = openNotebook
        _poidh = State(initialValue: PoidhStore(saves: selection.poidhSaves))
        _taskmarket = State(
            initialValue: AppDelegate.current?.taskmarketStore
                ?? TaskmarketStore(settings: settings, supervisor: supervisor)
        )
    }
    #endif

    private var activeAntseed: AntseedMode? { AppDelegate.current?.madeAntseedMode }
    private var antseedRunning: Bool {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if let ov = BreakUIStore.shared.workShellOverride { return ov.antseedRunning }
        #endif
        guard let seed = activeAntseed else { return false }
        return seed.servingActive || seed.colony.active
    }
    private var activeMalibu: MalibuStore? { AppDelegate.current?.madeMalibuStore }
    private var malibuRunning: Bool {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if let ov = BreakUIStore.shared.workShellOverride { return ov.malibuRunning }
        #endif
        return activeMalibu?.hostDaemonRunning == true
    }
    #if DARKBLOOM
    private var activeDarkbloom: DarkbloomMode? { AppDelegate.current?.madeDarkbloomMode }
    private var darkbloomRunning: Bool {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if let ov = BreakUIStore.shared.workShellOverride { return ov.darkbloomRunning }
        #endif
        guard let db = activeDarkbloom else { return false }
        return db.state == .serving || db.state == .loading || db.state == .connecting
    }
    #else
    private var darkbloomRunning: Bool { false }
    #endif

    var body: some View {
        let isVisible = selection.sphere == .localWork
        let stopAntseed: (() -> Void)? = antseedRunning ? {
            if let seed = activeAntseed { Task { await seed.stopServing() } }
        } : nil
        #if DARKBLOOM
        let stopDarkbloom: (() -> Void)? = darkbloomRunning ? { activeDarkbloom?.stop() } : nil
        #else
        let stopDarkbloom: (() -> Void)? = nil
        #endif

        GeometryReader { geo in
            let canShowSidebar = geo.size.width >= 900, showSidebar = sidebarOpen && canShowSidebar
            HStack(spacing: 0) {
                if showSidebar {
                    LocalWorkSidebar(
                        settings: settings,
                        selection: $selection.localWorkTab,
                        darkbloomRunning: darkbloomRunning,
                        antseedRunning: antseedRunning,
                        malibuRunning: malibuRunning,
                        onOpenFirstPending: { openFirstPendingProposal(for: $0) }
                    )
                    .frame(width: min(sidebarWidth, 280))
                    .background(.bar)
                    Divider()
                }
                VStack(spacing: 0) {
                    LocalWorkHeaderBar(
                        selection: $selection.localWorkTab,
                        sidebarOpen: $sidebarOpen,
                        canToggleSidebar: canShowSidebar,
                        showCompactPicker: !showSidebar,
                        stopDarkbloom: stopDarkbloom,
                        stopAntseed: stopAntseed
                    )
                    workContent(isVisible: isVisible)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
        }
        .onChange(of: selection.localWorkTab) { _, next in
            #if DARKBLOOM
            if selection.sphere == .localWork {
                if next == .darkbloom { darkbloom().open() } else { activeDarkbloom?.close() }
            }
            #endif
        }
        .onChange(of: selection.sphere == .localWork) { _, visible in
            if visible { activeAntseed?.reapIfNeeded() }
        }
        .onChange(of: settings.projectProfiles.map(\.id)) { _, ids in
            let keep = Set(ids)
            antseedNavByProject = antseedNavByProject.filter { $0.key == nil || keep.contains($0.key!) }
        }
        .cloakExternalBrowserSheet($confirmExternalURL)
    }

    @ViewBuilder
    private func workContent(isVisible: Bool) -> some View {
        switch selection.localWorkTab {
        case .overview:
            WorkCatalogGalleryView(
                settings: settings,
                darkbloomRunning: darkbloomRunning,
                antseedRunning: antseedRunning,
                malibuRunning: malibuRunning,
                onOpen: { selection.localWorkTab = $0 },
                onExternalURL: { confirmExternalURL = $0 }
            )
        case .malibu:
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            let resolvedMalibu = BreakUIStore.shared.malibuStore ?? AppDelegate.current?.malibuStore
            #else
            let resolvedMalibu = AppDelegate.current?.malibuStore
            #endif
            if let store = resolvedMalibu {
                MalibuWorkspaceView(
                    settings: settings,
                    store: store,
                    isVisible: isVisible,
                    onExternalURL: { confirmExternalURL = $0 },
                    onOpenCloudSettings: {
                        AppDelegate.current?.settingsSelection.cloudProvider = .malibu
                        AppDelegate.current?.showMain(
                            sphere: .cloudAndCredits,
                            returnTo: .init(sphere: .localWork, localWorkTabRaw: LocalWorkTab.malibu.rawValue, label: "Malibu")
                        )
                    }
                )
            }
        case .antseed:
            let navBinding = Binding(
                get: { antseedNavByProject[settings.activeProjectProfileID] ?? AntseedView.Navigation() },
                set: { antseedNavByProject[settings.activeProjectProfileID] = $0 }
            )
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            let shownSeed = BreakUIStore.shared.antseedMode ?? antseed()
            AntseedView(mode: shownSeed, settings: settings, isVisible: isVisible, navigation: navBinding)
            #else
            AntseedView(mode: antseed(), settings: settings, isVisible: isVisible, navigation: navBinding)
            #endif
        case .darkbloom:
            #if DARKBLOOM
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            DarkbloomView(mode: BreakUIStore.shared.darkbloomMode ?? darkbloom(), settings: settings, embedded: true, isVisible: isVisible)
            #else
            DarkbloomView(mode: darkbloom(), settings: settings, embedded: true, isVisible: isVisible)
            #endif
            #else
            ContentUnavailableView("Darkbloom Unavailable", systemImage: "bolt.slash", description: Text("This build does not include the Darkbloom Earn runtime."))
            #endif
        case .taskmarket:
            TaskmarketWorkbenchView(
                settings: settings,
                supervisor: supervisor,
                store: taskmarket,
                isVisible: isVisible,
                onExternalURL: { confirmExternalURL = $0 },
                openVisa: { task in
                    visa.show(task, project: settings.activeProjectProfileID)
                    selection.localWorkTab = .visa
                }
            )
        case .visa:
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            if BreakUIStore.shared.isActive {
                VisaBreakPreview(settings: settings, mode: BreakUIStore.shared.mode)
                    .id(BreakUIStore.shared.mode)
                    .id(settings.activeProjectProfileID)
            } else {
                visaTab(isVisible: isVisible)
            }
            #else
            visaTab(isVisible: isVisible)
            #endif
        case .poidh:
            let liveSettings = settings
            let liveSupervisor = supervisor
            let liveSelection = selection
            let readLivePoidhContext: @MainActor () -> PoidhLiveAuthContext = {
                let liveVisible = liveSelection.sphere == .localWork && liveSelection.localWorkTab == .poidh
                let liveRoute = IMDConnection.route(
                    visible: liveVisible,
                    offline: liveSettings.offlineSessionEnforced,
                    allowed: liveSettings.effectiveSecurityProfile.allowsCloudIntegrations,
                    requireTor: liveSettings.tokenTor,
                    socket: liveSupervisor.torSocket,
                    service: "POIDH"
                )
                let liveProject = liveSettings.activeProjectProfile
                let liveTerms = ProjectProfileResolver
                    .mergedPrivateTermsRaw(active: liveProject, globalTermsRaw: liveSettings.doorPrivateTerms)
                    .split { $0 == "," || $0 == "\n" || $0 == "\r" || $0 == ";" }
                    .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                    .filter { $0.count >= 2 }
                let livePolicy = PoidhPolicyContext(
                    dataDir: Launch.layout.support.path,
                    securityProfile: liveSettings.effectiveSecurityProfile,
                    offlineSessionEnforced: liveSettings.offlineSessionEnforced,
                    preferTor: liveSettings.tokenTor,
                    torSocksProxy: liveSupervisor.torSocket,
                    privateTerms: liveTerms,
                    approvedFolders: ProjectProfileResolver.effectiveApprovedFolders(active: liveProject, globalFolders: liveSettings.localApprovedFolders),
                    useMemory: liveSettings.localUseMemory,
                    syncHermesMemory: liveSettings.localSyncHermesMemory,
                    projectName: liveProject?.name,
                    projectNotes: liveProject?.localNotes
                )
                return PoidhLiveAuthContext(connection: liveRoute, policy: livePolicy)
            }
            let initialPoidhContext = readLivePoidhContext()
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            let resolvedPoidh = BreakUIStore.shared.poidhStore ?? poidh
            #else
            let resolvedPoidh = poidh
            #endif
            PoidhWorkspaceView(
                store: resolvedPoidh,
                projectID: settings.activeProjectProfileID,
                connection: initialPoidhContext.connection,
                policy: initialPoidhContext.policy,
                readLiveContext: readLivePoidhContext,
                chatAvailable: chatAvailable,
                onExternalURL: { confirmExternalURL = $0 },
                onOpenPrivateFunds: {
                    AppDelegate.current?.showShieldedWallet(rail: .privacyPools)
                }
            ) { id, brief, attachmentURL in
                let label = "POIDH \(id.label)"
                if let brief, selection.sphere == .localWork {
                    let attachments = attachmentURL.map { [$0] } ?? []
                    AppDelegate.current?.openLocalChatWithDraft(brief, attachments: attachments)
                    selection.returnLink = .init(sphere: .localWork, localWorkTabRaw: LocalWorkTab.poidh.rawValue, label: label)
                } else {
                    selection.openChat(returnTo: .init(sphere: .localWork, localWorkTabRaw: LocalWorkTab.poidh.rawValue, label: label))
                }
            }
        case .imd:
            let route = IMDConnection.route(visible: isVisible, offline: settings.offlineSessionEnforced,
                allowed: settings.effectiveSecurityProfile.allowsCloudIntegrations, requireTor: settings.tokenTor, socket: supervisor.torSocket)
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            let resolvedIMD = BreakUIStore.shared.imdStore ?? imd
            #else
            let resolvedIMD = imd
            #endif
            IMDWorkspaceView(
                store: resolvedIMD,
                settings: settings,
                supervisor: supervisor,
                connection: route,
                chatAvailable: chatAvailable,
                onExternalURL: { confirmExternalURL = $0 }
            ) { draft in
                openDraft(draft, from: LocalWorkTab.imd.rawValue, tab: .imd)
            }
        case .arkhai:
            ArkhaiView(
                settings: settings,
                chatAvailable: chatAvailable,
                isVisible: isVisible,
                supervisor: supervisor,
                door: door,
                darkbloomRunning: darkbloomRunning,
                antseedRunning: antseedRunning,
                onExternalURL: { confirmExternalURL = $0 },
                onNavigateSphere: { selection.navigate(to: $0, returnTo: .init(sphere: .localWork, localWorkTabRaw: LocalWorkTab.arkhai.rawValue, label: LocalWorkTab.arkhai.rawValue)) },
                onOpenWorkTab: { selection.localWorkTab = $0 }
            ) { brief, onFailure in
                openDraft(brief, from: LocalWorkTab.arkhai.rawValue, tab: .arkhai, onFailure: onFailure)
            }
        case .bio:
            BioWorkspaceView(
                settings: settings,
                supervisor: supervisor,
                isVisible: isVisible,
                openNotebook: openNotebook,
                openDraft: chatAvailable ? { brief in openDraft(brief, from: LocalWorkTab.bio.rawValue, tab: .bio) } : nil,
                onExternalURL: { confirmExternalURL = $0 }
            )
        case .yukon:
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            let resolvedYukon = BreakUIStore.shared.yukonStore ?? yukon
            #else
            let resolvedYukon = yukon
            #endif
            YukonView(
                store: resolvedYukon,
                settings: settings,
                supervisor: supervisor,
                door: door,
                visible: isVisible,
                chatAvailable: chatAvailable,
                openDraft: { brief in openDraft(brief, from: LocalWorkTab.yukon.rawValue, tab: .yukon) },
                onExternalURL: { confirmExternalURL = $0 }
            )
        case .pearl:
            PearlWorkspaceView(settings: settings, supervisor: supervisor, isVisible: isVisible)
        case .gray:
            GrayPane(
                mode: .work,
                settings: settings,
                supervisor: supervisor,
                isVisible: isVisible,
                onOpenCloudSettings: {
                    AppDelegate.current?.settingsSelection.cloudProvider = .gray
                    AppDelegate.current?.showMain(
                        sphere: .cloudAndCredits,
                        returnTo: .init(
                            sphere: .localWork,
                            localWorkTabRaw: LocalWorkTab.gray.rawValue,
                            label: "Gray.ai"
                        )
                    )
                },
                onExternalURL: { confirmExternalURL = $0 }
            )
        }
    }

    private func visaTab(isVisible: Bool) -> some View {
        VisaTab(
            settings: settings,
            workspace: visa,
            isVisible: isVisible,
            compose: chatAvailable ? { text, link in
                guard let app = AppDelegate.current, app.conversations.isOpen,
                      selection.sphere == .localWork, selection.localWorkTab == .visa,
                      !app.conversations.attachingLocalFiles, !app.conversations.voice.isListening
                else {
                    visa.failure = "Finish the current chat action and try again."
                    return
                }
                app.conversations.composeIsolated(text, visa: link)
                app.showMain(sphere: .chat, returnTo: .init(
                    sphere: .localWork, localWorkTabRaw: LocalWorkTab.visa.rawValue, label: LocalWorkTab.visa.rawValue
                ))
            } : nil,
            previews: (taskmarket.browseResult?.tasks ?? []) + taskmarket.highlightedTasks,
            openTaskmarket: { selection.localWorkTab = .taskmarket },
            onExternalURL: { confirmExternalURL = $0 }
        )
    }

    private var chatAvailable: Bool { AppDelegate.current?.conversations.isOpen == true }

    private func openFirstPendingProposal(for tab: LocalWorkTab) {
        let store = UnifiedAgentProposalsStore.shared
        if let domainID = tab.proposalDomainID,
           let first = store.snapshot.items.first(where: { $0.domainId == domainID }) {
            selection.selectedAgentHomeProposalID = first.targetId ?? first.id
            store.openProposal(
                first,
                selection: selection,
                settings: settings,
                localSelection: AppDelegate.current?.localWorkspaceSelection
            )
            return
        }
        selection.localWorkTab = tab
    }

    private func openDraft(_ text: String, from label: String, tab: LocalWorkTab? = nil, onFailure: (() -> Void)? = nil) {
        AppDelegate.current?.openLocalChatWithDraft(text, onFailure: onFailure)
        selection.returnLink = .init(sphere: .localWork, localWorkTabRaw: (tab ?? selection.localWorkTab).rawValue, label: label)
    }
}

private struct LocalWorkSidebar: View {
    let settings: AppSettings
    @Binding var selection: LocalWorkTab
    let darkbloomRunning: Bool
    let antseedRunning: Bool
    let malibuRunning: Bool
    let onOpenFirstPending: (LocalWorkTab) -> Void
    @State private var showAllApps = true
    @State private var proposals = UnifiedAgentProposalsStore.shared
    @ScaledMetric(relativeTo: .callout) private var iconWidth: CGFloat = 16

    private func isLive(_ tab: LocalWorkTab) -> Bool {
        (tab == .darkbloom && darkbloomRunning)
            || (tab == .antseed && antseedRunning)
            || (tab == .malibu && malibuRunning)
    }

    private func pendingCount(_ tab: LocalWorkTab) -> Int {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if let ov = BreakUIStore.shared.workShellOverride { return ov.pendingCounts[tab] ?? 0 }
        #endif
        return tab.proposalDomainID.map { proposals.count(forDomain: $0) } ?? 0
    }

    var body: some View {
        let pinned = LocalWorkTab.integrations.filter { settings.isSphereAppPinned($0.pinKey) }
        ScrollView {
            VStack(alignment: .leading, spacing: 3) {
                sidebarButton(.overview, isLive: false, pending: 0)
                if !pinned.isEmpty {
                    Text("Pinned")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.secondary)
                        .padding(.leading, 10)
                        .padding(.top, 10)
                    ForEach(pinned) { tab in
                        sidebarButton(tab, isLive: isLive(tab), pending: pendingCount(tab), pinnedSection: true)
                    }
                }
                DisclosureGroup(isExpanded: $showAllApps) {
                    VStack(alignment: .leading, spacing: 3) {
                        ForEach(LocalWorkCategory.allCases) { category in
                            let group = LocalWorkTab.integrations.filter { $0.category == category }
                            if !group.isEmpty {
                                Text(category.rawValue)
                                    .font(.caption2.weight(.medium))
                                    .foregroundStyle(.tertiary)
                                    .padding(.leading, 10)
                                    .padding(.top, 8)
                                ForEach(group) { tab in
                                    sidebarButton(tab, isLive: isLive(tab), pending: pendingCount(tab))
                                }
                            }
                        }
                    }
                } label: {
                    Text("All Work (\(LocalWorkTab.integrations.count))")
                        .font(.caption.weight(.medium)).monospacedDigit()
                        .foregroundStyle(.secondary)
                }
                .padding(.top, 10)
                .padding(.horizontal, 4)
            }
            .padding(10)
        }
    }

    private func sidebarButton(_ tab: LocalWorkTab, isLive: Bool, pending: Int, pinnedSection: Bool = false) -> some View {
        let (symbol, axID) = tab.button
        let resolvedAxID = pinnedSection ? "cloak.localWork.pinned.\(tab.id)" : axID
        let active = selection == tab
        return HStack(spacing: 4) {
            Button { selection = tab } label: {
                HStack(spacing: 8) {
                    if let asset = tab.logoAsset {
                        BrandLogoView(asset: asset, size: 15).frame(width: iconWidth)
                    } else {
                        Image(systemName: symbol).frame(width: iconWidth)
                    }
                    Text(verbatim: tab.rawValue)
                        .lineLimit(1)
                        .help(tab.rawValue)
                    Spacer(minLength: 4)
                }
                .padding(.vertical, 7)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier(resolvedAxID)
            .accessibilityAddTraits(active ? .isSelected : [])
            if pending > 0 {
                let pendingTip = pending == 1
                    ? "Open pending proposal"
                    : "Open first of \(pending) pending proposals"
                Button { onOpenFirstPending(tab) } label: {
                    Circle()
                        .fill(Color.accentColor)
                        .frame(width: 7, height: 7)
                        .frame(width: 18, height: 18)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .help(pendingTip)
                .accessibilityLabel(pendingTip)
            } else if isLive {
                Circle()
                    .fill(Color.green)
                    .frame(width: 6, height: 6)
                    .accessibilityLabel("Running")
            }
        }
        .font(.callout.weight(active ? .semibold : .regular))
        .padding(.leading, 10)
        .padding(.trailing, 8)
        .foregroundStyle(active ? Color.accentColor : .primary)
        .background(active ? Color.accentColor.opacity(0.13) : .clear, in: RoundedRectangle(cornerRadius: 7))
    }
}

private struct LocalWorkHeaderBar: View {
    @Binding var selection: LocalWorkTab
    @Binding var sidebarOpen: Bool
    let canToggleSidebar: Bool
    let showCompactPicker: Bool
    let stopDarkbloom: (() -> Void)?
    let stopAntseed: (() -> Void)?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        VStack(spacing: 0) {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, trailingWrap: .trailing) {
                HStack(spacing: 8) {
                    CloakBackButton()
                    if canToggleSidebar {
                        Button {
                            withAnimation(reduceMotion ? nil : Motion.quick) { sidebarOpen.toggle() }
                        } label: {
                            Image(systemName: "sidebar.left").font(.callout).padding(5)
                        }
                        .buttonStyle(.tactile(cornerRadius: 6))
                        .help(sidebarOpen ? "Hide Work sidebar" : "Show Work sidebar")
                        .accessibilityLabel(sidebarOpen ? "Hide Work sidebar" : "Show Work sidebar")
                    }
                    if showCompactPicker {
                        Picker("Work", selection: $selection) {
                            ForEach(LocalWorkTab.allCases) { tab in Text(tab.rawValue).tag(tab) }
                        }
                        .pickerStyle(.menu).labelsHidden().accessibilityIdentifier("cloak.localWork.provider")
                    } else if selection != .overview {
                        Button {
                            withAnimation(reduceMotion ? nil : Motion.quick) { selection = .overview }
                        } label: {
                            Label("Overview", systemImage: "chevron.backward").font(.callout.weight(.medium)).padding(.horizontal, 8).padding(.vertical, 4)
                        }
                        .buttonStyle(.tactile(cornerRadius: 6)).fixedSize().help("Return to Work Overview (⌘[)")
                        if let asset = selection.logoAsset { BrandLogoView(asset: asset, size: 18) }
                        Text(selection.rawValue).font(.headline).lineLimit(1).help(selection.rawValue)
                    } else {
                        Text("Work Overview").font(.headline).lineLimit(1).help("Work Overview")
                    }
                }
            } trailing: {
                TMFlowLayout(spacing: 8) {
                    if let stopDarkbloom {
                        Button(role: .destructive, action: stopDarkbloom) { Label("Stop Darkbloom", systemImage: "stop.circle.fill") }
                            .controlSize(.small).fixedSize().tip("Immediately stop Darkbloom compute serving.")
                    }
                    if let stopAntseed {
                        Button(role: .destructive, action: stopAntseed) { Label("Stop Antseed", systemImage: "stop.circle.fill") }
                            .controlSize(.small).fixedSize().tip("Stop Colony and seller sharing started by Cloak.")
                    }
                    RegentsAgentsButton(); NetworkTrafficSigil()
                }
            }
            .padding(.horizontal, 16).padding(.vertical, 8).frame(maxWidth: .infinity).background(.bar)
            Divider()
        }
    }
}

private struct WorkCatalogGalleryView: View {
    let settings: AppSettings
    let darkbloomRunning: Bool
    let antseedRunning: Bool
    let malibuRunning: Bool
    let onOpen: (LocalWorkTab) -> Void
    let onExternalURL: (URL) -> Void
    @State private var selectedCategory: LocalWorkCategory?
    @State private var onlyAgentDrivable = false
    @State private var query = ""
    @State private var proposals = UnifiedAgentProposalsStore.shared

    private var filteredIntegrations: [LocalWorkTab] {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let matches = LocalWorkTab.integrations.filter { tab in
            if let selectedCategory, tab.category != selectedCategory { return false }
            if onlyAgentDrivable && tab.mcpToolCount == 0 { return false }
            guard !q.isEmpty else { return true }
            return tab.rawValue.lowercased().contains(q)
                || tab.subtitle.lowercased().contains(q)
                || tab.category.rawValue.lowercased().contains(q)
                || tab.searchKeywords.contains { $0.contains(q) }
        }
        return matches.sorted { a, b in
            let ap = settings.isSphereAppPinned(a.pinKey)
            let bp = settings.isSphereAppPinned(b.pinKey)
            return ap && !bp
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Work & Earn Integrations")
                        .font(.title2.bold())
                    Text("Serve idle compute, claim verifiable agent bounties, or monitor decentralized inference markets.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }

                AdaptiveSplitRow(leadingMinWidth: 260, trailingWrap: .trailing) {
                    TMFlowLayout(spacing: 10) {
                        AdaptiveSegmentedPicker(title: "Category", selection: $selectedCategory) {
                            Text("All").tag(LocalWorkCategory?.none)
                            ForEach(LocalWorkCategory.allCases) { category in
                                Text(category.rawValue).tag(LocalWorkCategory?.some(category))
                            }
                        }
                        .controlSize(.small)
                        Toggle("Agent-drivable", isOn: $onlyAgentDrivable)
                            .toggleStyle(.checkbox)
                            .controlSize(.small)
                            .fixedSize()
                    }
                } trailing: {
                    SphereGallerySearchBar(placeholder: "Filter Work", text: $query)
                }

                if filteredIntegrations.isEmpty {
                    RexEmptyStateCard(
                        symbol: "magnifyingglass",
                        title: "No Matching Integrations",
                        message: "No Work integrations matched your active filters. Clear the filter to browse all Work modules.",
                        actionTitle: "Clear filters"
                    ) {
                        selectedCategory = nil
                        onlyAgentDrivable = false
                        query = ""
                    }
                } else {
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 230, maximum: 420), spacing: 12)], spacing: 12) {
                        ForEach(filteredIntegrations) { tab in
                            let live = (tab == .darkbloom && darkbloomRunning)
                                || (tab == .antseed && antseedRunning)
                                || (tab == .malibu && malibuRunning)
                            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                            let pending = BreakUIStore.shared.workShellOverride.map { $0.pendingCounts[tab] ?? 0 }
                                ?? (tab.proposalDomainID.map { proposals.count(forDomain: $0) } ?? 0)
                            #else
                            let pending = tab.proposalDomainID.map { proposals.count(forDomain: $0) } ?? 0
                            #endif
                            WorkIntegrationCard(
                                tab: tab,
                                isLive: live,
                                pendingCount: pending,
                                postureBadge: tab.postureSupport.badge(for: settings.effectiveSecurityProfile, offline: settings.offlineSessionEnforced),
                                isPinned: settings.isSphereAppPinned(tab.pinKey),
                                onTogglePin: { settings.toggleSphereAppPin(tab.pinKey) },
                                onOpen: { onOpen(tab) },
                                onExternalURL: onExternalURL
                            )
                        }
                    }
                }
            }
            .padding(20)
            .frame(maxWidth: 960, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
    }
}

private struct WorkIntegrationCard: View {
    let tab: LocalWorkTab
    let isLive: Bool
    let pendingCount: Int
    let postureBadge: (title: String, tone: Tone)?
    let isPinned: Bool
    let onTogglePin: () -> Void
    let onOpen: () -> Void
    let onExternalURL: (URL) -> Void
    @ScaledMetric(relativeTo: .callout) private var iconBoxSize: CGFloat = 30

    var body: some View {
        SphereGalleryCard(title: tab.rawValue, pinned: isPinned, onTogglePin: onTogglePin) { active, controlsWidth in
            Button(action: onOpen) { label(active: active, controlsWidth: controlsWidth) }
        } website: {
            if let url = tab.websiteURL {
                ExternalLinkIconButton(title: tab.rawValue, url: url) { onExternalURL(url) }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("cloak.localWork.card.\(tab.id)")
    }

    private func label(active: Bool, controlsWidth: CGFloat) -> some View {
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        return VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 10) {
                Group {
                    if let asset = tab.logoAsset {
                        BrandLogoView(asset: asset, size: 22)
                    } else {
                        Image(systemName: tab.button.symbol)
                            .font(.callout.weight(.semibold))
                            .foregroundStyle(isLive ? Color.green : Color.accentColor)
                    }
                }
                .frame(width: iconBoxSize, height: iconBoxSize)
                .background((isLive ? Color.green : Color.primary).opacity(isLive ? 0.14 : 0.06), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: tab.rawValue).font(.headline).lineLimit(1).help(tab.rawValue)
                    Text(verbatim: tab.category.rawValue).font(.caption2).foregroundStyle(.secondary).lineLimit(1).help(tab.category.rawValue)
                }.frame(minWidth: 0, alignment: .leading)
                Spacer(minLength: controlsWidth)
            }
            Text(verbatim: tab.subtitle)
                .font(.callout).foregroundStyle(.secondary).lineLimit(3)
                .fixedSize(horizontal: false, vertical: true).help(tab.subtitle)
            Spacer(minLength: 0)
            AdaptiveSplitRow(spacing: 6, verticalSpacing: 6, trailingWrap: .trailing) {
                let hasLeadStatus = pendingCount > 0 || isLive || postureBadge != nil
                TMFlowLayout(spacing: 6) {
                    if pendingCount > 0 {
                        CalmStatusLabel("\(TaskmarketHelpers.formatCompactCount(UInt64(pendingCount))) pending", .attention)
                            .help(TaskmarketHelpers.plural(pendingCount, "pending proposal"))
                    } else if isLive {
                        CalmStatusLabel("Running", .ready)
                    } else if let postureBadge {
                        CalmStatusLabel(postureBadge.title, postureBadge.tone)
                    }
                    if tab.mcpToolCount > 0 {
                        CalmStatusLabel("\(tab.mcpToolCount) MCP", .off, symbol: "cpu", sep: hasLeadStatus)
                    }
                }
            } trailing: {
                Text("Open").font(.caption.weight(.medium)).fixedSize()
                    .padding(.horizontal, 9).padding(.vertical, 3.5)
                    .background(.background, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                    .opacity(active ? 1 : 0).allowsHitTesting(active)
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(Color.primary.opacity(active ? 0.065 : 0.035), in: shape)
        .overlay(shape.strokeBorder(active ? Color.accentColor.opacity(0.45) : Color.primary.opacity(0.08)))
        .contentShape(shape)
    }
}
