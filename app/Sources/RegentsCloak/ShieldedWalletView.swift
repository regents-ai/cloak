import CloakChat
import CloakControl
import SwiftUI

/// The Shielded Wallet window: a RAILGUN wallet for USDC and ETH, in dev
/// builds only.
struct ShieldedWalletView: View {
    static var isAvailable: Bool {
        #if CLOAK_SHIELDED_WALLET_DEV
        Bundle.main.bundleIdentifier == "sh.regents.cloak.dev" || Places.isWalletPreview
        #else
        false
        #endif
    }

    var body: some View {
        #if CLOAK_SHIELDED_WALLET_DEV
        // Each opening starts with fresh screens: no sheet, typed secret or
        // shown phrase outlives a closing of the window.
        WalletScreens(wallet: .shared)
            .id(ShieldedWallet.shared.visit)
            .frame(minWidth: 620, idealWidth: 660, minHeight: 620, idealHeight: 700)
        #else
        EmptyView()
        #endif
    }
}

#if CLOAK_SHIELDED_WALLET_DEV
private struct WalletScreens: View {
    let wallet: ShieldedWallet
    @State private var creating = false
    @State private var adding = false
    @State private var connectingHardware = false

    var body: some View {
        switch wallet.phase {
        case .closed, .opening:
            VStack(spacing: 12) {
                ProgressView()
                if wallet.torPosture == .bootstrapping {
                    Text("Starting isolated Tor circuit…")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .noWallet where creating:
            CreateWallet(wallet: wallet) { creating = false }
        case .noWallet:
            Form {
                NetworkSection(wallet: wallet)
                Section {
                    VStack(spacing: 16) {
                        Image(systemName: "lock.shield")
                            .font(.system(size: 34))
                            .foregroundStyle(.tint)
                        Text("Hold and send USDC and ETH privately on Ethereum.")
                            .multilineTextAlignment(.center)
                        HStack(spacing: 10) {
                            Button("Create wallet") { creating = true }
                                .buttonStyle(.borderedProminent)
                            Button("Add existing") { adding = true }
                            Button("USB Hardware…") { connectingHardware = true }
                        }
                        .controlSize(.large)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 28)
                }
            }
            .formStyle(.grouped)
            .sheet(isPresented: $adding) { AddWallet(wallet: wallet) }
            .sheet(isPresented: $connectingHardware) { ShieldedWalletHardwareSheet(wallet: wallet) }
        case .needsTestChain:
            Form {
                NetworkSection(wallet: wallet)
                Section {
                    HStack {
                        Text("Run a chain on this Mac with test funds.")
                        Spacer()
                        if wallet.startingTestChain {
                            ProgressView()
                                .controlSize(.small)
                            Text("Starting…")
                                .foregroundStyle(.secondary)
                        } else {
                            Button("Start") { wallet.startTestChain() }
                                .disabled(!wallet.online)
                        }
                    }
                    ProblemText(wallet: wallet, place: .testChain)
                } footer: {
                    ShieldedWalletOfflineNote(wallet: wallet)
                }
            }
            .formStyle(.grouped)
        case .ready(let opened):
            WalletForm(wallet: wallet, opened: opened)
        case .failed(let message):
            Form {
                NetworkSection(wallet: wallet)
                Section {
                    ShieldedWalletProblemText(message: message)
                    HStack {
                        Button("Try again") { wallet.reopen() }
                        Spacer()
                        ForgetButton(wallet: wallet)
                    }
                    ProblemText(wallet: wallet, place: .forget)
                }
            }
            .formStyle(.grouped)
        }
    }
}

private struct NetworkSection: View {
    @Bindable var wallet: ShieldedWallet

    var body: some View {
        Section {
            Picker(selection: $wallet.network) {
                ForEach(ShieldedWalletNetwork.allCases) { network in
                    Text(network.title).tag(network)
                }
            } label: {
                HStack(spacing: 8) {
                    Text("Network")
                    if wallet.network == .testChain { ShieldedWalletPill.testFunds }
                    if case .noWallet = wallet.phase {
                        if !wallet.online {
                            TorPosturePill(posture: .offline)
                        } else if wallet.allowDirectWithoutTor {
                            TorPosturePill(posture: .directClearnet)
                        }
                    } else {
                        TorPosturePill(posture: wallet.torPosture)
                    }
                }
            }
        }
    }
}

private struct TorPosturePill: View {
    let posture: ShieldedWallet.TorPosture

    var body: some View {
        switch posture {
        case .connected:
            ShieldedWalletPill(words: "Tor isolated", color: .green)
        case .bootstrapping:
            ShieldedWalletPill(words: "Tor connecting…", color: .blue)
        case .directClearnet:
            ShieldedWalletPill(words: "Direct · no Tor", color: .orange)
        case .offline:
            ShieldedWalletPill(words: "Offline", color: .gray)
        case .failed:
            ShieldedWalletPill(words: "Tor failed", color: .red)
        }
    }
}

private struct WalletForm: View {
    private enum WalletTab: String, CaseIterable, Identifiable {
        case overview = "Overview"
        case poolAndNotes = "Pool & Notes"
        case swap = "Swap"
        case fundAI = "Fund AI"

        var id: Self { self }
    }

    private struct SheetLaunch: Identifiable {
        let id = UUID()
        let kind: ShieldedWalletAction.Kind
        let tokenSymbol: String?
        let amount: String?
    }

    @Bindable var wallet: ShieldedWallet
    let opened: ShieldedWalletOpened
    @State private var selectedTab: WalletTab = .overview
    @State private var sheetLaunch: SheetLaunch?
    @State private var phrase: String?
    @State private var showingNodes = false
    @State private var showingAudit = false
    @State private var showingEphemeralVaults = false

    private var knownPublicEOAs: Set<String> {
        Set([opened.publicAddress].compactMap { $0 })
    }

    var body: some View {
        VStack(spacing: 0) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(WalletTab.allCases) { tab in
                        let isSelected = selectedTab == tab
                        Button {
                            selectedTab = tab
                        } label: {
                            Text(tab.rawValue)
                                .font(.callout.weight(isSelected ? .semibold : .regular))
                                .lineLimit(1)
                                .fixedSize()
                                .foregroundStyle(isSelected ? Color.white : Color.primary)
                                .padding(.horizontal, 14)
                                .padding(.vertical, 6)
                                .background(
                                    isSelected ? Color.accentColor : Color.primary.opacity(0.06),
                                    in: Capsule()
                                )
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(isSelected ? [.isSelected] : [])
                    }
                }
                .padding(.horizontal, 20)
                .padding(.top, 12)
                .padding(.bottom, 8)
            }
            .accessibilityLabel("Shielded Wallet sections")

            Divider()

            switch selectedTab {
            case .overview:
                overviewForm
            case .poolAndNotes:
                poolAndNotesForm
            case .swap:
                if opened.canSend {
                    ShieldedPrivateSwapView(
                        dataSource: wallet.liveDataSource,
                        securityProfile: wallet.securityProfile,
                        ledger: wallet.phase3Ledger,
                        poolSnapshot: wallet.poolSnapshot,
                        recentActivity: wallet.activitySnapshot?.entries ?? [],
                        spendableNotes: wallet.notesSnapshot?.spendableNotes ?? [],
                        transport: wallet.phase2TransportPosture,
                        initialSourceChainId: wallet.network.shieldedChainId,
                        onAuthenticateOwner: { _ in true }
                    )
                } else {
                    viewOnlyUnavailableForm(feature: "Private swaps")
                }
            case .fundAI:
                if opened.canSend {
                    VStack(spacing: 0) {
                        ShieldedFundPrivateAIView(
                            dataSource: wallet.liveDataSource,
                            securityProfile: wallet.securityProfile,
                            ledger: wallet.phase3Ledger,
                            knownPublicEOAs: knownPublicEOAs,
                            sourceChainId: wallet.network.shieldedChainId,
                            suggestedDestination: { target in
                                await wallet.suggestedAIDestinationAddress(for: target)
                            },
                            onAuthenticateOwner: { _ in true }
                        )
                        Divider()
                        HStack(spacing: 10) {
                            Image(systemName: "arrow.uturn.backward.circle")
                                .foregroundStyle(.secondary)
                                .accessibilityHidden(true)
                            let vaultCount = wallet.ephemeralVaults.count
                            Text(
                                vaultCount == 0
                                    ? "One-time ephemeral AI addresses can always be re-shielded back to 0zk."
                                    : "\(vaultCount) one-time ephemeral \(vaultCount == 1 ? "vault" : "vaults") tracked for 0zk recovery."
                            )
                            .font(.caption)
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                            Spacer()
                            Button("Ephemeral Vaults…") {
                                showingEphemeralVaults = true
                            }
                            .controlSize(.small)
                        }
                        .padding(.horizontal, 20)
                        .padding(.vertical, 10)
                        .background(.bar)
                    }
                    .task {
                        _ = try? await wallet.loadEphemeralVaults()
                    }
                } else {
                    viewOnlyUnavailableForm(feature: "1-click Private AI funding")
                }
            }
        }
        .sheet(item: $sheetLaunch) { launch in
            ShieldedWalletActionSheet(
                wallet: wallet,
                opened: opened,
                kind: launch.kind,
                initialTokenSymbol: launch.tokenSymbol,
                initialAmount: launch.amount
            )
        }
        .sheet(isPresented: $showingNodes) {
            PrivacyNodesSheet(wallet: wallet)
        }
        .sheet(isPresented: $showingAudit) {
            ShieldedPrivacyAuditSheet(wallet: wallet)
        }
        .sheet(isPresented: $showingEphemeralVaults) {
            VStack(alignment: .leading, spacing: 0) {
                ScrollView {
                    ShieldedEphemeralVaultsRecoveryView(wallet: wallet)
                        .padding(24)
                }
                Divider()
                HStack {
                    Spacer()
                    Button("Done") { showingEphemeralVaults = false }
                        .keyboardShortcut(.defaultAction)
                }
                .padding(.horizontal, 24)
                .padding(.vertical, 14)
            }
            .frame(minWidth: 540, idealWidth: 580, minHeight: 320, idealHeight: 480, maxHeight: 620)
        }
        .sheet(isPresented: Binding(get: { phrase != nil }, set: { if !$0 { phrase = nil } })) {
            VStack(alignment: .leading, spacing: 18) {
                Text("Recovery phrase")
                    .font(.title2.weight(.semibold))
                PhraseGrid(words: phrase?.split(whereSeparator: \.isWhitespace).map(String.init) ?? [])
                HStack(alignment: .center) {
                    if let phrase {
                        ShieldedCopyButton(text: phrase, sensitive: true, label: "Copy phrase")
                    }
                    Spacer()
                    Button("Done") {
                        ShieldedWalletClipboard.shared.clearNowIfOwned()
                        phrase = nil
                    }
                    .keyboardShortcut(.defaultAction)
                }
                Text("Copied secrets clear automatically after 30 seconds, or immediately when you close this window or sleep your Mac.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(24)
            .frame(width: 480)
        }
    }

    private var overviewForm: some View {
        Form {
            NetworkSection(wallet: wallet)
            Section {
                ShieldedVaultHeroCard(
                    wallet: wallet,
                    opened: opened,
                    onAction: { kind in
                        sheetLaunch = SheetLaunch(kind: kind, tokenSymbol: nil, amount: nil)
                    },
                    onVerifyPrivacy: {
                        showingAudit = true
                    }
                )
                SyncRow(wallet: wallet)
                ProblemText(wallet: wallet, place: .sync)
                if wallet.network == .testChain, opened.canSend {
                    HStack {
                        Button("Test funds") { wallet.addTestFunds() }
                            .disabled(!wallet.online)
                        if wallet.faucets > 0 {
                            ProgressView()
                                .controlSize(.small)
                        }
                    }
                    ProblemText(wallet: wallet, place: .testFunds)
                }
            } footer: {
                ShieldedWalletOfflineNote(wallet: wallet)
            }
            if opened.canSend, let snapshot = wallet.snapshot, !snapshot.publicTokens.isEmpty {
                Section("Public") {
                    ForEach(snapshot.publicTokens, id: \.token) { token in
                        let amt = ShieldedAmount(units: token.amount, decimals: token.decimals, symbol: token.symbol)
                        Text(amt.formatted)
                            .monospacedDigit()
                            .tip(amt.isSubMicroDust ? "\(amt.entry) \(amt.symbol)" : "")
                    }
                }
            }
            PrivacyAndNodesSection(
                wallet: wallet,
                opened: opened,
                showingNodes: $showingNodes)
            Section("Addresses") {
                LabeledContent("Private address") { ShieldedWalletAddress(address: opened.privateAddress) }
                if let address = opened.publicAddress {
                    LabeledContent("Public address") { ShieldedWalletAddress(address: address) }
                }
            }
            Section {
                if opened.canSend {
                    Button("Recovery phrase") {
                        Task { phrase = await wallet.recoveryPhrase() }
                    }
                    ProblemText(wallet: wallet, place: .recoveryPhrase)
                }
                ForgetButton(wallet: wallet)
                ProblemText(wallet: wallet, place: .forget)
            }
        }
        .formStyle(.grouped)
    }

    private var poolAndNotesForm: some View {
        Form {
            NetworkSection(wallet: wallet)
            Section {
                ShieldedWalletPhase2Panel(
                    dataSource: wallet.liveDataSource,
                    chainId: wallet.network.chainId,
                    onSelectBucketAmount: opened.canSend ? { symbol, bucketAmount in
                        sheetLaunch = SheetLaunch(kind: .deposit, tokenSymbol: symbol, amount: bucketAmount)
                    } : nil
                )
            }
        }
        .formStyle(.grouped)
    }

    private func viewOnlyUnavailableForm(feature: String) -> some View {
        Form {
            Section {
                VStack(alignment: .leading, spacing: 8) {
                    Label("View-only wallet", systemImage: "eye")
                        .font(.headline)
                    Text("\(feature) require spending keys. Add a wallet with a recovery phrase to sign transactions.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.vertical, 6)
            }
        }
        .formStyle(.grouped)
    }
}

private struct PrivacyAndNodesSection: View {
    @Bindable var wallet: ShieldedWallet
    let opened: ShieldedWalletOpened
    @Binding var showingNodes: Bool

    var body: some View {
        let status = wallet.artifactStatus ?? opened.artifacts
        Section {
            LabeledContent("Proof of Innocence") {
                HStack(spacing: 6) {
                    Text(poiLabel(for: opened.poiPosture))
                        .foregroundStyle(.secondary)
                    InfoButton(
                        "Proof of Innocence",
                        note: "Kohaku syncs PPOI Merkle leaves by range (zero blinded-commitment queries). Spend proofs are submitted over an isolated Tor circuit.")
                }
            }
            LabeledContent("Circuit artifacts") {
                HStack(spacing: 8) {
                    if wallet.prewarming {
                        ProgressView()
                            .controlSize(.small)
                        if let progress = wallet.artifactProgress {
                            Text("\(progress.circuit) (\(progress.done)/\(progress.total))")
                                .font(.caption)
                                .monospacedDigit()
                                .foregroundStyle(.secondary)
                        } else {
                            Text("Pre-warming…")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    } else if status.ready {
                        ShieldedWalletPill(words: "SHA-256 verified", color: .green)
                    } else {
                        Text("\(status.cachedCircuits.count)/\(status.cachedCircuits.count + status.missingCircuits.count) cached")
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                        Button("Pre-warm") { wallet.prewarmArtifacts() }
                            .controlSize(.small)
                            .disabled(!wallet.online)
                    }
                }
            }
            ProblemText(wallet: wallet, place: .artifacts)
            LabeledContent("RPC quorum") {
                HStack(spacing: 8) {
                    if opened.rpcQuorumCount >= 2 {
                        ShieldedWalletPill(words: "\(opened.rpcQuorumCount)-RPC quorum", color: .green)
                    } else {
                        Text("Single RPC")
                            .foregroundStyle(.secondary)
                    }
                    Button("Configure…") { showingNodes = true }
                        .controlSize(.small)
                }
            }
            if wallet.online && !wallet.isTorLocked {
                Toggle("Direct clearnet (disable Tor)", isOn: $wallet.allowDirectWithoutTor)
            }
        } header: {
            Text("Privacy & Nodes")
        } footer: {
            if wallet.isTorLocked {
                Text("Anon only locks Tor ON for every connection with per-operation circuit isolation and remote DNS. Clearnet fallback is disabled.")
            } else if wallet.allowDirectWithoutTor && wallet.online {
                Text("Direct clearnet exposes your IP address to RPC, indexer, and broadcaster servers. Turn this off to restore Tor isolation.")
            } else {
                Text("Tor isolation is ON by default (remote DNS, TLS session resumption off, fail-closed on Tor errors). Pre-warmed circuit artifacts are SHA-256 pinned locally.")
            }
        }
    }

    private func poiLabel(for posture: String) -> String {
        switch posture {
        case "local-merkle-poi": "Local Merkle POI"
        case "test-chain-no-poi", "disabled-testchain": "Test chain (no POI)"
        default: posture
        }
    }
}

private struct PrivacyNodesSheet: View {
    @Bindable var wallet: ShieldedWallet
    @Environment(\.dismiss) private var dismiss
    @State private var rpcsText = ""
    @State private var broadcasterURL = ""
    @State private var broadcasterAddress = ""
    @State private var fallbackBroadcastersText = ""
    @State private var contract7702 = ""
    @State private var builderRPC = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Privacy & Node Endpoints")
                .font(.title2.weight(.semibold))
                .padding(.horizontal, 20)
            Form {
                Section {
                    TextEditor(text: $rpcsText)
                        .font(.system(.caption, design: .monospaced))
                        .frame(height: 76)
                    Toggle("Require pre-warmed circuits before proving", isOn: $wallet.requirePrewarmedArtifacts)
                } header: {
                    Text("\(wallet.network.title) HTTPS RPCs (one per line)")
                } footer: {
                    Text("Configure 2 or more independent HTTPS RPCs to require quorum agreement on critical chain reads. Leave empty to use the default endpoint.")
                }

                Section {
                    TextField("Broadcaster HTTPS URL", text: $broadcasterURL, prompt: Text("https://…"))
                    TextField("Broadcaster 0zk address", text: $broadcasterAddress, prompt: Text("0zk…"))
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Fallback broadcasters (optional · https://url | 0zk… per line)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        TextEditor(text: $fallbackBroadcastersText)
                            .font(.system(.caption, design: .monospaced))
                            .frame(height: 60)
                    }
                } header: {
                    Text("Pinned Public Broadcaster & Failover")
                } footer: {
                    Text("Only the primary and fallback broadcaster URLs you pin are allowlisted in the Tor tunnel. On network failure, Cloak checks on-chain nullifiers before automatically failing over with shared-nullifier mutual exclusion.")
                }

                Section {
                    TextField("RelayAdapt7702 contract", text: $contract7702, prompt: Text("0x…"))
                    TextField("Builder RPC HTTPS URL", text: $builderRPC, prompt: Text("https://…"))
                } header: {
                    Text("Sponsored EIP-7702 (Experimental)")
                }
            }
            .formStyle(.grouped)
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Save") {
                    wallet.updatePrivacyNodes(
                        customRPCs: rpcsText,
                        broadcasterURL: wallet.network != .testChain
                            ? broadcasterURL.trimmingCharacters(in: .whitespacesAndNewlines) : nil,
                        broadcasterAddress: wallet.network != .testChain
                            ? broadcasterAddress.trimmingCharacters(in: .whitespacesAndNewlines) : nil,
                        fallbackBroadcasters: fallbackBroadcastersText,
                        contract7702: contract7702.trimmingCharacters(in: .whitespacesAndNewlines),
                        builderRPC: builderRPC.trimmingCharacters(in: .whitespacesAndNewlines)
                    )
                    dismiss()
                }
                .keyboardShortcut(.defaultAction)
            }
            .padding(.horizontal, 20)
            .padding(.bottom, 16)
        }
        .padding(.top, 20)
        .frame(minWidth: 520, minHeight: 560)
        .onAppear {
            rpcsText = wallet.customRPCsText
            broadcasterURL = wallet.configuredBroadcasterURL
            broadcasterAddress = wallet.configuredBroadcasterAddress
            fallbackBroadcastersText = wallet.configuredFallbackBroadcastersText
            contract7702 = wallet.configured7702Contract
            builderRPC = wallet.configured7702BuilderRPC
        }
    }
}

private struct PrivateRow: View {
    let token: ShieldedWalletSnapshot.Private

