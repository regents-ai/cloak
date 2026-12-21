import AppKit
import CloakChat
import SwiftUI

struct PoidhWorkspaceView: View {
    let store: PoidhStore
    let projectID: UUID?
    let connection: WorkReadConnection
    let policy: PoidhPolicyContext
    let readLiveContext: @MainActor () -> PoidhLiveAuthContext
    let chatAvailable: Bool
    let onExternalURL: (URL) -> Void
    let onOpenPrivateFunds: () -> Void
    let openChat: (PoidhID, String?, URL?) -> Void

    private var networkNotice: String? {
        if let msg = connection.blockMessage { return msg }
        return connection == .needsTor ? "Start Tor to connect to POIDH." : nil
    }

    var body: some View {
        let activeRead = connection.canRead ? store.pending : nil
        PoidhBrowser(
            store: store,
            projectID: projectID,
            connection: connection,
            policy: policy,
            readLiveContext: readLiveContext,
            networkNotice: networkNotice,
            chatAvailable: chatAvailable,
            onExternalURL: onExternalURL,
            onOpenPrivateFunds: onOpenPrivateFunds,
            openChat: openChat
        )
        .onChange(of: projectID, initial: true) { _, id in store.proofProjectID = id }
        .onChange(of: connection, initial: true) { _, next in
            store.liveContextProvider = readLiveContext
            store.onNotifyEvent = { id, title, body, target in
                Notifier.shared.post(id: id, title: title, body: body, poidhTarget: target, category: .work)
            }
            store.connect(next)
            if next.canRead {
                store.autoLoadIfNeeded()
                store.startWatchtower(policyProvider: readLiveContext)
                Task { await store.refreshEthUsdPrice(network: .base, policy: readLiveContext().policy) }
            }
        }
        .task(id: activeRead) {
            if let activeRead { await store.load(activeRead) }
        }
        .task(id: policy.dataDir) {
            await store.refreshWalletStatus(policy: policy)
        }
        .onChange(
            of: UnifiedAgentProposalsStore.shared.snapshot.items
                .filter { $0.domainId == "poidh" }
                .map(\.id)
        ) { _, _ in
            Task { await store.refreshOps(policy: readLiveContext().policy) }
        }
        .onDisappear { store.connect(.hidden) }
    }
}

struct PoidhBrowser: View {
    @Bindable var store: PoidhStore
    let projectID: UUID?
    let connection: WorkReadConnection
    let policy: PoidhPolicyContext
    let readLiveContext: @MainActor () -> PoidhLiveAuthContext
    let networkNotice: String?
    let chatAvailable: Bool
    let onExternalURL: (URL) -> Void
    let onOpenPrivateFunds: () -> Void
    let openChat: (PoidhID, String?, URL?) -> Void

    @State private var activeTab: PoidhWorkspaceTab = .discover
    @State private var activeActionSheet: PoidhActionSheetMode?
    @State private var lightboxItem: PoidhMediaPreviewItem?
    @State private var compactCompareIndex = 0
    @State private var claimsQueries: [PoidhID: String] = [:]
    @State private var expandedBodies: Set<String> = []
    @State private var dropTargeted = false

    private var busy: Bool { store.request != nil }
    private func validDate(_ d: Date) -> Date? { d.timeIntervalSince1970 >= 1_577_836_800 ? d : nil }

    private var walletAttentionCount: Int {
        store.pendingAgentProposals.count + store.totalWithdrawableCount
    }

    private func scheduleDates(review: [PoidhBounty]) -> [Date] {
        let now = Date.now
        guard connection != .hidden else { return [now] }
        var dates = [now]
        if let staleAt = store.page?.received.addingTimeInterval(600), staleAt > now {
            dates.append(staleAt)
        }
        let deadlines = (review.isEmpty ? store.results : review)
            .compactMap { resolvedStage(for: $0) == .voting && !$0.detailUnavailable ? resolvedVoteDeadline(for: $0) : nil }
            .filter { $0 > now }
        if let nextDeadline = deadlines.min() { dates.append(nextDeadline) }
        return dates.sorted()
    }

    var body: some View {
        let review = store.review
        TimelineView(.explicit(scheduleDates(review: review))) { tick in
            GeometryReader { area in
                let compact = area.size.width < 700
                VStack(spacing: 0) {
                    header(review, compact: compact, now: tick.date)
                    Divider()
                    if !store.pendingAgentProposals.isEmpty {
                        agentProposalsBanner
                        Divider()
                    }
                    if activeTab == .discover && !review.isEmpty {
                        if compact && review.count == 2 {
                            Picker("Compare bounty", selection: $compactCompareIndex) {
                                Text("Pinned").tag(0)
                                Text("Focused").tag(1)
                            }
                            .pickerStyle(.segmented)
                            .labelsHidden()
                            .padding(.horizontal, 16)
                            .padding(.vertical, 8)
                            inspector(review[min(compactCompareIndex, 1)], compact: compact, now: tick.date)
                        } else {
                            HStack(alignment: .top, spacing: 0) {
                                ForEach(review) { bounty in
                                    if bounty.id != review.first?.id { Divider() }
                                    inspector(bounty, compact: compact, now: tick.date)
                                }
                            }
                        }
                    } else {
                        switch activeTab {
                        case .discover:
                            discovery(compact: compact, now: tick.date)
                        case .myPoidh:
                            PoidhMyProfileTabView(
                                store: store,
                                policy: policy,
                                readLiveContext: readLiveContext,
                                networkNotice: networkNotice,
                                onInspectBountyLink: { link in
                                    activeTab = .discover
                                    store.focus = nil
                                    store.query = link
                                    if case .success(let id) = store.lookup, networkNotice == nil {
                                        store.start(.detail(id))
                                    }
                                },
                                onPreviewMedia: { lightboxItem = $0 }
                            )
                        case .post:
                            PoidhPostTabView(
                                store: store,
                                policy: policy,
                                networkNotice: networkNotice,
                                onCreateNew: { activeActionSheet = .createBounty(draft: nil) },
                                onOpenDraft: { draft in activeActionSheet = .createBounty(draft: draft) },
                                onOpenWallet: { activeTab = .wallet }
                            )
                        case .wallet:
                            PoidhWalletTabView(
                                store: store,
                                policy: policy,
                                readLiveContext: readLiveContext,
                                networkNotice: networkNotice,
                                onWithdraw: { net, amt in activeActionSheet = .withdraw(network: net, amountEth: amt) },
                                onReviewProposal: { op in activeActionSheet = .reviewProposal(op: op) },
                                onOpenPrivateFunds: onOpenPrivateFunds
                            )
                        }
                    }
                }
            }
        }
        .buttonStyle(.cloakPush)
        .onChange(of: store.focus) { _, _ in
            compactCompareIndex = 0
            store.clearProof()
        }
        .onChange(of: policy) { _, _ in store.clearProof() }
        .onReceive(NotificationCenter.default.publisher(for: .cloakPoidhNotificationTarget)) { note in
            guard let target = note.object as? String else { return }
            handleNotificationTarget(target)
        }
        .sheet(item: $activeActionSheet) { sheetMode in
            PoidhTransactionReviewSheet(
                store: store,
                mode: sheetMode,
                projectID: projectID,
                policy: policy,
                connection: connection,
                readLiveContext: readLiveContext,
                onOpenPinningSetup: { activeTab = .wallet },
                onOpenPrivateFunds: onOpenPrivateFunds
            )
        }
        .sheet(item: $lightboxItem) { item in
            PoidhMediaLightboxSheet(item: item, onOpenExternal: onExternalURL)
        }
    }

