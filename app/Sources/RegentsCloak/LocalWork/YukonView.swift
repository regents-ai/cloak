import AppKit
import CloakChat
import CloakDoor
import CloakSupervisor
import SwiftUI

struct YukonView: View {
    @Bindable var store: YukonStore
    @Bindable var settings: AppSettings
    let supervisor: Supervisor
    let door: Door
    let visible, chatAvailable: Bool
    let openDraft: (String) -> Void
    let onExternalURL: (URL) -> Void
    @State private var expandedDescriptions: Set<UUID> = []
    @State private var tools: YukonToolStatus?
    @State private var toolCheckToken = 0

    private static let agentNames = ["claude": "Claude Code", "codex": "Codex", "opencode": "OpenCode", "pi": "Pi"]
    private static let teeRoutes: Set<Door.MacRoute> = [
        .phala, .near, .blackthorn, .orbioIncognito, .chutes, .openGradientPrivate, .openGradientVerified,
    ]

    private func actionSteps(at now: Date) -> [YukonActionStep] {
        let ready = YukonIncognitoReadiness(door: door, settings: settings, agentName: agentName)
        var ctx = YukonActionGraph.Context()
        ctx.online = online
        ctx.needsTor = policy.needsTor
        ctx.blockedMessage = policy.blockedMessage
        ctx.hasCatalog = !store.cache.tracks.isEmpty
        ctx.selectedTrack = store.cache.selected
        ctx.selectedInCatalog = store.selectedInCatalog
        ctx.evaluationIssue = store.evaluationIssue
        ctx.canPreflightInspect = store.canPreflightInspect
        ctx.currentCandidate = store.trackState.candidates.first
        ctx.stagedOps = store.stagedOps
        ctx.gatewayOpen = ready.gatewayOpen
        ctx.preferredAppRegistered = ready.singleApp != nil
        ctx.preferredAppPaused = ready.singleApp?.policy.isPaused == true
        ctx.spendCapSet = ready.dailyCap != nil
        ctx.spendCorrupt = door.spendSnapshot.corruption != nil
        ctx.privateMaskOn = settings.doorBlockSecrets
        ctx.stealthWanted = store.cache.campaign.stealthPrivateCloudOnly
        ctx.stealthRouteReady = ready.stealthReady
        ctx.privateFundsReady = ready.privateFundsReady
        ctx.yukonCLIPath = tools?.yukonPath
        ctx.now = now
        return YukonActionGraph.evaluate(ctx)
    }

    private func handleAction(_ target: YukonActionStep.Target) {
        switch target {
        case .openGeneral: AppDelegate.current?.showSettings(on: .general)
        case .refreshCatalog: store.refresh(results: false)
        case .refreshResults: store.refresh(results: true)
        case .openChallenges: store.page = .challenges
        case .openRuns: store.page = .runs
        case .openSubmissions: store.page = .submissions
        case .openConnectedApps: AppDelegate.current?.showAgents()
        case .openLocalModels: AppDelegate.current?.openLocalModels()
        case .openCloudAI: AppDelegate.current?.showCloudAndFunds()
        case .openPrivateFunds: AppDelegate.current?.showShieldedWallet()
        case .openYukonSetup: onExternalURL(URL(string: "https://www.yukon.org/")!)
        }
    }

    private var policy: YukonStore.TransportPolicy {
        .init(
            visible: visible,
            securityProfile: settings.effectiveSecurityProfile.rawValue,
            offline: settings.offlineSessionEnforced,
            viaTor: settings.tokenTor,
            torProxy: supervisor.torProxyURL(enabled: settings.tokenTor)
        )
    }

    private var online: Bool { policy.isOnline }
    private var agentName: String { Self.agentNames[settings.yukonRunnerConfig.agentCLI] ?? "Unknown agent" }

    private var observedAttribution: YukonObservedAttribution {
        let matched = door.requests.filter { req in
            req.senderName?.caseInsensitiveCompare(agentName) == .orderedSame
                || req.senderName?.caseInsensitiveCompare(settings.yukonRunnerConfig.agentCLI) == .orderedSame
        }
        guard !matched.isEmpty else { return .empty }
        let models = Array(Set(matched.compactMap(\.model).filter { !$0.isEmpty })).sorted()
        let routes = Array(Set(matched.compactMap { $0.route?.providerName })).sorted()
        return YukonObservedAttribution(
            requestCount: matched.count,
            models: models,
            routes: routes,
            promptTokens: matched.compactMap(\.promptTokens).reduce(0, +),
            completionTokens: matched.compactMap(\.completionTokens).reduce(0, +),
            cachedPromptTokens: matched.compactMap(\.cachedPromptTokens).reduce(0, +),
            chargedMicroUSD: matched.compactMap(\.chargedMicroUSD).reduce(0, +),
            teeVerifiedCount: matched.filter { r in r.route.map { Self.teeRoutes.contains($0) } == true }.count,
            secretsBlockedCount: matched.filter { $0.blockedSecret != nil }.count
        )
    }

