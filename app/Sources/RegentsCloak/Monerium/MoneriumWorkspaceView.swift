import AppKit
import CloakChat
import CloakControl
import SwiftUI

private enum MoneriumActiveSheet: Identifiable {
    case connectOAuth
    case linkSiwe
    case clearSignReview

    var id: String {
        switch self {
        case .connectOAuth: "connectOAuth"
        case .linkSiwe: "linkSiwe"
        case .clearSignReview: "clearSignReview"
        }
    }
}

struct MoneriumWorkspaceView: View {
    private static let docsURL = URL(string: "https://docs.monerium.com")!
    private static let moneriumBlue = Color(red: 49.0 / 255.0, green: 109.0 / 255.0, blue: 244.0 / 255.0)

    let isVisible: Bool
    var onSwitchRail: (PrivateFundsRail) -> Void = { _ in }

    @Bindable var store: MoneriumStore = .shared
    private let settings = AppSettings.standard

    @State private var selectedTab: MoneriumWorkspaceTab
    @State private var activeSheet: MoneriumActiveSheet?

    init(
        isVisible: Bool,
        onSwitchRail: @escaping (PrivateFundsRail) -> Void = { _ in },
        store: MoneriumStore = .shared,
        initialTab: MoneriumWorkspaceTab = .overview
    ) {
        self.isVisible = isVisible
        self.onSwitchRail = onSwitchRail
        self.store = store
        self._selectedTab = State(initialValue: initialTab)
    }
    @State private var confirmExternalURL: URL?

    // OAuth & SIWE form inputs
    @State private var oauthClientID = ""
    @State private var oauthEmail = ""
    @State private var oauthCodeInput = ""
    @State private var oauthStateInput = ""
    @State private var siweAddressInput = ""
    @State private var siweSignatureInput = ""

    // Send SEPA form inputs
    @State private var sourceAddressInput = ""
    @State private var recipientNameInput = ""
    @State private var recipientCountryInput = ""
    @State private var recipientIbanInput = ""
    @State private var amountEurInput = ""
    @State private var memoInput = ""
    @State private var dailyLimitInput = ""
    @State private var reviewSignatureInput = ""
    @State private var reviewRiskAck = false
    @State private var reviewProductionAck = false

    // Activity inline filter
    @State private var activityFilter = ""
    @State private var copiedTag: String?

    private var normalizedIban: String? {
        MoneriumIbanValidator.validate(recipientIbanInput)
    }

    private var ibanValid: Bool { normalizedIban != nil }

    private var counterpartError: String? {
        guard let iban = normalizedIban else { return nil }
        return MoneriumCounterpartValidator.validate(
            kind: store.selectedRecipientKind,
            name: recipientNameInput,
            country: recipientCountryInput,
            normalizedIban: iban
        )
    }

    private var amountCents: UInt64? {
        MoneriumAmountParser.parseEurToCents(amountEurInput)
    }