    var body: some View {
        HStack(spacing: 8) {
            Text(ShieldedAmount(units: token.available, decimals: token.decimals, symbol: token.symbol).formatted)
                .monospacedDigit()
                .privacySensitive()
            Spacer()
            if !token.pending.isZero {
                Text(ShieldedAmount(units: token.pending, decimals: token.decimals, symbol: token.symbol).formatted)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
                    .privacySensitive()
                ShieldedWalletPill(words: "Pending", color: .orange)
                InfoButton("Pending", note: "New funds wait for an innocence check before they can be spent.")
            }
        }
    }
}

private struct ShieldedVaultHeroCard: View {
    let wallet: ShieldedWallet
    let opened: ShieldedWalletOpened
    let onAction: (ShieldedWalletAction.Kind) -> Void
    let onVerifyPrivacy: () -> Void

    var body: some View {
        let artifactReady = (wallet.artifactStatus ?? opened.artifacts).ready
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Label("Shielded Pool", systemImage: "lock.shield.fill")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.secondary)
                if !opened.canSend {
                    ShieldedWalletPill(words: "View only", color: .gray)
                }
                Spacer()
                Button {
                    onVerifyPrivacy()
                } label: {
                    Label("Verify Privacy…", systemImage: "checkmark.shield")
                        .font(.caption.weight(.medium))
                }
                .controlSize(.small)
                .buttonStyle(.bordered)
            }

