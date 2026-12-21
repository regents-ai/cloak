import AppKit
import CloakChat
import CloakSupervisor
import SwiftUI

struct IMDWorkspaceView: View {
    @Bindable var store: IMDStore
    let settings: AppSettings
    let supervisor: Supervisor
    let connection: IMDConnection
    let chatAvailable: Bool
    let onExternalURL: (URL) -> Void
    let openDraft: (String) -> Void

    @State private var input = ""
    @State private var requestKind = "report"
    @State private var requestBrief = ""
    @State private var requestSourceURL = ""
    @State private var requestGoalSteps: UInt32 = 4
    @State private var requestMainnetOptIn = false
    @State private var permit2MainnetOptIn = false
    @State private var showInlineWatchBuilder = false
    @State private var secondaryRPCURL = ""
    @State private var pendingProposalAutoCheck = false
    @State private var listQueries: [String: String] = [:]
    @State private var watchQuery = ""
    @State private var proposalQuery = ""
    @State private var orderQuery = ""
    @State private var orderFilter: IMDMineOrdersSection.OrderFilter = .all
    @State private var expandedSections: Set<String> = []
    @ScaledMetric(relativeTo: .body) private var actionButtonCap: CGFloat = 200
    @Environment(\.layoutDirection) private var layoutDirection

    private var policyContext: IMDStore.PolicyContext {
        IMDStore.PolicyContext(
            dataDir: Launch.layout.support.path,
            securityProfile: settings.effectiveSecurityProfile.rawValue,
            offline: settings.offlineSessionEnforced,
            viaTor: settings.tokenTor,
            torProxy: supervisor.torSocket
        )
    }

    private var isReadSection: Bool { store.section == .workers || store.section == .activity }

    private var disclosureFingerprint: [String] {
        let p = settings.activeProjectProfile
        let folders = ProjectProfileResolver.effectiveApprovedFolders(
            active: p, globalFolders: settings.localApprovedFolders
        )
        return [
            requestKind, requestBrief, requestSourceURL, "\(requestGoalSteps)", settings.doorPrivateTerms,
            p?.id.uuidString ?? "", p?.name ?? "", p?.privateTerms ?? "", p?.localNotes ?? "",
            "\(settings.localUseMemory):\(settings.localSyncHermesMemory)",
        ] + folders
    }

    var body: some View {
        // +0.25s epsilon prevents TimelineView vsync from freezing stale/cooldown UI (SM-3).
        let dates = [
            Date.now,
            activeSnapshot?.asOf.addingTimeInterval(60.25),
            store.retryAfter?.addingTimeInterval(0.25),
            store.preparedQuote.map { Date(timeIntervalSince1970: TimeInterval($0.review.expiresAt)).addingTimeInterval(0.25) },
        ].compactMap { $0 }.sorted()
        TimelineView(.explicit(dates)) { context in
            screen(at: context.date)
        }
        .onChange(of: connection, initial: true) { _, _ in syncConnection() }
        .onChange(of: policyContext) { _, _ in syncConnection() }
        .onChange(of: store.route) { _, _ in
            input = ""
            listQueries = [:]
        }
        .onChange(of: store.watchlist.isEmpty) { _, empty in
            if empty { watchQuery = "" }
        }
        .onChange(of: store.pendingProposals.isEmpty) { _, empty in
            if empty { proposalQuery = "" }
        }
        .onChange(of: store.orders.isEmpty) { _, empty in
            if empty {
                orderQuery = ""
                orderFilter = .all
            }
        }
        .onChange(of: activeSnapshot?.page.sections) { _, sections in
            guard let sections else { return }
            let emptyKeys = Set(
                sections.enumerated().compactMap { idx, sec in
                    sec.rows.isEmpty ? "\(idx):\(sec.title)" : nil
                }
            )
            if !emptyKeys.isEmpty {
                listQueries = listQueries.filter { !emptyKeys.contains($0.key) }
            }
        }
        .onChange(of: disclosureFingerprint) { _, _ in
            let autoCheck = pendingProposalAutoCheck
            pendingProposalAutoCheck = false
            store.clearDraftCheck(preserveActiveProposal: autoCheck)
            if autoCheck {
                store.runDraftDisclosureCheck(
                    outputKind: requestKind, brief: requestBrief,
                    publicSourceURL: requestSourceURL, settings: settings
                )
            }
        }
        .onChange(of: secondaryRPCURL) { _, _ in store.clearOnChainStatus() }
        .onChange(of: store.quoteSubmitSuccessCount) { _, _ in requestMainnetOptIn = false }
        .onChange(of: store.permit2SuccessCount) { _, _ in permit2MainnetOptIn = false }
        .onDisappear { store.connect(.hidden, policy: policyContext) }
    }

