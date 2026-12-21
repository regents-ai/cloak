import CloakChat
import CloakControl
import SwiftUI

private struct IMDStatusCaption: View {
    let text: String
    let isError: Bool

    var body: some View {
        Label {
            Text(verbatim: text).fixedSize(horizontal: false, vertical: true)
        } icon: {
            Image(systemName: isError ? "exclamationmark.triangle" : "checkmark.circle")
        }
        .font(.caption)
        .foregroundStyle(isError ? .red : .green)
    }
}

private func imdClampedBinding(_ source: Binding<String>, maxLength: Int) -> Binding<String> {
    Binding(get: { source.wrappedValue }, set: { source.wrappedValue = String($0.prefix(maxLength)) })
}

/// Compact grouped surface card for static IMD controls inside a virtualized `LazyVStack`.
struct IMDCardSection<Content: View>: View {
    let title: String?
    @ViewBuilder var content: () -> Content

    init(_ title: String? = nil, @ViewBuilder content: @escaping () -> Content) {
        self.title = title
        self.content = content
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let title, !title.isEmpty {
                IMDVirtualSectionHeader(title)
            }
            VStack(alignment: .leading, spacing: 10) {
                content()
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .cloakSurfaceCard(cornerRadius: 10)
        }
        .padding(.bottom, 14)
    }
}

/// Consistent section heading for direct `LazyVStack` virtualized lists.
struct IMDVirtualSectionHeader: View {
    let title: String

    init(_ title: String) {
        self.title = title
    }

    var body: some View {
        Text(verbatim: title)
            .font(.caption.weight(.semibold))
            .foregroundStyle(.secondary)
            .monospacedDigit()
            .padding(.horizontal, 4)
            .padding(.bottom, 4)
    }
}

/// One natively virtualized grouped-list row placed directly inside `ScrollView { LazyVStack }`.
struct IMDVirtualGroupedRow<Content: View>: View {
    let isFirst: Bool
    let isLast: Bool
    @ViewBuilder var content: () -> Content

    var body: some View {
        let shape = UnevenRoundedRectangle(
            topLeadingRadius: isFirst ? 10 : 0,
            bottomLeadingRadius: isLast ? 10 : 0,
            bottomTrailingRadius: isLast ? 10 : 0,
            topTrailingRadius: isFirst ? 10 : 0,
            style: .continuous
        )
        VStack(alignment: .leading, spacing: 6) {
            content()
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(nsColor: .controlBackgroundColor), in: shape)
        .overlay(alignment: .bottom) {
            if !isLast {
                Divider().padding(.horizontal, 12)
            }
        }
        .overlay(shape.strokeBorder(.separator.opacity(0.6), lineWidth: 0.5))
        .padding(.bottom, isLast ? 14 : -0.5)
    }
}

/// Lightweight inline live-filter bar for virtualized IMD lists (shown only when count > 5).
struct IMDInlineFilterBar: View {
    let placeholder: String
    @Binding var query: String
    let shownCount: Int
    let totalCount: Int

    var body: some View {
        let clamped = Binding(get: { query }, set: { query = String($0.prefix(128)) })
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: nil, trailingWrap: .flow) {
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                TextField(placeholder, text: clamped)
                    .textFieldStyle(.plain)
                if !query.isEmpty {
                    Button {
                        query = ""
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Clear filter")
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 5)
            .cloakTextWell(cornerRadius: 6)
        } trailing: {
            Text(
                verbatim: trimmed.isEmpty
                    ? "\(totalCount.formatted()) total"
                    : "\(shownCount.formatted()) of \(totalCount.formatted())"
            )
            .font(.caption.monospacedDigit())
            .foregroundStyle(.secondary)
            .fixedSize()
        }
    }
}

/// Guided human action-graph card summarizing watched external portfolio and local paid-requester readiness.
struct IMDActionGuideSection: View {
    let store: IMDStore
    let now: Date
    let rpcURL: String
    let onOpenWatchBuilder: () -> Void
    let onCopyAddress: (String) -> Void

    var body: some View {
        IMDCardSection("What you can do right now") {
            watchPortfolioRow
            Divider()
            localAccountRow
            if let ws = store.walletStatus, ws.configured, let addr = ws.address {
                Divider()
                localSeatOwnershipRow(address: addr)
            }
        }
    }