            if let snapshot = wallet.snapshot, let primary = snapshot.privateTokens.first {
                VStack(alignment: .leading, spacing: 6) {
                    Text(ShieldedAmount(units: primary.available, decimals: primary.decimals, symbol: primary.symbol).formatted)
                        .font(.system(size: 30, weight: .semibold, design: .rounded))
                        .monospacedDigit()
                        .privacySensitive()

                    if !primary.pending.isZero {
                        HStack(spacing: 6) {
                            Text(ShieldedAmount(units: primary.pending, decimals: primary.decimals, symbol: primary.symbol).formatted)
                                .font(.callout)
                                .monospacedDigit()
                                .foregroundStyle(.secondary)
                                .privacySensitive()
                            ShieldedWalletPill(words: "Pending POI", color: .orange)
                            InfoButton("Pending", note: "New funds wait for an innocence check before they can be spent.")
                        }
                    }

                    let secondaryTokens = Array(snapshot.privateTokens.dropFirst())
                    if !secondaryTokens.isEmpty {
                        VStack(alignment: .leading, spacing: 4) {
                            ForEach(secondaryTokens, id: \.token) { token in
                                PrivateRow(token: token)
                                    .font(.callout.weight(.medium))
                            }
                        }
                        .padding(.top, 2)
                    }
                }
            } else {
                Text("Sync to reveal private balances.")
                    .font(.title3.weight(.medium))
                    .foregroundStyle(.secondary)
                    .padding(.vertical, 4)
            }