    private func handleNotificationTarget(_ target: String) {
        guard activeActionSheet == nil, !store.executingTx, !store.preparingTx else { return }
        if target == "wallet" {
            activeTab = .wallet
            store.focus = nil
        } else if target.hasPrefix("proposal:") {
            let opID = String(target.dropFirst("proposal:".count))
            Task {
                await store.refreshOps(policy: readLiveContext().policy)
                guard activeActionSheet == nil, !store.executingTx else { return }
                let liveEpoch = AgentHomeStore.shared.livePolicy?.policyEpoch ?? store.walletStatus?.livePolicyEpoch
                if let op = store.ops.first(where: { $0.opId == opID && $0.status == .prepared && !$0.isExpired && !$0.isPolicyEpochDrifted(livePolicyEpoch: liveEpoch) }) {
                    activeActionSheet = .reviewProposal(op: op)
                } else {
                    activeTab = .wallet
                }
            }
        } else if let id = try? PoidhID(link: target) {
            activeTab = .discover
            store.focus = nil
            store.start(.detail(id))
        }
    }

    // MARK: - Header & Navigation Tabs

    private func header(_ review: [PoidhBounty], compact: Bool, now: Date) -> some View {
        let inspecting = activeTab == .discover && !review.isEmpty
        return VStack(alignment: .leading, spacing: 10) {
            AdaptiveSplitRow(spacing: 10) {
                HStack(spacing: 10) {
                    if inspecting {
                        Button { store.focus = nil; store.failure = nil } label: {
                            Label("Back", systemImage: "chevron.backward")
                        }
                        .keyboardShortcut(.escape, modifiers: [])
                        .disabled(busy)
                        .fixedSize()
                    }
                    Text(inspecting ? (review.count == 2 ? "Compare Bounties" : "POIDH Bounty") : "POIDH")
                        .font(.headline)
                        .accessibilityAddTraits(.isHeader)
                    if !compact { statusStrip(now: now, review: review) }
                }
            } trailing: {
                TMFlowLayout(spacing: 8) {
                    if busy {
                        ProgressView().controlSize(.small)
                        Button("Cancel") { store.cancel() }.fixedSize()
                    } else if !inspecting {
                        if activeTab == .discover && !store.isLink && networkNotice == nil {
                            Button {
                                store.start(.recent)
                            } label: {
                                Label(store.page == nil ? "Load Bounties" : "Refresh", systemImage: "arrow.clockwise")
                            }
                            .fixedSize()
                            .accessibilityIdentifier("cloak.poidh.load")
                        }
                        let offlineDraft = networkNotice != nil || store.walletStatus?.configured != true
                        Button {
                            activeActionSheet = .createBounty(draft: nil)
                        } label: {
                            Label(offlineDraft ? "Draft Bounty" : "New Bounty", systemImage: "plus")
                        }
                        .buttonStyle(.cloakProminent)
                        .fixedSize()
                    }
                }
            }

            if !inspecting {
                Picker("POIDH section", selection: $activeTab) {
                    ForEach(PoidhWorkspaceTab.allCases) { tab in
                        let badge = tab == .wallet ? walletAttentionCount : (tab == .post ? store.drafts.count : 0)
                        Text(verbatim: badge > 0 ? "\(tab.rawValue) (\(badge.formatted()))" : tab.rawValue).tag(tab)
                    }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
            }

            if compact { statusStrip(now: now, review: review) }

            if let save = store.saves.notice(for: projectID) {
                let status = switch save.state {
                case .preparing: "Preparing clean copy…"
                case .saving: "Saving copy…"
                case .finished(let message): message
                }
                AdaptiveSplitRow(alignment: .top) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: "\(save.bounty.label) · \(status)").fixedSize(horizontal: false, vertical: true)
                        Text(verbatim: save.destination).lineLimit(1).truncationMode(.middle)
                            .environment(\.layoutDirection, .leftToRight).help(save.destination)
                    }
                    .font(.caption)
                    .accessibilityElement(children: .combine)
                } trailing: {
                    if store.savingProof {
                        ProgressView().controlSize(.small)
                    } else {
                        Button("Dismiss") { store.saves.dismiss(for: projectID) }.controlSize(.small)
                    }
                }
            } else if store.savingProof {
                Text("A proof copy is being saved in another project.").font(.caption)
            }