    private func guideRow<Action: View>(
        _ title: String,
        status: String,
        tone: Tone,
        detail: String,
        @ViewBuilder action: @escaping () -> Action
    ) -> some View {
        AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, trailingWrap: .flow) {
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(verbatim: title).font(.callout.weight(.medium))
                    CalmStatusLabel(status, tone)
                }
                CaptionNote(detail)
            }
        } trailing: {
            action()
        }
    }

    @ViewBuilder
    private var watchPortfolioRow: some View {
        let state = store.watchPortfolioState
        let discoveredSeats = store.watchedWallets.reduce(0) { acc, entry in
            if case .ownsSeats(let ids) = store.seatOwnership(forWallet: entry.value) { return acc + ids.count }
            return acc
        }
        let (statusText, tone, detail): (String, Tone, String) = switch state {
        case .empty:
            (
                "Add wallet or seats", .off,
                "Keep Seat NFTs on your external wallet. Add a 0x address, #seat IDs, or both — zero private keys."
            )
        case .walletsOnly(let w):
            (
                "Watching", .ready,
                "\(imdCount(w, "external wallet")) saved"
                    + (discoveredSeats > 0 ? " · \(imdCount(discoveredSeats, "Seat NFT")) seen" : "")
                    + " · 0 private keys · 0 local RAM."
            )
        case .seatsOnly(let s):
            ("Watching", .ready, "\(imdCount(s, "Seat NFT")) saved · 0 private keys · 0 local RAM.")
        case .both(let w, let s):
            (
                "Watching", .ready,
                "\(imdCount(w, "external wallet")) + \(imdCount(s, "Seat NFT")) saved"
                    + (discoveredSeats > 0 ? " · \(imdCount(discoveredSeats, "wallet seat")) seen" : "")
                    + " · 0 local RAM."
            )
        }
        guideRow("Watched external portfolio", status: statusText, tone: tone, detail: detail) {
            Button(state == .empty ? "Add Wallet / Seats" : "Add More") { onOpenWatchBuilder() }
                .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
        }
    }

    @ViewBuilder
    private var localAccountRow: some View {
        let readiness = store.localAccountReadiness
        let canRead = store.canRead(at: now)
        let info: (String, Tone, String) = switch readiness {
        case .corrupted(let reason):
            ("Recovery needed", .blocked, "Local IMD wallet or journal couldn't be read: \(reason)")
        case .notCreated:
            (
                "No wallet yet", .off,
                "No Seat NFT is needed to hire the swarm. Create a dedicated Ethereum wallet to quote and pay."
            )
        case .needsSpendPolicy:
            ("Caps needed", .attention, "Trust IMD's verified Mainnet treasury and set spend caps before quoting.")
        case .createdUnchecked:
            (
                "Check balances", .working,
                "Dedicated requester wallet is ready locally. Check Mainnet IMD, ETH gas, and Permit2 allowance."
            )
        case .contractUnsupported:
            (
                "Unsupported payer", .blocked,
                "IMD requires an EOA or EIP-7702 account; Safe and contract wallets are not supported."
            )
        case .needsFunding(let missingIMD, let missingGas):
            ("Funding needed", .attention, fundingSummary(missingIMD: missingIMD, missingGas: missingGas))
        case .lockedByUncertainOrders(let n):
            (
                "Reconcile first", .attention,
                "\(imdCount(n, "pending order")) awaiting confirmation before retrying or changing Permit2."
            )
        case .unlimitedPermit2:
            (
                "Unlimited Permit2", .blocked,
                "Unlimited Permit2 allowance detected on-chain. Revoke to 0 and approve a bounded cap."
            )
        case .needsPermit2:
            (
                "Permit2 needed", .attention,
                "Approve a bounded Permit2 allowance with Touch ID before paying for a quote."
            )
        case .ready:
            (
                "Ready to hire", .ready,
                "Dedicated IMD wallet, spend caps, funds, and bounded Permit2 allowance are ready for Touch ID."
            )
        }
        guideRow("Local paid requester", status: info.0, tone: info.1, detail: info.2) {
            localAccountAction(readiness, canRead: canRead)
        }
    }

    private func fundingSummary(missingIMD: Bool, missingGas: Bool) -> String {
        switch (missingIMD, missingGas) {
        case (true, true): "Fund this wallet on Ethereum Mainnet with IMD tokens and >= 0.0005 ETH for Permit2 gas."
        case (true, false): "Add Ethereum Mainnet IMD tokens to pay for swarm requests."
        case (false, true): "Add >= 0.0005 ETH on Ethereum Mainnet for Permit2 setup gas."
        case (false, false): "On-chain balances checked."
        }
    }

    @ViewBuilder
    private func localAccountAction(_ readiness: IMDLocalAccountReadiness, canRead: Bool) -> some View {
        switch readiness {
        case .corrupted:
            Button("Wallet & Settings") { store.section = .settings }
                .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
        case .notCreated:
            Button(store.walletBusy ? "Creating…" : "Create Wallet") { store.createDedicatedWallet() }
                .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                .disabled(store.walletBusy)
        case .needsSpendPolicy:
            Button(store.walletBusy ? "Saving…" : "Trust IMD Treasury") {
                store.saveDefaultVerifiedTreasuryPolicy()
            }
            .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
            .disabled(store.walletBusy)
        case .createdUnchecked:
            Button(store.walletBusy ? "Checking…" : "Check Balances") {
                store.refreshOnChainWallet(rpcURL: rpcURL)
            }
            .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
            .disabled(store.walletBusy || !canRead)
        case .needsFunding:
            TMFlowLayout(spacing: 6) {
                if let addr = store.walletStatus?.address {
                    Button("Copy Address") { onCopyAddress(addr) }
                        .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                }
                Button(store.walletBusy ? "Checking…" : "Refresh") {
                    store.refreshOnChainWallet(rpcURL: rpcURL)
                }
                .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                .disabled(store.walletBusy || !canRead)
            }
        case .lockedByUncertainOrders:
            Button("Open Activity → Mine") {
                store.activityFilter = .mine
                store.section = .activity
            }
            .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
        case .unlimitedPermit2:
            Button("Revoke (0)") {
                store.approvePermit2(amountAtomic: "0", mainnetOptIn: false, rpcURL: rpcURL)
            }
            .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
            .disabled(store.walletBusy || !canRead || store.hasUncertainOrders)
        case .needsPermit2, .contractUnsupported:
            Button("Wallet & Settings") { store.section = .settings }
                .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
        case .ready:
            Button("New Request") { store.section = .request }
                .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
        }
    }

    @ViewBuilder
    private func localSeatOwnershipRow(address: String) -> some View {
        let owned = store.localWalletSeatOwnership
        let canInspect = store.canInspect(at: now)
        let copy: String = switch owned {
        case .unchecked:
            "Local requester wallet normally holds 0 Seat NFTs — keep Seat NFTs on your external wallet."
        case .noneOwned:
            "0 Seat NFTs found on your local requester wallet (expected). No Seat NFT is required to hire."
        case .ownsSeats(let ids):
            "Local requester wallet owns \(imdCount(ids.count, "Seat NFT")): "
                + ids.prefix(5).map { "#\($0)" }.joined(separator: ", ")
                + (ids.count > 5 ? " +\((ids.count - 5).formatted()) more" : "")
        }
        AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, trailingWrap: .flow) {
            CaptionNote(copy)
        } trailing: {
            Button(owned == .unchecked ? "Check local NFTs" : "Inspect") {
                store.show(.wallet(address))
            }
            .buttonStyle(.link).font(.caption).fixedSize()
            .disabled(!canInspect)
        }
    }
}