            if opened.canSend {
                HStack(spacing: 10) {
                    Button {
                        onAction(.deposit)
                    } label: {
                        Label("Deposit", systemImage: "arrow.down.circle.fill")
                    }
                    .buttonStyle(.borderedProminent)

                    Button {
                        onAction(.send)
                    } label: {
                        Label("Send", systemImage: "paperplane.fill")
                    }
                    .buttonStyle(.bordered)

                    Button {
                        onAction(.withdraw)
                    } label: {
                        Label("Withdraw", systemImage: "arrow.up.circle")
                    }
                    .buttonStyle(.bordered)

                    Spacer()
                }
                .controlSize(.large)
                .disabled(!wallet.online)
            }

            HStack(spacing: 6) {
                ShieldedWalletPill(words: "CSW2 0600", color: .green)
                ShieldedWalletPill(
                    words: artifactReady ? "SHA-256 Pinned" : "Artifacts Pending",
                    color: artifactReady ? .green : .secondary
                )
                if !wallet.configuredBroadcasterURL.isEmpty {
                    ShieldedWalletPill(words: "0-ETH Gasless", color: .green)
                }
                if let hw = wallet.custodyMetadata {
                    ShieldedWalletPill(words: hw.badgeLabel, color: .blue)
                        .tip(ShieldedHardwareDisclosure.summary)
                }
                Spacer()
            }
            .padding(.top, 2)
        }
        .padding(.vertical, 6)
    }
}