    private var filteredOrders: [MoneriumOrderDTO] {
        let q = activityFilter.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return store.orders }
        return store.orders.filter { order in
            order.id.lowercased().contains(q)
                || order.kind.lowercased().contains(q)
                || order.state.lowercased().contains(q)
                || order.chain.lowercased().contains(q)
                || order.amount.lowercased().contains(q)
                || (order.memo?.lowercased().contains(q) ?? false)
                || (order.counterpart?.details.name.lowercased().contains(q) ?? false)
                || (order.counterpart?.identifier.iban.lowercased().contains(q) ?? false)
        }
    }

    var body: some View {
        Form {
            headerSection
            postureSection

            if let err = store.lastError {
                Section { ShieldedWalletProblemText(message: err) }
            }

            if !store.isConnected, let oauthErr = store.status?.lastOauthError, !oauthErr.isEmpty {
                Section { ShieldedWalletProblemText(message: "OAuth callback: \(oauthErr)") }
            }

            if let note = store.lastAttentionNotice {
                Section {
                    InlineNoticeBanner(text: note, tone: .attention, symbol: "info.circle.fill") {
                        Button("Dismiss") { store.lastAttentionNotice = nil }
                            .controlSize(.small)
                    }
                }
            }

            switch selectedTab {
            case .overview:
                overviewSections
            case .send:
                sendSepaSections
            case .activity:
                activitySections
            }
        }
        .formStyle(.grouped)
        .scrollContentBackground(.hidden)
        .textSelection(.enabled)
        .contentMargins(.top, 8, for: .scrollContent)
        .cloakExternalBrowserSheet($confirmExternalURL)
        .onAppear {
            store.setVisible(isVisible)
        }
        .onChange(of: isVisible) { _, next in
            store.setVisible(next)
        }
        .onDisappear {
            store.setVisible(false)
        }
        .onChange(of: store.sessionToken.generation) { _, _ in
            activeSheet = nil
            confirmExternalURL = nil
            oauthClientID = ""
            reviewRiskAck = false
            reviewProductionAck = false
        }
        .onChange(of: store.status?.configuredClientId) { _, next in
            if oauthClientID.isEmpty, let next, !next.isEmpty { oauthClientID = next }
        }
        .onChange(of: store.linkedAddressInput) { _, next in
            if sourceAddressInput.isEmpty && !next.isEmpty { sourceAddressInput = next }
        }
        .onChange(of: store.pendingReview != nil) { _, hasReview in
            if hasReview {
                reviewRiskAck = false
                reviewProductionAck = false
                reviewSignatureInput = ""
                activeSheet = .clearSignReview
            }
        }
        .sheet(item: $activeSheet) { sheet in
            sheetContent(for: sheet)
        }
        .cloakAgentDetails(
            CloakAgentDetailSpec(
                elementID: "monerium.workspace.surface",
                tier: .surface,
                title: "Monerium EURe / SEPA Instant",
                summary: "Self-custody SEPA Instant IBAN bridge to EURe on Gnosis, Base, "
                    + "Ethereum, and Polygon with local ERC-7730 clear-signing.",
                fields: [
                    .init("API Base", store.environment.apiBaseURLString, monospaced: true),
                    .init("API Header", "Accept: application/vnd.monerium.api-v2+json", monospaced: true),
                    .init("Auth Flow", "OAuth 2.0 PKCE (S256) + EIP-4361 SIWE"),
                    .init("Signing Gate", "ApprovalBindingV3 + PolicyEpoch + Touch ID"),
                ],
                mcpTools: [
                    "cloak_monerium_status",
                    "cloak_monerium_list_ibans",
                    "cloak_monerium_list_orders",
                    "cloak_monerium_draft_sepa_order",
                ]
            ),
            settings: settings
        )
    }

    private var headerSection: some View {
        Section {
            AdaptiveSplitRow(spacing: 10, verticalSpacing: 8, minSpacer: 8) {
                HStack(spacing: 10) {
                    BrandLogoView(asset: .monerium, size: 28)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Monerium")
                            .font(.headline)
                        Text("SEPA Instant IBAN ↔ EURe · \(store.environment.displayName)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
            } trailing: {
                HStack(spacing: 8) {
                    Picker(
                        "Monerium Environment",
                        selection: Binding(
                            get: { store.environment },
                            set: { store.selectEnvironment($0) }
                        )
                    ) {
                        Text("Sandbox").tag(MoneriumEnvironment.sandbox)
                        Text("Production").tag(MoneriumEnvironment.production)
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .frame(width: 170)
                    .disabled(store.busy || store.signing)

                    Button {
                        confirmExternalURL = Self.docsURL
                    } label: {
                        HStack(spacing: 3) {
                            Text("Docs")
                            Image(systemName: "arrow.up.right")
                                .font(.caption2)
                                .accessibilityHidden(true)
                        }
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(Color.accentColor)
                    .controlSize(.small)
                }
            }

            AdaptiveSegmentedPicker(title: "Monerium Section", selection: $selectedTab, fixedSegmented: false) {
                ForEach(MoneriumWorkspaceTab.allCases) { tab in
                    Text(tabLabel(for: tab)).tag(tab)
                }
            }

            if store.environment.isProduction {
                InlineNoticeBanner(
                    text: store.productionOptedIn
                        ? "Production is unlocked for this session. Outgoing SEPA transfers "
                            + "burn real EURe and still require Touch ID."
                        : "Production moves real EUR on mainnet. Sandbox is recommended "
                            + "for testing; unlock Production with Touch ID when ready.",
                    title: "Production Mainnet Safety Gate",
                    tone: .attention,
                    symbol: "exclamationmark.triangle.fill"
                ) {
                    if !store.productionOptedIn {
                        Button("Unlock with Touch ID") {
                            Task { await store.enableProductionWithTouchID() }
                        }
                        .controlSize(.small)
                        .disabled(store.signing || !store.liveAllowed)
                    }
                }
            }
        }
    }

    @ViewBuilder
    private var postureSection: some View {
        if !store.liveAllowed, let reason = store.transportDecision.reasonMessage {
            Section {
                InlineNoticeBanner(
                    text: reason,
                    title: "Network Paused by Global Connections",
                    tone: .off,
                    symbol: "lock.fill"
                ) {
                    Button("Connection Settings") {
                        ArrivalCueStore.shared.pulse(.settingsConnections)
                        AppDelegate.current?.showSettings(on: .general)
                    }
                    .controlSize(.small)
                }
            }
        }
    }

    @ViewBuilder
    private var overviewSections: some View {
        Section("Account & Session") {
            LabeledContent("Status") {
                HStack(spacing: 6) {
                    Circle()
                        .fill(store.isConnected ? Color.green : Color.secondary.opacity(0.45))
                        .frame(width: 7, height: 7)
                    Text(store.isConnected ? "Connected" : "Not connected")
                        .foregroundStyle(store.isConnected ? .primary : .secondary)
                }
            }

            if let email = store.status?.session.email {
                LabeledContent("Monerium Account", value: email)
            }
            if let profileState = store.status?.session.profileState, !profileState.isEmpty {
                LabeledContent("KYC Profile State", value: profileState.capitalized)
            }

            Toggle(
                "Route Monerium over Tor",
                isOn: Binding(
                    get: { store.preferTor },
                    set: { store.setPreferTor($0) }
                )
            )
            LabeledContent("Network Routing") {
                Text(
                    store.preferTor
                        ? (store.torAvailable
                            ? "Routed via Tor (socks5h)"
                            : "Tor required — paused until Tor is running")
                        : "Direct HTTPS (pinned origin)"
                )
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.trailing)
            }

            TMFlowLayout(spacing: 8, lineSpacing: 6) {
                if store.isConnected {
                    Button(store.busy ? "Syncing…" : "Sync Now") {
                        Task { await store.syncFromMonerium(silent: false) }
                    }
                    .buttonStyle(.cloakProminent)
                    .controlSize(.small)
                    .disabled(store.busy || !store.liveAllowed)

                    Button("Link Wallet (SIWE)…") {
                        siweAddressInput = store.linkedAddressInput
                        siweSignatureInput = ""
                        activeSheet = .linkSiwe
                    }
                    .controlSize(.small)
                    .disabled(store.busy || !store.liveAllowed)

                    Button("Disconnect") {
                        Task { await store.disconnectSession() }
                    }
                    .controlSize(.small)
                    .disabled(store.busy)
                } else {
                    Button("Connect Monerium (OAuth PKCE)…") {
                        activeSheet = .connectOAuth
                    }
                    .buttonStyle(.cloakProminent)
                    .controlSize(.small)
                    .disabled(store.busy || !store.liveAllowed)
                }
            }
        }

        Section("Dedicated SEPA Instant IBAN") {
            if store.ibans.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Text("No dedicated IBAN provisioned yet for \(store.environment.displayName).")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                    HStack(spacing: 8) {
                        Picker(
                            "Target Chain",
                            selection: Binding(
                                get: { store.selectedChain },
                                set: { store.selectChain($0) }
                            )
                        ) {
                            ForEach(MoneriumChain.allCases) { chain in
                                Text(chain.displayName).tag(chain)
                            }
                        }
                        .frame(maxWidth: 160)

                        Button("Provision IBAN (Touch ID)") {
                            let target = store.linkedAddressInput.isEmpty ? sourceAddressInput : store.linkedAddressInput
                            Task { await store.provisionIban(address: target) }
                        }
                        .controlSize(.small)
                        .disabled(!store.isConnected || !store.liveAllowed || store.busy || store.signing)
                    }
                }
            } else {
                ForEach(store.ibans) { iban in
                    VStack(alignment: .leading, spacing: 6) {
                        LabeledContent("IBAN") {
                            HStack(spacing: 6) {
                                Text(MoneriumIbanValidator.formatGrouped(iban.iban))
                                    .font(.system(.callout, design: .monospaced))
                                copyButton(iban.iban, tag: "iban-\(iban.iban)")
                            }
                        }
                        if !iban.bic.isEmpty {
                            LabeledContent("BIC / SWIFT") {
                                HStack(spacing: 6) {
                                    Text(iban.bic).font(.system(.callout, design: .monospaced))
                                    copyButton(iban.bic, tag: "bic-\(iban.iban)")
                                }
                            }
                        }
                        LabeledContent("Target Chain", value: iban.chain.capitalized)
                        LabeledContent("Status", value: iban.state.isEmpty ? "Active" : iban.state.capitalized)
                        LabeledContent("Linked Wallet") {
                            ShieldedWalletAddress(address: iban.address, sensitive: false, copyLabel: "Copy wallet address")
                        }
                        if store.isConnected && store.liveAllowed {
                            let targetAddr = store.linkedAddressInput.isEmpty
                                ? sourceAddressInput : store.linkedAddressInput
                            let needsMove = !targetAddr.isEmpty && (
                                iban.chain.caseInsensitiveCompare(store.selectedChain.wireName(for: store.environment)) != .orderedSame
                                || iban.address.caseInsensitiveCompare(targetAddr) != .orderedSame
                            )
                            if needsMove {
                                Button("Move IBAN to \(store.selectedChain.displayName) (Touch ID)") {
                                    Task { await store.moveIban(iban: iban.iban, address: targetAddr) }
                                }
                                .controlSize(.small)
                                .disabled(store.busy || store.signing)
                            }
                        }
                    }
                    .padding(.vertical, 2)
                }
            }
        }

        Section("EURe Balances & Private Routing") {
            if store.balances.isEmpty {
                Text("Connect and sync to inspect EURe balances across Gnosis, Base, Ethereum, and Polygon.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else {
                ForEach(store.balances) { bal in
                    LabeledContent("\(bal.chain.capitalized) (\(bal.address.prefix(6))…\(bal.address.suffix(4)))") {
                        Text("\(MoneriumAmountParser.formatCents(bal.amountCents)) EURe")
                            .font(.system(.callout, design: .monospaced))
                    }
                }
            }

            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Shield EURe into Private Funds")
                        .font(.callout.weight(.medium))
                    Text("Route settled EURe into Privacy Pools v2 or RAILGUN over Tor.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            } trailing: {
                HStack(spacing: 8) {
                    Button("Privacy Pools v2") { onSwitchRail(.privacyPools) }
                        .controlSize(.small)
                    Button("RAILGUN") { onSwitchRail(.railgun) }
                        .controlSize(.small)
                }
            }
        }

        if let daily = store.status?.dailySpend {
            Section("Durable Daily Outflow Limit") {
                LabeledContent("Used Today (\(daily.utcDay))", value: daily.usedFormatted)
                LabeledContent("Remaining Today", value: "\(daily.remainingFormatted) of \(daily.limitFormatted)")
                HStack(spacing: 8) {
                    TextField("New daily EUR cap (e.g. 2500.00)", text: $dailyLimitInput)
                        .font(.system(.callout, design: .monospaced))
                    Button("Update Cap (Touch ID)") {
                        let raw = dailyLimitInput
                        Task {
                            await store.updateDailyLimit(limitEur: raw)
                            if store.lastError == nil { dailyLimitInput = "" }
                        }
                    }
                    .controlSize(.small)
                    .disabled(store.signing || MoneriumAmountParser.parseEurToCents(dailyLimitInput) == nil)
                }
            }
        }
    }

    @ViewBuilder
    private var sendSepaSections: some View {
        if !store.pendingDrafts.isEmpty {
            Section("Agent-Drafted SEPA Intents (Owner Approval Required)") {
                ForEach(store.pendingDrafts) { draft in
                    VStack(alignment: .leading, spacing: 6) {
                        AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, minSpacer: 8) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("\(draft.preview.amountEurFormatted) → \(draft.recipientName)")
                                    .font(.callout.weight(.semibold))
                                Text("\(MoneriumIbanValidator.formatGrouped(draft.recipientIban)) · drafted by \(draft.proposedBy)")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        } trailing: {
                            HStack(spacing: 6) {
                                Button("Review & Sign…") {
                                    let kind = MoneriumRecipientKind(rawValue: draft.recipientKind ?? "") ?? .company
                                    store.selectRecipientKind(kind)
                                    sourceAddressInput = draft.sourceAddress
                                    recipientNameInput = draft.recipientName
                                    recipientCountryInput = draft.recipientCountry ?? ""
                                    recipientIbanInput = draft.recipientIban
                                    amountEurInput = draft.preview.amountEurDecimal
                                    memoInput = draft.memo ?? ""
                                    Task {
                                        await store.prepareSepaOrder(
                                            sourceAddress: draft.sourceAddress,
                                            recipientName: draft.recipientName,
                                            recipientKind: kind,
                                            recipientCountry: draft.recipientCountry,
                                            recipientIban: draft.recipientIban,
                                            amountEur: draft.preview.amountEurDecimal,
                                            memo: draft.memo,
                                            sourceDraftId: draft.draftId
                                        )
                                    }
                                }
                                .buttonStyle(.cloakProminent)
                                .controlSize(.small)

                                Button("Dismiss") {
                                    Task { await store.dismissDraft(draft.draftId) }
                                }
                                .controlSize(.small)
                            }
                        }
                        if !draft.rationale.isEmpty {
                            Text(draft.rationale)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    .padding(.vertical, 2)
                }
            }
        }

        Section("Prepare EURe → SEPA Instant Wire") {
            Picker(
                "Source Chain",
                selection: Binding(get: { store.selectedChain }, set: { store.selectChain($0) })
            ) {
                ForEach(MoneriumChain.allCases) { chain in
                    Text("\(chain.displayName) (Chain \(chain.chainID(for: store.environment)))").tag(chain)
                }
            }

            Picker(
                "Signing Account",
                selection: Binding(get: { store.selectedAccountKind }, set: { store.selectAccountKind($0) })
            ) {
                ForEach(MoneriumAccountKind.allCases) { kind in
                    Text(kind.displayName).tag(kind)
                }
            }

            TextField("Source EVM / Safe Address (0x…)", text: $sourceAddressInput)
                .font(.system(.callout, design: .monospaced))
            Picker(
                "Recipient Type",
                selection: Binding(
                    get: { store.selectedRecipientKind },
                    set: { store.selectRecipientKind($0) }
                )
            ) {
                ForEach(MoneriumRecipientKind.allCases) { kind in
                    Text(kind.displayName).tag(kind)
                }
            }
            .pickerStyle(.segmented)
            TextField(
                store.selectedRecipientKind == .individual
                    ? "Recipient First & Last Name" : "Recipient Company Name",
                text: $recipientNameInput
            )
            TextField("Recipient Country (2-letter ISO, optional — defaults to IBAN)", text: $recipientCountryInput)
                .font(.system(.callout, design: .monospaced))
            if let cerr = counterpartError, !recipientNameInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Text(cerr)
                    .font(.caption)
                    .foregroundStyle(Color.orange)
            }
            VStack(alignment: .leading, spacing: 3) {
                TextField("Recipient SEPA IBAN", text: $recipientIbanInput)
                    .font(.system(.callout, design: .monospaced))
                if !recipientIbanInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Text(
                        ibanValid
                            ? "Valid IBAN: \(MoneriumIbanValidator.formatGrouped(recipientIbanInput))"
                            : "Enter a valid ISO 13616 IBAN (MOD-97 checksum checked locally)."
                    )
                    .font(.caption)
                    .foregroundStyle(ibanValid ? Color.secondary : Color.orange)
                }
            }
            TextField("Amount (EUR, e.g. 125.50)", text: $amountEurInput)
                .font(.system(.callout, design: .monospaced))
            TextField("SEPA Reference / Invoice Memo", text: $memoInput)

            HStack {
                if let cents = amountCents {
                    Text("Exact wire: \(MoneriumAmountParser.formatCents(cents))")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer(minLength: 8)
                Button("Review Clear-Sign Preview…") {
                    Task {
                        await store.prepareSepaOrder(
                            sourceAddress: sourceAddressInput.trimmingCharacters(in: .whitespacesAndNewlines),
                            recipientName: recipientNameInput,
                            recipientKind: store.selectedRecipientKind,
                            recipientCountry: recipientCountryInput,
                            recipientIban: recipientIbanInput,
                            amountEur: amountEurInput,
                            memo: memoInput
                        )
                    }
                }
                .buttonStyle(.cloakProminent)
                .disabled(
                    store.busy
                        || !ibanValid
                        || counterpartError != nil
                        || amountCents == nil
                        || recipientNameInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        || sourceAddressInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                )
            }
        }
    }

    @ViewBuilder
    private var activitySections: some View {
        Section("SEPA & EURe Orders") {
            if store.orders.count > 5 {
                TextField("Filter by IBAN, recipient, chain, or memo…", text: $activityFilter)
                    .textFieldStyle(.roundedBorder)
            }

            if filteredOrders.isEmpty {
                Text(
                    store.orders.isEmpty
                        ? "No incoming SEPA Instant mints or outgoing wires recorded yet."
                        : "No orders match “\(activityFilter)”."
                )
                .font(.callout)
                .foregroundStyle(.secondary)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        ForEach(filteredOrders) { order in
                            orderRow(order)
                            Divider()
                        }
                    }
                    .padding(.vertical, 4)
                }
                .frame(minHeight: 160, maxHeight: 360)
            }

            if !store.orders.isEmpty {
                HStack {
                    Text(filteredOrders.count == 1 ? "1 order" : "\(filteredOrders.count) orders")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button("Clear Displayed History") {
                        Task { await store.clearDisplayHistory() }
                    }
                    .controlSize(.small)
                }
            }
        }

        if !store.intents.isEmpty {
            Section("Durable Pre-Broadcast Journal") {
                LazyVStack(alignment: .leading, spacing: 8) {
                    ForEach(store.intents) { intent in
                        LabeledContent("\(intent.preview.amountEurFormatted) → \(intent.recipientName)") {
                            Text(intent.phase.capitalized)
                                .font(.caption)
                                .foregroundStyle(intent.phase == "reconciling" ? Color.orange : Color.secondary)
                        }
                    }
                }
            }
        }
    }

    private func orderRow(_ order: MoneriumOrderDTO) -> some View {
        let isIncoming = order.kind.lowercased() == "issue"
        return AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, minSpacer: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(isIncoming ? "Incoming SEPA → EURe" : "Outgoing EURe → SEPA")
                    .font(.callout.weight(.medium))
                Text(
                    [
                        order.counterpart?.details.name,
                        order.memo,
                        order.chain.capitalized,
                    ]
                    .compactMap { $0 }
                    .filter { !$0.isEmpty }
                    .joined(separator: " · ")
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }
        } trailing: {
            VStack(alignment: .trailing, spacing: 2) {
                Text("\(isIncoming ? "+" : "−")€\(order.amount)")
                    .font(.system(.callout, design: .monospaced).weight(.semibold))
                    .foregroundStyle(isIncoming ? Color.green : Color.primary)
                Text(order.state.capitalized)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
    }

    @ViewBuilder
    private func sheetContent(for sheet: MoneriumActiveSheet) -> some View {
        switch sheet {
        case .connectOAuth:
            VStack(alignment: .leading, spacing: 14) {
                Text("Connect Monerium (\(store.environment.displayName))")
                    .font(.title3.weight(.semibold))
                Text("Uses OAuth 2.0 PKCE (S256). Tokens are sealed in your macOS Keychain and never written in plaintext.")
                    .font(.callout)
                    .foregroundStyle(.secondary)

                HStack(spacing: 8) {
                    TextField("Monerium OAuth Client ID", text: $oauthClientID)
                        .textFieldStyle(.roundedBorder)
                        .font(.system(.callout, design: .monospaced))
                    Button("Save") {
                        Task { await store.saveClientId(oauthClientID) }
                    }
                    .controlSize(.small)
                    .disabled(store.busy)
                    Button("Portal ↗") {
                        let portal = store.environment.isProduction
                            ? "https://monerium.app" : "https://monerium.dev"
                        confirmExternalURL = URL(string: portal)
                    }
                    .controlSize(.small)
                }
                if let src = store.status?.clientIdSource {
                    Text("Client ID source: \(src)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Picker(
                    "OAuth Callback",
                    selection: Binding(
                        get: { store.useLoopbackOAuth },
                        set: { store.setUseLoopbackOAuth($0) }
                    )
                ) {
                    Text("cloak:// Deep Link").tag(false)
                    Text("127.0.0.1:47814 Loopback").tag(true)
                }
                .pickerStyle(.segmented)
                TextField("Pre-fill Email (optional)", text: $oauthEmail)
                    .textFieldStyle(.roundedBorder)

                HStack {
                    Button("Open Monerium Sign-In ↗") {
                        Task {
                            if let url = await store.startOAuthSignIn(clientId: oauthClientID, email: oauthEmail) {
                                oauthStateInput = store.pendingOAuth?.state ?? ""
                                confirmExternalURL = url
                            }
                        }
                    }
                    .buttonStyle(.cloakProminent)
                    .disabled(store.busy)
                    Spacer()
                }

                Divider()
                Text("Finish Sign-In (paste code & state from redirect URL)")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                TextField("Authorization Code", text: $oauthCodeInput)
                    .textFieldStyle(.roundedBorder)
                    .font(.system(.callout, design: .monospaced))
                TextField("OAuth State", text: $oauthStateInput)
                    .textFieldStyle(.roundedBorder)
                    .font(.system(.callout, design: .monospaced))

                HStack {
                    Spacer()
                    Button("Cancel") { activeSheet = nil }
                    Button("Complete Sign-In") {
                        Task {
                            await store.completeOAuth(code: oauthCodeInput, state: oauthStateInput)
                            if store.isConnected { activeSheet = nil }
                        }
                    }
                    .buttonStyle(.cloakProminent)
                    .disabled(oauthCodeInput.isEmpty || oauthStateInput.isEmpty || store.busy)
                }
            }
            .padding(20)
            .frame(minWidth: 420)
            .textSelection(.enabled)

        case .linkSiwe:
            VStack(alignment: .leading, spacing: 14) {
                Text("Link Self-Custody Wallet (EIP-4361 SIWE)")
                    .font(.title3.weight(.semibold))
                TextField("Wallet or Safe Address (0x…)", text: $siweAddressInput)
                    .textFieldStyle(.roundedBorder)
                    .font(.system(.callout, design: .monospaced))

                HStack(spacing: 8) {
                    if store.activeWalletMatches(siweAddressInput) {
                        Button("Sign & Link with Cloak Wallet (Touch ID)") {
                            let pid = store.status?.session.defaultProfile ?? ""
                            Task {
                                await store.signAndLinkWithCloakWallet(profileId: pid, address: siweAddressInput)
                                if store.lastError == nil { activeSheet = nil }
                            }
                        }
                        .buttonStyle(.cloakProminent)
                        .controlSize(.small)
                        .disabled(store.signing || (store.status?.session.defaultProfile ?? "").isEmpty)
                    }
                    Button("Generate SIWE & Ownership Message") {
                        Task { await store.buildSiweChallenge(address: siweAddressInput) }
                    }
                    .controlSize(.small)
                    .disabled(siweAddressInput.isEmpty || store.busy)
                }

                if let ch = store.pendingSiwe {
                    GroupBox("Ownership Proof Message") {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(ch.ownershipMessage)
                                .font(.system(.caption, design: .monospaced))
                            Text("SIWE EIP-191 Digest: \(ch.siweEip191DigestHex)")
                                .font(.system(.caption2, design: .monospaced))
                                .foregroundStyle(.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }

                    TextField("Signed 0x… Signature", text: $siweSignatureInput)
                        .textFieldStyle(.roundedBorder)
                        .font(.system(.callout, design: .monospaced))
                }

                HStack {
                    Spacer()
                    Button("Cancel") { activeSheet = nil }
                    Button("Link with Touch ID") {
                        let pid = store.status?.session.defaultProfile ?? ""
                        Task {
                            await store.submitAddressLink(
                                profileId: pid,
                                address: siweAddressInput,
                                signature: siweSignatureInput
                            )
                            if store.pendingSiwe == nil { activeSheet = nil }
                        }
                    }
                    .buttonStyle(.cloakProminent)
                    .disabled(siweSignatureInput.isEmpty || store.signing)
                }
            }
            .padding(20)
            .frame(minWidth: 440)
            .textSelection(.enabled)

        case .clearSignReview:
            if let review = store.pendingReview {
                let preview = review.intent.preview
                VStack(alignment: .leading, spacing: 12) {
                    Text(preview.action)
                        .font(.title3.weight(.semibold))
                    Text(preview.summary)
                        .font(.callout)
                        .foregroundStyle(.secondary)

                    GroupBox("ERC-7730 Clear-Sign Details") {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(preview.fields) { field in
                                LabeledContent(field.label) {
                                    Text(field.value)
                                        .font(field.monospaced ? .system(.caption, design: .monospaced) : .caption)
                                }
                            }
                            Divider()
                            Text("Signed Message: \(preview.placeOrderMessage)")
                                .font(.system(.caption2, design: .monospaced))
                            Text("ApprovalBindingV3 Digest: \(review.intent.approvalBinding.artifactOrArgsSha256)")
                                .font(.system(.caption2, design: .monospaced))
                                .foregroundStyle(.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }

                    ForEach(preview.risks) { flag in
                        InlineNoticeBanner(
                            text: flag.detail,
                            title: flag.title,
                            tone: flag.severity == "critical" ? .attention : .off,
                            symbol: "exclamationmark.triangle.fill"
                        ) {}
                    }

                    if preview.requiresProductionOptIn {
                        Toggle("I confirm sending real live EUR on Production mainnet", isOn: $reviewProductionAck)
                    }
                    if preview.requiresRiskAck {
                        Toggle("I verified the recipient name, IBAN, and EUR amount", isOn: $reviewRiskAck)
                    }

                    let useCloakWallet = review.intent.accountKind == "selfCustodyEoa"
                        && store.activeWalletMatches(review.intent.sourceAddress)
                        && reviewSignatureInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty

                    TextField(
                        useCloakWallet
                            ? "External / Safe Signature Override (optional — Cloak Wallet ready)"
                            : "Wallet EIP-191 / Safe Signature (0x…)",
                        text: $reviewSignatureInput
                    )
                    .textFieldStyle(.roundedBorder)
                    .font(.system(.callout, design: .monospaced))

                    HStack {
                        Spacer()
                        Button("Cancel") {
                            store.cancelPendingReview()
                            activeSheet = nil
                        }
                        Button(useCloakWallet ? "Sign & Send with Cloak Wallet (Touch ID)" : "Approve & Send (Touch ID)") {
                            Task {
                                await store.approveAndExecutePendingOrder(
                                    signatureHex: reviewSignatureInput,
                                    riskAcknowledged: reviewRiskAck || !preview.requiresRiskAck,
                                    productionConfirmed: reviewProductionAck || !preview.requiresProductionOptIn,
                                    submitRemote: true,
                                    signWithCloakWallet: useCloakWallet
                                )
                                if store.pendingReview == nil { activeSheet = nil }
                            }
                        }
                        .buttonStyle(.cloakProminent)
                        .disabled(
                            store.signing
                                || (!useCloakWallet
                                    && reviewSignatureInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                                || (preview.requiresRiskAck && !reviewRiskAck)
                                || (preview.requiresProductionOptIn && !reviewProductionAck)
                        )
                    }
                }
                .padding(20)
                .frame(minWidth: 480)
                .textSelection(.enabled)
            }
        }
    }

    private func tabLabel(for tab: MoneriumWorkspaceTab) -> String {
        switch tab {
        case .overview:
            return tab.rawValue
        case .send:
            let count = store.pendingDrafts.count
            return count > 0 ? "Send SEPA (\(count) \(count == 1 ? "draft" : "drafts"))" : tab.rawValue
        case .activity:
            let count = store.orders.count
            return count > 0 ? "Activity (\(count))" : tab.rawValue
        }
    }

    private func copyButton(_ value: String, tag: String) -> some View {
        Button {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(value, forType: .string)
            copiedTag = tag
        } label: {
            Image(systemName: copiedTag == tag ? "checkmark" : "doc.on.doc")
                .font(.caption)
        }
        .buttonStyle(.plain)
        .foregroundStyle(copiedTag == tag ? Color.green : Self.moneriumBlue)
        .accessibilityLabel("Copy value")
    }
}