/// Reusable inline portfolio builder accepting external 0x wallets, Seat NFT #IDs, or mixed batches.
struct IMDWatchPortfolioBuilder: View {
    let store: IMDStore
    @State private var input = ""
    @State private var label = ""

    var body: some View {
        let inputBind = imdClampedBinding($input, maxLength: 512)
        let labelBind = imdClampedBinding($label, maxLength: 64)
        let parsed = imdParseWatchBatch(input)
        let submit = {
            guard parsed != nil else { return }
            let raw = input.trimmingCharacters(in: .whitespacesAndNewlines)
            let lbl = label.trimmingCharacters(in: .whitespacesAndNewlines)
            store.addWatchTarget(raw, label: lbl.isEmpty ? nil : lbl)
        }
        VStack(alignment: .leading, spacing: 6) {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: nil, trailingWrap: .flow) {
                TextField("0x wallet, #seat, or batch (e.g. 0x…, #17, #42)", text: inputBind)
                    .textFieldStyle(.roundedBorder)
                    .environment(\.layoutDirection, .leftToRight)
                    .onSubmit(submit)
            } trailing: {
                Button("Add to Watchlist", action: submit)
                    .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                    .disabled(parsed == nil)
            }
            TextField("Optional label (e.g. Cold Ledger or VPS Seats)", text: labelBind)
                .textFieldStyle(.roundedBorder)
            if let targets = parsed {
                let w = targets.filter { if case .wallet = $0 { true } else { false } }.count
                let s = targets.filter { if case .worker = $0 { true } else { false } }.count
                let parts = [w > 0 ? imdCount(w, "wallet") : nil, s > 0 ? imdCount(s, "Seat NFT") : nil]
                    .compactMap { $0 }.joined(separator: " and ")
                CaptionNote("Ready to add \(parts) · public watch only · 0 private keys.").monospacedDigit()
            } else if !input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                CaptionNote("Enter 1–50 valid 42-char 0x addresses or numeric #seat IDs separated by commas or spaces.", color: .orange)
            } else {
                CaptionNote("Build a watchlist from an external wallet holding your Seat NFTs, specific #seat IDs, or both.")
            }
            if let err = store.watchError {
                IMDStatusCaption(text: err, isError: true)
            } else if let note = store.watchNotice {
                IMDStatusCaption(text: note, isError: false)
            }
        }
        .onChange(of: store.watchAddSuccessCount) { _, _ in
            input = ""
            label = ""
        }
    }
}

struct IMDEmptyFilterRow: View {
    let message: String
    var buttonTitle = "Clear Filter"
    let onClear: () -> Void

    var body: some View {
        AdaptiveSplitRow(spacing: 8, minSpacer: nil) {
            CaptionNote(message)
        } trailing: {
            Button(buttonTitle, action: onClear)
                .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
        }
    }
}

/// Pinned attention banners for interrupted IMD payments and pending agent proposals.
struct IMDPinnedPaidBanner: View {
    let store: IMDStore
    let now: Date
    @Binding var proposalQuery: String
    let onLoadProposal: (IMDRequestProposal) -> Void

    private var filteredProposals: [IMDRequestProposal] {
        let q = proposalQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return store.pendingProposals }
        return store.pendingProposals.filter { prop in
            prop.outputKind.lowercased().contains(q)
                || prop.brief.lowercased().contains(q)
                || prop.proposalId.lowercased().contains(q)
        }
    }

    var body: some View {
        let canRead = store.canRead(at: now)
        if store.hasUncertainOrders {
            IMDCardSection {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: nil, trailingWrap: .flow) {
                    Label {
                        Text(
                            "Interrupted IMD payment awaiting confirmation. "
                                + "Reconcile before retrying or changing Permit2."
                        )
                        .fixedSize(horizontal: false, vertical: true)
                    } icon: {
                        Image(systemName: "exclamationmark.triangle.fill")
                    }
                    .foregroundStyle(.orange)
                } trailing: {
                    if let first = store.uncertainOrders.first {
                        Button("Reconcile") { store.reconcileOrder(first.operationId) }
                            .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                            .disabled(store.paidBusy || !canRead)
                    }
                }
            }
        }
        if !store.pendingProposals.isEmpty {
            let hasActiveQuery = !proposalQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            let showFilter = store.pendingProposals.count > 5 || hasActiveQuery
            let shown = filteredProposals
            IMDVirtualSectionHeader(
                "Pending agent proposals (\(store.pendingProposals.count.formatted()))"
            )
            if showFilter {
                IMDVirtualGroupedRow(isFirst: true, isLast: shown.isEmpty) {
                    IMDInlineFilterBar(
                        placeholder: "Filter agent proposals…",
                        query: $proposalQuery,
                        shownCount: shown.count,
                        totalCount: store.pendingProposals.count
                    )
                    if shown.isEmpty {
                        IMDEmptyFilterRow(message: "No proposals match this filter.") { proposalQuery = "" }
                    }
                }
            }
            ForEach(Array(shown.enumerated()), id: \.element.id) { idx, prop in
                let cleanBrief = prop.brief
                    .replacingOccurrences(of: "\n", with: " ")
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                IMDVirtualGroupedRow(
                    isFirst: !showFilter && idx == 0,
                    isLast: idx == shown.count - 1
                ) {
                    AdaptiveSplitRow(
                        spacing: 8, verticalSpacing: 6, leadingMinWidth: 160, trailingWrap: .flow
                    ) {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(verbatim: "Agent proposal · \(prop.outputKind)")
                                .font(.callout.weight(.medium))
                                .lineLimit(1).truncationMode(.tail)
                            Text(verbatim: cleanBrief.isEmpty ? "Untitled brief" : cleanBrief)
                                .font(.caption).foregroundStyle(.secondary)
                                .lineLimit(2).truncationMode(.tail)
                                .fixedSize(horizontal: false, vertical: true)
                                .help(cleanBrief)
                        }
                    } trailing: {
                        TMFlowLayout(spacing: 6) {
                            Button("Review") { onLoadProposal(prop) }
                                .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                            Button("Dismiss") { store.dismissProposal(prop.proposalId) }
                                .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                                .disabled(store.paidBusy)
                        }
                    }
                }
            }
        }
    }
}