private struct SyncRow: View {
    let wallet: ShieldedWallet

    var body: some View {
        HStack(spacing: 8) {
            // The time since the last save moves on by itself.
            TimelineView(.everyMinute) { _ in
                Text(status)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
            Spacer()
            if wallet.syncs > 0 {
                ProgressView()
                    .controlSize(.small)
                Button("Cancel") { wallet.endSession() }
            }
            Button("Sync") { wallet.sync() }
                .disabled(!wallet.online || wallet.syncs > 0)
        }
    }

    private var status: String {
        if wallet.syncs > 0 {
            guard let progress = wallet.syncProgress else { return "Syncing…" }
            return "Block \(progress.block.formatted()) of \(progress.target.formatted())"
        }
        guard let snapshot = wallet.snapshot else { return "Not synced yet" }
        let block = "Block \(snapshot.block.formatted())"
        guard let savedAt = wallet.savedAt else { return block }
        return "\(block) · \(savedAt.formatted(.relative(presentation: .named)))"
    }
}

private struct ForgetButton: View {
    let wallet: ShieldedWallet
    @State private var asking = false

    var body: some View {
        Button("Forget wallet", role: .destructive) { asking = true }
            .alert("Forget this wallet?", isPresented: $asking) {
                Button("Forget wallet", role: .destructive) { wallet.forget() }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("You’ll need its recovery phrase or viewing key to add it again.")
            }
    }
}

private struct CreateWallet: View {
    let wallet: ShieldedWallet
    let finish: () -> Void
    @State private var phrase: String?
    @State private var revealed = false
    @State private var problem: String?
    @State private var saved = false
    @State private var attempt = 0