    var body: some View {
        TimelineView(.explicit(store.scheduleDates())) { clock in
            VStack(spacing: 0) {
                header
                Divider()
                Form {
                    access(at: clock.date)
                    switch store.page {
                    case .challenges: challenges(at: clock.date)
                    case .runs: runs(at: clock.date)
                    case .submissions: submissions(at: clock.date)
                    case .settings: preferences(at: clock.date)
                    }
                }
                .formStyle(.grouped).scrollContentBackground(.hidden)
                .contentMargins(.top, 8, for: .scrollContent).textSelection(.enabled)
            }
            .onChange(of: clock.date) { _, now in store.clearExpiredRetry(at: now) }
        }
        .onChange(of: policy, initial: true) { _, new in store.connect(new) }
        .onChange(of: YukonDraftPrivacy(settings)) { store.cancelDraft() }
        .task(id: store.cache.selected?.id) {
            if let id = store.cache.selected?.id { await store.refreshOps(for: id) }
        }
        .onDisappear { store.disconnect() }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 8) {
            TMFlowLayout(spacing: 6) {
                Text("Yukon").font(.headline)
                CalmStatusLabel("Public · Read only", .off, symbol: "globe", truncatable: false, sep: true)
                if online { CalmStatusLabel(policy.viaTor ? "Tor" : "Direct HTTPS", .working, truncatable: false, sep: true) }
                CalmStatusLabel("Preferred agent · \(settings.yukonRunnerConfig.agentCLI)", .off, sep: true)
                CalmStatusLabel("Trace unknown", .attention, truncatable: false, sep: true)
            }
            AdaptiveSegmentedPicker(title: "Yukon section", selection: $store.page) {
                ForEach(YukonStore.Page.allCases, id: \.self) { Text($0.rawValue) }
            }.accessibilityIdentifier("cloak.yukon.sections")
        }
        .padding(.horizontal, 16).padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading).background(.bar).focusSection()
    }

    private func externalLink(_ title: String, url: URL) -> some View {
        Button { onExternalURL(url) } label: {
            Label(title, systemImage: "arrow.up.right.square").font(.callout)
        }.buttonStyle(.link)
    }

    private func banner(icon: String, text: String, tint: Color? = nil, button: String, action: @escaping () -> Void) -> some View {
        Section {
            AdaptiveSplitRow(alignment: .top) {
                Label { YukonLine(text: text) } icon: { Image(systemName: icon) }.foregroundStyle(tint ?? .primary)
            } trailing: { Button(button, action: action).controlSize(.small).fixedSize() }
        }
    }

    @ViewBuilder private func access(at now: Date) -> some View {
        if let blocked = policy.blockedMessage {
            banner(icon: "network.slash", text: blocked, button: "Open Settings…") {
                AppDelegate.current?.showSettings(on: .general)
            }
        } else if policy.needsTor {
            Section { InlineStartTorBanner(message: "Start Tor to read public Yukon data.", supervisor: supervisor, settings: settings) }
        }
        if let progress = store.activeOp.label {
            Section {
                TMFlowLayout(spacing: 8) {
                    ProgressView().controlSize(.small)
                    YukonLine(text: progress)
                    Button("Cancel") { store.cancel() }.fixedSize()
                }
            }
        } else if let notice = store.notice {
            banner(icon: "info.circle", text: notice, tint: .secondary, button: "Dismiss") { store.notice = nil }
        }
        if store.hasUnsavedChanges {
            banner(icon: "exclamationmark.triangle",
                   text: "Offline storage couldn’t save recent Yukon changes. Check available space and retry before closing Work.",
                   tint: .orange, button: "Retry saving") { store.retrySave() }
        }
        if store.page != .settings { YukonActionGraphSection(steps: actionSteps(at: now), onAction: handleAction) }
        if store.page == .challenges || (store.page == .submissions && store.cache.selected != nil) {
            let results = store.page == .submissions
            let date = results ? store.trackState.resultsDate : store.cache.catalogDate
            let missing = results && !store.selectedInCatalog
            Section {
                TMFlowLayout(spacing: 8) {
                    Button(results ? "Refresh results" : "Refresh challenges") { store.refresh(results: results) }
                        .disabled(!online || missing || store.isBusy || store.isRateLimited(at: now)).fixedSize()
                    if let date {
                        YukonLine(text: "\(store.cacheNeedsSave ? "Fetched" : "Saved") \(validTimestamp(date)?.formatted() ?? "Time unknown")", secondary: true, digits: true)
                        if !online || now.timeIntervalSince(date) > 300 { CalmStatusLabel("May be stale", .attention, truncatable: false, sep: true) }
                    }
                    if results {
                        YukonLine(text: "Catalog · \(store.cache.catalogDate.flatMap(validTimestamp)?.formatted() ?? "Time unknown")", secondary: true, digits: true)
                    }
                    if let until = store.retryAfter, until > now {
                        CalmStatusLabel("Retry after \(until.formatted(date: .omitted, time: .standard))", .attention, truncatable: false)
                    }
                    if online { externalLink("Yukon Points", url: URL(string: "https://www.yukon.org/leaderboard")!) }
                }
            }
        }
    }

    @ViewBuilder private func challenges(at now: Date) -> some View {
        Section {
            TextField("Find a track", text: $store.query, prompt: Text("Name, ID or Yukon challenge link"))
                .textFieldStyle(.roundedBorder).accessibilityIdentifier("cloak.yukon.search")
            TMFlowLayout(spacing: 12) {
                Toggle("Cryptography", isOn: $store.crypto)
                Picker("Status", selection: $store.status) {
                    ForEach(["All", "Open", "Closed"], id: \.self) { Text($0) }
                }.fixedSize()
                Picker("Host", selection: $store.host) {
                    Text("Any host").tag(nil as YukonTrack.Host?)
                    ForEach(YukonTrack.Host.allCases, id: \.self) { Text($0.rawValue).tag(Optional($0)) }
                }.fixedSize()
            }
        }
        let matches = store.matchingTracks(at: now)
        if !store.cache.tracks.isEmpty && matches.count != store.cache.tracks.count {
            Section {
                AdaptiveSplitRow(spacing: 8, minSpacer: nil) {
                    Text("\(matches.count.formatted()) of \(store.cache.tracks.count.formatted()) tracks")
                        .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                } trailing: { Button("Clear filters") { store.resetCatalogFilters() }.controlSize(.small).fixedSize() }
            }
        }
        if matches.isEmpty && !store.isBusy {
            Section {
                if store.cache.tracks.isEmpty {
                    YukonLine(text: store.cache.catalogDate == nil
                        ? "No saved catalog. Refresh challenges when online." : "Yukon returned no public tracks.")
                } else {
                    YukonLine(text: "No matching tracks. Try the exact benchmark name or clear filters.")
                    Button("Clear filters") { store.resetCatalogFilters() }
                }
            }
        }
        if matches.count > 8 {
            Section {
                YukonBoundedList(count: matches.count, threshold: 8, height: 340, spacing: 10) {
                    ForEach(matches) { track in
                        let isSelected = track.id == store.cache.selected?.id
                        Button { store.select(track) } label: {
                            VStack(alignment: .leading, spacing: 4) {
                                YukonLine(text: track.displayTitle, headline: true)
                                YukonLine(
                                    text: "\(track.state(at: now)) · \(track.host.rawValue) · \(track.measure)",
                                    secondary: true
                                )
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityHint("Show requirements and results")
                        .accessibilityAddTraits(isSelected ? .isSelected : [])
                        Divider()
                    }
                }
            }
            if let selected = store.cache.selected, matches.contains(where: { $0.id == selected.id }) {
                Section { details(selected) }
            }
        } else {
            ForEach(matches) { track in
                let isSelected = track.id == store.cache.selected?.id
                Section {
                    Button { store.select(track) } label: {
                        VStack(alignment: .leading, spacing: 4) {
                            YukonLine(text: track.displayTitle, headline: true)
                            YukonLine(
                                text: "\(track.state(at: now)) · \(track.host.rawValue) · \(track.measure)",
                                secondary: true
                            )
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityHint("Show requirements and results")
                    .accessibilityAddTraits(isSelected ? .isSelected : [])
                    if isSelected { details(track) }
                }
            }
        }
    }

    private func trackScopeLabel(for track: YukonTrack) -> String {
        track.labinius
            ? (track.isArmPilot ? "solution-arm/" : "solution/")
            : (track.editablePaths ?? []).joined(separator: ", ")
    }

    private func trackBriefPrompt(for track: YukonTrack) -> String {
        let scope = trackScopeLabel(for: track)
        return [
            "Plan one local Yukon experiment for \(track.displayTitle) (\(track.id.uuidString)).",
            "Editable paths: \(scope.isEmpty ? "check track rules" : scope). Metric: \(track.measure).",
            track.requirements,
            "Propose one falsifiable hypothesis, a baseline, and a stop condition. "
                + "Keep local estimates separate from official results.",
            "This is planning only. Do not run tools, change files or publish.",
        ].joined(separator: "\n")
    }

    private func solverMCPPrompt(for track: YukonTrack) -> String {
        let scope = trackScopeLabel(for: track)
        return "Use Cloak's local Yukon MCP tools (cloak_yukon_describe, cloak_yukon_preflight_scan, "
            + "cloak_yukon_inspect_checkout, cloak_yukon_ledger, cloak_yukon_stage_candidate, "
            + "cloak_yukon_propose_submission) for track \(track.displayTitle) (\(track.id.uuidString)). "
            + "Editable scope: \(scope.isEmpty ? "see rules" : scope). Metric: \(track.measure). "
            + "Route inference through Cloak Privacy Shield. Keep trace capture off manually and never auto-submit."
    }

    private var yukonDesktopSummary: String {
        if observedAttribution.requestCount > 0 {
            let reqs = observedAttribution.requestCount
            let blocked = observedAttribution.secretsBlockedCount
            let reqWord = reqs == 1 ? "req" : "reqs"
            let secWord = blocked == 1 ? "secret" : "secrets"
            return "\(agentName) · \(reqs.formatted()) \(reqWord) · \(blocked.formatted()) \(secWord) blocked"
        }
        return "Preferred · \(agentName)"
    }

    @ViewBuilder private func details(_ track: YukonTrack) -> some View {
        YukonLine(text: track.requirements)
        YukonLine(text: track.deadline.map { "Deadline · \($0.formatted())" } ?? "Deadline unknown", secondary: track.deadline == nil, digits: true)
        ForEach(Array(track.summaryLines.enumerated()), id: \.offset) { _, line in YukonLine(text: line, digits: true) }
        if store.evaluationIssue == nil, let history = store.trackState.history {
            frontierChart(for: track, history: history)
        }
        DesktopWorkflowStrip(title: "Desktop Solver & Local Agents", summary: yukonDesktopSummary) {
            if track.labinius || (track.editablePaths?.isEmpty == false) {
                Button("Draft in Local Chat", systemImage: "bubble.left.and.bubble.right") {
                    openDraft(trackBriefPrompt(for: track))
                }
                .buttonStyle(.cloakProminent)
                .disabled(!chatAvailable)
            }
            CopyPromptButton(title: "Copy Solver MCP Prompt", copiedTitle: "Copied MCP Prompt") {
                solverMCPPrompt(for: track)
            }
            Button("Connected Apps", systemImage: "app.connected.to.app.below.fill") {
                AppDelegate.current?.showAgents()
            }
            Button("Leaderboard") { store.page = .submissions }
            Button("Research Lab") { store.page = .runs }
            if online, let page = track.page, let url = URL(string: "https://www.yukon.org/\(page)") {
                externalLink("Challenge", url: url)
            }
        }
        DisclosureGroup("Source and rules") {
            detailLines(track.ruleLines)
            if let desc = track.description?.trimmingCharacters(in: .whitespacesAndNewlines), !desc.isEmpty {
                let expanded = expandedDescriptions.contains(track.id)
                Text(verbatim: desc).lineLimit(expanded ? nil : 4).fixedSize(horizontal: false, vertical: true)
                if desc.count > 240 || desc.split(separator: "\n", omittingEmptySubsequences: false).count > 4 {
                    Button(expanded ? "Show less" : "Show full description") {
                        if expanded { expandedDescriptions.remove(track.id) } else { expandedDescriptions.insert(track.id) }
                    }.controlSize(.small)
                }
            }
            if online, let source = track.sourceUrl, let url = URL(string: source),
               url.scheme == "https", url.host == "github.com", url.user == nil, url.password == nil {
                Button { onExternalURL(url) } label: {
                    YukonLine(text: url.absoluteString, mono: true)
                }.buttonStyle(.link)
            }
            if online && track.labinius {
                TMFlowLayout(spacing: 12) {
                    externalLink("Labinius terms", url: URL(string: "https://www.yukon.org/labinius/terms")!)
                    externalLink("Labinius privacy", url: URL(string: "https://www.yukon.org/labinius/privacy")!)
                }
            }
        }
    }

    @ViewBuilder private func frontierChart(for track: YukonTrack, history: YukonHistory) -> some View {
        let board = history.leaderboard
        if !board.paretoPoints.isEmpty {
            YukonParetoChartView(points: board.paretoPoints, objectives: track.objectives ?? []) { id in
                store.resultQuery = id.uuidString
                store.page = .submissions
            }.id(track.id)
        } else if !board.frontier.isEmpty {
            YukonFrontierChartView(
                points: board.frontier,
                unitSuffix: track.labinius ? " ms" : "",
                higherWins: track.higherIsBetter == true,
                localEstimateMs: store.bestLocalMedianMs
            ) { id in
                store.resultQuery = id.uuidString
                store.page = .submissions
            }.id(track.id)
        }
    }

    @ViewBuilder private var selection: some View {
        Section {
            if let track = store.cache.selected {
                YukonLine(text: track.displayTitle, headline: true)
                if !store.selectedInCatalog {
                    YukonLine(text: "Track missing from the current catalog. Availability unknown.", secondary: true)
                }
            } else {
                YukonLine(text: "Choose a track in Challenges to see its requirements and public results.")
            }
            Button(store.cache.selected == nil ? "Choose track" : "Change track") { store.page = .challenges }
        }
    }

    @ViewBuilder private func runs(at now: Date) -> some View {
        Section {
            Label {
                YukonLine(text: "Managed runs are unavailable. Cloak must verify that trace capture is off, the runner is isolated, and spending is capped per run.")
            } icon: {
                Image(systemName: "hand.raised")
            }
        }
        selection
        if let track = store.cache.selected {
            Section("Local preparation") {
                YukonLine(text: track.requirements)
                if track.labinius {
                    let arm = track.isArmPilot
                    YukonLine(text: "Choose the checkout containing benchmark.json. Cloak saves file names, sizes, SHA-256 hashes, and Privacy Shield leak status from \(arm ? "solution-arm/" : "solution/"). No code runs.")
                    if store.canInspect {
                        inspectButton(track)
                    } else {
                        YukonLine(
                            text: "This catalog entry is missing or differs from the supported source and folder. "
                                + "Refresh challenges to check again."
                        )
                    }
                } else if let paths = track.editablePaths, !paths.isEmpty {
                    YukonLine(
                        text: "Unpinned pre-flight inspection checks \(paths.joined(separator: ", ")) for upload byte budget, "
                            + "SHA-256 inventory, and Privacy Shield secrets. Source revision remains unverified and no code runs."
                    )
                    if store.canPreflightInspect { inspectButton(track, label: "Inspect checkout (unpinned pre-flight)…") }
                }
                if track.labinius || (track.editablePaths?.isEmpty == false) {
                    Button("Draft a Local Chat brief") {
                        openDraft(trackBriefPrompt(for: track))
                    }.disabled(!chatAvailable)
                    if !chatAvailable { YukonLine(text: "Open Local Chat first, then return to draft a brief.", secondary: true) }
                }
            }
            if let current = store.trackState.candidates.first {
                YukonInventory(current: current, previous: store.trackState.candidates.dropFirst().first, maxBytes: track.maxSubmissionBytes).id(current.date)
                Section("Local review") {
                    if let reviewed = current.reviewedAt {
                        YukonLine(text: "Past inventory review · \(validTimestamp(reviewed)?.formatted(date: .abbreviated, time: .standard) ?? "Time unknown"). Inspect again to check for later edits.", digits: true)
                        Button("Withdraw review") { store.withdrawReview() }.disabled(store.isBusy || store.pickingFolder)
                    } else if current.isManifestVerified && store.canInspect {
                        YukonLine(text: "Review the file list, then choose the checkout again. Only matching files can be marked reviewed.")
                        inspectButton(track, reviewing: current)
                    } else if !current.isManifestVerified {
                        YukonLine(text: "Unpinned pre-flight inventory only. Source manifest is unverified; formal review requires a pinned track.")
                    } else {
                        YukonLine(text: "Historical inventory only. Review unavailable for this catalog entry.")
                    }
                    let overBudget = track.maxSubmissionBytes.map { UInt64(current.totalBytes) > $0 } == true
                    let trackClosed = track.state(at: now) == "Closed"
                    if let findings = current.preflightFindings, findings.isEmpty {
                        if overBudget, let maxB = track.maxSubmissionBytes {
                            let over = (UInt64(current.totalBytes) - maxB).formatted()
                            YukonLine(text: "Over upload limit by \(over) bytes. Trim files and re-inspect.", secondary: true, digits: true)
                        } else {
                            if trackClosed {
                                YukonLine(text: "Track deadline passed. Local archive only; approval is blocked.", secondary: true)
                            }
                            Button("Freeze candidate for review") {
                                Task { @MainActor in _ = await store.stageCandidate(current, for: track) }
                            }.disabled(store.isBusy || store.pickingFolder || store.stagingOp)
                        }
                    } else if current.preflightFindings == nil {
                        YukonLine(text: "Re-inspect this checkout to run Privacy Shield secret detection before freezing.", secondary: true)
                    } else {
                        YukonLine(text: "Remove flagged secrets above and re-inspect to unlock candidate freezing.", secondary: true)
                    }
                }
            }
            YukonExperimentLedgerSection(store: store, track: track, attribution: observedAttribution,
                                         settings: settings, chatAvailable: chatAvailable, openDraft: openDraft)
        }
        YukonCrossCloakStackSection(store: store, settings: settings, track: store.cache.selected,
                                    agentName: agentName, attribution: observedAttribution, door: door)
    }

    @ViewBuilder private func submissions(at now: Date) -> some View {
        Section {
            YukonLine(
                text: "Review locally, verify trace capture and the dry run, then run the copied submit command yourself. "
                    + "Each exact submission needs separate owner approval. "
                    + "If the outcome is unknown, check history and do not resubmit."
            )
        }
        selection
        if let track = store.cache.selected {
            let state = store.trackState
            YukonProposalsSection(store: store, track: track, now: now, defaultHarness: settings.yukonRunnerConfig.agentCLI,
                                  observedModel: observedAttribution.models.first, privateTerms: YukonDraftPrivacy(settings).terms)
                .task(id: track.id) { await store.refreshOps(for: track.id) }
            if let pinned = state.savedReceipt {
                let saved = pinned.receipt
                Section("Saved receipt") {
                    receiptRows(saved, showID: true)
                    if let seen = validTimestamp(pinned.lastSeenAt) { YukonLine(text: "Last seen · \(seen.formatted())", secondary: true, digits: true) }
                    if state.history?.submissions.contains(where: { $0.id == saved.id }) == true {
                        if store.savedReceiptChanged { Text("The history shows a different version of this receipt.").foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
                        Button("Find in history") { store.resultQuery = saved.id.uuidString }
                    } else if let missing = pinned.missingSince ?? state.resultsDate {
                        YukonLine(text: "Missing from results dated \(validTimestamp(missing)?.formatted() ?? "unknown time"). Showing the last saved copy.", secondary: true, digits: true)
                    }
                }
            }
            if let pending = store.unsavedReceipt {
                Section("Receipt not saved") {
                    receiptRows(pending, showID: true)
                    YukonLine(text: "Check available storage and retry. Any previously saved receipt is unchanged.", secondary: true)
                    Button("Retry saving receipt") { store.pin(pending) }
                }
            }
            if let history = state.history {
                let board = store.leaderboardStatus
                Section("Frontier & track leaderboard") {
                    if store.evaluationIssue == nil { frontierChart(for: track, history: history) }
                    if let reason = board.reason {
                        YukonLine(text: reason)
                    } else {
                        YukonLine(text: "Best accepted score per solver · up to ten · \(track.measure)", secondary: true)
                        if board.leaders.isEmpty { YukonLine(text: "No ranked leaders in this snapshot.", secondary: true) }
                        ForEach(Array(board.leaders.enumerated()), id: \.element.id) { idx, row in
                            VStack(alignment: .leading, spacing: 3) {
                                YukonLine(text: "#\(idx + 1) · \(row.displaySolver)", headline: true, digits: true)
                                YukonLine(text: "\(row.score.map { "\($0)\(track.labinius ? " ms" : "")" } ?? "Unscored") · Promotion · \(row.promotionStatus ?? "Unreported")", secondary: true, digits: true)
                            }
                        }
                    }
                }
                Section("Public submissions") {
                    let q = store.resultQuery.trimmingCharacters(in: .whitespacesAndNewlines)
                    let rows = history.submissions.filter { $0.matches(q) }
                    YukonInlineFilterBar(prompt: "Filter by solver or receipt ID", query: $store.resultQuery,
                                         shownCount: rows.count, totalCount: history.submissions.count, alwaysVisible: true)
                    if rows.isEmpty {
                        YukonLine(text: q.isEmpty ? "No public submissions returned." : "No match. Clear the search to see all results.")
                    }
                    YukonBoundedList(count: rows.count, threshold: 8, height: 380, spacing: 8) {
                        ForEach(rows) { row in
                            DisclosureGroup {
                                YukonLine(text: row.id.uuidString, mono: true)
                                YukonReceiptProvenanceView(receipt: row) {
                                    Task { @MainActor in
                                        await copyOrDraftYukonExport(
                                            store: store, kind: .submissionNote, track: track, receipt: row,
                                            attribution: observedAttribution, settings: settings
                                        )
                                    }
                                }
                                if row == store.unsavedReceipt {
                                    Button("Retry saving this receipt") { store.pin(row) }
                                } else if row != state.savedReceipt?.receipt {
                                    Button(state.savedReceipt == nil ? "Save receipt" : "Replace saved receipt") { store.pin(row) }
                                }
                                detailLines(row.details)
                            } label: {
                                VStack(alignment: .leading, spacing: 4) {
                                    receiptRows(row, showID: false)
                                    if let d = row.createdAt.flatMap(yukonDate) {
                                        YukonLine(text: d.formatted(), secondary: true, digits: true)
                                    }
                                }
                            }
                        }
                    }
                }
            } else if !store.isBusy {
                Section { YukonLine(text: "No saved results. Refresh results to read public history for this track. Large histories can take a moment.") }
            }
        }
    }

    @ViewBuilder private func preferences(at now: Date) -> some View {
        Section("Yukon access") {
            YukonLine(text: "Solver and CLI version unverified. Public browsing needs no sign-in.")
            Group {
                if let detected = tools {
                    YukonLine(text: "Yukon CLI · \(detected.yukonPath ?? "Not found")", ltr: detected.yukonPath != nil)
                    YukonLine(text: "Regents CLI · \(detected.regentsPath ?? "Not found")", ltr: detected.regentsPath != nil)
                    Button("Recheck paths") {
                        tools = nil
                        toolCheckToken &+= 1
                    }.controlSize(.small)
                } else {
                    YukonLine(text: "Checking CLI locations…", secondary: true)
                }
            }.task(id: toolCheckToken) {
                let detected = await Self.detectToolsAsync()
                guard !Task.isCancelled else { return }
                tools = detected
            }
            LabeledContent("Trace capture", value: "Unknown")
            LabeledContent("CLI telemetry", value: "Unknown")
            YukonLine(text: "Trace capture can be on even if telemetry is off or no transcript is present. Cloak skips the CLI status check because it can sync transcripts in the background.", secondary: true)
            if online { externalLink("Yukon setup", url: URL(string: "https://www.yukon.org/")!) }
        }
        Section("Optional Regents guidance") {
            YukonLine(text: "Installs research instructions for local agents. Review the source before installing. This is separate from the Yukon CLI.")
            if online {
                Button { onExternalURL(YukonRunnerConfig.skillURL) } label: {
                    YukonLine(text: YukonRunnerConfig.skillURL.absoluteString, mono: true)
                }.buttonStyle(.link)
            } else {
                YukonLine(text: YukonRunnerConfig.skillURL.absoluteString, mono: true, secondary: true)
            }
            TMFlowLayout(spacing: 8) {
                Button("Install or update guidance") { store.installGuidance() }
                    .disabled(!online || store.isBusy || store.isRateLimited(at: now)).fixedSize()
                if let until = store.retryAfter, until > now {
                    CalmStatusLabel("Retry after \(until.formatted(date: .omitted, time: .standard))", .attention, truncatable: false)
                }
            }
        }
        Section("Offline storage") {
            YukonLine(text: "Cloak stores the dated catalog, per-track results, pinned receipts, research ledger, and local file inventories on this Mac. Clearing removes cached Yukon data and non-dispatched drafts while preserving active submission recovery records.", secondary: true)
            if store.confirmingClear {
                TMFlowLayout(spacing: 8) {
                    Button("Confirm clear", role: .destructive) { store.clearSavedData() }.disabled(store.isBusy)
                    Button("Keep data") { store.confirmingClear = false }
                }
            } else {
                Button("Clear saved data…", role: .destructive) { store.confirmingClear = true }.disabled(store.isBusy)
            }
        }
        Section("Saved preferences") {
            TextField("Benchmark", text: $settings.yukonRunnerConfig.benchmark).environment(\.layoutDirection, .leftToRight)
                .onChange(of: settings.yukonRunnerConfig.benchmark) { _, v in if v.count > 200 { settings.yukonRunnerConfig.benchmark = String(v.prefix(200)) } }
            Picker("Agent", selection: $settings.yukonRunnerConfig.agentCLI) { ForEach(YukonRunnerConfig.supportedAgents, id: \.self) { Text($0) } }
            Picker("MLX research lens", selection: $settings.yukonRunnerConfig.lens) { ForEach(YukonLens.allCases) { Text($0.title).tag($0) } }
            Toggle("Pause on battery or Low Power Mode", isOn: $settings.yukonRunnerConfig.pauseOnBattery)
            Toggle("Pause when the Mac runs hot", isOn: $settings.yukonRunnerConfig.pauseOnHighThermal)
            Toggle("Limit hours", isOn: $settings.yukonRunnerConfig.overnightOnly)
            if settings.yukonRunnerConfig.overnightOnly {
                Stepper("Start hour · \(String(format: "%02d:00", settings.yukonRunnerConfig.windowStartHour))", value: $settings.yukonRunnerConfig.windowStartHour, in: 0...23).monospacedDigit()
                Stepper("End hour · \(String(format: "%02d:00", settings.yukonRunnerConfig.windowEndHour))", value: $settings.yukonRunnerConfig.windowEndHour, in: 0...23).monospacedDigit()
                YukonLine(text: "Local time, 24-hour clock. Matching hours allow the full day.", secondary: true)
            }
            TextField("Optional Keyfleet ID", text: $settings.yukonRunnerConfig.fleetID).environment(\.layoutDirection, .leftToRight)
                .onChange(of: settings.yukonRunnerConfig.fleetID) { _, v in if v.count > 128 { settings.yukonRunnerConfig.fleetID = String(v.prefix(128)) } }
            if online { externalLink("Personal fleets", url: URL(string: "https://regents.sh/keyfleet/personal")!) }
            YukonLine(text: "Scheduling, fleet sharing and publication are unavailable. Saved preferences grant no permission.", secondary: true)
        }
    }

    private func detailLines(_ items: [YukonDetailLine]) -> some View {
        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
            YukonLine(text: item.text, mono: item.mono, digits: !item.mono)
        }
    }

    @ViewBuilder private func receiptRows(_ receipt: YukonReceipt, showID: Bool) -> some View {
        if showID { YukonLine(text: receipt.id.uuidString, mono: true) }
        YukonLine(text: "\(receipt.displaySolver) · \(receipt.decision)", headline: !showID)
        YukonLine(text: "Official score · \(receipt.score ?? "Unavailable") · Promotion · \(receipt.promotionStatus ?? "Unreported")", digits: true)
    }

    @concurrent private static func detectToolsAsync() async -> YukonToolStatus {
        YukonRunner.detectTools()
    }

    private func inspectButton(_ track: YukonTrack, reviewing: YukonCandidate? = nil, label: String? = nil) -> some View {
        Button(label ?? (reviewing == nil ? "Inspect checkout…" : "Recheck and mark reviewed…")) {
            guard !store.pickingFolder, !store.isBusy else { return }
            store.pickingFolder = true
            Task { @MainActor in
                defer { store.pickingFolder = false }
                let panel = NSOpenPanel()
                panel.canChooseDirectories = true
                panel.canChooseFiles = false
                panel.prompt = reviewing == nil ? "Inspect" : "Recheck"
                let response = if let win = NSApp.keyWindow ?? NSApp.mainWindow { await panel.beginSheetModal(for: win) } else { await panel.begin() }
                guard response == .OK, let url = panel.url else { return }
                store.inspect(url, for: track, reviewing: reviewing)
            }
        }.disabled(store.isBusy || store.pickingFolder)
    }
}

private func validTimestamp(_ d: Date) -> Date? { d.timeIntervalSince1970 >= 1_577_836_800 ? d : nil }

private struct YukonLine: View {
    let text: String
    var headline = false, mono = false, secondary = false, digits = false, ltr = false
    @Environment(\.layoutDirection) private var dir
    var body: some View {
        let base = Text(verbatim: text).font(headline ? .headline : mono ? .callout.monospaced() : .body)
            .foregroundStyle(secondary ? .secondary : .primary).fixedSize(horizontal: false, vertical: true)
        Group { if digits { base.monospacedDigit() } else { base } }
            .environment(\.layoutDirection, (mono || ltr) ? .leftToRight : dir)
    }
}

private struct YukonInventory: View {
    let current: YukonCandidate
    let previous: YukonCandidate?
    let maxBytes: UInt64?
    @State private var filter = ""
    @State private var changeFilter = ""

    var body: some View {
        let binaryCount = current.files.filter(\.binary).count
        let tsText = validTimestamp(current.date)?.formatted(date: .abbreviated, time: .standard) ?? "Time unknown"
        let fileWord = current.files.count == 1 ? "file" : "files"
        Section("Local inspection · \(tsText)") {
            YukonLine(
                text: "\(current.folder)/ · \(current.files.count.formatted()) \(fileWord) · \(binaryCount.formatted()) binary",
                digits: true, ltr: true
            )
            YukonScopePreflightCard(current: current, previous: previous, maxBytes: maxBytes)
            YukonLine(text: "No local score. Source revision and upload contents are unverified; cannot publish.", secondary: true)
            if let previous {
                let old = Dictionary(previous.files.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
                let updatedRows = current.files.filter { old[$0.id] != $0 }.map {
                    ("cur:\($0.id)", "\(old[$0.id] == nil ? "Added" : "Changed") · \($0.id)")
                }
                let removedRows = Set(old.keys).subtracting(current.files.map(\.id)).sorted().map { ("del:\($0)", "Removed · \($0)") }
                let diffRows = updatedRows + removedRows
                let cq = changeFilter.trimmingCharacters(in: .whitespacesAndNewlines)
                let shownDiffs = diffRows.filter { cq.isEmpty || $0.1.localizedCaseInsensitiveContains(cq) }
                let prevTs = validTimestamp(previous.date)?.formatted(date: .abbreviated, time: .standard) ?? "prior inspection"
                DisclosureGroup("Changes since \(prevTs)") {
                    if previous.files.first?.executable == nil {
                        YukonLine(text: "Earlier inspections omitted executable flags. Recording them counts as a change.", secondary: true)
                    }
                    YukonInlineFilterBar(
                        prompt: "Filter changes by path", query: $changeFilter, shownCount: shownDiffs.count, totalCount: diffRows.count
                    )
                    if diffRows.isEmpty { YukonLine(text: "No inventory changes.") }
                    else if shownDiffs.isEmpty { YukonLine(text: "No changes match this filter.", secondary: true) }
                    else {
                        YukonBoundedList(count: shownDiffs.count, threshold: 6, height: 220, spacing: 4) {
                            ForEach(shownDiffs, id: \.0) { YukonLine(text: $0.1) }
                        }
                    }
                }
            }
            DisclosureGroup("File list and SHA-256") {
                YukonLine(
                    text: current.isManifestVerified ? "benchmark.json · \(current.manifest)" : "Manifest · Unpinned (local editablePaths)",
                    mono: true
                )
                let fq = filter.trimmingCharacters(in: .whitespacesAndNewlines)
                let matches = current.files.filter { fq.isEmpty || $0.id.localizedCaseInsensitiveContains(fq) }
                YukonInlineFilterBar(
                    prompt: "Filter files by path", query: $filter, shownCount: matches.count, totalCount: current.files.count, ltr: true
                )
                if matches.isEmpty { YukonLine(text: "No matching files. Clear the path filter.") }
                else { YukonBoundedList(count: matches.count, threshold: 5, height: 280, spacing: 10) { ForEach(matches) { fileRow($0) } } }
            }
        }
    }

    private func fileRow(_ file: YukonCandidate.Entry) -> some View {
        let byteWord = file.bytes == 1 ? "byte" : "bytes"
        let binTag = file.binary ? " · Binary" : ""
        let execTag = file.executable == true ? " · Executable" : ""
        return VStack(alignment: .leading, spacing: 2) {
            YukonLine(text: file.id, mono: true)
            YukonLine(text: "\(file.bytes.formatted()) \(byteWord)\(binTag)\(execTag)", mono: true, digits: true)
            YukonLine(text: file.digest, mono: true, secondary: true)
        }
    }
}