/// Native macOS paid checkout steps (Preflight -> Quote -> Touch ID Review & Submit) inside Request tab.
struct IMDPaidCheckoutSection: View {
    let store: IMDStore
    let settings: AppSettings
    let outputKind: String
    let brief: String
    let publicSourceURL: String
    @Binding var goalSteps: UInt32
    @Binding var mainnetOptIn: Bool
    let rpcURL: String
    let now: Date
    @Environment(\.layoutDirection) private var layoutDirection

    var body: some View {
        let canRead = store.canRead(at: now)
        if outputKind == "research_goal" {
            IMDCardSection("Bounded research goal limits (v1)") {
                Stepper(value: $goalSteps, in: 1...8) {
                    Text(verbatim: "Max research steps: \(goalSteps) (ceiling: 8)")
                        .monospacedDigit()
                }
                CaptionNote("Research-only goals only. Purchased child jobs, schedules, and deployments are disabled in Cloak v1.")
            }
        }
        if let check = store.draftCheck, check.disclosureScan.passed {
            IMDCardSection("Paid checkout with Cloak IMD wallet") {
                if let loadErr = store.walletLoadError ?? store.journalLoadError {
                    IMDStatusCaption(text: loadErr, isError: true)
                    Button("Open Wallet & Settings") { store.section = .settings }
                        .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                } else if store.walletStatus?.configured != true {
                    AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: nil, trailingWrap: .flow) {
                        Text(
                            "Create a dedicated IMD Ethereum wallet to quote and pay inside Cloak "
                                + "(no Seat NFT required to hire)."
                        )
                        .font(.callout).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    } trailing: {
                        TMFlowLayout(spacing: 6) {
                            Button(store.walletBusy ? "Creating…" : "Create IMD Wallet") {
                                store.createDedicatedWallet()
                            }
                            .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                            .disabled(store.walletBusy)
                            Button("Wallet & Settings") { store.section = .settings }
                                .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                        }
                    }
                } else {
                    if !store.hasConfiguredSpendPolicy {
                        AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: nil, trailingWrap: .flow) {
                            CaptionNote(
                                "Set spend caps and allow IMD's verified Mainnet treasury before requesting a quote.",
                                color: .orange
                            )
                        } trailing: {
                            TMFlowLayout(spacing: 6) {
                                Button(store.walletBusy ? "Saving…" : "Trust IMD Treasury (5 / 25 IMD)") {
                                    store.saveDefaultVerifiedTreasuryPolicy()
                                }
                                .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                                .disabled(store.walletBusy)
                                Button("Customize Caps") { store.section = .settings }
                                    .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                            }
                        }
                    }
                    Toggle("Confirm Ethereum Mainnet (eip155:1) IMD spend", isOn: $mainnetOptIn)
                        .fixedSize(horizontal: false, vertical: true)
                    AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: nil, trailingWrap: .flow) {
                        Button(store.paidBusy ? "Checking…" : "Check Preflight") {
                            store.runRemotePreflight(
                                outputKind: outputKind,
                                brief: brief,
                                publicSourceURL: publicSourceURL,
                                requestedGoalSteps: outputKind == "research_goal" ? goalSteps : nil,
                                settings: settings
                            )
                        }
                        .buttonStyle(.cloakPush).fixedSize()
                        .disabled(store.paidBusy || !canRead)
                    } trailing: {
                        if let pre = store.preflight, pre.blockers.isEmpty {
                            let optInRequired = store.journalPolicy?.mainnetOptInRequired ?? true
                            Button(store.paidBusy ? "Quoting…" : "Request Quote") {
                                store.requestPaidQuote(
                                    outputKind: outputKind,
                                    brief: brief,
                                    publicSourceURL: publicSourceURL,
                                    requestedGoalSteps: pre.effectiveMaxSteps ?? goalSteps,
                                    mainnetOptIn: mainnetOptIn
                                )
                            }
                            .buttonStyle(.cloakProminent).fixedSize()
                            .disabled(
                                store.paidBusy || !canRead || (optInRequired && !mainnetOptIn)
                                    || !store.hasConfiguredSpendPolicy || store.hasUncertainOrders
                            )
                        }
                    }
                    if let pre = store.preflight {
                        preflightHeadlineView(pre)
                    }
                    if let quote = store.preparedQuote {
                        Divider()
                        quoteReviewCard(quote, canRead: canRead)
                    }
                }
                if let err = store.paidError {
                    IMDStatusCaption(text: err, isError: true)
                }
                if let note = store.paidNotice {
                    IMDStatusCaption(text: note, isError: false)
                }
            }
            if let pre = store.preflight {
                preflightVirtualizedDetails(pre)
            }
        }
    }

    @ViewBuilder
    private func preflightHeadlineView(_ pre: IMDRemotePreflightResult) -> some View {
        CalmStatusLabel(
            pre.blockers.isEmpty
                ? "Preflight ready"
                : "Preflight blocked (\(pre.blockers.count.formatted()))",
            pre.blockers.isEmpty ? .ready : .blocked
        )
        if let summary = pre.planSummary, !summary.isEmpty {
            Text(verbatim: summary).font(.callout).fixedSize(horizontal: false, vertical: true)
        }
        if let maxSteps = pre.effectiveMaxSteps {
            Text(verbatim: "Effective max steps: \(maxSteps.formatted())").font(.caption.monospacedDigit())
                .foregroundStyle(.secondary)
        }
    }

    @ViewBuilder
    private func preflightList(_ title: String, items: [String], color: Color) -> some View {
        if !items.isEmpty {
            IMDVirtualSectionHeader("\(title) (\(items.count.formatted()))")
            ForEach(Array(items.enumerated()), id: \.offset) { idx, item in
                IMDVirtualGroupedRow(isFirst: idx == 0, isLast: idx == items.count - 1) {
                    CaptionNote("• \(item)", color: color)
                }
            }
        }
    }

    @ViewBuilder
    private func preflightVirtualizedDetails(_ pre: IMDRemotePreflightResult) -> some View {
        preflightList("Preflight blockers", items: pre.blockers, color: .red)
        preflightList("Preflight suggestions", items: pre.suggestions, color: .secondary)
    }

    @ViewBuilder
    private func quoteReviewCard(_ quote: IMDPreparedQuote, canRead: Bool) -> some View {
        let validExp = quote.review.expiresAt >= 1_577_836_800
        let exp = Date(timeIntervalSince1970: TimeInterval(quote.review.expiresAt))
        let expired = !validExp || exp <= now
        let shortfall = quoteFundingShortfall(for: quote)
        let optInRequired = store.journalPolicy?.mainnetOptInRequired ?? true
        VStack(alignment: .leading, spacing: 6) {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, minSpacer: nil, trailingWrap: .flow) {
                Text(expired ? "Quote expired" : "Exact quote ready for Touch ID")
                    .font(.callout.weight(.semibold))
            } trailing: {
                CalmStatusLabel(
                    expired ? "Expired" : imdFormatExactAtomic(quote.review.amountAtomic),
                    expired ? .blocked : .working
                )
            }
            Text(verbatim: "Order \(quote.orderId) · \(quote.review.action) · Chain \(quote.review.chainId)")
                .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 6) {
                Text(verbatim: "Pay to: \(quote.review.payTo)")
                    .font(.caption.monospaced()).lineLimit(1).truncationMode(.middle)
                    .environment(\.layoutDirection, .leftToRight)
                    .help(quote.review.payTo)
                Spacer(minLength: 4)
                CopyButton("Copy pay-to address", side: 20, text: quote.review.payTo)
            }
            if quote.review.payTo.caseInsensitiveCompare(imdCanonicalPayTo) != .orderedSame {
                CaptionNote(
                    "This recipient differs from the verified IMD treasury. Check the address before paying.",
                    color: .orange
                )
            }
            let expLabel = validExp ? exp.formatted(date: .abbreviated, time: .standard) : "Time unknown"
            let hashPrefix = String(quote.reviewedPayloadHash.prefix(14))
            Text(verbatim: "\(expired ? "Expired" : "Expires") \(expLabel) · Hash \(hashPrefix)…")
                .font(.caption2.monospacedDigit()).foregroundStyle(expired ? .red : .secondary)
                .fixedSize(horizontal: false, vertical: true)
                .environment(\.layoutDirection, layoutDirection)
            if let shortfall {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, minSpacer: nil, trailingWrap: .flow) {
                    CaptionNote(shortfall, color: .orange)
                } trailing: {
                    TMFlowLayout(spacing: 6) {
                        Button(store.walletBusy ? "Reading chain…" : "Refresh Balances") {
                            store.refreshOnChainWallet(rpcURL: rpcURL)
                        }
                        .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                        .disabled(store.walletBusy || !canRead)
                        Button("Open Wallet & Settings") { store.section = .settings }
                            .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                    }
                }
            }
            if expired {
                CaptionNote("This quote has expired. Request a fresh quote before paying.", color: .red)
            }
            HStack {
                Spacer()
                Button(store.paidBusy ? "Authorizing…" : "Approve & Pay with Touch ID") {
                    store.approveAndSubmitQuote(mainnetOptIn: mainnetOptIn, rpcURL: rpcURL)
                }
                .buttonStyle(.cloakProminent).fixedSize()
                .disabled(
                    store.paidBusy || !canRead || (optInRequired && !mainnetOptIn)
                        || expired || shortfall != nil || store.hasUncertainOrders
                )
                .accessibilityIdentifier("cloak.imd.approveAndPay")
            }
        }
        .padding(.vertical, 4)
    }

    private func quoteFundingShortfall(for quote: IMDPreparedQuote) -> String? {
        if quote.review.chainId != 1
            || quote.review.tokenAddress.caseInsensitiveCompare(imdMainnetTokenAddress) != .orderedSame {
            return "Quote asset or chain does not match verified Ethereum Mainnet IMD."
        }
        if store.contractUnsupported {
            return "Payer account is a contract wallet — IMD requires an EOA or EIP-7702 account."
        }
        guard let oc = store.onChainStatus else {
            return "Refresh balances to check payer, IMD balance, ETH gas, and Permit2 allowance before paying."
        }
        if oc.payerKind.lowercased().contains("unsupported") || oc.payerKind.lowercased().contains("contract") {
            return "Payer account is a contract wallet — IMD requires an EOA or EIP-7702 account."
        }
        if oc.payerAddress.caseInsensitiveCompare(quote.review.payer) != .orderedSame {
            return "Refresh balances for the requester wallet named in this quote."
        }
        if imdCompareAtomic(oc.tokenBalanceAtomic, quote.review.amountAtomic) == .orderedAscending {
            let need = imdFormatExactAtomic(quote.review.amountAtomic)
            return "Insufficient IMD balance (\(oc.tokenBalanceDisplay) < \(need)). Fund your wallet first."
        }
        if imdCompareAtomic(oc.permit2AllowanceAtomic, quote.review.amountAtomic) == .orderedAscending {
            let need = imdFormatExactAtomic(quote.review.amountAtomic)
            return "Permit2 allowance (\(oc.permit2AllowanceDisplay)) is below quote \(need). "
                + "Approve a bounded cap first."
        }
        if !oc.hasMinimumGas {
            return "Add >= 0.0005 ETH on Ethereum Mainnet for gas before paying."
        }
        if oc.unlimitedAllowanceDetected {
            return "Unlimited Permit2 allowance detected. Revoke (0) and set a bounded allowance first."
        }
        return nil
    }
}