    var body: some View {
        Form {
            Section("Recovery phrase") {
                if let phrase {
                    if revealed {
                        PhraseGrid(words: phrase.split(whereSeparator: \.isWhitespace).map(String.init))
                        HStack(alignment: .top) {
                            Text("Write these 12 words down. Anyone who has them can spend from this wallet, and nothing can recover them.")
                                .fixedSize(horizontal: false, vertical: true)
                            Spacer()
                            ShieldedCopyButton(text: phrase, sensitive: true, label: "Copy")
                        }
                        Toggle("I saved them", isOn: $saved)
                            .toggleStyle(.checkbox)
                    } else {
                        VStack(alignment: .leading, spacing: 10) {
                            Text("Your 12-word recovery phrase is hidden until you reveal it. Make sure nobody can see your screen.")
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                            Button("Reveal recovery phrase") { revealed = true }
                                .buttonStyle(.borderedProminent)
                        }
                        .padding(.vertical, 6)
                    }
                } else if problem == nil {
                    ProgressView()
                        .frame(maxWidth: .infinity)
                }
                if let problem {
                    ShieldedWalletProblemText(message: problem)
                    if phrase == nil {
                        Button("Try again") { attempt += 1 }
                    }
                }
            }
            Section {
                HStack {
                    Spacer()
                    Button("Cancel") {
                        ShieldedWalletClipboard.shared.clearNowIfOwned()
                        finish()
                    }
                    .keyboardShortcut(.cancelAction)
                    Button("Continue", action: save)
                        .keyboardShortcut(.defaultAction)
                        .disabled(phrase == nil || !revealed || !saved)
                }
            }
        }
        .formStyle(.grouped)
        .task(id: attempt) {
            problem = nil
            do {
                phrase = try await wallet.newPhrase()
            } catch {
                problem = ShieldedWallet.message(for: error)
            }
        }
    }