    private func syncConnection() {
        if !connection.canRead {
            requestMainnetOptIn = false
            permit2MainnetOptIn = false
        }
        store.connect(connection, policy: policyContext)
    }

    private var activeSnapshot: IMDSnapshot? {
        store.snapshot
    }

    private func screen(at now: Date) -> some View {
        VStack(spacing: 0) {
            header(at: now)
            Divider()
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    banners(at: now)
                    if store.section == .request || store.section == .activity {
                        IMDPinnedPaidBanner(
                            store: store,
                            now: now,
                            proposalQuery: $proposalQuery,
                            onLoadProposal: loadProposalForReview
                        )
                    }
                    switch store.section {
                    case .workers: workersTab(at: now)
                    case .request: requestTab(at: now)
                    case .activity: activityTab(at: now)
                    case .settings: settingsTab(at: now)
                    }
                }
                .padding(.horizontal, 18)
                .padding(.vertical, 12)
                .frame(maxWidth: 980, alignment: .leading)
                .frame(maxWidth: .infinity)
            }
            .scrollContentBackground(.hidden)
            .textSelection(.enabled)
            .id("\(store.section.rawValue):\(String(describing: store.route))")
        }
    }

    @ViewBuilder
    private func banners(at now: Date) -> some View {
        if case .blocked(let offline, let disallowed, _) = connection,
           let reason = connection.blockMessage {
            IMDCardSection {
                WorkBlockedBanner(offline: offline, disallowed: disallowed, message: reason)
            }
        } else if connection == .needsTor {
            IMDCardSection {
                InlineStartTorBanner(
                    message: "Start Tor to read public IMD data.",
                    supervisor: supervisor,
                    settings: settings
                )
            }
        }
        if let date = store.retryAfter, date > now {
            IMDCardSection {
                let until = date.formatted(date: .omitted, time: .standard)
                iconBanner("IMD paused requests until \(until).", systemImage: "clock", color: .primary)
                    .monospacedDigit()
            }
        } else if isReadSection, let failure = store.failure, !store.loading {
            IMDCardSection { iconBanner(failure, systemImage: "exclamationmark.triangle") }
        }
    }

    private func header(at now: Date) -> some View {
        let stalePill: CalmStatusLabel? = isReadSection ? activeSnapshot.flatMap { snap in
            isStale(snap, at: now)
                ? CalmStatusLabel(snap.fromCache ? "Cached" : "Last known", .attention)
                : nil
        } : nil
        let pills = AdaptiveSplitRow(spacing: 6, minSpacer: nil) {
            HStack(spacing: 6) {
                Text("IMD").font(.headline)
                CalmStatusLabel("Public", .off, symbol: "globe")
            }
        } trailing: {
            HStack(spacing: 6) {
                connection.statusPill
                if let stalePill { stalePill }
            }
        }
        let controls = TMFlowLayout(spacing: 8) {
            if let snap = activeSnapshot {
                if snap.asOf.timeIntervalSince1970 >= 1_577_836_800 {
                    Text(snap.asOf, format: .dateTime.year().month().day().hour().minute().second())
                        .font(.caption).monospacedDigit().foregroundStyle(.secondary)
                } else {
                    Text("Time unknown").font(.caption).foregroundStyle(.secondary)
                }
            }
            if store.loading {
                ProgressView().controlSize(.small)
                Button("Cancel", action: store.cancel).buttonStyle(.cloakPush).fixedSize()
            } else {
                Button(store.failure == nil ? "Refresh" : "Retry", action: store.refresh)
                    .buttonStyle(.cloakPush).fixedSize()
                    .disabled(!store.canRead(at: now))
                    .accessibilityIdentifier("cloak.imd.refresh")
            }
        }
        let sections = AdaptiveSegmentedPicker(title: "IMD section", selection: $store.section) {
            ForEach(IMDSection.allCases) { Text($0.title).tag($0) }
        }.accessibilityIdentifier("cloak.imd.section")

        return VStack(alignment: .leading, spacing: 10) {
            if isReadSection {
                AdaptiveSplitRow { pills } trailing: { controls }
            } else {
                pills
            }
            if isReadSection,
               let parent = store.path.dropLast().last {
                AdaptiveSplitRow { sections } trailing: {
                    HStack(spacing: 6) {
                        Button(action: store.back) {
                            Label {
                                Text(verbatim: parent.title).lineLimit(1).truncationMode(.middle)
                            } icon: { Image(systemName: "chevron.backward") }
                        }
                        .buttonStyle(.cloakPush).frame(maxWidth: actionButtonCap)
                        .help(Text(verbatim: parent.title))
                        .keyboardShortcut("[", modifiers: .command)
                        .accessibilityLabel(Text(verbatim: "Back to \(parent.title)"))
                        Text(verbatim: store.route.title)
                            .font(.headline).lineLimit(1).truncationMode(.middle)
                            .help(Text(verbatim: store.route.title))
                    }
                }
            } else {
                sections
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
    }

    private func isStale(_ snapshot: IMDSnapshot, at date: Date) -> Bool {
        !store.available || store.failure != nil || snapshot.stale(at: date)
    }

    private var filteredWatchlist: [IMDWatchEntry] {
        let q = watchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return store.watchlist }
        return store.watchlist.filter { item in
            item.value.lowercased().contains(q)
                || item.kind.lowercased().contains(q)
                || (item.label?.lowercased().contains(q) ?? false)
        }
    }

    @ViewBuilder
    private func watchedPortfolioSection(
        at now: Date,
        title: String,
        subtitleSuffix: String,
        footerNote: String? = nil
    ) -> some View {
        let shown = filteredWatchlist
        let hasActiveWatchQuery = !watchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let showFilter = !store.watchlist.isEmpty && (store.watchlist.count > 5 || hasActiveWatchQuery)
        let hasFooter = footerNote != nil
        IMDVirtualSectionHeader(title)
        if showFilter {
            IMDVirtualGroupedRow(isFirst: true, isLast: shown.isEmpty && !hasFooter) {
                IMDInlineFilterBar(
                    placeholder: "Filter watched wallets or #seats…",
                    query: $watchQuery,
                    shownCount: shown.count,
                    totalCount: store.watchlist.count
                )
                if shown.isEmpty {
                    IMDEmptyFilterRow(message: "No watched targets match this filter.") { watchQuery = "" }
                }
            }
        }
        ForEach(Array(shown.enumerated()), id: \.element.id) { idx, item in
            let titleText = item.label ?? (item.kind == "seat" ? "Seat #\(item.value)" : item.value)
            let (ownershipNote, statusText, statusTone): (String, String, Tone) = {
                guard item.kind == "wallet" else {
                    return ("Watched Seat NFT · \(subtitleSuffix)", "Watching", .off)
                }
                switch store.seatOwnership(forWallet: item.value) {
                case .unchecked:
                    return ("Watched external wallet · \(subtitleSuffix)", "Watching", .off)
                case .noneOwned:
                    return ("Watched external wallet · 0 Seat NFTs found", "0 NFTs", .off)
                case .ownsSeats(let ids):
                    let preview = ids.prefix(4).map { "#\($0)" }.joined(separator: ", ")
                    let more = ids.count > 4 ? " +\((ids.count - 4).formatted())" : ""
                    let note = "Watched wallet · \(imdCount(ids.count, "Seat NFT")) (\(preview)\(more))"
                    return (note, imdCount(ids.count, "seat"), .ready)
                }
            }()
            IMDVirtualGroupedRow(
                isFirst: !showFilter && idx == 0,
                isLast: !hasFooter && idx == shown.count - 1
            ) {
                row(
                    titleText, ownershipNote, statusText, statusTone, item.route,
                    at: now, middleTruncateTitle: item.kind == "wallet"
                )
            }
        }
        if let footerNote {
            IMDVirtualGroupedRow(isFirst: !showFilter && shown.isEmpty, isLast: true) {
                CaptionNote(footerNote)
            }
        }
    }

    @ViewBuilder
    private func workersTab(at now: Date) -> some View {
        if store.path.count == 1 {
            IMDActionGuideSection(
                store: store,
                now: now,
                rpcURL: secondaryRPCURL,
                onOpenWatchBuilder: { showInlineWatchBuilder = true },
                onCopyAddress: { Clipboard.copy($0) }
            )
            if showInlineWatchBuilder || store.watchlist.isEmpty {
                IMDCardSection("Watch external wallets or Seat NFT IDs") {
                    IMDWatchPortfolioBuilder(store: store)
                }
            }
            if !store.watchlist.isEmpty {
                watchedPortfolioSection(
                    at: now,
                    title: "Watched portfolio (\(store.watchlist.count.formatted()))",
                    subtitleSuffix: "0 local RAM"
                )
            }
            lookup(at: now).disabled(!store.canInspect(at: now))
        }
        snapshotBody(at: now)
    }

    @ViewBuilder
    private func activityTab(at now: Date) -> some View {
        if store.path.count == 1 {
            IMDCardSection {
                AdaptiveSegmentedPicker(title: "Activity filter", selection: $store.activityFilter) {
                    ForEach(IMDActivityFilter.allCases) { Text($0.rawValue).tag($0) }
                }
            }
            lookup(at: now).disabled(!store.canInspect(at: now))
        }
        snapshotBody(at: now)
    }

    @ViewBuilder
    private func requestTab(at now: Date) -> some View {
        let handoffURL = store.draftCheck.flatMap { $0.disclosureScan.passed ? URL(string: $0.browserHandoffUrl) : nil }
        let overLimit = requestBrief.count > 8_000
        let urlBind = Binding(get: { requestSourceURL }, set: { requestSourceURL = String($0.prefix(1_024)) })
        let briefBind = Binding(get: { requestBrief }, set: { requestBrief = String($0.prefix(8_192)) })
        IMDCardSection("Prepare an IMD request") {
            Picker("Output type", selection: $requestKind) {
                Text("Sourced report").tag("report")
                Text("Website").tag("website")
                Text("Bounded research goal (research-only)").tag("research_goal")
            }
            .pickerStyle(.menu)
            TextField("Public source URL (optional https://)", text: urlBind)
                .textFieldStyle(.roundedBorder).environment(\.layoutDirection, .leftToRight)
            VStack(alignment: .trailing, spacing: 3) {
                TextEditor(text: briefBind)
                    .font(.body).frame(minHeight: 110, maxHeight: 280)
                    .cloakTextWell(cornerRadius: 6).accessibilityLabel("Request brief")
                Text(verbatim: "\(requestBrief.count.formatted()) / 8,000")
                    .font(.caption2.monospacedDigit()).foregroundStyle(overLimit ? .red : .secondary)
            }
            AdaptiveSplitRow(minSpacer: nil) {
                Button("Run Disclosure Check") {
                    store.runDraftDisclosureCheck(
                        outputKind: requestKind, brief: requestBrief,
                        publicSourceURL: requestSourceURL, settings: settings
                    )
                }
                .buttonStyle(.cloakProminent).fixedSize()
                .disabled(requestBrief.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || overLimit)
            } trailing: {
                if let handoffURL {
                    Button { onExternalURL(handoffURL) } label: {
                        HStack(spacing: 4) {
                            Text("Open on explorer.imd.fun")
                            Image(systemName: "arrow.up.right")
                                .font(.caption2.weight(.semibold))
                                .flipsForRightToLeftLayoutDirection(true)
                                .accessibilityHidden(true)
                        }
                    }
                    .buttonStyle(.cloakPush).fixedSize()
                }
            }
            if let err = store.draftError {
                iconBanner(err, systemImage: "exclamationmark.triangle", color: .red)
            }
            if let check = store.draftCheck {
                let count = check.disclosureScan.findings.count.formatted()
                CalmStatusLabel(
                    check.disclosureScan.passed ? "Disclosure check passed" : "Disclosure findings (\(count))",
                    check.disclosureScan.passed ? .ready : .blocked
                )
                CaptionNote(check.boundaryNotice)
            }
            CaptionNote("Cloak checks your brief locally before opening explorer.imd.fun or running paid preflight.")
        }
        if let check = store.draftCheck, !check.disclosureScan.findings.isEmpty {
            let findings = check.disclosureScan.findings
            IMDVirtualSectionHeader("Disclosure findings (\(findings.count.formatted()))")
            ForEach(Array(findings.enumerated()), id: \.offset) { idx, finding in
                IMDVirtualGroupedRow(isFirst: idx == 0, isLast: idx == findings.count - 1) {
                    CaptionNote("• \(finding)", color: .red)
                }
            }
        }
        IMDPaidCheckoutSection(
            store: store,
            settings: settings,
            outputKind: requestKind,
            brief: requestBrief,
            publicSourceURL: requestSourceURL,
            goalSteps: $requestGoalSteps,
            mainnetOptIn: $requestMainnetOptIn,
            rpcURL: secondaryRPCURL,
            now: now
        )
    }

    private func loadProposalForReview(_ prop: IMDRequestProposal) {
        let sameInputs = requestKind == prop.outputKind
            && requestBrief == prop.brief
            && requestSourceURL == (prop.publicSourceUrl ?? "")
            && requestGoalSteps == (prop.goalBounds?.maxSteps ?? 4)
        store.activeProposalID = prop.proposalId
        store.section = .request
        if sameInputs {
            store.runDraftDisclosureCheck(
                outputKind: requestKind, brief: requestBrief,
                publicSourceURL: requestSourceURL, settings: settings
            )
        } else {
            pendingProposalAutoCheck = true
            requestKind = prop.outputKind
            requestBrief = prop.brief
            requestSourceURL = prop.publicSourceUrl ?? ""
            requestGoalSteps = prop.goalBounds?.maxSteps ?? 4
        }
    }

    @ViewBuilder
    private func settingsTab(at now: Date) -> some View {
        let shownWatch = filteredWatchlist
        let hasActiveWatchQuery = !watchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let showWatchFilter = !store.watchlist.isEmpty && (store.watchlist.count > 5 || hasActiveWatchQuery)
        IMDVirtualSectionHeader("Watched wallets & Seat NFTs (no private key required)")
        IMDVirtualGroupedRow(isFirst: true, isLast: shownWatch.isEmpty) {
            IMDWatchPortfolioBuilder(store: store)
            if store.watchlist.isEmpty {
                Text("No saved wallets or seats yet.")
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            } else if showWatchFilter {
                Divider()
                IMDInlineFilterBar(
                    placeholder: "Filter saved wallets or #seats…",
                    query: $watchQuery,
                    shownCount: shownWatch.count,
                    totalCount: store.watchlist.count
                )
                if shownWatch.isEmpty {
                    IMDEmptyFilterRow(message: "No saved targets match this filter.") { watchQuery = "" }
                }
            }
        }
        ForEach(Array(shownWatch.enumerated()), id: \.element.id) { idx, entry in
            let rawVal = entry.kind == "seat" ? "Seat #\(entry.value)" : entry.value
            IMDVirtualGroupedRow(isFirst: false, isLast: idx == shownWatch.count - 1) {
                AdaptiveSplitRow(leadingMinWidth: 160, trailingWrap: .flow) {
                    VStack(alignment: .leading, spacing: 2) {
                        if let lbl = entry.label?.trimmingCharacters(in: .whitespacesAndNewlines),
                           !lbl.isEmpty {
                            Text(verbatim: lbl).font(.callout.weight(.medium)).lineLimit(1).help(lbl)
                        }
                        Text(verbatim: rawVal).font(.callout.monospaced())
                            .lineLimit(1).truncationMode(.middle)
                            .textSelection(.enabled).help(entry.value)
                            .environment(\.layoutDirection, .leftToRight)
                        CaptionNote("Public watch · 0 keys · 0 local RAM").monospacedDigit()
                    }
                } trailing: {
                    TMFlowLayout(spacing: 6) {
                        if let route = entry.route {
                            Button("Inspect") { store.show(route) }
                                .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                                .disabled(!store.canInspect(at: now))
                        }
                        Button("Remove") { store.removeWatchTarget(entry) }
                            .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                    }
                }
            }
        }
        IMDWalletSettingsSection(
            store: store,
            rpcURL: $secondaryRPCURL,
            permit2MainnetOptIn: $permit2MainnetOptIn,
            now: now
        )
        IMDCardSection("Four IMD identities") {
            kvRow("1. Watched targets", "\(store.watchlist.count.formatted()) saved · public only", monospacedDigits: true)
            Divider()
            kvRow("2. Owner control", "Unavailable until IMD enables third-party app links")
            Divider()
            kvRow(
                "3. Paid requester wallet",
                store.walletStatus?.address ?? "Not created yet — create in Paid requester wallet above",
                ltr: store.walletStatus?.address != nil
            )
            Divider()
            kvRow("4. Local worker", "Unavailable pending IMD package licensing")
        }
        IMDCardSection("Protocol & capability diagnostics") {
            kvRow("API host", "api.imd.fun (fixed, redirects disabled)", ltr: true)
            if let proto = store.versionProtocol {
                let commit = store.versionCommit.map { String($0.prefix(12)) } ?? "Build unknown"
                kvRow("Protocol", "\(proto) · \(commit)", monospacedDigits: true, ltr: true)
            }
            kvRow("Advertised actions", store.capabilities?.summary ?? "Unavailable")
            if let unknown = store.capabilities?.unknownServerActions, !unknown.isEmpty {
                let extra = unknown.count > 8 ? " +\((unknown.count - 8).formatted()) more" : ""
                kvRow("Ignored unknown actions", unknown.prefix(8).joined(separator: ", ") + extra)
            }
            CaptionNote(
                "IMD reports public activity. Cloak does not verify ownership, admission, "
                    + "runtime access, payment or transaction finality."
            )
        }
    }

    @ViewBuilder
    private func snapshotBody(at now: Date) -> some View {
        if let snapshot = activeSnapshot {
            if store.path.count > 1 { review(snapshot, at: now) }
            renderPage(snapshot.page, at: now)
        } else if store.loading {
            IMDCardSection {
                Text(verbatim: "Reading \(store.route.title) from IMD…").foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        } else if store.failure == nil {
            IMDCardSection {
                Text("No snapshot yet.").foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func lookup(at now: Date) -> some View {
        let workers = store.section == .workers
        let next = IMDRoute.lookup(input)
        let hint = workers ? "Seat #, 0x address, or job/goal link" : "Job ID, Explorer link, or #seat"
        let clamped = Binding(get: { input }, set: { input = String($0.prefix(256)) })
        return IMDCardSection {
            AdaptiveSplitRow(minSpacer: nil) {
                TextField(hint, text: clamped, prompt: Text(hint))
                    .labelsHidden().textFieldStyle(.roundedBorder)
                    .environment(\.layoutDirection, .leftToRight)
                    .accessibilityIdentifier("cloak.imd.lookup")
                    .onSubmit {
                        if store.canInspect(at: now), let next {
                            input = ""
                            store.show(next)
                        }
                    }
            } trailing: {
                HStack(spacing: 8) {
                    if !input.isEmpty {
                        Button("Clear") { input = "" }.controlSize(.small).fixedSize()
                    }
                    Button(workers ? "Inspect" : "View") {
                        if let next {
                            input = ""
                            store.show(next)
                        }
                    }
                    .buttonStyle(.cloakProminent).fixedSize().disabled(next == nil)
                }
            }
            CaptionNote(
                (!input.isEmpty && next == nil)
                    ? "Enter a seat #, 42-char 0x address, job UUID, or canonical explorer.imd.fun link."
                    : "Public lookups go to api.imd.fun and auto-route without a wallet connection."
            )
        }
    }

    private func review(_ snapshot: IMDSnapshot, at now: Date) -> some View {
        let summaryText = localizeTimestamps(snapshot.summary)
        return IMDCardSection {
            ResponsiveActionRow(alignment: .top, minWidth: 180) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(verbatim: summaryText).font(.callout.weight(.medium)).monospacedDigit()
                        .fixedSize(horizontal: false, vertical: true)
                        .help(summaryText == snapshot.summary ? "" : snapshot.summary)
                    if let previous = snapshot.previous {
                        let prevText = localizeTimestamps(previous)
                        Text(verbatim: "Previously · \(prevText)").font(.caption).monospacedDigit()
                            .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            .help(prevText == previous ? "" : previous)
                    }
                }
            } actions: {
                TMFlowLayout(spacing: 6) {
                    if store.route.isWatchTarget {
                        let watched = store.isWatched(store.route)
                        Button(watched ? "Watching ✓" : "Add to Watchlist") {
                            store.toggleWatch(store.route)
                        }
                        .buttonStyle(.cloakPush).fixedSize()
                    }
                    Button("Draft in Chat") { openDraft(snapshot.draft(stale: isStale(snapshot, at: now))) }
                        .buttonStyle(.cloakPush).fixedSize()
                        .help("Opens an isolated unsent status review in local Chat without public text or identifiers.")
                        .accessibilityIdentifier("cloak.imd.draft")
                }
            }
            if !chatAvailable {
                AdaptiveSplitRow(spacing: 6, minSpacer: nil) {
                    CaptionNote("Chat will open automatically when drafting.")
                } trailing: {
                    Button("Open Chat") { AppDelegate.current?.showChat() }
                        .buttonStyle(.link).font(.caption).fixedSize()
                }
            }
        }
    }

    @ViewBuilder
    private func renderPage(_ page: IMDPageView, at now: Date) -> some View {
        if store.route == .activity && store.activityFilter == .mine {
            IMDMineOrdersSection(
                store: store,
                canInspect: store.canInspect(at: now),
                now: now,
                query: $orderQuery,
                filter: $orderFilter
            )
        } else if store.route == .activity && store.activityFilter == .watching {
            IMDCardSection("Add external wallets or Seat NFTs to watch") {
                IMDWatchPortfolioBuilder(store: store)
            }
            if store.watchlist.isEmpty {
                IMDCardSection("Watched activity") {
                    Text("Add an external 0x wallet, one or more #seat IDs, or both above to inspect watched work.")
                        .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            } else {
                watchedPortfolioSection(
                    at: now,
                    title: "Watched targets (\(store.watchlist.count.formatted()))",
                    subtitleSuffix: "inspect recent work",
                    footerNote: "Public listings omit wallet and seat IDs. "
                        + "Open any watched wallet or seat above to inspect its work."
                )
            }
        } else {
            ForEach(Array(page.sections.enumerated()), id: \.offset) { idx, sec in
                let key = "\(idx):\(sec.title)"
                if sec.collapsible {
                    let secID = "\(store.route):\(key)"
                    let open = Binding(
                        get: { expandedSections.contains(secID) },
                        set: {
                            if $0 { expandedSections.insert(secID) }
                            else { expandedSections.remove(secID) }
                        }
                    )
                    IMDVirtualGroupedRow(isFirst: true, isLast: !open.wrappedValue) {
                        DisclosureHeader(sec.title, isExpanded: open)
                    }
                    if open.wrappedValue {
                        virtualizedSectionRows(sec, at: now, sectionKey: key, startsCard: false)
                    }
                } else {
                    IMDVirtualSectionHeader(sec.title)
                    virtualizedSectionRows(sec, at: now, sectionKey: key, startsCard: true)
                }
            }
        }
    }

    private func queryBinding(for sectionKey: String) -> Binding<String> {
        Binding(
            get: { listQueries[sectionKey] ?? "" },
            set: { listQueries[sectionKey] = $0 }
        )
    }

    @ViewBuilder
    private func virtualizedSectionRows(
        _ sec: IMDPageSection,
        at now: Date,
        sectionKey: String,
        startsCard: Bool
    ) -> some View {
        let query = listQueries[sectionKey] ?? ""
        let trimmedQuery = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let filteredRows: [IMDListRow] = trimmedQuery.isEmpty ? sec.rows : sec.rows.filter { item in
            item.title.lowercased().contains(trimmedQuery)
                || item.detail.lowercased().contains(trimmedQuery)
                || item.status.lowercased().contains(trimmedQuery)
                || (item.copyValue?.lowercased().contains(trimmedQuery) ?? false)
        }
        let showFilter = !sec.rows.isEmpty && (sec.rows.count > 5 || !trimmedQuery.isEmpty)
        let hasMeta = sec.headline != nil || sec.progress != nil || !sec.facts.isEmpty
            || (sec.rows.isEmpty && sec.emptyText != nil) || showFilter
        let hasFooter = sec.footer != nil
        if hasMeta {
            IMDVirtualGroupedRow(
                isFirst: startsCard,
                isLast: filteredRows.isEmpty && !hasFooter
            ) {
                if let headline = sec.headline {
                    let loc = localizeTimestamps(headline)
                    Text(verbatim: loc).textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        .help(loc == headline ? "" : headline)
                }
                if let progress = sec.progress { progressBar(progress) }
                ForEach(Array(sec.facts.enumerated()), id: \.offset) { _, fact in
                    if let tone = fact.tone {
                        AdaptiveSplitRow {
                            Text(verbatim: fact.label).fixedSize(horizontal: false, vertical: true)
                        } trailing: {
                            CalmStatusLabel(fact.value, tone.tone)
                        }
                    } else if fact.copyable {
                        copyableRow(fact.label, fact.value, copyable: true)
                    } else {
                        let loc = localizeTimestamps(fact.value)
                        kvRow(
                            fact.label, loc, monospacedDigits: true,
                            tooltip: loc == fact.value ? nil : fact.value
                        )
                    }
                }
                if sec.rows.isEmpty, let empty = sec.emptyText {
                    Text(verbatim: empty).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                } else if showFilter {
                    IMDInlineFilterBar(
                        placeholder: "Filter \(sec.title.lowercased())…",
                        query: queryBinding(for: sectionKey),
                        shownCount: filteredRows.count,
                        totalCount: sec.rows.count
                    )
                    if filteredRows.isEmpty {
                        IMDEmptyFilterRow(message: "No items match this filter.") { listQueries[sectionKey] = "" }
                    }
                }
            }
        }
        ForEach(Array(filteredRows.enumerated()), id: \.offset) { idx, item in
            IMDVirtualGroupedRow(
                isFirst: startsCard && !hasMeta && idx == 0,
                isLast: !hasFooter && idx == filteredRows.count - 1
            ) {
                VStack(alignment: .leading, spacing: 3) {
                    row(
                        item.title, item.detail, item.status, item.tone.tone, item.target,
                        at: now, fullTitle: item.fullTitle, middleTruncateTitle: item.middleTruncate
                    )
                    if let label = item.copyLabel {
                        copyableRow(label, item.copyValue ?? "Unavailable", copyable: item.copyValue != nil)
                    }
                }
            }
        }
        if let footer = sec.footer {
            IMDVirtualGroupedRow(isFirst: startsCard && !hasMeta && filteredRows.isEmpty, isLast: true) {
                CaptionNote(footer)
            }
        }
    }

    @ViewBuilder
    private func progressBar(_ p: IMDProgress) -> some View {
        if p.total > 0 {
            let clamped = min(p.accepted, p.total)
            let over = p.accepted > p.total
            ProgressView(value: Double(clamped), total: Double(p.total)) {
                Text(verbatim: "\(p.unit.capitalized) accepted")
            } currentValueLabel: {
                Text(verbatim: "\(p.accepted.formatted()) of \(p.total.formatted())\(over ? " (over target)" : "")")
                    .monospacedDigit().foregroundStyle(over ? .orange : .secondary)
            }
            .tint(over ? .orange : .accentColor)
        }
    }

    private func localizeTimestamps(_ text: String) -> String {
        guard text.contains(" UTC") else { return text }
        return text.replacing(/\b(\d{4}-\d{2}-\d{2}) (\d{2}:\d{2}:\d{2}) UTC\b/) { m in
            imdDate("\(m.1)T\(m.2)Z")?.formatted(date: .abbreviated, time: .shortened) ?? String(m.0)
        }
    }

    private func iconBanner(_ text: String, systemImage: String, color: Color = .secondary) -> some View {
        Label {
            Text(verbatim: text).fixedSize(horizontal: false, vertical: true)
        } icon: { Image(systemName: systemImage) }
        .foregroundStyle(color)
    }

    private func kvRow(_ label: String, _ value: String, monospacedDigits: Bool = false, ltr: Bool = false, tooltip: String? = nil) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: label).font(.caption).foregroundStyle(.secondary)
            Group { if monospacedDigits { Text(verbatim: value).monospacedDigit() } else { Text(verbatim: value) } }
                .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                .help(tooltip ?? "").environment(\.layoutDirection, ltr ? .leftToRight : layoutDirection)
        }.padding(.vertical, 1)
    }

    private func copyableRow(_ label: String, _ value: String, copyable: Bool = true) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack {
                Text(verbatim: label).font(.caption).foregroundStyle(.secondary)
                Spacer()
                if copyable { CopyButton("Copy \(label)", side: 22, text: value) }
            }
            Text(verbatim: value).font(.caption.monospaced()).textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true).environment(\.layoutDirection, .leftToRight)
        }.padding(.vertical, 1)
    }

    private func row(
        _ title: String, _ detail: String, _ status: String, _ tone: Tone, _ target: IMDRoute?,
        at now: Date, fullTitle: Bool = false, middleTruncateTitle: Bool = false
    ) -> some View {
        let displayTitle = title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "Untitled" : title
        let detailText = localizeTimestamps(detail)
        return ResponsiveActionRow(alignment: .firstTextBaseline, minWidth: 180) {
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: displayTitle)
                    .lineLimit(fullTitle ? nil : (middleTruncateTitle ? 1 : 2))
                    .truncationMode(middleTruncateTitle ? .middle : .tail)
                    .fixedSize(horizontal: false, vertical: fullTitle)
                    .environment(\.layoutDirection, middleTruncateTitle ? .leftToRight : layoutDirection)
                    .help(Text(verbatim: displayTitle))
                Text(verbatim: detailText).font(.caption).monospacedDigit().foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true).help(detailText == detail ? "" : detail)
            }
        } actions: {
            AdaptiveSplitRow(spacing: 6, minSpacer: nil) {
                CalmStatusLabel(status, tone)
            } trailing: {
                if let target {
                    TMFlowLayout(spacing: 6) {
                        if case .wallet = store.route, case .worker = target {
                            let pinned = store.isWatched(target)
                            Button(pinned ? "Pinned" : "Pin Seat") { store.toggleWatch(target) }
                                .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                        }
                        let label = displayTitle == target.title ? "Inspect" : target.title
                        Button { store.show(target) } label: {
                            Text(verbatim: label).lineLimit(1).truncationMode(.middle)
                        }
                        .buttonStyle(.cloakPush).controlSize(.small)
                        .frame(minWidth: 0, maxWidth: actionButtonCap).fixedSize(horizontal: false, vertical: true)
                        .disabled(!store.canInspect(at: now))
                        .help(Text(verbatim: "Inspect \(target.title)"))
                        .accessibilityLabel(Text(verbatim: "Inspect \(target.title) · \(displayTitle)"))
                    }
                }
            }
        }
        .padding(.vertical, 2)
    }
}