/// 6-dimension Activity -> Mine order tracking and bearer-less paid-by recovery.
struct IMDMineOrdersSection: View {
    enum OrderFilter: String, CaseIterable, Identifiable {
        case all = "All"
        case actionNeeded = "Action needed"
        case active = "Active"
        case settled = "Settled"
        var id: Self { self }
    }

    let store: IMDStore
    let canInspect: Bool
    let now: Date
    @Binding var query: String
    @Binding var filter: OrderFilter
    @ScaledMetric(relativeTo: .body) private var actionButtonCap: CGFloat = 200

    private var filteredOrders: [IMDOrderStatusSummary] {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return store.orders.filter { ord in
            let matchesStatus: Bool = switch filter {
            case .all:
                true
            case .actionNeeded:
                ord.needsReconcile || ord.admissionTrack.state == "refusedAfterPayment"
            case .active:
                ord.paymentTrack.state == "signedPending"
                    || ord.paymentTrack.state == "quoted"
                    || ord.admissionTrack.state == "pending"
            case .settled:
                ord.paymentTrack.state == "confirmed"
                    || ord.paymentTrack.state == "refunded"
                    || ord.admissionTrack.state == "accepted"
            }
            guard matchesStatus else { return false }
            guard !q.isEmpty else { return true }
            return (ord.orderId?.lowercased().contains(q) ?? false)
                || ord.operationId.lowercased().contains(q)
                || ord.paymentTrack.state.lowercased().contains(q)
                || ord.admissionTrack.state.lowercased().contains(q)
                || (ord.paymentTrack.txHash?.lowercased().contains(q) ?? false)
                || ord.payTo.lowercased().contains(q)
        }
    }