    private func save() {
        guard let phrase else { return }
        do {
            try wallet.create(phrase: phrase)
            ShieldedWalletClipboard.shared.clearNowIfOwned()
            finish()
        } catch {
            problem = ShieldedWallet.message(for: error)
        }
    }
}

private struct AddWallet: View {
    let wallet: ShieldedWallet
    @Environment(\.dismiss) private var dismiss
    @State private var kind = Kind.phrase
    @State private var secret = ""
    @State private var problem: String?
    @State private var adding = false

    private enum Kind {
        case phrase, viewingKey
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Add wallet")
                .font(.title2.weight(.semibold))
            Picker("Kind", selection: $kind) {
                Text("Phrase").tag(Kind.phrase)
                Text("Viewing key").tag(Kind.viewingKey)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            SecureField(kind == .phrase ? "Recovery phrase" : "Viewing key", text: $secret)
                .textFieldStyle(.roundedBorder)
                .privacySensitive()
            if let problem { ShieldedWalletProblemText(message: problem) }
            HStack {
                if adding {
                    ProgressView()
                        .controlSize(.small)
                }
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Add", action: add)
                    .keyboardShortcut(.defaultAction)
                    .disabled(secret.isEmpty || adding)
            }
        }
        .padding(24)
        .frame(width: 440)
        .onChange(of: kind) {
            secret = ""
            problem = nil
        }
    }

    private func add() {
        let entry: ShieldedWalletSecret = switch kind {
        // A phrase is its words, in lower case, one space apart.
        case .phrase: .phrase(secret.lowercased().split(whereSeparator: \.isWhitespace).joined(separator: " "))
        case .viewingKey: .viewingKey(secret.trimmingCharacters(in: .whitespacesAndNewlines))
        }
        problem = nil
        adding = true
        Task {
            defer { adding = false }
            do {
                try await wallet.add(entry)
                dismiss()
            } catch {
                problem = ShieldedWallet.message(for: error)
            }
        }
    }
}

/// The words of a recovery phrase, numbered, three to a row.
private struct PhraseGrid: View {
    let words: [String]

    var body: some View {
        Grid(alignment: .leading, horizontalSpacing: 24, verticalSpacing: 10) {
            ForEach(0..<(words.count + 2) / 3, id: \.self) { row in
                GridRow {
                    ForEach(row * 3..<min(row * 3 + 3, words.count), id: \.self) { index in
                        HStack(spacing: 8) {
                            Text("\(index + 1)")
                                .monospacedDigit()
                                .foregroundStyle(.secondary)
                                .frame(minWidth: 18, alignment: .trailing)
                            Text(words[index])
                                .monospaced()
                        }
                    }
                }
            }
        }
        .privacySensitive()
        .padding(.vertical, 6)
    }
}

private struct ProblemText: View {
    let wallet: ShieldedWallet
    let place: ShieldedWallet.Place

    var body: some View {
        if let problem = wallet.problem, problem.place == place {
            ShieldedWalletProblemText(message: problem.message)
        }
    }
}

/// Why the network buttons are off, under them, while the security profile
/// keeps the wallet off the network.
struct ShieldedWalletOfflineNote: View {
    let wallet: ShieldedWallet

    var body: some View {
        if !wallet.online {
            Text("Local only blocks all network access. Choose Anon only (Tor) or All modes in Settings to sync.")
        }
    }
}

/// A problem, beside the control that caused it.
/// Long or multi-line technical RPC errors collapse into a 1–2 line plain-English summary
/// with an expandable scrollable "Technical details" disclosure so dialogs never overflow.
struct ShieldedWalletProblemText: View {
    let message: String
    @State private var showDetails = false

