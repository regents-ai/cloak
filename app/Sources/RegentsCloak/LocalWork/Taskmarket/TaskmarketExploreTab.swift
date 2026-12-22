import CloakChat
import CloakControl
import SwiftUI

/// Tab 1: Master-Detail Explore Feed & Right-Hand Task Detail Inspector.
struct TaskmarketExploreTab: View {
    @Bindable var settings: AppSettings
    @Bindable var store: TaskmarketStore
    @Binding var narrowShowingDetail: Bool
    @Binding var inspectorExternalURL: URL?
    var openVisa: ((TMRichTaskSummary?) -> Void)? = nil

    @State private var showActionQueue = false
    @State private var filterQueries: [String: String] = [:]
    @State private var expandedDescriptions: Set<String> = []
    @State private var expandedPitches: Set<String> = []
    @Environment(\.colorScheme) private var colorScheme

    private func filterBinding(_ key: String) -> Binding<String> {
        Binding(get: { filterQueries[key] ?? "" }, set: { filterQueries[key] = $0 })
    }

    var body: some View {
        let paused = store.isOfflineSessionActive
            || (store.snap?.networkGate.allowed != true && settings.effectiveSecurityProfile != .privateCloud)
        if paused {
            pausedExplorePane
        } else {
            VStack(spacing: 0) {
                exploreFilterBar
                Divider()
                if showActionQueue && !store.actionQueue.isEmpty {
                    actionQueueStrip
                    Divider()
                }
                GeometryReader { geo in
                    if geo.size.width >= 780 {
                        HSplitView {
                            exploreFeedList(isCompact: false).frame(minWidth: 320, idealWidth: 380, maxWidth: 460)
                            exploreDetailInspector(showBackButton: false).frame(minWidth: 380, maxWidth: .infinity)
                        }
                    } else if narrowShowingDetail, store.selectedTaskBundle != nil || store.selectedTaskID != nil {
                        exploreDetailInspector(showBackButton: true)
                    } else {
                        exploreFeedList(isCompact: true)
                    }
                }
            }
        }
    }