    var body: some View {
        let canRead = store.canRead(at: now)
        let shown = filteredOrders
        let hasActiveQuery = !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let showControls = !store.orders.isEmpty
            && (store.orders.count > 5 || filter != .all || hasActiveQuery)
        IMDVirtualSectionHeader("My paid orders")
        IMDVirtualGroupedRow(isFirst: true, isLast: shown.isEmpty) {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: nil, trailingWrap: .flow) {
                Text(
                    store.orders.isEmpty
                        ? "No paid IMD orders recorded in Cloak yet."
                        : imdCount(store.orders.count, "local IMD order")
                )
                .font(.callout).foregroundStyle(.secondary).monospacedDigit()
                .fixedSize(horizontal: false, vertical: true)
            } trailing: {
                Button("Recover Past Orders") { store.recoverOrdersByPayer() }
                    .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                    .disabled(store.paidBusy || !canRead || store.walletStatus?.configured != true)
                    .help("Queries public GET /requests/paid-by/:address after restoring a .cloakvault backup.")
            }
            if showControls {
                AdaptiveSegmentedPicker(title: "Order status", selection: $filter) {
                    ForEach(OrderFilter.allCases) { Text($0.rawValue).tag($0) }
                }
                IMDInlineFilterBar(
                    placeholder: "Filter orders by ID, status, or tx hash…",
                    query: $query,
                    shownCount: shown.count,
                    totalCount: store.orders.count
                )
            }
            if let err = store.journalLoadError ?? store.paidError {
                IMDStatusCaption(text: err, isError: true)
            }
            if let note = store.paidNotice {
                IMDStatusCaption(text: note, isError: false)
            }
            if !store.orders.isEmpty && shown.isEmpty {
                IMDEmptyFilterRow(message: "No orders match these filters.", buttonTitle: "Clear Filters") {
                    query = ""
                    filter = .all
                }
            }
        }
        ForEach(Array(shown.enumerated()), id: \.element.id) { idx, ord in
            IMDVirtualGroupedRow(isFirst: false, isLast: idx == shown.count - 1) {
                orderCard(ord, canRead: canRead)
            }
        }
    }

    @ViewBuilder
    private func orderCard(_ ord: IMDOrderStatusSummary, canRead: Bool) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, minSpacer: nil, trailingWrap: .flow) {
                Text(verbatim: ord.orderId ?? ord.operationId)
                    .font(.callout.monospaced()).lineLimit(1).truncationMode(.middle)
                    .environment(\.layoutDirection, .leftToRight)
                    .help(ord.orderId ?? ord.operationId)
            } trailing: {
                TMFlowLayout(spacing: 8) {
                    let pay = paymentBadge(ord.paymentTrack)
                    let adm = admissionBadge(ord.admissionTrack)
                    CalmStatusLabel(pay.0, pay.1)
                    CalmStatusLabel(adm.0, adm.1, sep: true)
                }
            }
            let amtLabel = imdFormatAtomicDisplay(ord.amountAtomic)
            Text(verbatim: "\(amtLabel) · Chain \(ord.chainId) · To \(ord.payTo.prefix(10))…")
                .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if let tx = ord.paymentTrack.txHash, !tx.isEmpty {
                HStack(spacing: 6) {
                    Text(verbatim: "Tx: \(tx)").font(.caption2.monospaced())
                        .lineLimit(1).truncationMode(.middle)
                        .environment(\.layoutDirection, .leftToRight)
                        .help(tx)
                    Spacer(minLength: 4)
                    CopyButton("Copy transaction hash", side: 18, text: tx)
                }
            }
            if ord.admissionTrack.state == "refusedAfterPayment" {
                let reason = ord.admissionTrack.reason ?? "Admission refused after payment settlement."
                let refund = ord.admissionTrack.refundStatus ?? "Not verified by IMD"
                CaptionNote("Refused after payment: \(reason) · Refund: \(refund)", color: .orange)
            } else if let reason = ord.paymentTrack.reason, !reason.isEmpty {
                CaptionNote(reason)
            }
            TMFlowLayout(spacing: 8) {
                if let target = ord.targetRoute {
                    Button { store.show(target) } label: {
                        Text(verbatim: "Inspect \(target.title)").lineLimit(1).truncationMode(.middle)
                    }
                    .buttonStyle(.cloakPush).controlSize(.small)
                    .frame(minWidth: 0, maxWidth: actionButtonCap)
                    .disabled(!canInspect)
                }
                if ord.needsReconcile {
                    Button("Reconcile") { store.reconcileOrder(ord.operationId) }
                        .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                        .disabled(store.paidBusy || !canRead)
                }
            }
        }
        .padding(.vertical, 3)
    }

    private func paymentBadge(_ t: IMDOrderPaymentTrackDTO) -> (String, Tone) {
        switch t.state {
        case "confirmed": ("Payment confirmed", .ready)
        case "signedPending": ("Signed · pending", .working)
        case "uncertain": ("Payment uncertain", .attention)
        case "refunded": ("Refunded", .ready)
        case "failed": ("Payment failed", .blocked)
        case "quoted": ("Quoted", .working)
        default: (t.state, .off)
        }
    }

    private func admissionBadge(_ t: IMDOrderAdmissionTrackDTO) -> (String, Tone) {
        switch t.state {
        case "accepted": ("Accepted", .ready)
        case "refusedAfterPayment": ("Refused after payment", .attention)
        case "expired": ("Expired", .blocked)
        case "pending": ("Admission pending", .working)
        default: ("Not submitted", .off)
        }
    }
}