            if connection == .needsTor {
                InlineStartTorBanner(message: "Start Tor to browse and verify POIDH bounties.")
            } else if case .blocked(let offline, let disallowed, _) = connection, let reason = connection.blockMessage {
                WorkBlockedBanner(offline: offline, disallowed: disallowed, message: reason, compact: compact)
            } else if let failure = store.failure {
                AdaptiveSplitRow(alignment: .top) {
                    Label("\(failure.read.label) · \(failure.reason.rawValue)", systemImage: "exclamationmark.triangle")
                        .fixedSize(horizontal: false, vertical: true)
                } trailing: {
                    TMFlowLayout(spacing: 6) {
                        if failure.reason != .oversized {
                            Button("Retry") { store.start(failure.read) }.fixedSize()
                        }
                        Button("Dismiss") { store.failure = nil }.fixedSize()
                    }.controlSize(.small)
                }
            }
        }
        .font(.callout)
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.bar)
    }

    private func statusStrip(now: Date, review: [PoidhBounty]) -> some View {
        let statuses = review.compactMap { store.verifications[$0.id]?.status }
        let allVerified = !review.isEmpty && statuses.count == review.count && statuses.allSatisfy { $0 == "verified" }
        let anyMismatch = statuses.contains("mismatch")
        return TMFlowLayout(spacing: 6) {
            connection.statusPill.fixedSize()
            if let rate = store.primaryEthUsdRate, let formatted = PoidhMoney.formatUSD(rate) {
                Text("ETH \(formatted)")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 2)
                    .background(Color.primary.opacity(0.05), in: Capsule())
                    .fixedSize()
            }
            if let page = store.page, networkNotice != nil || store.failure != nil || now.timeIntervalSince(page.received) >= 600 {
                let stamp = validDate(page.received).map { "Updated \($0.formatted(date: .omitted, time: .shortened))" } ?? "Cached"
                CalmStatusLabel(stamp, .attention).fixedSize()
            }
            if allVerified {
                CalmStatusLabel("Chain-verified", .ready, symbol: "checkmark.shield").fixedSize()
            } else if anyMismatch {
                CalmStatusLabel("Chain mismatch", .blocked, symbol: "exclamationmark.triangle").fixedSize()
            }
        }
    }

    // MARK: - Agent Proposals Inbox Strip

    private var agentProposalsBanner: some View {
        let count = store.pendingAgentProposals.count
        let liveEpoch = AgentHomeStore.shared.livePolicy?.policyEpoch ?? store.walletStatus?.livePolicyEpoch
        return VStack(alignment: .leading, spacing: 6) {
            ForEach(store.pendingAgentProposals.prefix(3)) { prop in
                let staleEpoch = prop.isPolicyEpochDrifted(livePolicyEpoch: liveEpoch)
                let blocked = prop.isExpired || staleEpoch
                AdaptiveSplitRow(spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        TMFlowLayout(spacing: 6) {
                            CalmStatusLabel(
                                prop.isExpired ? "Expired Proposal" : (staleEpoch ? "Stale Epoch" : "Agent Proposal"),
                                prop.isExpired ? .off : (staleEpoch ? .blocked : .attention),
                                symbol: "sparkles"
                            ).fixedSize()
                            Text(verbatim: "\(prop.actionLabel) · \(prop.network.capitalized)")
                                .font(.callout.weight(.semibold))
                            if let by = prop.proposedBy {
                                Text("from \(by)").font(.caption).foregroundStyle(.secondary)
                            }
                        }
                        if let rationale = prop.proposalRationale, !rationale.isEmpty {
                            Text(verbatim: rationale)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(2)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                } trailing: {
                    HStack(spacing: 6) {
                        if !blocked {
                            Button("Review & Sign…") { activeActionSheet = .reviewProposal(op: prop) }
                                .buttonStyle(.cloakProminent)
                                .controlSize(.small)
                                .fixedSize()
                        }
                        Button("Dismiss") {
                            Task { await store.dismissPreparedOp(prop.opId, policy: readLiveContext().policy) }
                        }
                        .controlSize(.small)
                        .fixedSize()
                    }
                }
            }
            if count > 3 {
                Button("View all \(count.formatted()) proposals in Wallet…") { activeTab = .wallet }
                    .buttonStyle(.link)
                    .font(.caption)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.orange.opacity(0.08))
    }

    // MARK: - Discover Tab

    private func discovery(compact: Bool, now: Date) -> some View {
        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 8) {
                AdaptiveSplitRow(minSpacer: nil) {
                    TextField(
                        compact ? "Search bounties or paste a poidh.xyz link" : "Search titles, requirements, albums, or paste a https://poidh.xyz/… link",
                        text: $store.query
                    )
                    .textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("cloak.poidh.search")
                } trailing: {
                    TMFlowLayout(spacing: 8) {
                        if !store.search.isEmpty {
                            Button("Clear") { store.query = ""; store.failure = nil }.fixedSize()
                        }
                        if store.isLink {
                            if case .success(let id) = store.lookup, networkNotice == nil {
                                Button("Open \(id.label)") {
                                    store.focus = nil
                                    store.start(.detail(id))
                                }
                                .buttonStyle(.cloakProminent)
                                .fixedSize()
                            }
                        } else {
                            Picker("Network", selection: $store.network) {
                                Text("All chains").tag(PoidhID.Network?.none)
                                ForEach(PoidhID.Network.allCases) { Text($0.name).tag(Optional($0)) }
                            }
                            .labelsHidden()
                            .fixedSize()
                            Picker("Sort", selection: $store.sortOrder) {
                                ForEach(PoidhSortOrder.allCases) { Text($0.rawValue).tag($0) }
                            }
                            .labelsHidden()
                            .fixedSize()
                        }
                    }
                }

                if !store.isLink {
                    let albums: [String] = {
                        var list = Array(store.availableAlbums.prefix(8))
                        if let active = store.albumFilter,
                           !list.contains(where: { $0.caseInsensitiveCompare(active) == .orderedSame })
                        {
                            list.insert(active, at: 0)
                        }
                        return list
                    }()
                    let hasFilters = !store.search.isEmpty || store.network != nil || store.kindFilter != .all || store.albumFilter != nil
                    TMFlowLayout(spacing: 8, lineSpacing: 6) {
                        Picker("Kind filter", selection: $store.kindFilter) {
                            ForEach(PoidhKindFilter.allCases) { filter in
                                Text(filter.rawValue).tag(filter)
                            }
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        .controlSize(.small)
                        .fixedSize()
                        if !albums.isEmpty {
                            Divider().frame(height: 16)
                            ForEach(albums, id: \.self) { album in
                                let on = store.albumFilter?.caseInsensitiveCompare(album) == .orderedSame
                                Button {
                                    store.albumFilter = on ? nil : album
                                } label: {
                                    Text(on ? "/\(album) ×" : "/\(album)")
                                        .font(.caption.weight(on ? .semibold : .regular))
                                        .foregroundStyle(on ? Color.primary : Color.secondary)
                                        .lineLimit(1)
                                        .truncationMode(.tail)
                                        .frame(maxWidth: 150, alignment: .leading)
                                        .padding(.horizontal, 8)
                                        .padding(.vertical, 3)
                                        .background(
                                            on ? Color(nsColor: .controlBackgroundColor) : Color.primary.opacity(0.045),
                                            in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                                        )
                                        .overlay(
                                            RoundedRectangle(cornerRadius: 6, style: .continuous)
                                                .strokeBorder(Color.primary.opacity(on ? 0.18 : 0.08), lineWidth: 0.75)
                                        )
                                }
                                .buttonStyle(.plain)
                                .help("/\(album)")
                            }
                        }
                        if hasFilters {
                            Button("Reset", action: resetFilters).controlSize(.small).fixedSize()
                        }
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .disabled(busy || (networkNotice != nil && store.page == nil))

            if let id = store.pin {
                AdaptiveSplitRow(spacing: 8) {
                    HStack(spacing: 8) {
                        Label("Pinned: \(id.label)", systemImage: "pin.fill")
                            .font(.caption.weight(.medium))
                            .monospacedDigit()
                            .fixedSize()
                        if let pin = store.pinned {
                            Text(verbatim: pin.displayTitle)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                                .help(pin.displayTitle)
                        }
                    }
                } trailing: {
                    Button("Unpin") { store.pin = nil }.controlSize(.small).disabled(busy).fixedSize()
                }
                .padding(.horizontal, 16)
                .padding(.bottom, 8)
            } else if let id = store.removedPin {
                AdaptiveSplitRow(alignment: .top) {
                    Text(verbatim: "\(id.label) is no longer in the open feed. Look it up directly to check its status.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } trailing: {
                    if networkNotice == nil {
                        Button("Open \(id.label)") { store.start(.detail(id)) }.controlSize(.small).disabled(busy).fixedSize()
                    }
                }
                .padding(.horizontal, 16)
                .padding(.bottom, 8)
            }

            Divider()

            if let ws = store.walletStatus, !ws.configured {
                discoverSetupStrip(
                    "Browsing works without a wallet. Create a local POIDH EOA to claim bounties, "
                        + "post on chain, or approve agent proposals."
                ) {
                    PoidhCreateWalletButton(store: store, policy: policy, prominent: false, small: true)
                }
            } else if store.allLoadedBalancesZero {
                discoverSetupStrip(
                    "Your POIDH wallet has 0 ETH across checked chains — fund it on Base or Arbitrum "
                        + "(gas <$0.01) to submit claims or post bounties."
                ) {
                    Button("Open Wallet & Fund…") { activeTab = .wallet }.controlSize(.small).fixedSize()
                }
            }

            if store.isLink {
                linkNotice.frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if let page = store.page {
                let results = store.results
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 12) {
                        if results.isEmpty {
                            VStack(alignment: .leading, spacing: 8) {
                                Text(page.rows.isEmpty
                                     ? "No open v3 bounties returned right now. Try refreshing or pasting a POIDH link."
                                     : "No bounties match these filters.")
                                    .font(.callout)
                                    .foregroundStyle(.secondary)
                                if !page.rows.isEmpty {
                                    Button("Clear filters", action: resetFilters)
                                }
                            }
                            .padding(.vertical, 24)
                        } else {
                            AdaptiveSplitRow(spacing: 8) {
                                Text(results.count == 1 ? "1 open bounty" : "\(results.count.formatted()) open bounties")
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(.secondary)
                                    .monospacedDigit()
                            } trailing: {
                                if !page.exclusions.isEmpty {
                                    Text("Filtered out: \(page.exclusions)")
                                        .font(.caption2)
                                        .foregroundStyle(.tertiary)
                                }
                            }

                            let columns = compact
                                ? [GridItem(.flexible())]
                                : [GridItem(.adaptive(minimum: 320, maximum: 540), spacing: 12)]
                            LazyVGrid(columns: columns, alignment: .leading, spacing: 12) {
                                ForEach(results) { bounty in
                                    PoidhBountyCard(
                                        bounty: bounty,
                                        ethUsdRate: store.ethUsdRates[bounty.id.network]?.priceUsd ?? store.primaryEthUsdRate,
                                        isPinned: store.pin == bounty.id,
                                        hasPin: store.pin != nil,
                                        isVerified: store.verifications[bounty.id]?.status == "verified",
                                        busy: busy,
                                        now: now,
                                        onPin: { store.pin = store.pin == bounty.id ? nil : bounty.id },
                                        onInspect: {
                                            store.failure = nil
                                            store.focus = bounty.id
                                        }
                                    )
                                }
                            }

                            if let cursor = page.nextCursor, networkNotice == nil {
                                HStack {
                                    Spacer()
                                    Button(busy ? "Loading more…" : "Load More Bounties") {
                                        store.start(.more(cursor: cursor))
                                    }
                                    .disabled(busy)
                                    .fixedSize()
                                    Spacer()
                                }
                                .padding(.top, 4)
                            }
                        }
                    }
                    .padding(16)
                }
            } else if busy {
                VStack(spacing: 10) {
                    ProgressView()
                    Text("Loading live POIDH v3 bounties…")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ContentUnavailableView(
                    "POIDH Proof Bounties",
                    systemImage: "photo.on.rectangle.angled",
                    description: Text("Browse visual proof bounties on Base, Arbitrum, and Ethereum, verify payouts on chain, and submit EXIF-scrubbed claims with Touch ID.")
                )
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    private var linkNotice: some View {
        let message = switch store.lookup {
        case .success(let id): networkNotice == nil
            ? "Open \(id.label) directly to inspect claims, photos, discussion, and live v3 contract state."
            : "Connect to read \(id.label)."
        case .failure(let reason): reason.rawValue
        }
        return ContentUnavailableView("POIDH Bounty Link", systemImage: "link", description: Text(verbatim: message))
    }

    // MARK: - Bounty Inspector (Auto-Hydrated, Visual Claims Gallery, Full Discussion, Proof Airlock)

    private func inspector(_ bounty: PoidhBounty, compact: Bool, now: Date) -> some View {
        let rate = store.ethUsdRates[bounty.id.network]?.priceUsd ?? store.primaryEthUsdRate
        let usdLabel = PoidhMoney.usdLabel(amountWei: bounty.amountWei, indexedPriceUsd: bounty.priceUsd, ethUsdRate: rate)

        return VStack(alignment: .leading, spacing: 10) {
            AdaptiveSplitRow(alignment: .top, spacing: 10) {
                VStack(alignment: .leading, spacing: 4) {
                    TMFlowLayout(spacing: 8, lineSpacing: 4) {
                        PoidhChainDot(network: bounty.id.network)
                        stagePill(bounty, now: now)
                        CalmStatusLabel(bounty.kind, bounty.multiplayer ? .working : .off).fixedSize()
                        if let album = bounty.album { PoidhAlbumTag(album: album) }
                        if let v = store.verifications[bounty.id] {
                            CalmStatusLabel(
                                v.status == "verified" ? "Verified on \(bounty.id.network.name)" : (v.status == "mismatch" ? "Chain mismatch" : "Not on chain"),
                                v.status == "verified" ? .ready : (v.status == "mismatch" ? .blocked : .attention),
                                symbol: v.status == "verified" ? "checkmark.shield" : "exclamationmark.triangle"
                            ).fixedSize()
                        } else if store.verifyingIDs.contains(bounty.id) {
                            HStack(spacing: 4) {
                                ProgressView().controlSize(.mini)
                                Text("Verifying on chain…").font(.caption2).foregroundStyle(.secondary)
                            }
                        }
                    }
                    Text(verbatim: bounty.displayTitle)
                        .font(.title3.weight(.semibold))
                        .fixedSize(horizontal: false, vertical: true)
                }
            } trailing: {
                VStack(alignment: .trailing, spacing: 2) {
                    if let usdLabel {
                        Text(usdLabel).font(.title2.weight(.bold)).monospacedDigit()
                        Text(bounty.compactReward).font(.caption).monospacedDigit().foregroundStyle(.secondary)
                    } else {
                        Text(bounty.compactReward).font(.title3.weight(.bold)).monospacedDigit()
                    }
                    if networkNotice == nil {
                        Button("Refresh") {
                            store.start(.detail(bounty.id))
                            Task {
                                let live = readLiveContext().policy
                                await store.verifyOnChain(bounty, policy: live)
                                await store.loadOnChainClaims(for: bounty.id, policy: live)
                            }
                        }
                        .controlSize(.mini)
                        .disabled(busy)
                        .fixedSize()
                    }
                }
                .fixedSize()
            }

            Divider()

            ScrollView {
                LazyVStack(alignment: .leading, spacing: 14) {
                    if let v = store.verifications[bounty.id], v.status != "verified" {
                        ForEach(Array(v.mismatches.enumerated()), id: \.offset) { _, msg in
                            InlineNoticeBanner(msg, tone: .attention)
                        }
                    } else if let err = store.verificationErrors[bounty.id] {
                        Text(verbatim: "Chain verification error: \(err)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }

                    VStack(alignment: .leading, spacing: 6) {
                        Text(bounty.decision)
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        if !bounty.requirements.isEmpty {
                            clampedBody(bounty.requirements, key: "req:\(bounty.id.label)", limit: 2_000)
                        }
                        TMFlowLayout(spacing: 8, lineSpacing: 4) {
                            Text("Issuer: \(PoidhMoney.shortAddress(bounty.issuer))")
                                .font(.caption.monospaced())
                                .foregroundStyle(.secondary)
                                .help(bounty.issuer)
                                .environment(\.layoutDirection, .leftToRight)
                            Text("· v3 #\(bounty.id.contractID.formatted())")
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(.tertiary)
                            if networkNotice == nil {
                                Button {
                                    onExternalURL(bounty.id.url)
                                } label: {
                                    HStack(spacing: 3) {
                                        Text("View on poidh.xyz")
                                        Image(systemName: "arrow.up.right")
                                            .font(.caption2.weight(.semibold))
                                            .flipsForRightToLeftLayoutDirection(true)
                                            .accessibilityHidden(true)
                                    }
                                }
                                .buttonStyle(.link)
                                .font(.caption)
                                .help("Opens on poidh.xyz in your browser after confirmation.")
                            }
                        }
                    }

                    let effectiveStage = resolvedStage(for: bounty)
                    let isIssuer = isPoidhIssuerWallet(bounty)
                    if effectiveStage == .open && !bounty.detailUnavailable {
                        if isIssuer {
                            issuerGuidanceStrip(bounty)
                        } else {
                            proofAirlockStrip(bounty)
                        }
                    }

                    if !bounty.indexedClaims.isEmpty {
                        claimsGallerySection(bounty, effectiveStage: effectiveStage, compact: compact)
                    }

                    if let claimsPage = store.claimPages[bounty.id],
                       bounty.indexedClaims.isEmpty || claimsPage.items.count > bounty.indexedClaims.count || claimsPage.hasMore
                    {
                        onChainClaimsFallbackSection(bounty, effectiveStage: effectiveStage, page: claimsPage)
                    }

                    if !bounty.comments.isEmpty {
                        Divider()
                        PoidhCommentsSection(comments: bounty.comments, now: now)
                    }
                }
                .frame(maxWidth: 820, alignment: .leading)
                .padding(.bottom, 12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .textSelection(.enabled)
            }
            .scrollIndicators(.visible)

            Divider()

            inspectorActionFooter(bounty, now: now)
        }
        .padding(16)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .task(id: "\(bounty.id.label)|\(bounty.claimCount ?? -1)|\(bounty.received.timeIntervalSinceReferenceDate)|\(networkNotice == nil)") {
            await store.autoHydrate(bounty, policy: readLiveContext().policy)
        }
    }

    // MARK: - Proof Airlock + Local Vision Proof Coach

    @ViewBuilder
    private func issuerGuidanceStrip(_ bounty: PoidhBounty) -> some View {
        let hasExternal = store.verifications[bounty.id]?.everHadExternalContributor ?? bounty.contributors
        let loadingClaims = store.loadingClaimsIDs.contains(bounty.id)
        let moreClaims = store.claimPages[bounty.id]?.hasMore == true
        VStack(alignment: .leading, spacing: 6) {
            Label("You Created This Bounty", systemImage: "person.badge.shield.checkmark")
                .font(.subheadline.weight(.semibold))
            Text(
                bounty.multiplayer && hasExternal
                    ? "External contributors joined this open pool — pick a claim below to start a "
                        + "48-hour stake-weighted vote, or cancel to refund contributors."
                    : "Issuers cannot claim their own bounty. Review proofs below to accept a winner directly, or cancel to refund."
            )
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
            if loadingClaims {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.mini)
                    Text("Matching on-chain claim IDs so winner/vote actions unlock…")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            } else if moreClaims && networkNotice == nil {
                Button("Load more on-chain claims to match all proofs") {
                    Task { await store.loadOnChainClaims(for: bounty.id, policy: readLiveContext().policy, loadMore: true) }
                }
                .controlSize(.small)
                .disabled(busy)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
    }

    @ViewBuilder
    private func proofAirlockStrip(_ bounty: PoidhBounty) -> some View {
        let hasProof = store.proofProjectID == projectID && store.proofBountyID == bounty.id
        VStack(alignment: .leading, spacing: 8) {
            AdaptiveSplitRow(spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Label("Local Proof Airlock & Vision Coach", systemImage: "camera.metering.spot")
                        .font(.subheadline.weight(.semibold))
                    Text("Drop a photo from Finder or iPhone Mesh to strip EXIF/GPS locally, check for leaks, or grade it with Local Vision before submitting.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            } trailing: {
                let checking = hasProof && store.checkingProof && !store.savingProof
                Button(checking ? "Checking…" : "Choose Proof File…") { pickProofFile(for: bounty) }
                    .controlSize(.small)
                    .disabled(busy || store.checkingProof)
                    .fixedSize()
            }

            if hasProof {
                if let proof = store.proofReview {
                    proofReviewCard(proof.report, bounty: bounty, sourcePath: proof.sourcePath)
                } else if let err = store.proofError {
                    Text(verbatim: err).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .padding(12)
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(dropTargeted ? Color.accentColor.opacity(0.08) : Color.primary.opacity(0.03))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(
                    dropTargeted ? Color.accentColor : Color.primary.opacity(0.1),
                    style: StrokeStyle(lineWidth: dropTargeted ? 1.5 : 1, dash: [5, 3])
                )
        )
        .onDrop(of: [.fileURL], isTargeted: $dropTargeted) { providers in
            handleProofDrop(providers: providers, for: bounty)
        }
    }

    @ViewBuilder
    private func proofReviewCard(_ report: PoidhProofFileReportDTO, bounty: PoidhBounty, sourcePath: String) -> some View {
        let fields = report.metadataReport.removedFields
        VStack(alignment: .leading, spacing: 6) {
            TMFlowLayout(spacing: 6) {
                CalmStatusLabel(
                    !report.ready ? "Blocked" : (report.leakScan.binaryUnscanned ? "Metadata scrubbed" : "Clean · Ready"),
                    !report.ready ? .blocked : .ready
                ).fixedSize()
                Text(verbatim: "\(report.fileName) (\(report.format))")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .environment(\.layoutDirection, .leftToRight)
            }
            if !fields.isEmpty {
                let extra = fields.count > 6 ? " +\((fields.count - 6).formatted()) more" : ""
                Text(verbatim: "Automatically stripped: \(fields.prefix(6).joined(separator: ", "))\(extra)")
                    .font(.caption)
                    .foregroundStyle(.green)
                    .fixedSize(horizontal: false, vertical: true)
            }
            ForEach(Array(report.blockers.enumerated()), id: \.offset) { _, blocker in
                Text(verbatim: blocker).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
            }
            if report.ready {
                TMFlowLayout(spacing: 8) {
                    Button("Submit Claim with This File…") {
                        openCreateClaimSheet(for: bounty, attachedPath: sourcePath)
                    }
                    .buttonStyle(.cloakProminent)
                    .controlSize(.small)
                    .disabled(busy)
                    .fixedSize()

                    if report.isVisionImageFormat {
                        Button {
                            Task {
                                let cleanURL = await store.exportScrubbedTempCopy(
                                    for: bounty,
                                    sourcePath: sourcePath,
                                    policy: readLiveContext().policy
                                )
                                openChat(bounty.id, bounty.visionReviewPrompt(fileName: report.fileName), cleanURL)
                            }
                        } label: {
                            Label("Grade with Local Vision", systemImage: "eye")
                        }
                        .controlSize(.small)
                        .disabled(busy || !chatAvailable)
                        .fixedSize()
                        .help(chatAvailable
                              ? "Exports a scrubbed copy and opens an isolated local Vision chat with "
                                  + "the bounty rubric (zero cloud upload)."
                              : "Download a local model in Local -> Models to use Local Vision grading.")
                    }

                    Button("Save Clean Copy…") {
                        saveProofCopy(for: bounty, sourcePath: sourcePath, suggestedName: report.fileName)
                    }
                    .controlSize(.small)
                    .disabled(busy || store.checkingProof)
                    .fixedSize()
                }
            }
        }
        .padding(.top, 4)
    }

    // MARK: - Claims Photo Gallery & Fallback On-Chain List

    @ViewBuilder
    private func claimsGallerySection(_ bounty: PoidhBounty, effectiveStage: PoidhBounty.Stage, compact: Bool) -> some View {
        let isIssuer = isPoidhIssuerWallet(bounty)
        let hasExternal = store.verifications[bounty.id]?.everHadExternalContributor ?? bounty.contributors
        let cols = compact ? [GridItem(.flexible())] : [GridItem(.adaptive(minimum: 220, maximum: 320), spacing: 12)]
        let queryBinding = Binding(
            get: { claimsQueries[bounty.id] ?? "" },
            set: { claimsQueries[bounty.id] = $0 }
        )
        let q = (claimsQueries[bounty.id] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let shownClaims = q.isEmpty ? bounty.indexedClaims : bounty.indexedClaims.filter { c in
            c.displayTitle.lowercased().contains(q)
                || c.description.lowercased().contains(q)
                || c.displayAuthor.lowercased().contains(q)
                || c.issuerAddress.lowercased().contains(q)
        }
        Divider()
        LazyVStack(alignment: .leading, spacing: 8) {
            Text(bounty.indexedClaims.count == 1 ? "Submitted Proof (1)" : "Submitted Proofs (\(bounty.indexedClaims.count.formatted()))")
                .font(.headline)
                .monospacedDigit()
            PoidhInlineFilterBar(
                prompt: "Filter proofs by title, author, or description",
                query: queryBinding,
                shownCount: shownClaims.count,
                totalCount: bounty.indexedClaims.count
            )
            if shownClaims.isEmpty && !bounty.indexedClaims.isEmpty {
                PoidhEmptyFilterRow(message: "No submitted proofs match this filter.") { claimsQueries[bounty.id] = "" }
            }
            LazyVGrid(columns: cols, alignment: .leading, spacing: 12) {
                ForEach(shownClaims) { claim in
                    let uri = claim.uri ?? ""
                    let onChainMatch = matchOnChainClaimID(for: claim, in: bounty)
                    let canAct = isIssuer
                        && effectiveStage == .open
                        && !claim.isAccepted
                        && networkNotice == nil
                        && onChainMatch != nil
                    let canAccept = canAct && (!bounty.multiplayer || !hasExternal)
                    let canVote = canAct && bounty.multiplayer
                    PoidhClaimGalleryCard(
                        claim: claim,
                        media: uri.isEmpty ? nil : store.claimMedia[uri],
                        loadingMedia: !uri.isEmpty && store.loadingMediaURIs.contains(uri),
                        mediaError: uri.isEmpty ? nil : store.mediaErrors[uri],
                        canAccept: canAccept,
                        canStartVote: canVote,
                        busy: busy,
                        onRetryMedia: {
                            Task { await store.retryClaimMedia(uri: uri, policy: readLiveContext().policy) }
                        },
                        onPreview: { lightboxItem = $0 },
                        onAccept: {
                            guard let cid = onChainMatch else { return }
                            openAcceptClaimSheet(bounty, claimID: cid)
                        },
                        onStartVote: {
                            guard let cid = onChainMatch else { return }
                            openStartVoteSheet(bounty, claimID: cid)
                        }
                    )
                    .task(id: "\(uri)|\(networkNotice == nil)") {
                        if !uri.isEmpty && networkNotice == nil {
                            await store.loadClaimMedia(uri: uri, policy: readLiveContext().policy)
                        }
                    }
                }
            }
        }
    }

    private func matchOnChainClaimID(for claim: PoidhIndexedClaim, in bounty: PoidhBounty) -> UInt64? {
        guard let onChain = store.claimPages[bounty.id]?.items else { return nil }
        let matches = onChain.filter {
            $0.issuer.lowercased() == claim.issuerAddress.lowercased()
                && $0.name.trimmingCharacters(in: .whitespacesAndNewlines) == claim.title.trimmingCharacters(in: .whitespacesAndNewlines)
                && $0.description.trimmingCharacters(in: .whitespacesAndNewlines) == claim.description.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        // Only trust an unambiguous authoritative on-chain claim ID; never fall back to frontend claimId.
        return matches.count == 1 ? matches[0].id : nil
    }

    @ViewBuilder
    private func onChainClaimsFallbackSection(
        _ bounty: PoidhBounty,
        effectiveStage: PoidhBounty.Stage,
        page: PoidhClaimsPageState
    ) -> some View {
        let claims = page.items
        let isIssuer = isPoidhIssuerWallet(bounty)
        let hasExternal = store.verifications[bounty.id]?.everHadExternalContributor ?? bounty.contributors
        let loadingClaims = store.loadingClaimsIDs.contains(bounty.id)
        Divider()
        LazyVStack(alignment: .leading, spacing: 6) {
            Text(page.headingLabel).font(.headline).monospacedDigit()
            Text(page.statusCaption).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if let err = page.lastError {
                Text(verbatim: "Claims load error: \(err)").font(.caption).foregroundStyle(.red)
            }
            ForEach(claims) { claim in
                AdaptiveSplitRow(spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        TMFlowLayout(spacing: 6) {
                            Text(verbatim: "#\(claim.id) · \(claim.name)").font(.callout.weight(.medium))
                            if claim.accepted { CalmStatusLabel("Winner", .ready).fixedSize() }
                        }
                        if !claim.description.isEmpty {
                            Text(verbatim: claim.description).font(.caption).foregroundStyle(.secondary).lineLimit(3)
                        }
                        Text(verbatim: "Claimant: \(PoidhMoney.shortAddress(claim.issuer))")
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                            .help(claim.issuer)
                            .environment(\.layoutDirection, .leftToRight)
                    }
                } trailing: {
                    if isIssuer && effectiveStage == .open && !claim.accepted && networkNotice == nil {
                        HStack(spacing: 6) {
                            if !bounty.multiplayer || !hasExternal {
                                Button("Accept…") { openAcceptClaimSheet(bounty, claimID: claim.id) }
                                    .controlSize(.small).fixedSize()
                            }
                            if bounty.multiplayer {
                                Button("Start Vote…") { openStartVoteSheet(bounty, claimID: claim.id) }
                                    .controlSize(.small).fixedSize()
                            }
                        }
                    }
                }
            }
            if page.hasMore && networkNotice == nil {
                Button(loadingClaims ? "Loading more…" : "Load more claims") {
                    Task { await store.loadOnChainClaims(for: bounty.id, policy: readLiveContext().policy, loadMore: true) }
                }
                .controlSize(.small)
                .disabled(busy || loadingClaims)
                .fixedSize()
            }
        }
    }

    // MARK: - Inspector Footer Actions

    private func resetFilters() {
        store.query = ""
        store.network = nil
        store.kindFilter = .all
        store.albumFilter = nil
    }

    private func discoverSetupStrip<Action: View>(_ message: String, @ViewBuilder action: () -> Action) -> some View {
        let trailing = action()
        return VStack(spacing: 0) {
            AdaptiveSplitRow(spacing: 8) {
                Text(message).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } trailing: {
                trailing
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .background(Color.primary.opacity(0.03))
            Divider()
        }
    }

    private func openCreateClaimSheet(for bounty: PoidhBounty, attachedPath: String?) {
        let pinMatches = attachedPath != nil
            && store.pinnedRecord?.bountyID == bounty.id
            && store.pinnedRecord?.sourcePath == attachedPath
        let matchingURL = pinMatches ? store.pinnedRecord?.artifact.metadataUri : nil
        activeActionSheet = .createClaim(
            id: bounty.id,
            title: bounty.displayTitle,
            initialProofURL: matchingURL,
            initialFilePath: attachedPath
        )
    }

    private func openGovernanceSheet(for bounty: PoidhBounty, title: String, summary: String, action: PoidhTxActionRequest) {
        activeActionSheet = .governanceAction(
            id: bounty.id,
            title: bounty.displayTitle,
            actionTitle: title,
            summary: summary,
            action: action
        )
    }

    private func openAcceptClaimSheet(_ bounty: PoidhBounty, claimID: UInt64) {
        openGovernanceSheet(
            for: bounty,
            title: "Accept Claim #\(claimID)",
            summary: "Finalizes bounty, credits claimant pendingWithdrawals (minus 2.5% fee), and transfers the claim NFT to your wallet.",
            action: .acceptClaim(bountyUrl: bounty.id.url.absoluteString, claimId: claimID)
        )
    }

    private func openStartVoteSheet(_ bounty: PoidhBounty, claimID: UInt64) {
        openGovernanceSheet(
            for: bounty,
            title: "Start Vote for Claim #\(claimID)",
            summary: "Starts a 48-hour stake-weighted contributor vote on claim #\(claimID).",
            action: .submitClaimForVote(bountyUrl: bounty.id.url.absoluteString, claimId: claimID)
        )
    }

    private func resolvedStage(for bounty: PoidhBounty) -> PoidhBounty.Stage {
        store.verifications[bounty.id]?.resolvedStage ?? bounty.stage
    }

    private func resolvedVoteDeadline(for bounty: PoidhBounty) -> Date? {
        store.verifications[bounty.id]?.resolvedVoteDeadline ?? bounty.voteDeadline
    }

    @ViewBuilder
    private func inspectorActionFooter(_ bounty: PoidhBounty, now: Date) -> some View {
        if bounty.detailUnavailable {
            Text("Details temporarily unavailable. Refresh to retry.").foregroundStyle(.secondary)
        } else {
            let effectiveStage = resolvedStage(for: bounty)
            let effectiveDeadline = resolvedVoteDeadline(for: bounty)
            let isIssuer = isPoidhIssuerWallet(bounty)
            let url = bounty.id.url.absoluteString
            VStack(alignment: .leading, spacing: 6) {
                TMFlowLayout(spacing: 8) {
                    if effectiveStage == .open && networkNotice == nil {
                        if !isIssuer {
                            Button("Submit Proof Claim…") {
                                let matchesProof = store.proofProjectID == projectID
                                    && store.proofBountyID == bounty.id
                                let attached = matchesProof ? store.proofReview?.sourcePath : nil
                                openCreateClaimSheet(for: bounty, attachedPath: attached)
                            }
                            .buttonStyle(.cloakProminent).disabled(busy).fixedSize()

                            if bounty.multiplayer {
                                Button("Add ETH to Pool…") {
                                    activeActionSheet = .joinOpenBounty(
                                        id: bounty.id,
                                        title: bounty.displayTitle,
                                        minContributionWei: store.verifications[bounty.id]?.minContributionWei
                                    )
                                }
                                .disabled(busy).fixedSize()

                                Button("Leave Pool…") {
                                    openGovernanceSheet(
                                        for: bounty,
                                        title: "Leave Open Pool",
                                        summary: "Returns your open-pool ETH contribution to pendingWithdrawals "
                                            + "(available only if your POIDH wallet contributed and no vote is active).",
                                        action: .withdrawFromOpenBounty(bountyUrl: url)
                                    )
                                }
                                .disabled(busy).fixedSize()
                                .help("Available if your POIDH wallet contributed ETH to this open pool.")
                            }
                        } else {
                            Button("Cancel Bounty…") {
                                openGovernanceSheet(
                                    for: bounty,
                                    title: bounty.multiplayer ? "Cancel Open Bounty" : "Cancel Solo Bounty",
                                    summary: "Cancels this bounty on POIDH v3 and credits your refund to pendingWithdrawals.",
                                    action: bounty.multiplayer ? .cancelOpenBounty(bountyUrl: url) : .cancelSoloBounty(bountyUrl: url)
                                )
                            }
                            .disabled(busy).fixedSize()
                        }
                    }

                    if effectiveStage == .voting && networkNotice == nil {
                        let deadlinePassed = effectiveDeadline.map { now >= $0 } ?? false
                        if !deadlinePassed {
                            Button("Vote Yes…") {
                                openGovernanceSheet(
                                    for: bounty,
                                    title: "Vote Yes on Claim",
                                    summary: "Casts your stake-weighted Yes vote in the active POIDH v3 vote round.",
                                    action: .voteClaim(bountyUrl: url, voteYes: true)
                                )
                            }
                            .buttonStyle(.cloakProminent).disabled(busy).fixedSize()
                            .help("Only wallets that contributed ETH to this open pool can vote.")

                            Button("Vote No…") {
                                openGovernanceSheet(
                                    for: bounty,
                                    title: "Vote No on Claim",
                                    summary: "Casts your stake-weighted No vote in the active POIDH v3 vote round.",
                                    action: .voteClaim(bountyUrl: url, voteYes: false)
                                )
                            }
                            .disabled(busy).fixedSize()
                            .help("Only wallets that contributed ETH to this open pool can vote.")
                        }
                        Button("Resolve Vote…") {
                            openGovernanceSheet(
                                for: bounty,
                                title: "Resolve Contributor Vote",
                                summary: "Finalizes the vote round on chain once the 48-hour deadline has passed.",
                                action: .resolveVote(bountyUrl: url)
                            )
                        }
                        .disabled(busy || (effectiveDeadline != nil && !deadlinePassed)).fixedSize()
                        .help(deadlinePassed ? "Finalizes this vote round on chain." : "Unlocks after the 48-hour voting window ends.")
                    } else if effectiveStage == .canceled && bounty.multiplayer && !isIssuer && networkNotice == nil {
                        Button("Claim Refund…") {
                            openGovernanceSheet(
                                for: bounty,
                                title: "Claim Canceled Pool Refund",
                                summary: "Credits your contribution from this canceled open pool to pendingWithdrawals.",
                                action: .claimRefundFromCancelledOpenBounty(bountyUrl: url)
                            )
                        }
                        .buttonStyle(.cloakProminent).disabled(busy).fixedSize()
                    }

                    if let brief = bounty.brief {
                        Button("Plan in Local Chat") { openChat(bounty.id, brief, nil) }
                            .disabled(busy || !chatAvailable).fixedSize()
                            .accessibilityIdentifier("cloak.poidh.brief.\(bounty.id.network.slug).\(bounty.id.number)")
                            .help(chatAvailable
                                  ? "Opens an isolated local Chat checklist for this bounty."
                                  : "Download a local model in Local -> Models to use Local Chat.")
                    }
                }
                if effectiveStage == .voting, let dl = effectiveDeadline, now < dl {
                    Text("Only open-pool contributors can vote · Resolve unlocks \(dl.formatted(date: .abbreviated, time: .shortened)).")
                        .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    @ViewBuilder
    private func stagePill(_ bounty: PoidhBounty, now: Date) -> some View {
        let effectiveStage = resolvedStage(for: bounty)
        let effectiveDeadline = resolvedVoteDeadline(for: bounty)
        if bounty.detailUnavailable {
            CalmStatusLabel("Unavailable", .attention).fixedSize()
        } else if effectiveStage == .voting, let deadline = effectiveDeadline {
            CalmStatusLabel(now >= deadline ? "Vote ready to resolve" : "Voting", .attention).fixedSize()
        } else {
            let tone: Tone = effectiveStage == .open ? .working : (effectiveStage == .accepted ? .ready : .off)
            CalmStatusLabel(effectiveStage.rawValue, tone).fixedSize()
        }
    }

    private func isPoidhIssuerWallet(_ bounty: PoidhBounty) -> Bool {
        guard let addr = store.walletStatus?.walletAddress else { return false }
        let issuer = store.verifications[bounty.id]?.onChainIssuer ?? bounty.issuer
        return addr.lowercased() == issuer.lowercased()
    }

    @ViewBuilder
    private func clampedBody(_ text: String, key: String, limit: Int) -> some View {
        let expanded = expandedBodies.contains(key)
        Text(verbatim: (!expanded && text.count > limit) ? "\(text.prefix(limit))…" : text)
            .fixedSize(horizontal: false, vertical: true)
        if text.count > limit {
            Button(expanded ? "Collapse" : "Expand") {
                if expanded {
                    expandedBodies.remove(key)
                } else {
                    expandedBodies.insert(key)
                }
            }
            .controlSize(.small)
        }
    }

    private func handleProofDrop(providers: [NSItemProvider], for bounty: PoidhBounty) -> Bool {
        PoidhFilePicker.handleSingleFileDrop(providers: providers) { url in
            Task {
                await store.preflightProofFile(
                    for: bounty,
                    projectID: projectID,
                    sourcePath: url.path,
                    policy: readLiveContext().policy
                )
            }
        }
    }

    private func pickProofFile(for bounty: PoidhBounty) {
        if let url = PoidhFilePicker.pickSingleFile() {
            Task { [store, projectID] in
                await store.preflightProofFile(for: bounty, projectID: projectID, sourcePath: url.path, policy: readLiveContext().policy)
            }
        }
    }

    private func saveProofCopy(for bounty: PoidhBounty, sourcePath: String, suggestedName: String) {
        let panel = NSSavePanel()
        panel.message = "Choose a new name. Cloak won’t replace an existing file or save an edited original."
        panel.nameFieldStringValue = "clean-\(suggestedName)"
        if panel.runModal() == .OK, let dest = panel.url {
            Task { [store, projectID] in
                await store.preflightProofFile(
                    for: bounty,
                    projectID: projectID,
                    sourcePath: sourcePath,
                    exportPath: dest.path,
                    policy: readLiveContext().policy
                )
            }
        }
    }
}