    private var isLongTechnicalError: Bool {
        message.count > 140 || message.contains("\n")
    }

    private var summaryLine: String {
        let firstLine = message
            .split(whereSeparator: \.isNewline)
            .first
            .map(String.init) ?? message
        if firstLine.count <= 140 {
            return firstLine
        }
        return String(firstLine.prefix(137)).trimmingCharacters(in: .whitespacesAndNewlines) + "…"
    }

    var body: some View {
        if isLongTechnicalError {
            VStack(alignment: .leading, spacing: 6) {
                Label(summaryLine, systemImage: "exclamationmark.circle.fill")
                    .font(.callout)
                    .foregroundStyle(.red)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
                DisclosureGroup("Technical details", isExpanded: $showDetails) {
                    VStack(alignment: .leading, spacing: 6) {
                        ScrollView {
                            Text(message)
                                .font(.caption.monospaced())
                                .textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .frame(maxHeight: 110)
                        HStack {
                            Spacer()
                            ShieldedCopyButton(text: message, sensitive: false, label: "Copy details")
                        }
                    }
                    .padding(8)
                    .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
                .font(.caption)
                .foregroundStyle(.secondary)
            }
        } else {
            Label(message, systemImage: "exclamationmark.circle.fill")
                .font(.callout)
                .foregroundStyle(.red)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// A state word on a faint tint of its colour with scheme-adapted contrast ink.
struct ShieldedWalletPill: View {
    let words: String
    let color: Color
    @Environment(\.colorScheme) private var scheme

    /// On everything on the test chain, so nobody mistakes it for real money.
    static var testFunds: Self { Self(words: "Test funds", color: .purple) }

    private var foregroundInk: Color {
        if color == .secondary || color == .gray {
            return .secondary
        }
        return scheme == .dark ? color.mix(with: .white, by: 0.25) : color.mix(with: .black, by: 0.38)
    }

    var body: some View {
        Text(words)
            .font(.caption2.weight(.semibold))
            .lineLimit(1)
            .foregroundStyle(foregroundInk)
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .background(color.opacity(scheme == .dark ? 0.22 : 0.14), in: Capsule())
            .fixedSize()
    }
}

/// Copies via `ShieldedWalletClipboard` with automatic 30-second clearing.
struct ShieldedCopyButton: View {
    let text: String
    var sensitive: Bool = false
    var label: String? = nil
    @State private var copied = false

    var body: some View {
        Button {
            ShieldedWalletClipboard.shared.copy(text, sensitive: sensitive)
            copied = true
            Task {
                try? await Task.sleep(for: .seconds(2))
                copied = false
            }
        } label: {
            if let label {
                Label(
                    copied ? (sensitive ? "Copied · 30s" : "Copied") : label,
                    systemImage: copied ? "checkmark" : "doc.on.doc")
            } else {
                Image(systemName: copied ? "checkmark" : "doc.on.doc")
            }
        }
        .controlSize(.small)
        .help(sensitive ? "Copy (this Mac only · clears automatically after 30s)" : "Copy (this Mac only)")
    }
}

/// An address or transaction hash with auto-clearing Copy.
/// Set `wrappedFull: true` on confirm/review screens so the user can visually verify every
/// character without relying on a hover tooltip.
struct ShieldedWalletAddress: View {
    let address: String
    var sensitive: Bool = true
    var wrappedFull: Bool = false

    var body: some View {
        if wrappedFull {
            HStack(alignment: .top, spacing: 6) {
                Text(address)
                    .font(.caption.monospaced())
                    .textSelection(.enabled)
                    .multilineTextAlignment(.trailing)
                    .fixedSize(horizontal: false, vertical: true)
                    .privacySensitive(sensitive)
                ShieldedCopyButton(text: address, sensitive: sensitive)
                    .buttonStyle(.borderless)
            }
        } else {
            HStack(spacing: 4) {
                Text(Self.short(address))
                    .monospaced()
                    .lineLimit(1)
                    .tip(address)
                    .privacySensitive(sensitive)
                ShieldedCopyButton(text: address, sensitive: sensitive)
                    .buttonStyle(.borderless)
            }
        }
    }

    /// `0x` or `0zk`, the first four characters after it, `..`, the last four.
    static func short(_ value: String) -> String {
        let prefix = value.hasPrefix("0zk") ? "0zk" : value.hasPrefix("0x") ? "0x" : ""
        let rest = value.dropFirst(prefix.count)
        guard rest.count > 8 else { return value }
        return "\(prefix)\(rest.prefix(4))..\(rest.suffix(4))"
    }
}
#endif