/// Dedicated IMD Ethereum wallet custody, spend caps, and bounded Permit2 controls in Wallet & Settings.
struct IMDWalletSettingsSection: View {
    let store: IMDStore
    @Binding var rpcURL: String
    @Binding var permit2MainnetOptIn: Bool
    let now: Date
    @State private var allowedRecipient = ""
    @State private var perRequestIMD = "5"
    @State private var cumulativeIMD = "25"
    @State private var permit2GrantIMD = "10"
    @State private var mainnetOptInRequired = true
    @State private var lastHydratedPolicy: IMDTokenSpendPolicy?

    var body: some View {
        let canRead = store.canRead(at: now)
        let rpcBind = imdClampedBinding($rpcURL, maxLength: 512)
        let recipBind = imdClampedBinding($allowedRecipient, maxLength: 512)
        let perBind = imdClampedBinding($perRequestIMD, maxLength: 64)
        let cumBind = imdClampedBinding($cumulativeIMD, maxLength: 64)
        let grantBind = imdClampedBinding($permit2GrantIMD, maxLength: 64)
        IMDCardSection("Paid requester wallet (dedicated Ethereum key)") {
            if let loadErr = store.walletLoadError {
                IMDStatusCaption(text: loadErr, isError: true)
                Button("Retry Load") { store.reloadPaidState() }
                    .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
            } else if let ws = store.walletStatus, ws.configured, let addr = ws.address {
                VStack(alignment: .leading, spacing: 4) {
                    AdaptiveSplitRow(spacing: 6, verticalSpacing: 4, minSpacer: nil, trailingWrap: .flow) {
                        Text("Address").font(.caption).foregroundStyle(.secondary)
                    } trailing: {
                        HStack(spacing: 6) {
                            CalmStatusLabel(ws.backing.label, ws.backing.degradedFallback ? .attention : .ready)
                            CopyButton("Copy IMD wallet address", side: 20, text: addr)
                        }
                    }
                    Text(verbatim: addr).font(.caption.monospaced()).textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        .environment(\.layoutDirection, .leftToRight)
                    CaptionNote(
                        "Backed up in Wallet Recovery (.cloakvault) under IMD Ethereum Wallet. "
                            + "Keep Seat NFTs on your external wallet — this wallet is only for paying requests."
                    )
                }
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: nil, trailingWrap: .flow) {
                    TMFlowLayout(spacing: 6) {
                        Button(store.walletBusy ? "Reading chain…" : "Refresh Balances") {
                            store.refreshOnChainWallet(rpcURL: rpcURL)
                        }
                        .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                        .disabled(store.walletBusy || !canRead)
                        Button("Check Local Seat NFTs") { store.show(.wallet(addr)) }
                            .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                            .disabled(!store.canInspect(at: now))
                    }
                } trailing: {
                    if let oc = store.onChainStatus {
                        let isContract = oc.payerKind.lowercased().contains("unsupported")
                            || oc.payerKind.lowercased().contains("contract")
                        CalmStatusLabel(oc.payerKind.uppercased(), isContract ? .blocked : .ready)
                    } else if store.contractUnsupported {
                        CalmStatusLabel("CONTRACT", .blocked)
                    }
                }
                if store.contractUnsupported {
                    CaptionNote(
                        "Contract wallets are unsupported. IMD paid checkout requires an EOA or EIP-7702 wallet.",
                        color: .red
                    )
                }
                if let oc = store.onChainStatus {
                    LabeledContent("IMD balance", value: oc.tokenBalanceDisplay).monospacedDigit()
                    LabeledContent("ETH gas balance", value: oc.ethBalanceDisplay).monospacedDigit()
                    LabeledContent("Permit2 allowance", value: oc.permit2AllowanceDisplay).monospacedDigit()
                    if !oc.hasMinimumGas {
                        CaptionNote("Low ETH gas (< 0.0005 ETH) — add ETH before sending Permit2 approve or revoke.", color: .orange)
                    }
                    if oc.unlimitedAllowanceDetected {
                        CaptionNote("Unlimited Permit2 allowance detected on-chain. Use Revoke (0) to reset.", color: .red)
                    }
                }
                TextField("Secondary Ethereum RPC URL (optional https://)", text: rpcBind)
                    .textFieldStyle(.roundedBorder).environment(\.layoutDirection, .leftToRight)
            } else {
                Text(
                    "No dedicated IMD requester wallet yet. "
                        + "Watching external wallets/seats and checking briefs requires zero wallet keys."
                )
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                Button(store.walletBusy ? "Creating…" : "Create Dedicated IMD Wallet") {
                    store.createDedicatedWallet()
                }
                .buttonStyle(.cloakProminent).fixedSize().disabled(store.walletBusy)
            }
            if let err = store.walletError {
                IMDStatusCaption(text: err, isError: true)
            }
            if let note = store.walletNotice {
                IMDStatusCaption(text: note, isError: false)
            }
        }
        if store.walletStatus?.configured == true {
            IMDCardSection("IMD spend caps & Permit2 allowance") {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: nil, trailingWrap: .flow) {
                    TextField("Allowed payTo recipient (0x…)", text: recipBind)
                        .textFieldStyle(.roundedBorder).environment(\.layoutDirection, .leftToRight)
                } trailing: {
                    Button("Use Verified IMD Treasury") { allowedRecipient = imdCanonicalPayTo }
                        .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                }
                VStack(alignment: .leading, spacing: 6) {
                    LabeledContent("Per-request cap (IMD)") {
                        TextField("5", text: perBind).textFieldStyle(.roundedBorder)
                            .frame(maxWidth: 180)
                    }
                    LabeledContent("Cumulative cap (IMD)") {
                        TextField("25", text: cumBind).textFieldStyle(.roundedBorder)
                            .frame(maxWidth: 180)
                    }
                    Toggle("Require explicit Mainnet opt-in", isOn: $mainnetOptInRequired)
                        .fixedSize(horizontal: false, vertical: true)
                    HStack {
                        Spacer()
                        Button("Save Caps") { saveCaps() }
                            .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                            .disabled(store.walletBusy)
                    }
                }
                let optInRequired = store.journalPolicy?.mainnetOptInRequired ?? true
                Toggle("Allow Ethereum Mainnet Permit2 transaction", isOn: $permit2MainnetOptIn)
                    .fixedSize(horizontal: false, vertical: true)
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: nil, trailingWrap: .flow) {
                    TextField("Bounded Permit2 grant (IMD)", text: grantBind)
                        .textFieldStyle(.roundedBorder)
                } trailing: {
                    TMFlowLayout(spacing: 6) {
                        Button("Approve Permit2") { approveGrant() }
                            .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                            .disabled(
                                store.walletBusy || !canRead || store.hasUncertainOrders
                                    || (optInRequired && !permit2MainnetOptIn)
                            )
                        Button("Revoke (0)") {
                            store.approvePermit2(
                                amountAtomic: "0", mainnetOptIn: false, rpcURL: rpcURL
                            )
                        }
                        .buttonStyle(.cloakPush).controlSize(.small).fixedSize()
                        .disabled(store.walletBusy || !canRead || store.hasUncertainOrders)
                    }
                }
                if store.hasUncertainOrders {
                    CaptionNote(
                        "Permit2 allowance changes are locked while an IMD payment is pending or uncertain. "
                            + "Reconcile in Activity → Mine first.",
                        color: .orange
                    )
                }
                if let rule = store.journalPolicy?.rules.values.first {
                    let spentStr = imdFormatAtomicDisplay(rule.cumulativeSpentAtomic)
                    let capStr = imdFormatAtomicDisplay(rule.cumulativeCapAtomic)
                    Text(verbatim: "Recorded spend: \(spentStr) / \(capStr) cap")
                        .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .onAppear { hydrateFromPolicy() }
            .onChange(of: store.journalPolicy) { _, _ in hydrateFromPolicy() }
        }
    }

    private func hydrateFromPolicy() {
        guard let pol = store.journalPolicy, pol != lastHydratedPolicy else { return }
        lastHydratedPolicy = pol
        mainnetOptInRequired = pol.mainnetOptInRequired
        if !pol.allowedRecipients.isEmpty {
            allowedRecipient = pol.allowedRecipients.joined(separator: ", ")
        }
        if let rule = pol.rules.values.first {
            perRequestIMD = imdFormatExactAtomic(rule.perRequestCapAtomic, symbol: "", grouped: false)
            cumulativeIMD = imdFormatExactAtomic(rule.cumulativeCapAtomic, symbol: "", grouped: false)
        }
    }

    private func saveCaps() {
        let trimmedRecip = allowedRecipient.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRecip.isEmpty else {
            store.setWalletError(
                "Enter at least one allowed payTo 0x recipient (or click Use Verified IMD Treasury)."
            )
            return
        }
        guard let perAtom = imdDecimalToAtomicString(perRequestIMD),
              let cumAtom = imdDecimalToAtomicString(cumulativeIMD)
        else {
            store.setWalletError("Enter valid non-negative IMD cap amounts (up to 18 decimals).")
            return
        }
        store.saveSpendPolicy(
            allowedRecipient: trimmedRecip,
            perRequestCapAtomic: perAtom,
            cumulativeCapAtomic: cumAtom,
            mainnetOptInRequired: mainnetOptInRequired
        )
    }

    private func approveGrant() {
        guard let grantAtom = imdDecimalToAtomicString(permit2GrantIMD), grantAtom != "0" else {
            store.setWalletError("Enter a positive IMD Permit2 allowance amount, or use Revoke (0).")
            return
        }
        store.approvePermit2(
            amountAtomic: grantAtom, mainnetOptIn: permit2MainnetOptIn, rpcURL: rpcURL
        )
    }
}