    private var pausedExplorePane: some View {
        let offline = store.isOfflineSessionActive
        let title = offline
            ? "Offline Session is active"
            : "Taskmarket is paused under \(settings.effectiveSecurityProfile.title)"
        let copy = offline
            ? "Network browsing, syncing, and Taskmarket actions are paused while Offline Session is on. "
                + "Local drafts, workspaces, and keys stay private on this Mac."
            : "Browsing live tasks and claiming work uses Cloak's All modes connection profile. "
                + "Your local drafts, workspace files, and keys remain private on this Mac."
        return ScrollView {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: offline ? "wifi.slash" : "network.slash")
                    .font(.title2).foregroundStyle(.secondary).padding(.top, 2)
                VStack(alignment: .leading, spacing: 6) {
                    Text(title).font(.headline)
                    Text(copy).font(.callout).foregroundStyle(.secondary).tmWrapText()
                    HStack(spacing: 8) {
                        if offline {
                            Button("End Offline Session") {
                                Task { await store.endOfflineSessionAndSync() }
                            }
                            .tmPrimaryButton()
                        } else {
                            Button("Open Connections…") {
                                AppDelegate.current?.showSettings(on: .general)
                            }
                            .tmPrimaryButton()
                        }
                        Button("Open Setup Tour…") { store.openTour() }.tmPushButton()
                    }
                    .padding(.top, 4)
                }
            }
            .padding(18).frame(maxWidth: 600, alignment: .leading)
            .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
            .padding(24).frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private var exploreFilterBar: some View {
        AdaptiveSplitRow(spacing: 10, verticalSpacing: 8, trailingWrap: .trailing) {
            TMFlowLayout(spacing: 4, lineSpacing: 4) {
                ForEach(TaskmarketWorkMode.allCases) { mode in
                    let active = store.browseModeFilter == mode.rawValue
                    Button {
                        store.browseModeFilter = mode.rawValue
                        filterQueries["browse"] = ""
                        Task { await store.browsePublicTasks() }
                    } label: {
                        Text(mode.label).font(.caption.weight(active ? .semibold : .regular))
                            .foregroundStyle(active ? Color.accentColor : .secondary)
                            .padding(.horizontal, 9).padding(.vertical, 4)
                            .background(
                                active ? Color.accentColor.opacity(0.13) : Color.primary.opacity(0.04),
                                in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                            )
                    }
                    .buttonStyle(.plain).fixedSize()
                }
            }
        } trailing: {
            TMFlowLayout(spacing: 8) {
                if let openVisa {
                    Button("Visa tasks and drafts") { openVisa(nil) }
                        .buttonStyle(.cloakPush)
                        .controlSize(.small)
                }
                Picker("Sort", selection: $store.browseSort) {
                    ForEach(TaskmarketSortOption.allCases) { Text($0.rawValue).tag($0) }
                }
                .pickerStyle(.menu).labelsHidden().controlSize(.small).fixedSize().help("Sort open tasks")
                HStack(spacing: 4) {
                    TextField("Search", text: $store.browseSearchQuery, prompt: Text("Search or paste task link"))
                        .labelsHidden().textFieldStyle(.roundedBorder).controlSize(.small)
                        .frame(minWidth: 100, idealWidth: 170, maxWidth: 240)
                        .onSubmit {
                            filterQueries["browse"] = ""
                            Task { await store.searchTasks() }
                        }
                    Button("Search") {
                        filterQueries["browse"] = ""
                        Task { await store.searchTasks() }
                    }
                    .tmPushButton().accessibilityIdentifier("cloak.taskmarket.browseButton")
                }
                Button {
                    showActionQueue.toggle()
                    if showActionQueue && store.actionQueue.isEmpty && store.vaultWalletSealed {
                        Task { await store.loadActionQueue() }
                    }
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "tray.full")
                        if !store.actionQueue.isEmpty {
                            Text(TMH.formatCompactCount(UInt64(store.actionQueue.count))).monospacedDigit()
                        }
                    }
                }
                .tmPushButton().disabled(!store.vaultWalletSealed)
                .tip(store.vaultWalletSealed ? "Toggle server action queue" : "Set up a wallet to load your action queue")
            }
        }
        .padding(.horizontal, 16).padding(.vertical, 8).background(Color.primary.opacity(0.015))
    }

    private var actionQueueStrip: some View {
        let gateTitles = [
            "refundExpired": "Refund", "settleTask": "Settle", "requesterTimeout": "Timeout",
            "forfeitClaim": "Forfeit", "cancelTask": "Cancel", "releaseTask": "Release",
        ]
        return VStack(alignment: .leading, spacing: 6) {
            AdaptiveSplitRow(trailingWrap: .trailing) {
                Text("Action Queue (\(TMH.formatCount(store.actionQueue.count)))")
                    .font(.caption.weight(.semibold)).monospacedDigit()
            } trailing: {
                HStack(spacing: 8) {
                    Button("Refresh") { Task { await store.loadActionQueue() } }.tmPushButton(size: .mini)
                    Button("Hide") { showActionQueue = false }.buttonStyle(.plain).font(.caption).foregroundStyle(.secondary)
                }
            }
            TaskmarketFilterableList(
                store.actionQueue, noun: "action queue items", prompt: "Filter action queue by task ID or action",
                query: filterBinding("actionQueue"), spacing: 6, boundedHeight: 156,
                search: { "\($0.taskId ?? "") \($0.command ?? "") \($0.action ?? "") \($0.reason ?? "")" }
            ) { item in
                let label = item.command ?? item.action ?? "action"
                AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                    TMPartyLabel(display: "\(item.taskId ?? "—") · \(label)", fullTooltip: "\(item.taskId ?? "") · \(label)")
                } trailing: {
                    if let tid = item.taskId {
                        if let kind = item.resolvedOpKind, let title = gateTitles[kind] {
                            TMGateActionButton(store: store, title: title, kind: kind, taskID: tid, controlSize: .mini)
                        } else if item.resolvedOpKind == "reviewSubmissions" {
                            Button("Review…") {
                                store.openReviewSubmissions(taskID: tid, rewardMicro: nil)
                            }
                            .tmPushButton(size: .mini)
                        } else if item.resolvedOpKind == "stageDeliverable" {
                            Button("Stage…") { Task { await store.stageForCommittedTask(tid) } }.tmPushButton(size: .mini)
                        } else {
                            Button("Inspect") { Task { await store.inspectTask(tid) } }.tmPushButton(size: .mini)
                        }
                    }
                }
            }
        }
        .padding(.horizontal, 16).padding(.vertical, 8).background(Color.accentColor.opacity(0.04))
    }

    // MARK: - Virtualized Task Feed

    private func exploreFeedList(isCompact: Bool) -> some View {
        let tasks = store.sortedBrowseTasks
        let showingFeatured = !store.highlightedTasks.isEmpty && store.browseModeFilter.isEmpty && store.browseSearchQuery.isEmpty
        let highlightedIDs = showingFeatured ? Set(store.highlightedTasks.map(\.id)) : []
        let feedTasks = showingFeatured ? tasks.filter { !highlightedIDs.contains($0.id) } : tasks
        let activeAlerts = (store.snap?.scoutAlerts ?? []).filter { !$0.dismissed }
        let q = (filterQueries["browse"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let shownFeed = q.isEmpty ? feedTasks : feedTasks.filter { l in
            let s = l.summary
            let hay = "\(s.displayTitle) \(s.descriptionPreview) \(s.settlement.requesterShortLabel) \(s.effectiveMode) \(s.id)"
            return hay.lowercased().contains(q)
        }
        return ScrollView {
            LazyVStack(alignment: .leading, spacing: 8) {
                ForEach(tmUniqueRows(Array(activeAlerts.prefix(3)))) {
                    scoutAlertCompactCard($0.item, isCompact: isCompact)
                }
                if showingFeatured {
                    Text("Featured").font(.caption.weight(.medium)).foregroundStyle(.secondary)
                        .padding(.horizontal, 4).padding(.top, 2)
                    ForEach(tmUniqueRows(store.highlightedTasks)) { feedTaskCard($0.item, isCompact: isCompact) }
                    if !feedTasks.isEmpty { Divider().padding(.vertical, 4) }
                }
                if store.loadingBrowse && tasks.isEmpty && !showingFeatured {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text("Loading live tasks…").font(.callout).foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity, minHeight: 120)
                } else if let err = store.browseError, tasks.isEmpty && !showingFeatured {
                    InlineNoticeBanner(text: err, tone: .blocked) {
                        Button("Retry") { Task { await store.browsePublicTasks(bypassCache: true) } }.tmPushButton()
                    }
                } else if tasks.isEmpty && !showingFeatured {
                    let prefix = store.browseModeFilter.isEmpty ? "" : "\(store.browseModeFilter) "
                    RexEmptyStateCard(
                        symbol: "tray", title: "No open tasks found",
                        message: "No open \(prefix)tasks match your filter on \(TaskmarketNetwork.badge(for: store.activeChainID)).",
                        actionTitle: "Reset Filters"
                    ) {
                        store.browseModeFilter = ""
                        store.browseSearchQuery = ""
                        filterQueries["browse"] = ""
                        Task { await store.searchTasks() }
                    }
                } else if !feedTasks.isEmpty {
                    TaskmarketInlineFilterBar(
                        prompt: "Filter loaded tasks by title, mode, or requester", query: filterBinding("browse"),
                        shownCount: shownFeed.count, totalCount: feedTasks.count
                    )
                    if shownFeed.isEmpty {
                        TaskmarketEmptyFilterRow(message: "No loaded tasks match this filter.") {
                            filterQueries["browse"] = ""
                        }
                    } else {
                        ForEach(tmUniqueRows(shownFeed)) { feedTaskCard($0.item, isCompact: isCompact) }
                    }
                }
            }
            .padding(12)
        }
    }

    private func scoutAlertCompactCard(_ alert: TMScoutAlert, isCompact: Bool) -> some View {
        let titleText = TMH.nonEmpty(alert.title) ?? alert.taskId
        return AdaptiveSplitRow(alignment: .top, spacing: 8, trailingWrap: .trailing) {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: "sparkle.magnifyingglass").font(.caption).foregroundStyle(Color.accentColor).padding(.top, 2)
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: titleText).font(.caption.weight(.semibold))
                        .lineLimit(1).truncationMode(.tail).help(titleText)
                    Text(verbatim: "Scout match · \(TMH.formatMicro(alert.netRewardMicroUsd)) · \(alert.scoutLabel)")
                        .font(.caption2.monospacedDigit()).foregroundStyle(.secondary).lineLimit(1).help(alert.scoutReason)
                }
            }
        } trailing: {
            HStack(spacing: 6) {
                Button("Open") {
                    if isCompact { narrowShowingDetail = true }
                    Task { await store.inspectTask(alert.taskId) }
                }
                .tmPushButton(size: .mini)
                Button { Task { await store.dismissScoutAlert(alert.alertId) } } label: {
                    Image(systemName: "xmark").font(.caption2)
                }
                .buttonStyle(.plain).foregroundStyle(.secondary).accessibilityLabel("Dismiss scout alert")
            }
        }
        .padding(9).background(Color.accentColor.opacity(0.06), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.accentColor.opacity(0.20), lineWidth: 1))
    }

    private func feedTaskCard(_ listing: TMTaskListing, isCompact: Bool) -> some View {
        let t = listing.summary
        let selected = store.selectedTaskID == t.id
        let rec = t.chainId == store.activeChainID ? store.browseResult?.recommendations[t.id] : nil
        let rewardText: String = if t.effectiveMode == "campaign", let unit = t.campaignUnitMicroUsd, unit > 0 {
            "\(TMH.formatMicro(unit)) / entry"
        } else if t.netRewardUnknown == true {
            "Auction · TBD"
        } else {
            TMH.formatMicro(t.netRewardMicroUsd)
        }
        let activityText: String = switch t.effectiveMode {
        case "auction": TMH.plural(t.auctionBidCount, "bid")
        case "pitch": TMH.plural(t.pitchCount, "pitch", "pitches")
        case "campaign": TMH.plural(t.campaignEntriesCount ?? t.submissionCount, "entry", "entries")
        default: TMH.plural(t.submissionCount, "submission")
        }
        let localNote: String = if let rec {
            if rec.installed && rec.fitsHardware { "$0 Local · \(TMH.shortMiddle(rec.modelId, head: 14, tail: 0))" }
            else if !rec.fitsHardware { "Needs more RAM · \(TMH.shortMiddle(rec.modelId, head: 12, tail: 0))" }
            else { "Not installed · \(TMH.shortMiddle(rec.modelId, head: 12, tail: 0))" }
        } else {
            store.installedModelIDs.isEmpty ? "No local model" : "$0 Local"
        }

        return Button {
            if isCompact { narrowShowingDetail = true }
            Task { await store.selectTask(listing) }
        } label: {
            VStack(alignment: .leading, spacing: 6) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(verbatim: t.displayTitle).font(.callout.weight(.semibold)).foregroundStyle(.primary)
                        .lineLimit(2).multilineTextAlignment(.leading).tmWrapText().help(t.displayTitle)
                    if let excerpt = TMH.nonEmpty(t.descriptionPreview), excerpt != t.displayTitle {
                        Text(verbatim: excerpt).font(.caption).foregroundStyle(.secondary)
                            .lineLimit(2).multilineTextAlignment(.leading)
                    }
                }
                AdaptiveSplitRow(alignment: .firstTextBaseline, spacing: 6, verticalSpacing: 2, minSpacer: 4, trailingWrap: .leading) {
                    TMFlowLayout(spacing: 6) {
                        Text(verbatim: rewardText).tmAmountText().foregroundStyle(.primary).help(rewardText)
                        if t.estimatedWorkerUsdBonus > 0 {
                            Text(verbatim: "+\(TMH.formatMicro(t.estimatedWorkerUsdBonus)) bonus")
                                .font(.caption.monospacedDigit()).foregroundStyle(.secondary).lineLimit(1)
                        }
                    }
                } trailing: {
                    Text(verbatim: localNote).font(.caption2).foregroundStyle(.secondary)
                        .lineLimit(1).help(rec?.modelId ?? localNote)
                }
                AdaptiveSplitRow(spacing: 6, verticalSpacing: 2, minSpacer: 4, trailingWrap: .trailing) {
                    HStack(spacing: 6) {
                        Label(
                            TaskmarketWorkMode.displayLabel(for: t.mode),
                            systemImage: TaskmarketWorkMode(rawValue: t.effectiveMode)?.symbol ?? "briefcase"
                        )
                        .font(.caption2.weight(.medium)).foregroundStyle(selected ? Color.accentColor : .secondary)
                        if t.isProtected {
                            Image(systemName: "lock.fill").font(.caption2).foregroundStyle(.secondary)
                                .help("Requires access password")
                        }
                        if t.briefSafety.flagged {
                            Image(systemName: "exclamationmark.shield.fill").font(.caption2).foregroundStyle(.orange)
                                .help("Prompt-injection risk flagged")
                        }
                    }
                } trailing: {
                    if let exp = t.expiryRemainingSecs {
                        Text(verbatim: TMH.formatExpiry(exp)).font(.caption2.monospacedDigit())
                            .foregroundStyle(exp <= 0 ? .red : .secondary)
                    }
                }
                AdaptiveSplitRow(spacing: 6, verticalSpacing: 2, minSpacer: 4, trailingWrap: .trailing) {
                    TMPartyLabel(
                        display: t.settlement.requesterShortLabel,
                        fullTooltip: t.settlement.requesterDisplayName ?? t.settlement.requester ?? "Requester",
                        font: .caption2, style: .secondary
                    )
                } trailing: {
                    Text(verbatim: activityText).font(.caption2.monospacedDigit()).foregroundStyle(.tertiary)
                }
            }
            .padding(11).frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .fill(selected ? Color.accentColor.opacity(colorScheme == .dark ? 0.16 : 0.09) : Color.primary.opacity(0.03))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .strokeBorder(selected ? Color.accentColor.opacity(0.55) : Color.primary.opacity(0.08), lineWidth: selected ? 1.25 : 1)
            )
            .contentShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
        }
        .buttonStyle(.plain).accessibilityElement(children: .combine)
        .accessibilityIdentifier("cloak.taskmarket.task.\(t.id).card")
    }

    // MARK: - Right-Hand Task Detail Inspector

    private var backToTasksButton: some View {
        Button { narrowShowingDetail = false } label: { Label("Back to Tasks", systemImage: "chevron.backward") }
            .tmPushButton()
    }

    @ViewBuilder
    private func exploreDetailInspector(showBackButton: Bool) -> some View {
        if let bundle = store.selectedTaskBundle {
            let s = bundle.detail.summary
            let isElsewhere = s.network != nil && s.network?.rawValue != store.activeChainID
            let effElig = store.effectiveEligibility(for: s, unlocked: bundle.privateAccessUnlocked)
            let needsUnlock = s.isProtected && !bundle.privateAccessUnlocked
            let pendingSet = Set(bundle.detail.pendingActions.map { $0.lowercased() })
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 14) {
                    if showBackButton { backToTasksButton }
                    inspectorHeader(bundle: bundle)
                    if needsUnlock { privateUnlockBar(taskID: s.id) }
                    if s.requiresTap {
                        TMTapVerificationCard(store: store, externalURL: $inspectorExternalURL, retainTaskIDOnSwitch: s.id)
                    }
                    TaskmarketWorkflowRail(store: store, bundle: bundle)
                    economicsAndActionsCard(bundle: bundle, isElsewhere: isElsewhere, effElig: effElig, needsUnlock: needsUnlock)
                    if let reqStats = bundle.requesterStats {
                        requesterTrustCard(reqStats, displayName: s.settlement.requesterDisplayName)
                    }
                    if let run = store.sandboxRuns[s.id] {
                        TMSandboxTimelineCard(store: store, run: run, taskID: s.id, rawJSON: bundle.rawJSON)
                    }
                    if !bundle.workspaceFiles.isEmpty {
                        TMWorkspaceDeliverablesCard(store: store, taskID: s.id, files: bundle.workspaceFiles)
                    }
                    modeSpecificPanel(for: bundle, pendingSet: pendingSet)
                    if !bundle.hooks.isEmpty { hooksInspectorCard(taskID: s.id, title: s.displayTitle, hooks: bundle.hooks) }
                    taskBriefCard(bundle: bundle)
                    secondaryLifecycleBar(summary: s, pendingSet: pendingSet)
                }
                .padding(16).frame(maxWidth: .infinity, alignment: .leading)
            }
        } else if let pendingID = store.selectedTaskID {
            VStack(alignment: .leading, spacing: 12) {
                if showBackButton { backToTasksButton }
                if store.loadingDetail {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text(verbatim: "Loading task \(TMH.shortMiddle(pendingID, head: 10, tail: 6))…")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if let err = store.selectedTaskError ?? store.detailError {
                    InlineNoticeBanner(text: err, tone: .blocked) {
                        Button("Retry") { Task { await store.inspectTask(pendingID) } }.tmPushButton()
                    }
                    Spacer()
                } else {
                    Text(verbatim: "Task \(pendingID) unavailable.")
                        .font(.callout).foregroundStyle(.secondary).frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .padding(16).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        } else {
            VStack(spacing: 10) {
                Image(systemName: "sidebar.right").font(.largeTitle).foregroundStyle(.tertiary)
                Text("Select a task to inspect").font(.headline)
                Text("View requester trust, eligibility, live bids or pitches, and solve inside Cloak's Pi MicroVM sandbox.")
                    .font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center).frame(maxWidth: 320)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func inspectorHeader(bundle: TMTaskDetailBundle) -> some View {
        let s = bundle.detail.summary
        return VStack(alignment: .leading, spacing: 6) {
            AdaptiveSplitRow(alignment: .top, spacing: 8, trailingWrap: .trailing) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(verbatim: s.displayTitle).font(.title3.weight(.semibold)).tmWrapText()
                    TMFlowLayout(spacing: 6) {
                        Text(verbatim: s.referenceCode ?? TMH.shortMiddle(s.id, head: 10, tail: 6))
                            .tmLTRMono().foregroundStyle(.secondary).help(s.id)
                        TMDotSep()
                        Text(verbatim: TaskmarketWorkMode.displayLabel(for: s.mode))
                            .font(.caption.weight(.medium)).foregroundStyle(.secondary)
                        if let st = TMH.nonEmpty(s.status) {
                            TMDotSep()
                            Text(verbatim: st.capitalized).font(.caption).foregroundStyle(.secondary)
                        }
                        if let exp = s.expiryRemainingSecs {
                            TMDotSep()
                            Text(verbatim: TMH.formatExpiry(exp))
                                .font(.caption.monospacedDigit()).foregroundStyle(exp <= 0 ? .red : .secondary)
                        }
                    }
                }
            } trailing: {
                HStack(spacing: 6) {
                    if store.loadingDetail { ProgressView().controlSize(.small) }
                    Button {
                        Task { await store.selectTask(TMTaskListing(summary: s, rawJSON: bundle.rawJSON), bypassCache: true) }
                    } label: { Image(systemName: "arrow.clockwise") }.tmPushButton().help("Refresh task details")
                    if let url = TMH.safeHttpsURL(s.settlement.webUrl) {
                        Button { inspectorExternalURL = url } label: { Image(systemName: "arrow.up.right") }
                            .tmPushButton().help("Open on Taskmarket website")
                    }
                }
            }
            if s.briefSafety.flagged {
                let risk = s.briefSafety.riskLevel.uppercased()
                InlineNoticeBanner(
                    "Prompt-injection risk (\(risk)): \(s.briefSafety.reasons.joined(separator: " • "))",
                    tone: .blocked, symbol: "exclamationmark.shield.fill"
                )
            }
            if let err = store.selectedTaskError { InlineNoticeBanner(err, tone: .attention) }
        }
    }

    private func privateUnlockBar(taskID: String) -> some View {
        AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, leadingMinWidth: 160, trailingWrap: .trailing) {
            HStack(spacing: 8) {
                Image(systemName: "lock.fill").foregroundStyle(.orange)
                SecureField("Access password", text: $store.privateAccessPassword, prompt: Text("Enter private task access password"))
                    .labelsHidden().textFieldStyle(.roundedBorder)
            }
        } trailing: {
            Button(store.unlockingPrivateTaskID == taskID ? "Unlocking…" : "Unlock") {
                Task { await store.verifyPrivateAccess(taskID: taskID) }
            }
            .tmPrimaryButton().disabled(TMH.nonEmpty(store.privateAccessPassword) == nil || store.unlockingPrivateTask)
        }
        .padding(10).background(Color.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }

    private func economicsAndActionsCard(
        bundle: TMTaskDetailBundle, isElsewhere: Bool, effElig: TMEligibility, needsUnlock: Bool
    ) -> some View {
        let s = bundle.detail.summary
        let bonus = s.estimatedWorkerUsdBonus > 0 ? " + \(TMH.formatMicro(s.estimatedWorkerUsdBonus)) bonus" : ""
        let recNote: String = if let rec = bundle.recommendation, rec.installed && rec.fitsHardware {
            " · $0 Local (\(rec.modelId))"
        } else if bundle.recommendation == nil && !store.installedModelIDs.isEmpty {
            " · $0 Local"
        } else { "" }
        return TMSurface {
            VStack(alignment: .leading, spacing: 10) {
                AdaptiveSplitRow(alignment: .top, spacing: 10, trailingWrap: .leading) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Net Payout").font(.caption).foregroundStyle(.secondary)
                        let netText = s.netRewardUnknown == true ? "Auction · TBD" : TMH.formatMicro(s.netRewardMicroUsd)
                        Text(verbatim: netText).font(.title2.weight(.semibold).monospacedDigit())
                            .lineLimit(1).minimumScaleFactor(0.7)
                        Text(verbatim: "Gross \(TMH.formatMicro(s.rewardMicroUsd))\(bonus)\(recNote)")
                            .font(.caption.monospacedDigit()).foregroundStyle(.secondary).tmWrapText()
                        if let rec = bundle.recommendation, !(rec.installed && rec.fitsHardware) {
                            let msg = rec.fitsHardware
                                ? "Recommended: \(rec.modelId) · Not installed"
                                : "Recommended: \(rec.modelId) · Exceeds local RAM"
                            TMInstallModelHintRow(message: msg)
                        } else if bundle.recommendation == nil && store.installedModelIDs.isEmpty {
                            TMInstallModelHintRow(message: "No local model installed")
                        }
                    }
                } trailing: {
                    primaryModeActions(for: bundle, isElsewhere: isElsewhere, effElig: effElig, needsUnlock: needsUnlock)
                }
                if needsUnlock {
                    Divider()
                    Label(
                        "Unlock with the access password above to claim, bid, pitch, or enter this private task.",
                        systemImage: "lock.fill"
                    )
                    .font(.caption).foregroundStyle(.orange).tmWrapText()
                }
                if store.commitmentCapReached {
                    Divider()
                    let active = TMH.formatCount(store.activeCommitmentCount)
                    let maxCnt = TMH.formatCount(store.maxActiveCommitments)
                    AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, trailingWrap: .trailing) {
                        Text("Commitment limit reached (\(active) of \(maxCnt) active)")
                            .font(.caption.monospacedDigit()).foregroundStyle(.orange).tmWrapText()
                    } trailing: {
                        TMFlowLayout(spacing: 6) {
                            Button("View Active Work") { store.selectedSubTab = .myWork }.tmPushButton(size: .mini)
                            if store.maxActiveCommitments < 5 {
                                Button("Raise Limit") {
                                    Task { await store.updateGrant(maxCommitments: min(5, store.maxActiveCommitments + 1)) }
                                }
                                .tmPushButton(size: .mini).disabled(store.isBusy)
                            }
                        }
                    }
                }
                if let budget = store.snap?.taskBudgets?[s.id], (budget.maxCloudSpendMicroUsd > 0 || budget.spentCloudMicroUsd > 0) {
                    Divider()
                    TMCloudMarginMeterRow(store: store, budget: budget, taskID: s.id, rawJSON: bundle.rawJSON)
                }
                TMBalanceGuidanceBanner(
                    store: store,
                    requiredMicro: s.isFreeSubmission ? 0 : TMH.parseMicro(store.actionFeeUSD)
                )
                if let entry = bundle.entryCheck {
                    Divider()
                    HStack(spacing: 6) {
                        Image(systemName: entry.eligible ? "checkmark.circle.fill" : "exclamationmark.circle.fill")
                            .font(.caption).foregroundStyle(entry.eligible ? .green : .orange)
                        Text(entryEligibilityLine(entry)).font(.caption.monospacedDigit())
                            .foregroundStyle(entry.eligible ? Color.secondary : Color.orange).tmWrapText()
                    }
                } else if !effElig.eligible && !effElig.reasons.isEmpty {
                    Divider()
                    Text(effElig.reasons.joined(separator: " · ")).font(.caption).foregroundStyle(.orange).tmWrapText()
                }
            }
        }
    }

    @ViewBuilder
    private func primaryModeActions(
        for bundle: TMTaskDetailBundle, isElsewhere: Bool, effElig: TMEligibility, needsUnlock: Bool
    ) -> some View {
        let s = bundle.detail.summary
        let isExpired = s.expiryRemainingSecs.map { $0 <= 0 } ?? false
        let entryReason = TMH.nonEmpty(bundle.entryCheck?.reason) ?? "Entry requirements not yet met for this task."
        let reason: String? = store.isBusy ? "Working…"
            : (store.isPaused ? "Taskmarket earning is paused — resume earning to enter tasks."
            : (store.isWorkerPaused ? "Worker earning is paused — resume worker earning to enter tasks."
            : (needsUnlock ? "Unlock this private task with its access password above first."
            : (isExpired ? "This task has expired."
            : (!s.submissionWindowOpen ? "Submission window is closed for this task."
            : (store.grantExpired ? "Your Taskmarket permission has expired — renew for 24h."
            : (store.commitmentCapReached
                ? "Active commitment limit reached (\(store.activeCommitmentCount) of \(store.maxActiveCommitments))."
            : (bundle.entryCheck?.eligible == false ? entryReason
            : (!effElig.eligible ? (effElig.reasons.first ?? "This task is not eligible for your wallet.") : nil)))))))))
        if s.network == .tempo, !s.isProtected, let openVisa {
            Button("Preview in Visa") { openVisa(s) }
                .buttonStyle(.cloakPush)
                .controlSize(.small)
                .disabled(store.isBusy)
        }
        if isElsewhere, let elsewhere = s.network {
            Button("Switch to \(elsewhere.name)") {
                Task { await store.switchNetwork(to: elsewhere, retainTaskID: s.id) }
            }
            .tmPrimaryButton()
        } else {
            let isBountySubmit = s.effectiveMode == "bounty" && s.submissionWindowOpen && !isExpired
            let hasEnter = isBountySubmit || s.isOpenClaim || ["auction", "pitch", "campaign"].contains(s.effectiveMode)
            let sandboxActive = store.sandboxRuns[s.id]?.stage.isActive == true
            TMFlowLayout(spacing: 6) {
                if isBountySubmit {
                    let submitTitle = s.isFreeSubmission ? "Compose Bounty Entry (Free)…" : "Compose Bounty Entry…"
                    Button(submitTitle) { store.openBountyComposer(for: s) }
                        .tmPrimaryButton()
                        .disabled(store.isBusy || (s.requiresTap && store.tapStatus?.readyToSign != true))
                        .tip(
                            (s.requiresTap && store.tapStatus?.readyToSign != true)
                                ? "Complete Visa TAP verification above before submitting to this bounty."
                                : "Compose entry.md + animated GIF (with built-in Video-to-GIF Studio) and submit in 1 click."
                        )
                }
                if s.hasPublicSubmissions && s.submissionCount > 0 {
                    Button("Browse \(TMH.formatCount(s.submissionCount)) Entries…") {
                        store.openReviewSubmissions(
                            taskID: s.id, rewardMicro: s.rewardMicroUsd, evaluatorAddress: s.settlement.evaluator
                        )
                    }
                    .tmPushButton()
                    .tip("View existing public entries, read entry.md notes, and watch animated GIF previews.")
                }
                if isBountySubmit {
                    Button {
                        Task { await store.beatCompetitionInCloakChat(bundle: bundle) }
                    } label: {
                        Label("Brainstorm in Chat", systemImage: "sparkles")
                    }
                    .tmPushButton()
                    .tip("Open Cloak Chat with this bounty's rules to brainstorm a sharper idea and video prompt.")
                }
                switch s.effectiveMode {
                case "auction":
                    Button("Place Bid…") {
                        let initial = s.currentLowestBid ?? s.auctionFloorPrice ?? s.rewardMicroUsd
                        store.bidAmountUSD = ArcUSDC(microUnits: initial).plainUSDString
                        store.bidNote = ""
                        store.activeSheet = .bidComposer(
                            taskID: s.id, title: s.displayTitle,
                            floorMicro: s.auctionFloorPrice, lowestMicro: s.currentLowestBid
                        )
                    }
                    .tmPrimaryButton().disabled(reason != nil)
                    .tip(reason ?? "Place a reverse-auction bid (Touch ID confirmed).")
                case "pitch":
                    Button("Submit Pitch…") {
                        store.pitchSummary = ""
                        store.pitchPriceUSD = ArcUSDC(microUnits: s.rewardMicroUsd).plainUSDString
                        store.activeSheet = .pitchComposer(taskID: s.id, title: s.displayTitle)
                    }
                    .tmPrimaryButton().disabled(reason != nil).tip(reason ?? "Submit a pitch proposal for this task.")
                case "campaign":
                    Button("Enter Campaign") { Task { await store.prepareActionWithGate(kind: "enterCampaign", taskID: s.id) } }
                        .tmPrimaryButton().disabled(reason != nil)
                        .tip(reason ?? "Enter this campaign pool (Touch ID confirmed).")
                default:
                    if s.isOpenClaim {
                        Button("Claim Task") { Task { await store.prepareActionWithGate(kind: "claimTask", taskID: s.id) } }
                            .tmPrimaryButton().disabled(reason != nil).tip(reason ?? "Claim this task (Touch ID confirmed).")
                            .accessibilityIdentifier("cloak.taskmarket.inspector.claim")
                    }
                }
                Button { Task { await store.solveInPiSandbox(taskID: s.id, rawJSON: bundle.rawJSON) } } label: {
                    Label("Solve in Pi Sandbox", systemImage: "cpu")
                }
                .buttonStyle(hasEnter ? .cloakPush : .cloakProminent).controlSize(.small).fixedSize().disabled(sandboxActive)
                .tip(sandboxActive
                    ? "Pi sandbox solver is currently running."
                    : "Run Pi autonomously in Cloak's NIC-less Linux MicroVM.")
                TMWorkInAgentMenu(store: store, taskID: s.id, rawJSON: bundle.rawJSON)
            }
        }
    }

    private func entryEligibilityLine(_ check: TMTaskEntryCheck) -> String {
        var parts = [check.eligible ? "Eligible to enter" : "Entry requirements not yet met"]
        if check.requiredJobs > 0 {
            parts.append("Jobs: \(TMH.formatCount(check.countedJobs))/\(TMH.formatCount(check.requiredJobs))")
        }
        if let reqR = check.requiredRating, reqR.isFinite {
            let cur = check.rating.map { TMH.formatDecimalRating($0) } ?? "—"
            parts.append("Rating: \(cur)/\(TMH.formatDecimalRating(reqR))")
        }
        if let reason = TMH.nonEmpty(check.reason) { parts.append(reason) }
        return parts.joined(separator: " · ")
    }

    private func requesterTrustCard(_ stats: TMRequesterTrustStats, displayName: String?) -> some View {
        let reqTitle = TMH.nonEmpty(displayName) ?? TMH.shortMiddle(stats.address, head: 8, tail: 6)
        let summary = "\(TMH.plural(stats.completedCount, "completed task")) of "
            + "\(TMH.formatCount(stats.totalTasksCreated)) posted · "
            + "\(TMH.plural(stats.totalUniqueWorkers, "unique worker")) · "
            + "\(TMH.plural(stats.totalSubmissionAttempts, "submission attempt"))"
        return TMSurface {
            VStack(alignment: .leading, spacing: 6) {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, trailingWrap: .trailing) {
                    TMFlowLayout(spacing: 5) {
                        TMPartyLabel(display: reqTitle, fullTooltip: displayName ?? stats.address, font: .callout.weight(.semibold))
                        TMDotSep()
                        Text(verbatim: "Trust: \(stats.trustTier.capitalized)").font(.caption.weight(.medium))
                            .foregroundStyle(stats.trustTier.lowercased() == "caution" ? Color.orange : .secondary)
                    }
                } trailing: {
                    Text(verbatim: "\(TMH.formatPct(stats.completionRatePct)) completion")
                        .font(.caption.weight(.medium).monospacedDigit()).foregroundStyle(.secondary)
                }
                Text(verbatim: summary).font(.caption.monospacedDigit()).foregroundStyle(.secondary).tmWrapText()
                if !stats.warningReasons.isEmpty {
                    Text(verbatim: "Caution: \(stats.warningReasons.joined(separator: " · "))")
                        .font(.caption).foregroundStyle(.orange).tmWrapText()
                }
            }
        }
    }

    // MARK: - Data-Driven Mode Panels, Hooks & Brief

    private func modePanelCard<Trailing: View, Content: View>(
        _ title: String, symbol: String, @ViewBuilder trailing: () -> Trailing, @ViewBuilder content: () -> Content
    ) -> some View {
        let trailingView = trailing()
        let contentView = content()
        return TMSurface {
            VStack(alignment: .leading, spacing: 8) {
                AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                    Label(title, systemImage: symbol).font(.callout.weight(.semibold))
                } trailing: { trailingView }
                contentView
            }
        }
    }

    @ViewBuilder
    private func modeSpecificPanel(for bundle: TMTaskDetailBundle, pendingSet: Set<String>) -> some View {
        let s = bundle.detail.summary
        let isReq = store.isMyTask(s)
        switch s.effectiveMode {
        case "auction":
            let canFinalize = isReq || pendingSet.contains("selectbidwinner") || pendingSet.contains("select_bid_winner")
            modePanelCard("Reverse Auction", symbol: "hammer") {
                if canFinalize {
                    TMGateActionButton(store: store, title: "Finalize Winner", kind: "selectBidWinner", taskID: s.id)
                }
            } content: {
                TMFlowLayout(spacing: 14) {
                    if let start = s.auctionStartPrice { TMStatMini("Start", TMH.formatMicro(start)) }
                    if let floor = s.auctionFloorPrice { TMStatMini("Floor", TMH.formatMicro(floor)) }
                    if let low = s.currentLowestBid { TMStatMini("Lowest Bid", TMH.formatMicro(low)) }
                    TMStatMini("Bids", TMH.formatCount(max(UInt64(bundle.bids.count), s.auctionBidCount)))
                }
                if !bundle.bids.isEmpty {
                    Divider()
                    TaskmarketFilterableList(
                        bundle.bids, noun: "bids", prompt: "Filter bids by bidder or status",
                        query: filterBinding("bids-\(s.id)"), spacing: 6, boundedHeight: 220,
                        search: { "\($0.bidderName ?? "") \($0.bidder) \($0.status ?? "") \($0.note ?? "")" }
                    ) { bid in
                        AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                            TMFlowLayout(spacing: 6) {
                                TMPartyLabel(
                                    display: bid.bidderName ?? TMH.shortMiddle(bid.bidder, head: 8, tail: 4),
                                    fullTooltip: bid.bidderName ?? bid.bidder
                                )
                                if let st = bid.status { Text(verbatim: st).font(.caption2).foregroundStyle(.secondary) }
                            }
                        } trailing: {
                            Text(verbatim: TMH.formatMicro(bid.amountMicroUsd)).tmAmountText(.caption.weight(.semibold))
                        }
                    }
                } else {
                    Text("No bids submitted yet.").font(.caption).foregroundStyle(.secondary)
                }
            }
        case "pitch":
            let canSelect = isReq || pendingSet.contains("selectpitch") || pendingSet.contains("select_pitch")
            modePanelCard("Worker Pitches", symbol: "megaphone") {
                if let dl = TMH.nonEmpty(s.pitchDeadline) {
                    Text(verbatim: "Deadline \(TMH.formatIsoShort(dl))")
                        .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                }
            } content: {
                if !bundle.pitches.isEmpty {
                    TaskmarketFilterableList(
                        bundle.pitches, noun: "pitches", prompt: "Filter pitches by worker or summary",
                        query: filterBinding("pitches-\(s.id)"), spacing: 6, boundedHeight: 240,
                        search: { "\($0.workerName ?? "") \($0.workerAddress) \($0.summary) \($0.status ?? "")" }
                    ) { pitch in
                        let isExp = expandedPitches.contains(pitch.id)
                        VStack(alignment: .leading, spacing: 4) {
                            AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                                TMFlowLayout(spacing: 6) {
                                    TMPartyLabel(
                                        display: pitch.workerName ?? TMH.shortMiddle(pitch.workerAddress, head: 8, tail: 4),
                                        fullTooltip: pitch.workerName ?? pitch.workerAddress,
                                        font: .caption.weight(.semibold)
                                    )
                                    if let p = pitch.proposedPriceMicroUsd {
                                        Text(verbatim: TMH.formatMicro(p)).tmAmountText(.caption).foregroundStyle(.secondary)
                                    }
                                }
                            } trailing: {
                                if canSelect {
                                    Button("Select Winner") {
                                        let body = TMH.encodeJSONObject(["pitchId": pitch.id, "workerAddress": pitch.workerAddress])
                                        Task {
                                            await store.prepareActionWithGate(
                                                kind: "selectPitch", taskID: s.id, worker: pitch.workerAddress, bodyJSON: body
                                            )
                                        }
                                    }
                                    .tmPushButton(size: .mini)
                                }
                            }
                            Text(verbatim: pitch.summary).font(.caption).foregroundStyle(.secondary)
                                .lineLimit(isExp ? nil : 3).tmWrapText()
                            if pitch.summary.count > 180 || pitch.summary.contains("\n") {
                                Button(isExp ? "Collapse" : "Expand") {
                                    if isExp { expandedPitches.remove(pitch.id) } else { expandedPitches.insert(pitch.id) }
                                }
                                .buttonStyle(.link).font(.caption2)
                            }
                        }
                        .tmItemCard(radius: 6)
                    }
                } else {
                    Text("No pitches submitted yet. Submit a concise proposal to be commissioned.")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
        case "campaign":
            let budget = s.campaignBudgetMicroUsd ?? s.rewardMicroUsd
            let unit = s.campaignUnitMicroUsd ?? 0
            let entries = max(UInt64(bundle.campaignEntries.count), s.campaignEntriesCount ?? s.submissionCount)
            let capacity = unit > 0 ? max(1, budget / unit) : 0
            let manageActions: Set<String> = ["campaignpause", "campaignresume", "campaignsettle", "campaigntopup"]
            let canManage = isReq || !pendingSet.isDisjoint(with: manageActions)
            modePanelCard("Campaign Pool", symbol: "person.3") {
                Text(verbatim: TMH.plural(entries, "entry", "entries"))
                    .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
            } content: {
                TMFlowLayout(spacing: 14) {
                    if unit > 0 { TMStatMini("Unit Payout", TMH.formatMicro(unit)) }
                    TMStatMini("Budget", TMH.formatMicro(budget))
                    if capacity > 0 {
                        TMStatMini("Slots", "\(TMH.formatCount(entries)) / \(TMH.formatCount(capacity))")
                    }
                }
                if capacity > 0 { ProgressView(value: min(1.0, Double(entries) / Double(capacity))).tint(Color.accentColor) }
                if canManage {
                    TMFlowLayout(spacing: 6) {
                        TMGateActionButton(store: store, title: "Pause", kind: "campaignPause", taskID: s.id, controlSize: .mini)
                        TMGateActionButton(store: store, title: "Resume", kind: "campaignResume", taskID: s.id, controlSize: .mini)
                        TMGateActionButton(store: store, title: "Settle Pending", kind: "campaignSettle", taskID: s.id, controlSize: .mini)
                        Button("Top Up…") {
                            store.topUpAmountUSD = "5.00"
                            store.activeSheet = .campaignTopUp(taskID: s.id, title: s.displayTitle)
                        }
                        .tmPushButton(size: .mini)
                    }
                }
                if !bundle.campaignEntries.isEmpty {
                    Divider()
                    TaskmarketFilterableList(
                        bundle.campaignEntries, noun: "campaign entries", prompt: "Filter entries by worker or status",
                        query: filterBinding("entries-\(s.id)"), spacing: 6, boundedHeight: 220,
                        search: { "\($0.workerName ?? "") \($0.workerAddress) \($0.status)" }
                    ) { ent in
                        AdaptiveSplitRow(spacing: 8, trailingWrap: .trailing) {
                            TMPartyLabel(
                                display: ent.workerName ?? TMH.shortMiddle(ent.workerAddress, head: 8, tail: 4),
                                fullTooltip: ent.workerName ?? ent.workerAddress
                            )
                        } trailing: {
                            Text(verbatim: ent.status.capitalized).font(.caption2).foregroundStyle(.secondary)
                        }
                    }
                }
            }
        case "benchmark":
            modePanelCard("Benchmark Evaluation", symbol: "gauge.with.dots.needle.67percent") {
                Button("Leaderboard & Submissions") {
                    store.openReviewSubmissions(taskID: s.id, rewardMicro: s.rewardMicroUsd, evaluatorAddress: s.settlement.evaluator)
                }
                .tmPushButton()
            } content: {
                if let m = TMH.nonEmpty(bundle.detail.metricDescription ?? s.metricDescription) {
                    KeyValueRow("Metric", value: m)
                }
                if let t = TMH.nonEmpty(bundle.detail.metricTarget ?? s.metricTarget) {
                    KeyValueRow("Target", value: t, monospaced: true)
                }
                Text(verbatim: "\(TMH.plural(s.submissionCount, "submission")) evaluated so far.")
                    .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
            }
        default: EmptyView()
        }
    }

    private func hooksInspectorCard(taskID: String, title: String, hooks: [TMHookSummary]) -> some View {
        TMSurface {
            VStack(alignment: .leading, spacing: 8) {
                Label("Attached Hooks (\(TMH.formatCount(hooks.count)))", systemImage: "link.badge.plus")
                    .font(.callout.weight(.semibold))
                ForEach(tmUniqueRows(hooks)) { entry in
                    let hook = entry.item
                    AdaptiveSplitRow(alignment: .top, spacing: 8, trailingWrap: .trailing) {
                        VStack(alignment: .leading, spacing: 2) {
                            TMFlowLayout(spacing: 5) {
                                Text(verbatim: hook.name ?? TMH.shortMiddle(hook.address, head: 8, tail: 6))
                                    .font(.caption.weight(.semibold)).lineLimit(1).truncationMode(.middle)
                                    .help(hook.name ?? hook.address)
                                let meta = [hook.verified ? "Verified" : nil, TMH.nonEmpty(hook.category)].compactMap { $0 }
                                if !meta.isEmpty {
                                    Text(verbatim: "· \(meta.joined(separator: " · "))")
                                        .font(.caption.weight(.medium)).foregroundStyle(.secondary)
                                }
                            }
                            if let desc = TMH.nonEmpty(hook.description) {
                                Text(verbatim: desc).font(.caption2).foregroundStyle(.secondary).lineLimit(2)
                            }
                            Text(verbatim: "\(hook.address) · \(TMH.plural(hook.activeTaskCount, "active task"))")
                                .tmLTRMono(.caption2.monospaced()).foregroundStyle(.tertiary).help(hook.address)
                        }
                    } trailing: {
                        Button("Call Hook…") {
                            store.hookCallPayloadJSON = "{\"hook\":\(TMH.jsonString(hook.address))}"
                            store.activeSheet = .hookCallComposer(taskID: taskID, title: title, hookAddress: hook.address)
                        }
                        .tmPushButton(size: .mini)
                    }
                }
            }
        }
    }

    private func taskBriefCard(bundle: TMTaskDetailBundle) -> some View {
        let d = bundle.detail
        let s = d.summary
        let isLong = d.description.count > 1_200
        let expanded = expandedDescriptions.contains(s.id)
        let shown = d.description.isEmpty
            ? "(No description provided)"
            : (isLong && !expanded ? String(d.description.prefix(1_200)) + "…" : d.description)
        let settlementSummary = TMH.settlementSummaryText(s.settlement)
        return TMSurface {
            VStack(alignment: .leading, spacing: 8) {
                AdaptiveSplitRow(spacing: 6, trailingWrap: .trailing) {
                    Label("Task Brief (Untrusted External Data)", systemImage: "shield.lefthalf.filled")
                        .font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                } trailing: {
                    CopyActionButton("Copy JSON", text: bundle.rawJSON).controlSize(.mini).fixedSize()
                }
                Text(verbatim: shown).font(.callout).tmWrapText().frame(maxWidth: .infinity, alignment: .leading)
                if isLong {
                    Button(expanded ? "Show less" : "Show full brief (\(TMH.formatCount(d.description.count)) chars)") {
                        if expanded { expandedDescriptions.remove(s.id) } else { expandedDescriptions.insert(s.id) }
                    }
                    .buttonStyle(.link).font(.caption)
                }
                if let fb = TMH.nonEmpty(d.feedback) {
                    Divider()
                    Text(verbatim: "Review Feedback: \(fb)").font(.caption).foregroundStyle(.secondary).tmWrapText()
                }
                if !d.checks.isEmpty {
                    Divider()
                    Text("Acceptance Checks (\(TMH.formatCount(d.checks.count)))")
                        .font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                    TaskmarketFilterableList(
                        d.checks, noun: "acceptance checks", prompt: "Filter acceptance checks",
                        query: filterBinding("checks-\(s.id)"), spacing: 4, boundedHeight: 200,
                        search: { "\($0.kind) \($0.summaryLine)" }
                    ) { chk in
                        Text(verbatim: "• \(chk.summaryLine)").font(.caption.monospacedDigit())
                            .foregroundStyle(chk.kind == "commandCheck" ? .orange : .primary).tmWrapText()
                    }
                }
                if !settlementSummary.isEmpty {
                    Divider()
                    Text(verbatim: settlementSummary).font(.caption).foregroundStyle(.secondary).tmWrapText()
                }
            }
        }
    }

    private func secondaryLifecycleBar(summary s: TMRichTaskSummary, pendingSet: Set<String>) -> some View {
        TMFlowLayout(spacing: 8) {
            let subsLabel = (s.hasPublicSubmissions && !store.isMyTask(s) && s.submissionCount > 0)
                ? "Browse \(TMH.formatCount(s.submissionCount)) Public Entries"
                : "Review Submissions"
            Button(subsLabel) {
                store.openReviewSubmissions(taskID: s.id, rewardMicro: s.rewardMicroUsd, evaluatorAddress: s.settlement.evaluator)
            }
            .tmPushButton()
            if store.isMyTask(s) || pendingSet.contains("updatetask") || pendingSet.contains("update_task") {
                Button("Update Open Task…") {
                    store.updateRewardUSD = ArcUSDC(microUnits: s.rewardMicroUsd).plainUSDString
                    store.updateDurationHours = ""
                    store.activeSheet = .updateTaskComposer(taskID: s.id, title: s.displayTitle)
                }
                .tmPushButton()
            }
            Button("Appeal Verdict…") {
                store.appealReason = ""
                store.activeSheet = .appealComposer(taskID: s.id, title: s.displayTitle)
            }
            .tmPushButton()
            Button("Stage File from Finder…") { Task { await store.stageForCommittedTask(s.id) } }.tmPushButton()
        }
    }
}
