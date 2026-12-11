import CloakChat
import CloakSupervisor
import SwiftUI

struct ShieldedAnonFundsTermsGateView: View {
    var embeddedInForm = false
    var readOnly = false
    var acceptedAt: Date? = nil
    var onAccept: (() -> Void)? = nil
    var onClose: (() -> Void)? = nil

    @State private var acceptedBetaLoss = false
    @State private var acceptedProtocols = false

    private static let riskBullets: [LocalizedStringKey] = [
        "**Beta software — permanent loss of funds is possible:** Cloak Private Funds Wallet (RAILGUN, Privacy Pools v2, Zcash Testnet Beta, stealth addresses, and private swaps) is experimental open-source software offered “as is” with zero warranties. Bugs, failed proofs, relayer errors, or lost recovery phrases can permanently lock or destroy funds.",
        "**Unaudited smart contracts & third-party protocols:** Cloak connects to independent smart contracts, ASP services, relayers, and DEX/bridge routers outside Regents Labs' control. Regents Labs has not audited these contracts and cannot reverse, rescue, or insure transactions.",
        "**BN254 cryptography advisory (keep balances modest):** On December 6, 2026, the Ethereum Foundation highlighted accelerated research into BN254 discrete-log attacks. Keep shielded deposits modest while Cloak migrates toward post-quantum proving.",
        "**Self-custody on this Mac only:** Your recovery phrases, Keychain secrets, and encrypted vault state stay exclusively on this Mac and never sync to iCloud. EVM Private Funds uses a 12-word phrase; Zcash Testnet Beta uses an isolated 24-word ZIP-32 seed (never covered by 12-word EVM phrases or `.cloakvault` v1 backups). Back up both before wiping or replacing this Mac.",
        "**ASP screening & public Ragequit:** Privacy Pools v2 deposits enter **ASP Screening Pending** until bulk association-set verification succeeds. **Ragequit** is an explicit public exit that permanently links the withdrawal to your original deposit address on-chain.",
    ]

    private var canSign: Bool { acceptedBetaLoss && acceptedProtocols }
    private var subtitle: String {
        if readOnly {
            return acceptedAt.map { "Signed locally on this Mac on \($0.formatted(date: .abbreviated, time: .shortened))." } ?? "Signed locally on this Mac."
        }
        return "Review and sign locally before using Cloak Private Funds Wallet."
    }

    var body: some View {
        if embeddedInForm {
            Form {
                Section { headerRow.padding(.vertical, 2) }
                Section { bulletList } header: { Label("Beta Warning & Terms", systemImage: "exclamationmark.triangle") }
                if !readOnly {
                    Section("Sign Locally") {
                        toggles
                        HStack(spacing: 10) {
                            Label("Stored on this Mac only.", systemImage: "lock.fill").font(.caption).foregroundStyle(.secondary)
                            Spacer()
                            Button("Sign & Continue") { onAccept?() }.buttonStyle(.cloakProminent).disabled(!canSign)
                        }
                    }
                }
            }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
        } else {
            VStack(spacing: 0) {
                headerRow.padding(.horizontal, 22).padding(.vertical, 16)
                Divider()
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        Label("Beta Warning & Terms", systemImage: "exclamationmark.triangle").font(.subheadline.weight(.semibold))
                        bulletList
                    }.padding(.horizontal, 22).padding(.vertical, 16)
                }.frame(maxWidth: .infinity, maxHeight: .infinity).textSelection(.enabled)
                Divider()
                if readOnly {
                    HStack {
                        Label("Stored on this Mac only.", systemImage: "lock.fill").font(.caption).foregroundStyle(.secondary)
                        Spacer()
                        Button("Done") { onClose?() }.keyboardShortcut(.defaultAction)
                    }.padding(.horizontal, 22).padding(.vertical, 14)
                } else {
                    VStack(alignment: .leading, spacing: 10) {
                        toggles
                        HStack(spacing: 10) {
                            Label("Stored on this Mac only.", systemImage: "lock.fill").font(.caption).foregroundStyle(.secondary)
                            Spacer()
                            if let onClose { Button("Cancel", action: onClose).keyboardShortcut(.cancelAction) }
                            Button("Sign & Continue") { onAccept?() }.buttonStyle(.cloakProminent).disabled(!canSign).keyboardShortcut(.defaultAction)
                        }.padding(.top, 4)
                    }.padding(.horizontal, 22).padding(.vertical, 14)
                }
            }.frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private var headerRow: some View {
        HStack(alignment: .center, spacing: 10) {
            Image(systemName: "exclamationmark.shield").font(.title2).foregroundStyle(.orange).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Text("Cloak Private Funds Wallet Beta Terms").font(.headline)
                    ShieldedWalletPill(words: "Beta", color: .orange)
                }
                Text(subtitle).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            Spacer()
        }
    }

    private var bulletList: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(Self.riskBullets.enumerated()), id: \.offset) { _, bullet in
                HStack(alignment: .top, spacing: 8) {
                    Text("•").foregroundStyle(.secondary).accessibilityHidden(true)
                    Text(bullet).font(.callout).foregroundStyle(.primary.opacity(0.9)).fixedSize(horizontal: false, vertical: true)
                }
            }
        }.padding(.vertical, 2)
    }

    @ViewBuilder private var toggles: some View {
        Toggle(isOn: $acceptedBetaLoss) {
            Text("I understand Cloak Private Funds Wallet is beta software and permanent loss of funds is possible.").font(.callout).fixedSize(horizontal: false, vertical: true)
        }.toggleStyle(.checkbox)
        Toggle(isOn: $acceptedProtocols) {
            Text("I accept self-custody on this Mac only, modest BN254 deposit limits, ASP screening rules, and third-party protocol risks.").font(.callout).fixedSize(horizontal: false, vertical: true)
        }.toggleStyle(.checkbox)
    }
}

struct ShieldedPrivacyPoolsTabView: View {
    @Bindable var wallet: ShieldedWallet
    let opened: ShieldedWalletOpened
    @State private var opSheet: OpLaunch?
    @State private var loadingPoolStats = false
    @State private var poolStatsError: String?

    private struct OpLaunch: Identifiable {
        let id = UUID()
        let kind: PrivacyPoolsOperationKind
        let note: PrivacyPoolsNoteView?
        var presetSymbol: String? = nil
        var presetAmount: String? = nil
    }

    var body: some View {
        Form {
            ShieldedNetworkSection(wallet: wallet)

            if let pp = wallet.privacyPoolsState, !pp.supportedOnChain {
                Section("Privacy Pools v2") {
                    VStack(alignment: .leading, spacing: 10) {
                        Text("Privacy Pools v2 is live on Base, Ethereum, and Sepolia — not on \(wallet.network.title).").foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        HStack(spacing: 8) {
                            Button("Switch to Base") { wallet.network = .base }.buttonStyle(.cloakProminent)
                            Button("Switch to Ethereum") { wallet.network = .ethereum }
                        }
                    }.padding(.vertical, 4)
                }
            } else if let pp = wallet.privacyPoolsState {
                statusAndActionsSection(pp)
                balancesSection(pp)
                if opened.canSend { FundedWorkCloudWalletsSection() }
                poolExplorerSection(pp)
                notesSection(pp)
                if !pp.inFlightOps.isEmpty { recoverySection(pp) }
            } else {
                Section("Privacy Pools v2") {
                    if let p = wallet.problem, p.place == .privacyPools {
                        ShieldedWalletProblemText(message: p.message)
                        Button("Try again") { Task { await wallet.refreshPrivacyPoolsState() } }.controlSize(.small)
                    } else {
                        HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Loading Privacy Pools state…").foregroundStyle(.secondary) }
                    }
                }
            }
        }
        .formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
        .task(id: wallet.network) {
            poolStatsError = nil
            Launch.supervisor.runtimePacks.refreshAsync()
            await wallet.refreshPrivacyPoolsState()
            if wallet.privacyPoolsState?.supportedOnChain == true && wallet.privacyPoolsPoolSnapshot == nil && wallet.online && wallet.syncs == 0 {
                await loadStats()
            }
        }
        .onChange(of: Launch.supervisor.runtimePacks.state(for: .privacyPoolsV2)) { old, next in
            if !old.isReady && next.isReady { Task { await wallet.refreshPrivacyPoolsState() } }
        }
        .onChange(of: wallet.pendingShieldDeposit, initial: true) { _, _ in consumePendingDepositIfReady() }
        .onChange(of: wallet.privacyPoolsState?.supportedOnChain) { _, _ in consumePendingDepositIfReady() }
        .sheet(item: $opSheet) { launch in
            if let pp = wallet.privacyPoolsState {
                PrivacyPoolsOperationSheet(wallet: wallet, opened: opened, state: pp, kind: launch.kind, presetNote: launch.note, presetSymbol: launch.presetSymbol, presetAmount: launch.presetAmount)
            }
        }
    }

    private func consumePendingDepositIfReady() {
        guard let req = wallet.pendingShieldDeposit, req.rail == .privacyPoolsV2,
              opened.canSend, wallet.privacyPoolsState?.supportedOnChain == true else { return }
        wallet.pendingShieldDeposit = nil
        opSheet = OpLaunch(kind: .deposit, note: nil, presetSymbol: req.symbol, presetAmount: req.amount)
    }

    private func statusAndActionsSection(_ pp: PrivacyPoolsLiveState) -> some View {
        let runtimePacks = Launch.supervisor.runtimePacks
        let ppPack = runtimePacks.manifest.pack(.privacyPoolsV2)
        let ppPackState = runtimePacks.state(for: .privacyPoolsV2)
        let isStalePack: Bool = if case .stalePin = ppPackState { true } else { false }
        return Section {
            if !pp.workerAvailable || ppPackState.isBusy || (ppPack != nil && isStalePack) {
                if let pack = ppPack {
                    runtimePackBanner(pack: pack, state: ppPackState, manager: runtimePacks)
                } else if !pp.workerAvailable {
                    Label(pp.workerHint, systemImage: "exclamationmark.triangle").foregroundStyle(.orange).font(.callout).fixedSize(horizontal: false, vertical: true)
                }
            }
            LabeledContent("Circuits (SHA-256 pinned)") {
                HStack(spacing: 8) {
                    if wallet.ppBusy, let prog = wallet.ppProgress {
                        ProgressView().controlSize(.small)
                        Text("\(prog.circuit) (\(prog.done)/\(prog.total))").font(.caption).monospacedDigit().foregroundStyle(.secondary)
                    } else if pp.artifactsReady {
                        Text("Ready").foregroundStyle(.secondary)
                    } else {
                        Text("\(pp.cachedCircuits.count)/\(pp.cachedCircuits.count + pp.missingCircuits.count) cached").monospacedDigit().foregroundStyle(.secondary)
                        Button("Pre-warm") { Task { await wallet.prewarmPrivacyPools() } }.controlSize(.small).disabled(!wallet.online || wallet.ppBusy)
                    }
                }
            }
            if !pp.artifactsReady || wallet.ppBusy {
                DownloadSourceLink(url: URL(string: "https://github.com/0xbow-io/privacy-pools-v2-monorepo/tree/61fac03acd1fc306164ddc234f7fac4147d04493/packages/circuits")!)
            }
            LabeledContent("ASP Association Set") {
                HStack(spacing: 8) {
                    if pp.syncedBlock > 0 && !pp.lastVerifiedAspRoot.isEmpty {
                        let leaves = (pp.aspLeafCount ?? 0) > 0 ? " · \(pp.aspLeafCount!.formatted()) leaves" : ""
                        Text("Block \(pp.syncedBlock.formatted())\(leaves)").monospacedDigit().foregroundStyle(.secondary)
                            .tip("Verified ASP root: \(pp.lastVerifiedAspRoot)")
                        ShieldedCopyButton(text: pp.lastVerifiedAspRoot, sensitive: false, accessibilityCopyLabel: "Copy verified ASP root").buttonStyle(.borderless)
                    } else {
                        Text("Not synced").foregroundStyle(.secondary)
                    }
                    if wallet.ppBusyKind == .sync { ProgressView().controlSize(.small) }
                    Button("Sync ASP") { Task { await wallet.syncPrivacyPools() } }
                        .controlSize(.small).disabled(!wallet.online || wallet.ppBusy || !pp.workerAvailable || !opened.canSend)
                }
            }
            if pp.syncedBlock > 0 {
                LabeledContent("Keystore & Receive") {
                    HStack(spacing: 6) {
                        if pp.keystoreRegistered == true {
                            Label("Registered", systemImage: "checkmark.circle.fill").font(.caption).foregroundStyle(.green)
                            if let vk = pp.viewingPublicKey, !vk.isEmpty {
                                ShieldedCopyButton(text: vk, sensitive: false, label: "Viewing key").buttonStyle(.borderless)
                            }
                        } else {
                            Text("Registers on first deposit").font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
            }
            LabeledContent("Per-tx Tor circuit") {
                let circuitLabel: String = switch wallet.transportDecision {
                case .torRequired: "Fresh isolated circuit per operation"
                case .directClearnetOptIn: "Direct clearnet (Tor off)"
                case .offline: "Offline (Local only)"
                }
                Text(circuitLabel).foregroundStyle(wallet.transportDecision == .directClearnetOptIn ? .orange : .secondary)
            }
            if opened.canSend {
                let canAct = wallet.online && pp.workerAvailable && pp.artifactsReady && pp.verifierCodehashVerified && !pp.lastVerifiedAspRoot.isEmpty
                let canInstallPackInline = wallet.online && !pp.workerAvailable && Launch.supervisor.manifest.pack(.privacyPoolsV2) != nil
                let hasSpendable = pp.notes.contains { $0.spendable }
                let hasRagequit = pp.notes.contains { $0.ragequitEligible }
                let prereqReason: String? = !wallet.online ? "Connect to the network (or Tor) first."
                    : (!pp.workerAvailable ? (canInstallPackInline ? "Downloads and verifies the Privacy Pools v2 runtime pack inline before quoting." : pp.workerHint)
                        : (!pp.artifactsReady ? "Click Pre-warm above to download SHA-256 verified ZK circuits first."
                            : (!pp.verifierCodehashVerified ? "Verifier contract codehash check failed — operations blocked fail-closed."
                                : (pp.lastVerifiedAspRoot.isEmpty ? "Click Sync ASP above to load the latest association set first." : nil))))
                HStack(spacing: 8) {
                    Button { opSheet = OpLaunch(kind: .deposit, note: nil) } label: { Label("Deposit", systemImage: "arrow.down.circle.fill") }
                        .buttonStyle(.cloakProminent).disabled(!canAct && !canInstallPackInline)
                        .tip(prereqReason ?? "Shield ETH or USDC into Privacy Pools v2 over a fresh Tor circuit.")
                    Button { opSheet = OpLaunch(kind: .relayedWithdraw, note: nil) } label: { Label("Withdraw", systemImage: "arrow.up.circle") }
                        .buttonStyle(.cloakPush).disabled((!canAct && !canInstallPackInline) || !hasSpendable)
                        .tip(prereqReason ?? (!hasSpendable ? "Requires at least one ASP-approved spendable note." : "Privately withdraw via a relayer over a fresh Tor circuit."))
                    Button { opSheet = OpLaunch(kind: .privateTransfer, note: nil) } label: { Label("Transfer", systemImage: "paperplane") }
                        .buttonStyle(.cloakPush).disabled((!canAct && !canInstallPackInline) || !hasSpendable)
                        .tip(prereqReason ?? (!hasSpendable ? "Requires at least one ASP-approved spendable note." : "Privately transfer a shielded note over Tor."))
                    Spacer()
                    Button("Ragequit", role: .destructive) { opSheet = OpLaunch(kind: .ragequitPublicExit, note: nil) }
                        .buttonStyle(.cloakPush).disabled(!canAct || !hasRagequit)
                        .tip(prereqReason ?? (!hasRagequit ? "No eligible note available for public Ragequit exit." : "Emergency public exit back to your original deposit address."))
                }.padding(.top, 4)
                if let prereqReason, wallet.online, pp.workerAvailable {
                    Text(prereqReason).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            } else {
                Text("View-only wallet cannot derive Privacy Pools keys or sign operations.").font(.caption).foregroundStyle(.secondary)
            }
            ShieldedWalletOfflineNote(wallet: wallet).font(.caption).foregroundStyle(.secondary)
            if let p = wallet.problem, p.place == .privacyPools { ShieldedWalletProblemText(message: p.message) }
        } header: {
            Text("Privacy Pools v2 · \(wallet.network.title)")
        } footer: {
            Text("Bulk association-set sync only — Cloak never queries individual deposit labels. Each sync, quote, and broadcast uses its own Tor circuit.")
        }
    }

    private func balancesSection(_ pp: PrivacyPoolsLiveState) -> some View {
        Section("Shielded Balances") {
            let assets = Array(Set(pp.spendableByAsset.keys).union(pp.pendingByAsset.keys)).sorted()
            if assets.isEmpty {
                let routeNames = pp.routes.map(\.routeTitle).joined(separator: " · ")
                Text("No Privacy Pools notes on \(wallet.network.title) yet. Supported routes: \(routeNames).").foregroundStyle(.secondary).font(.callout)
            } else {
                ForEach(assets, id: \.self) { sym in
                    HStack {
                        Text(sym).font(.callout.weight(.medium))
                        Spacer()
                        if let spend = pp.spendableByAsset[sym] {
                            Text("\(spend) \(sym)").monospacedDigit().privacySensitive()
                        }
                        if let pend = pp.pendingByAsset[sym] {
                            Text("\(pend) \(sym)").monospacedDigit().foregroundStyle(.secondary).privacySensitive()
                            ShieldedWalletPill(words: "ASP Pending", color: .orange)
                        }
                    }
                }
            }
        }
    }

    private func poolExplorerSection(_ pp: PrivacyPoolsLiveState) -> some View {
        let ownMap: [String: [Decimal]] = pp.notes.reduce(into: [:]) { acc, n in
            if n.status != .spent && n.status != .ragequitExited, let d = ShieldedDecimalParser.parsePositiveAmount(n.amountDecimal) {
                acc[n.assetSymbol.uppercased(), default: []].append(d)
            }
        }
        let canDeposit = wallet.online && opened.canSend && pp.workerAvailable && pp.artifactsReady && pp.verifierCodehashVerified && !pp.lastVerifiedAspRoot.isEmpty
        return Section {
            ShieldedWalletPoolView(
                snapshot: wallet.privacyPoolsPoolSnapshot ?? pp.poolStats,
                isLoading: loadingPoolStats,
                errorMessage: poolStatsError,
                ownDepositAmounts: ownMap,
                onRefresh: wallet.online ? { Task { await loadStats() } } : nil,
                onSelectBucketAmount: canDeposit ? { sym, amt in
                    opSheet = OpLaunch(kind: .deposit, note: nil, presetSymbol: sym, presetAmount: amt)
                } : nil
            )
        }
    }

    private func loadStats() async {
        loadingPoolStats = true; poolStatsError = nil; defer { loadingPoolStats = false }
        do { try await wallet.loadPrivacyPoolsStats() }
        catch { poolStatsError = ShieldedWallet.message(for: error) ?? error.localizedDescription }
    }

    @ViewBuilder private func runtimePackBanner(pack: Manifest.RuntimePack, state: RuntimePackManager.PackState, manager: RuntimePackManager) -> some View {
        let sizeText = ByteCountFormatter.string(fromByteCount: Int64(pack.archiveSize), countStyle: .file)
        let isStale: Bool = if case .stalePin = state { true } else { false }
        let isReadyPendingEngine = state.isReady
        let waitingReason: String = wallet.syncs > 0
            ? "Installed and verified. Waiting for the active wallet sync to finish before activating…"
            : (loadingPoolStats ? "Installed and verified. Waiting for the pool stats check to finish…"
                : (wallet.ppRefreshing ? "Checking installed runtime with wallet engine…" : "Installed and verified on disk. Click Refresh to activate in the wallet engine."))
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .center, spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Label(isStale ? "Privacy Pools v2 runtime update required"
                            : (isReadyPendingEngine ? "Privacy Pools v2 runtime installed" : "Privacy Pools v2 runtime required"),
                          systemImage: state.isBusy ? "arrow.down.circle" : (isReadyPendingEngine ? "checkmark.circle" : "exclamationmark.triangle"))
                        .font(.callout.weight(.medium))
                        .foregroundStyle(state.isBusy ? Color.primary : (isReadyPendingEngine ? .green : .orange))
                    Text(isStale ? "Installed files match an earlier Cloak release. Update to match this version’s verified pin."
                            : (isReadyPendingEngine ? waitingReason : pack.summary))
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    DownloadSourceLink(url: pack.archiveURL)
                }
                Spacer(minLength: 8)
                switch state {
                case .downloading, .extracting:
                    Button("Cancel") { manager.cancel(.privacyPoolsV2) }.controlSize(.small)
                case .stalePin:
                    Button("Update \(sizeText)") { manager.startDownload(.privacyPoolsV2) }.buttonStyle(.cloakProminent).controlSize(.small).disabled(!wallet.online)
                case .notInstalled, .failed:
                    Button("Install \(sizeText)") { manager.startDownload(.privacyPoolsV2) }.buttonStyle(.cloakProminent).controlSize(.small).disabled(!wallet.online)
                case .installed, .bundled:
                    if wallet.ppRefreshing || wallet.syncs > 0 || loadingPoolStats {
                        HStack(spacing: 6) {
                            ProgressView().controlSize(.small)
                            Text(wallet.syncs > 0 ? "Waiting for sync…" : "Refreshing…").font(.caption).foregroundStyle(.secondary)
                        }
                    } else {
                        Button("Refresh") { Task { await wallet.refreshPrivacyPoolsState() } }.controlSize(.small)
                    }
                }
            }
            if case .downloading(let done, let total) = state, total > 0 {
                HStack(spacing: 8) {
                    ProgressView(value: Double(done), total: Double(total)).controlSize(.small).accessibilityLabel("Download")
                    Text("\(ByteCountFormatter.string(fromByteCount: done, countStyle: .file)) / \(ByteCountFormatter.string(fromByteCount: total, countStyle: .file))").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                }
            } else if case .extracting = state {
                HStack(spacing: 6) { ProgressView().controlSize(.mini); Text("Verifying SHA-256 and unpacking…").font(.caption).foregroundStyle(.secondary) }
            } else if case .failed(let msg) = state {
                Text(msg).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
        }.padding(.vertical, 2)
    }

    private func notesSection(_ pp: PrivacyPoolsLiveState) -> some View {
        let active = pp.notes.filter { $0.status != .spent && $0.status != .ragequitExited }.sorted { $0.createdAtUnix > $1.createdAtUnix }
        let history = pp.notes.filter { $0.status == .spent || $0.status == .ragequitExited }.sorted { $0.createdAtUnix > $1.createdAtUnix }
        let canAct = wallet.online && opened.canSend && pp.workerAvailable && pp.artifactsReady && pp.verifierCodehashVerified && !pp.lastVerifiedAspRoot.isEmpty
        return Section("Notes (\(active.count) active)") {
            if active.isEmpty && history.isEmpty {
                Text("Pre-warm circuits, run Sync ASP, and deposit ETH or USDC — or Sync ASP to discover inbound private transfers.").font(.caption).foregroundStyle(.secondary)
            } else {
                if active.isEmpty { Text("No active shielded notes.").font(.caption).foregroundStyle(.secondary) }
                ForEach(active) { noteRow($0, canAct: canAct) }
                if !history.isEmpty {
                    DisclosureGroup("Spent & exited (\(history.count))") { ForEach(history) { noteRow($0, canAct: false) } }.font(.caption)
                }
            }
        }
    }

    private func noteRow(_ note: PrivacyPoolsNoteView, canAct: Bool) -> some View {
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text("\(note.amountDecimal) \(note.assetSymbol)").font(.callout.weight(.medium)).monospacedDigit().privacySensitive()
                    if note.status == .aspScreeningPending { ShieldedWalletPill(words: "ASP Pending", color: .orange) }
                    else if note.status == .inFlight { ShieldedWalletPill(words: "In flight", color: .blue) }
                    else if note.status != .aspApprovedSpendable { ShieldedWalletPill(words: note.status.label, color: .secondary) }
                }
                HStack(spacing: 4) {
                    Text(note.commitmentPrefix).font(.caption.monospaced()).foregroundStyle(.secondary).tip("Commitment: \(note.commitment)")
                    ShieldedCopyButton(text: note.commitment, sensitive: false, accessibilityCopyLabel: "Copy commitment").buttonStyle(.borderless)
                    if note.createdAtUnix > 0 {
                        Text("· \(Date(timeIntervalSince1970: TimeInterval(note.createdAtUnix)).formatted(.relative(presentation: .named)))").font(.caption).foregroundStyle(.tertiary)
                    }
                }
            }
            Spacer()
            if note.spendable && canAct {
                Button("Withdraw") { opSheet = OpLaunch(kind: .relayedWithdraw, note: note) }.controlSize(.small)
                Button("Transfer") { opSheet = OpLaunch(kind: .privateTransfer, note: note) }.controlSize(.small)
            }
            if note.ragequitEligible && opened.canSend {
                Button("Ragequit", role: .destructive) { opSheet = OpLaunch(kind: .ragequitPublicExit, note: note) }.controlSize(.small).disabled(!canAct)
            }
        }
    }

    private func recoverySection(_ pp: PrivacyPoolsLiveState) -> some View {
        Section {
            ForEach(pp.inFlightOps) { row in
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(row.kind.title) · \(PrivacyPoolsStatusLabel.display(row.status))").font(.callout)
                        HStack(spacing: 6) {
                            if let h = row.txHash { ShieldedWalletAddress(address: h, sensitive: false) }
                            if row.createdAtUnix > 0 {
                                Text(Date(timeIntervalSince1970: TimeInterval(row.createdAtUnix)).formatted(.relative(presentation: .named))).font(.caption).foregroundStyle(.tertiary)
                            }
                        }
                    }
                    Spacer()
                    Button("Reconcile") { Task { await wallet.reconcilePrivacyPools(opId: row.opId) } }.controlSize(.small).disabled(wallet.ppBusy || !wallet.online)
                }
            }
        } header: {
            HStack {
                Text("In-Flight Operations (\(pp.inFlightOps.count))")
                Spacer()
                if pp.inFlightOps.count > 1 {
                    Button("Reconcile all") { Task { await wallet.reconcilePrivacyPools() } }.controlSize(.mini).disabled(wallet.ppBusy || !wallet.online)
                }
            }
        }
    }
}

private struct PrivacyPoolsOperationSheet: View {
    let wallet: ShieldedWallet
    let opened: ShieldedWalletOpened
    let state: PrivacyPoolsLiveState
    let kind: PrivacyPoolsOperationKind
    let presetNote: PrivacyPoolsNoteView?
    var presetSymbol: String? = nil
    var presetAmount: String? = nil
    @Environment(\.dismiss) private var dismiss

    @State private var selectedRouteId = ""
    @State private var selectedNoteCommitment = ""
    @State private var amountText = ""
    @State private var recipient = ""
    @State private var resolvedEnsNote: String?
    @State private var ragequitAck = false
    @State private var privacyRiskAck = false
    @State private var allocatingFresh = false
    @State private var preparing = false
    @State private var executing = false
    @State private var step: ShieldedWalletSendStep?
    @State private var plan: PrivacyPoolsPreparedPlan?
    @State private var executed: PrivacyPoolsExecutedReply?
    @State private var errorMessage: String?
    @State private var nowUnix = Int64(Date().timeIntervalSince1970)

    private var selectedRoute: PrivacyPoolsAssetRoute? { state.routes.first { $0.id == selectedRouteId } ?? state.routes.first }
    private var eligibleRagequitNotes: [PrivacyPoolsNoteView] { state.notes.filter(\.ragequitEligible).sorted { $0.createdAtUnix > $1.createdAtUnix } }
    private var activeRagequitNote: PrivacyPoolsNoteView? {
        eligibleRagequitNotes.first { $0.commitment == selectedNoteCommitment } ?? presetNote ?? eligibleRagequitNotes.first
    }
    private func publicBalanceText(for symbol: String) -> String? {
        guard let tok = opened.snapshot?.publicTokens.first(where: { $0.symbol.caseInsensitiveCompare(symbol) == .orderedSame }) else { return nil }
        return ShieldedAmount(units: tok.amount, decimals: tok.decimals, symbol: tok.symbol).formatted
    }

    private var activeSymbolForReport: String { kind == .ragequitPublicExit ? (activeRagequitNote?.assetSymbol ?? "ETH") : (selectedRoute?.displaySymbol ?? "ETH") }
    private var currentPrivacyReport: PoolAdviceReport {
        let sym = activeSymbolForReport, activeNotes = state.notes.filter { $0.assetSymbol.caseInsensitiveCompare(sym) == .orderedSame && $0.status != .spent && $0.status != .ragequitExited }
        let ownDeps = activeNotes.compactMap { ShieldedDecimalParser.parsePositiveAmount($0.amountDecimal) }, ownSigs = activeNotes.compactMap { n in ShieldedDecimalParser.parsePositiveAmount(n.amountDecimal).map { OwnDepositSignal(amount: $0, timestampUnix: n.createdAtUnix) } }
        return ShieldedPoolAdvisor.evaluate(isPrivacyPoolsV2: true, isDeposit: kind == .deposit, isPrivateTransfer: kind == .privateTransfer, usesRelayerOrBroadcaster: kind != .ragequitPublicExit && kind != .deposit, isRagequit: kind == .ragequitPublicExit, tokenSymbol: sym, amountDecimal: kind == .ragequitPublicExit ? (activeRagequitNote?.amountDecimal ?? amountText) : amountText, availableBalanceDecimal: kind == .deposit ? nil : state.spendableByAsset[sym], poolSnapshot: wallet.privacyPoolsPoolSnapshot ?? state.poolStats, ownDepositAmounts: ownDeps, ownDepositSignals: ownSigs, recipientAddress: kind == .relayedWithdraw ? recipient : nil, ownDepositAddress: opened.publicAddress, knownPersonas: wallet.knownPersonaAddresses(), viaTor: wallet.phase2TransportPosture.viaTor, isOffline: wallet.isTransportOffline, aspLeafCount: state.aspLeafCount)
    }

    var body: some View {
        let runtimePacks = Launch.supervisor.runtimePacks
        let ppPack = runtimePacks.manifest.pack(.privacyPoolsV2)
        let ppPackState = runtimePacks.state(for: .privacyPoolsV2)
        let liveState = wallet.privacyPoolsState ?? state
        let needsPack = executed == nil && plan == nil && (!liveState.workerAvailable || (ppPack != nil && !ppPackState.isReady))
        ActionSheetChrome(title: "Privacy Pools · \(kind.title)", width: 520) {
            VStack(alignment: .leading, spacing: 14) {
                if needsPack, let ppPack {
                    let sizeText = ByteCountFormatter.string(fromByteCount: Int64(ppPack.archiveSize), countStyle: .file)
                    let isStale: Bool = if case .stalePin = ppPackState { true } else { false }
                    VStack(alignment: .leading, spacing: 10) {
                        Label(isStale ? "Privacy Pools v2 runtime update required" : (ppPackState.isReady ? "Activating Privacy Pools v2 runtime…" : "Install Privacy Pools v2 runtime first"), systemImage: ppPackState.isBusy ? "arrow.down.circle" : (ppPackState.isReady ? "checkmark.circle" : "arrow.down.circle.fill"))
                            .font(.callout.weight(.semibold)).foregroundStyle(ppPackState.isReady ? .green : Color.primary)
                        Text(isStale ? "Installed runtime files match an earlier Cloak release. Update to match this build's SHA-256 pin before quoting." : ppPack.summary)
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        DownloadSourceLink(url: ppPack.archiveURL)
                        if case .downloading(let done, let total) = ppPackState, total > 0 {
                            HStack(spacing: 8) {
                                ProgressView(value: Double(done), total: Double(total)).controlSize(.small)
                                Text("\(ByteCountFormatter.string(fromByteCount: done, countStyle: .file)) / \(ByteCountFormatter.string(fromByteCount: total, countStyle: .file))").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                            }
                            Button("Cancel Download") { runtimePacks.cancel(.privacyPoolsV2) }.controlSize(.small)
                        } else if case .extracting = ppPackState {
                            HStack(spacing: 6) { ProgressView().controlSize(.small); Text("Verifying SHA-256 and unpacking runtime…").font(.caption).foregroundStyle(.secondary) }
                        } else if ppPackState.isReady {
                            HStack(spacing: 8) {
                                if wallet.ppRefreshing { ProgressView().controlSize(.small); Text("Activating runtime…").font(.caption).foregroundStyle(.secondary) }
                                else { Button("Activate Runtime") { Task { await wallet.refreshPrivacyPoolsState() } }.buttonStyle(.cloakProminent).controlSize(.small) }
                            }
                        } else {
                            if case .failed(let msg) = ppPackState { ShieldedWalletProblemText(message: msg) }
                            Button(isStale ? "Update Runtime (\(sizeText))" : "Install Runtime (\(sizeText))") { runtimePacks.startDownload(.privacyPoolsV2) }
                                .buttonStyle(.cloakProminent).disabled(!wallet.online)
                        }
                    }.padding(12).frame(maxWidth: .infinity, alignment: .leading).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                } else if let executed {
                    Label("Submitted via isolated Tor circuit", systemImage: "checkmark.circle.fill").foregroundStyle(.green).font(.headline)
                    LabeledContent("Transaction") { ShieldedWalletAddress(address: executed.txHash, sensitive: false) }
                    LabeledContent("Status") { Text(PrivacyPoolsStatusLabel.display(executed.status)).foregroundStyle(.secondary) }
                    LabeledContent("Tor circuit scope") { Text(executed.torCircuitScope).font(.caption.monospaced()).foregroundStyle(.secondary) }
                } else if let plan {
                    LabeledContent("Route") { Text(plan.routeLabel) }
                    LabeledContent("Amount") { Text("\(plan.amountDecimal) \(plan.assetSymbol)").monospacedDigit() }
                    if let r = plan.recipient, !r.isEmpty { LabeledContent("Recipient") { ShieldedWalletAddress(address: r, sensitive: false) } }
                    if let ens = resolvedEnsNote { LabeledContent("Resolved ENS") { Text(ens).font(.caption).foregroundStyle(.secondary) } }
                    LabeledContent("Pinned processor") { ShieldedWalletAddress(address: plan.processorAddress, sensitive: false) }
                    LabeledContent("Estimated fee") { Text("\(plan.feeDecimal) \(plan.feeSymbol)").monospacedDigit().foregroundStyle(.secondary) }
                    LabeledContent("Plan fingerprint") { Text(ShieldedWalletAddress.short(plan.planSha256)).font(.caption.monospaced()).foregroundStyle(.secondary).tip(plan.planSha256) }
                    LabeledContent("Tor scope") { Text(plan.torCircuitScope).font(.caption.monospaced()).foregroundStyle(.secondary) }
                    let rem = max(0, plan.expiresAtUnix - nowUnix)
                    LabeledContent("Expires") {
                        Text(rem == 0 ? "Expired — refresh quote below" : (rem >= 60 ? "In \(rem / 60)m \(rem % 60)s" : "In \(rem)s"))
                            .monospacedDigit().foregroundStyle(rem == 0 ? .red : .secondary)
                    }
                    Text(plan.privacyImpactSummary).font(.caption).foregroundStyle(plan.requiresRagequitAck ? .orange : .secondary).fixedSize(horizontal: false, vertical: true)
                    if plan.requiresRagequitAck {
                        Toggle("I understand Ragequit publicly links this exit to my original deposit address.", isOn: $ragequitAck).toggleStyle(.checkbox).font(.callout)
                    }
                    if executing {
                        let stepText: String = switch step {
                        case .sending: "Broadcasting over fresh Tor circuit…"
                        case .confirming: "Waiting for on-chain confirmation…"
                        default: "Generating local Groth16 proof…"
                        }
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small)
                            Text(stepText).font(.callout).foregroundStyle(.secondary)
                        }
                    }
                } else {
                    if kind != .ragequitPublicExit {
                        let sym = selectedRoute?.displaySymbol ?? "ETH"
                        LabeledContent("Asset route") {
                            Picker("Asset route", selection: $selectedRouteId) { ForEach(state.routes) { Text($0.routeTitle).tag($0.id) } }
                                .pickerStyle(.menu).labelsHidden().fixedSize().disabled(presetNote != nil)
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Amount (\(sym))").font(.caption).foregroundStyle(.secondary)
                            HStack(spacing: 8) {
                                TextField("", text: $amountText, prompt: Text(sym == "ETH" ? "0.01" : "5.00")).labelsHidden().monospacedDigit().textFieldStyle(.roundedBorder)
                                if kind != .deposit, let noteAmt = presetNote?.amountDecimal ?? state.spendableByAsset[sym] {
                                    Button("Note") { amountText = noteAmt }.controlSize(.small).tip("Fill available balance (relayer fee is deducted from the note).")
                                }
                            }
                        }
                        if kind == .deposit {
                            if let pub = publicBalanceText(for: sym) {
                                Text("Public balance: \(pub)").font(.caption).monospacedDigit().foregroundStyle(.secondary)
                            }
                            if state.keystoreRegistered == false {
                                Text("First deposit automatically registers your on-chain Keystore auth policy & viewing key.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            }
                        } else if let note = presetNote {
                            Text("Spending note \(note.commitmentPrefix) (\(note.amountDecimal) \(note.assetSymbol); relayer fee deducted from note).").font(.caption).foregroundStyle(.secondary)
                        } else if let spend = state.spendableByAsset[sym] {
                            Text("Spendable: \(spend) \(sym) (relayer fee deducted from selected note).").font(.caption).monospacedDigit().foregroundStyle(.secondary)
                        }
                    } else if let note = activeRagequitNote {
                        if eligibleRagequitNotes.count > 1 {
                            Picker("Note to exit", selection: $selectedNoteCommitment) {
                                ForEach(eligibleRagequitNotes) { n in Text("\(n.amountDecimal) \(n.assetSymbol) (\(n.commitmentPrefix)) · \(n.status.label)").tag(n.commitment) }
                            }
                        } else {
                            Text("Exiting note \(note.amountDecimal) \(note.assetSymbol) (\(note.commitmentPrefix)).").font(.callout)
                        }
                        Text(PrivacyPoolsDisclosure.ragequitPrivacyWarning).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                    }
                    if kind == .relayedWithdraw || kind == .privateTransfer {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Destination address").font(.caption).foregroundStyle(.secondary)
                            HStack(spacing: 8) {
                                TextField("", text: $recipient, prompt: Text("0x… or name.eth")).labelsHidden().font(.callout.monospaced()).textFieldStyle(.roundedBorder)
                                if kind == .relayedWithdraw {
                                    Button(allocatingFresh ? "Deriving…" : "Fresh address") {
                                        allocatingFresh = true
                                        Task {
                                            defer { allocatingFresh = false }
                                            do { let eph = try await wallet.allocateEphemeralRecipient(purpose: "ppv2_withdraw"); recipient = eph.address; resolvedEnsNote = "One-time ephemeral #\(eph.addressIndex)" }
                                            catch { errorMessage = ShieldedWallet.message(for: error) }
                                        }
                                    }.controlSize(.small).disabled(allocatingFresh).tip("Derive a never-reused one-time ephemeral address disjoint from your deposit EOA.")
                                }
                            }
                        }
                        let sym = selectedRoute?.displaySymbol ?? "ETH"
                        if let pendingAmt = state.pendingByAsset[sym], !pendingAmt.isEmpty {
                            Label("ASP screening pending: \(pendingAmt) \(sym) (not spendable until Sync ASP clears; Ragequit remains available).", systemImage: "clock")
                                .font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    let report = currentPrivacyReport
                    ShieldedPrivacyChecksCard(report: report, onSelectAmount: kind == .ragequitPublicExit ? nil : { amountText = $0 })
                    if report.requiresExplicitAck && kind != .ragequitPublicExit {
                        Toggle("I understand this exit has high on-chain linkability risk and still want to proceed.", isOn: $privacyRiskAck)
                            .font(.caption).foregroundStyle(.orange).toggleStyle(.checkbox)
                    }
                }
                if let errorMessage { ShieldedWalletProblemText(message: errorMessage) }
            }.padding(20)
        } footer: {
            if needsPack {
                Spacer(); Button("Close") { dismiss() }.keyboardShortcut(.cancelAction).disabled(ppPackState.isBusy)
            } else if let _ = executed {
                Spacer(); Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
            } else if let plan {
                let isExpired = nowUnix >= plan.expiresAtUnix
                Button("Back") { self.plan = nil; ragequitAck = false; errorMessage = nil }.disabled(executing || preparing)
                Spacer()
                Button("Cancel") { dismiss() }.disabled(executing || preparing)
                if isExpired {
                    Button(preparing ? "Refreshing…" : "Refresh quote") { Task { await runPrepare() } }
                        .buttonStyle(.cloakProminent).disabled(!wallet.online || preparing)
                } else {
                    Button(kind == .ragequitPublicExit ? "Confirm Ragequit" : "Confirm & Send") { Task { await runExecute(plan) } }
                        .buttonStyle(.cloakProminent).tint(kind == .ragequitPublicExit ? .red : .accentColor)
                        .disabled(!wallet.online || executing || (plan.requiresRagequitAck && !ragequitAck))
                }
            } else {
                if preparing {
                    ProgressView().controlSize(.small)
                    Text("Fetching quote over isolated Tor circuit…").font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).disabled(preparing)
                Button(preparing ? "Quoting…" : "Review quote") { Task { await runPrepare() } }
                    .buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction)
                    .disabled(!wallet.online || preparing || allocatingFresh
                        || (kind != .ragequitPublicExit && amountText.trimmingCharacters(in: .whitespaces).isEmpty)
                        || ((kind == .relayedWithdraw || kind == .privateTransfer) && recipient.trimmingCharacters(in: .whitespaces).isEmpty)
                        || (kind != .ragequitPublicExit && currentPrivacyReport.requiresExplicitAck && !privacyRiskAck))
            }
        }
        .interactiveDismissDisabled(executing || preparing || ppPackState.isBusy)
        .onChange(of: ppPackState.isReady) { _, ready in if ready { Task { await wallet.refreshPrivacyPoolsState() } } }
        .onChange(of: wallet.network) { plan = nil; ragequitAck = false; privacyRiskAck = false; if !executing { dismiss() } }
        .onChange(of: selectedRouteId) { errorMessage = nil; privacyRiskAck = false }
        .onChange(of: amountText) { privacyRiskAck = false }
        .onChange(of: recipient) { privacyRiskAck = false; if !allocatingFresh { resolvedEnsNote = nil } }
        .task { await CloakFundedWalletsStore.shared.ensureLocalPersonaAddressesLoaded() }
        .task(id: plan?.opId) {
            guard plan != nil else { return }
            while !Task.isCancelled {
                nowUnix = Int64(Date().timeIntervalSince1970)
                try? await Task.sleep(for: .seconds(1))
            }
        }
        .onAppear {
            if let note = presetNote {
                selectedNoteCommitment = note.commitment
                if let match = state.routes.first(where: { $0.displaySymbol.caseInsensitiveCompare(note.assetSymbol) == .orderedSame }) { selectedRouteId = match.id }
            } else if let presetSymbol, let match = state.routes.first(where: { $0.displaySymbol.caseInsensitiveCompare(presetSymbol) == .orderedSame }) {
                selectedRouteId = match.id
            } else if selectedRouteId.isEmpty {
                selectedRouteId = state.routes.first?.id ?? ""
            }
            if selectedNoteCommitment.isEmpty, let first = eligibleRagequitNotes.first { selectedNoteCommitment = first.commitment }
            if let presetAmount, !presetAmount.isEmpty { amountText = presetAmount }
            else if let note = presetNote, kind == .ragequitPublicExit { amountText = note.amountDecimal }
        }
    }

    private func runPrepare() async {
        errorMessage = nil; resolvedEnsNote = nil; preparing = true; defer { preparing = false }
        let note = kind == .ragequitPublicExit ? activeRagequitNote : presetNote
        let sym = kind == .ragequitPublicExit ? (note?.assetSymbol ?? "ETH") : (selectedRoute?.displaySymbol ?? "ETH")
        let amt = kind == .ragequitPublicExit ? (note?.amountDecimal ?? "0") : amountText.trimmingCharacters(in: .whitespacesAndNewlines)
        var resolvedRecipient: String? = nil
        if kind == .relayedWithdraw || kind == .privateTransfer {
            let raw = recipient.trimmingCharacters(in: .whitespacesAndNewlines)
            if raw.lowercased().hasSuffix(".eth") {
                do {
                    let rec = try await wallet.resolveEnsOverTor(name: raw)
                    guard let addr = rec.address, case .valid(let cc) = ShieldedEIP55.validate(addr) else {
                        errorMessage = "ENS name \(raw) did not resolve to a valid Ethereum address."; return
                    }
                    resolvedRecipient = cc; resolvedEnsNote = raw
                } catch { errorMessage = ShieldedWallet.message(for: error) ?? "Could not resolve ENS name over Tor."; return }
            } else {
                switch ShieldedEIP55.validate(raw) {
                case .valid(let checksummed): resolvedRecipient = checksummed
                case .invalidChecksum: errorMessage = ShieldedWalletProblem.invalidChecksum.message; return
                case .invalidFormat: errorMessage = "Enter a valid 0x Ethereum address or .eth name."; return
                }
            }
        }
        let req = PrivacyPoolsPrepareRequest(
            kind: kind, assetSymbol: sym, amountDecimal: amt, recipient: resolvedRecipient,
            noteCommitment: note?.commitment, preferYieldRoute: selectedRoute?.isYieldWrapped ?? false)
        do {
            let prepared = try await wallet.preparePrivacyPools(req)
            guard wallet.network.chainId == state.chainId else { return }
            nowUnix = Int64(Date().timeIntervalSince1970); plan = prepared
        } catch { errorMessage = ShieldedWallet.message(for: error) }
    }

    private func runExecute(_ plan: PrivacyPoolsPreparedPlan) async {
        errorMessage = nil; executing = true; step = .proving; defer { executing = false; step = nil }
        do { executed = try await wallet.executePrivacyPools(plan, explicitRagequitAck: ragequitAck) { step = $0 } }
        catch { errorMessage = ShieldedWallet.message(for: error) }
    }
}

/// Live Privacy Pools v2 Cloud & Work funding hub (Base ppUSDC -> Venice/Surplus/OpenGradient/Taskmarket Requester; Ethereum ETH -> zkAPI).
struct ShieldedPPv2CloudWorkFunderView: View {
    let wallet: ShieldedWallet; let opened: ShieldedWalletOpened
    enum Target: String, CaseIterable, Identifiable {
        case venice, surplus, openGradient, taskmarketRequester, zkapi
        var id: String { rawValue }
        var title: String { switch self { case .venice: "Venice (Base USDC x402)"; case .surplus: "Surplus (Base USDC x402)"; case .openGradient: "OpenGradient (Base $OPG)"; case .taskmarketRequester: "Taskmarket Requester (Base)"; case .zkapi: "zkAPI (Ethereum ETH)" } }
        var detail: String { switch self { case .venice: "Phase 2 handoff: Base ppUSDC → fresh zero-ETH ephemeral EOA → EIP-3009 x402."; case .surplus: "Phase 2 handoff: Base ppUSDC → fresh zero-ETH ephemeral EOA → Permit2 upto x402."; case .openGradient: "Base Privacy Pools v2 relayed withdraw → fresh ephemeral EOA for $OPG top-up."; case .taskmarketRequester: "Fresh single-use zero-ETH Base requester EOA so bounties stay unlinkable."; case .zkapi: "Ethereum Privacy Pools v2 relayed withdraw → fresh ETH address for unlinkable zkAPI credits." } }
        var asset: String { self == .zkapi ? "ETH" : "USDC" }
        var presets: [String] { self == .zkapi ? ["0.01", "0.05", "0.1"] : ["10", "25", "50", "100"] }
        var isBase: Bool { self != .zkapi }
    }
    @State private var target: Target = .venice; @State private var amount = "25"; @State private var ephemeral: AllocatedEphemeralRecipient?
    @State private var phase2Plan: PrivacyPoolsPhase2PlanReply?; @State private var prepared: PrivacyPoolsPreparedPlan?; @State private var executed: PrivacyPoolsExecutedReply?
    @State private var riskAck = false; @State private var busy = false; @State private var errorMsg: String?; @State private var plannerAmt = ""; @State private var plannerError: String?
    @State private var schedule: OfflinePrivacySchedule?; @State private var prepareGen = 0; @State private var nowUnix = Int64(Date().timeIntervalSince1970)
    private var targetsForNetwork: [Target] { wallet.network == .base ? [.venice, .surplus, .openGradient, .taskmarketRequester] : [.zkapi] }
    private var liveReport: PoolAdviceReport {
        let pp = wallet.privacyPoolsState, sigs = (pp?.notes ?? []).filter { $0.assetSymbol.caseInsensitiveCompare(target.asset) == .orderedSame && $0.status != .spent && $0.status != .ragequitExited }.compactMap { n in ShieldedDecimalParser.parsePositiveAmount(n.amountDecimal).map { OwnDepositSignal(amount: $0, timestampUnix: n.createdAtUnix) } }
        return ShieldedPoolAdvisor.evaluate(isPrivacyPoolsV2: true, isDeposit: false, isPrivateTransfer: false, usesRelayerOrBroadcaster: true, isRagequit: false, tokenSymbol: target.asset, amountDecimal: amount, availableBalanceDecimal: pp?.spendableByAsset[target.asset], poolSnapshot: wallet.privacyPoolsPoolSnapshot ?? pp?.poolStats, ownDepositSignals: sigs, recipientAddress: ephemeral?.address, ownDepositAddress: opened.publicAddress, knownPersonas: wallet.knownPersonaAddresses(), viaTor: wallet.phase2TransportPosture.viaTor, isOffline: wallet.isTransportOffline, aspLeafCount: pp?.aspLeafCount)
    }
    var body: some View {
        Form {
            ShieldedNetworkSection(wallet: wallet)
            Section("Live Privacy Pools v2 → Cloud & Work Funding") {
                Picker("Destination", selection: $target) { ForEach(targetsForNetwork) { Text($0.title).tag($0) } }.pickerStyle(.menu)
                Text(target.detail).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                TMFlowLayout(spacing: 6) { ForEach(target.presets, id: \.self) { p in Button("\(p) \(target.asset)") { amount = p; clearQuote() }.controlSize(.small).buttonStyle(amount == p ? .cloakProminent : .cloakPush) } }
                LabeledContent("Amount (\(target.asset))") { TextField("", text: $amount, prompt: Text(target.presets[0])).labelsHidden().textFieldStyle(.roundedBorder).monospacedDigit().frame(minWidth: 110, maxWidth: 180).onChange(of: amount) { clearQuote() } }
                if let eph = ephemeral { LabeledContent("Fresh one-time EOA (#\(eph.addressIndex))") { ShieldedWalletAddress(address: eph.address, sensitive: false) } }
                if let p2 = phase2Plan { Label("Phase 2 x402 verified (\(ShieldedWalletAddress.short(p2.planSha256))) · Zero ETH on ephemeral EOA", systemImage: "checkmark.shield").font(.caption).foregroundStyle(.green).fixedSize(horizontal: false, vertical: true).tip(p2.honestScopeNote) }
                if let plan = prepared {
                    let rem = max(0, plan.expiresAtUnix - nowUnix)
                    LabeledContent("Quote expires") { Text(rem == 0 ? "Expired — click Back to refresh" : (rem >= 60 ? "In \(rem / 60)m \(rem % 60)s" : "In \(rem)s")).monospacedDigit().foregroundStyle(rem == 0 ? .red : .secondary) }
                }
                ShieldedPrivacyChecksCard(report: liveReport) { amount = $0; clearQuote() }
                if liveReport.requiresExplicitAck { Toggle("I understand this exit has high linkability risk and still want to proceed.", isOn: $riskAck).font(.caption).foregroundStyle(.orange).toggleStyle(.checkbox) }
                if let errorMsg { ShieldedWalletProblemText(message: errorMsg) }
                if let ex = executed { Label("Funded over isolated Tor circuit · tx \(ShieldedWalletAddress.short(ex.txHash))", systemImage: "checkmark.circle.fill").font(.callout).foregroundStyle(.green).fixedSize(horizontal: false, vertical: true) }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) { funderActions }
                    VStack(alignment: .trailing, spacing: 6) { funderActions }.frame(maxWidth: .infinity, alignment: .trailing)
                }
            }
            Section("Offline Split & Delay Planner (Zero-Network)") {
                HStack(spacing: 8) {
                    TextField("", text: $plannerAmt, prompt: Text(target.isBase ? "e.g. 362.45 USDC" : "e.g. 0.378 ETH")).labelsHidden().textFieldStyle(.roundedBorder).monospacedDigit().onChange(of: plannerAmt) { plannerError = nil }
                    Button("Plan Clean Legs") { runOfflinePlanner() }.controlSize(.small).buttonStyle(.cloakPush).fixedSize()
                }
                if let plannerError { Text(plannerError).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
                if let s = schedule {
                    ForEach(s.legs) { leg in
                        ViewThatFits(in: .horizontal) {
                            HStack { Text("Leg \(leg.id): \(leg.amount) \(s.tokenSymbol)").font(.caption.monospacedDigit().weight(.medium)).fixedSize(); Spacer(minLength: 8); Text(leg.note).font(.caption2).foregroundStyle(.secondary).lineLimit(1) }
                            VStack(alignment: .leading, spacing: 2) { Text("Leg \(leg.id): \(leg.amount) \(s.tokenSymbol)").font(.caption.monospacedDigit().weight(.medium)); Text(leg.note).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                        }
                    }
                    if let cyc = s.truncatedCyclesNote { Text(cyc).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                    if let rem = s.remainderText { Text("Leave \(rem) unshielded or as shielded change to avoid unique-amount fingerprinting.").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
                }
            }
        }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
        .onAppear { applyInitialTarget() }.task { await CloakFundedWalletsStore.shared.ensureLocalPersonaAddressesLoaded() }
        .onChange(of: wallet.pendingPrivateFund) { _, _ in applyInitialTarget() }
        .onChange(of: wallet.network) { ephemeral = nil; applyInitialTarget(); clearQuote() }
        .onChange(of: target) { ephemeral = nil; amount = target.presets[min(1, target.presets.count - 1)]; clearQuote() }
        .task(id: prepared?.opId) { guard prepared != nil else { return }; while !Task.isCancelled { nowUnix = Int64(Date().timeIntervalSince1970); try? await Task.sleep(for: .seconds(1)) } }
    }
    @ViewBuilder private var funderActions: some View {
        if busy { ProgressView().controlSize(.small) }
        Spacer(minLength: 0)
        if let plan = prepared {
            let expired = nowUnix >= plan.expiresAtUnix
            Button("Back") { prepared = nil; phase2Plan = nil; errorMsg = nil }.disabled(busy)
            Button("Confirm & Fund with Touch ID") { Task { await runExecute(plan) } }.buttonStyle(.cloakProminent).disabled(!wallet.online || wallet.isTransportOffline || busy || expired)
        } else {
            Button("Prepare Private Funding") { Task { await runPrepare() } }.buttonStyle(.cloakProminent).disabled(!wallet.online || wallet.isTransportOffline || busy || (liveReport.requiresExplicitAck && !riskAck))
        }
    }
    private func applyInitialTarget() {
        if let req = wallet.pendingPrivateFund {
            wallet.pendingPrivateFund = nil
            if Date().timeIntervalSince(req.createdAt) <= 120 { target = ["surplus": .surplus, "opengradient": .openGradient, "taskmarket_requester": .taskmarketRequester, "zkapi": .zkapi][req.target] ?? .venice }
        } else if !targetsForNetwork.contains(target), let first = targetsForNetwork.first { target = first }
    }
    private func clearQuote() { prepareGen += 1; prepared = nil; phase2Plan = nil; executed = nil; errorMsg = nil; riskAck = false }
    private func runOfflinePlanner() {
        plannerError = nil; schedule = nil
        let trimmed = plannerAmt.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count <= 32, let parsed = ShieldedDecimalParser.parsePositiveAmount(trimmed) else { plannerError = "Enter a positive \(target.asset) amount to plan clean legs."; return }
        guard parsed <= Decimal(10_000_000_000) else { plannerError = "Amount exceeds planner limit."; return }
        let s = ShieldedPoolAdvisor.planOfflineSchedule(totalDecimal: trimmed, tokenSymbol: target.asset, snapshot: wallet.privacyPoolsPoolSnapshot ?? wallet.privacyPoolsState?.poolStats)
        if let s, !s.legs.isEmpty { schedule = s } else { plannerError = "Amount is below the smallest common \(target.asset) bucket." }
    }
    private func runPrepare() async {
        guard let mainEoa = opened.publicAddress else { errorMsg = "Unlock Private Funds Wallet first."; return }
        let trimmedAmt = amount.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmedAmt.count <= 32, let dec = ShieldedDecimalParser.parsePositiveAmount(trimmedAmt), dec <= Decimal(10_000_000_000) else { errorMsg = "Enter a valid positive \(target.asset) amount."; return }
        prepareGen += 1; let gen = prepareGen; let startNet = wallet.network; let startTarget = target
        busy = true; errorMsg = nil; defer { if prepareGen == gen { busy = false } }
        do {
            let eph: AllocatedEphemeralRecipient = if let existing = ephemeral { existing } else { try await wallet.allocateEphemeralRecipient(purpose: startTarget.rawValue, destinationLabel: startTarget.title) }
            guard prepareGen == gen, wallet.network == startNet, target == startTarget else { return }
            ephemeral = eph
            if startTarget == .venice || startTarget == .surplus {
                guard let pp = wallet.privacyPoolsState, pp.verifierCodehashVerified else { errorMsg = "Sync Privacy Pools v2 and verify verifier codehash before preparing a Phase 2 x402 handoff."; return }
                var scaled = dec * Decimal(1_000_000), rounded = Decimal(0); NSDecimalRound(&rounded, &scaled, 0, .down)
                let micros = NSDecimalNumber(decimal: rounded).uint64Value
                guard micros > 0 else { errorMsg = "Amount must be at least 0.000001 USDC."; return }
                guard let payTo = try? await (startTarget == .venice ? VeniceWalletKeychain.address() : SurplusWalletKeychain.address()), !payTo.isEmpty else { errorMsg = "Configure your \(startTarget == .venice ? "Venice" : "Surplus") wallet first."; return }
                let used = wallet.ephemeralVaults.map(\.ephemeralAddress).filter { $0.caseInsensitiveCompare(eph.address) != .orderedSame }
                let p2 = try await wallet.buildPrivacyPoolsPhase2Plan(PrivacyPoolsPhase2PlanRequest(opId: "p2-\(UUID().uuidString.prefix(8))", target: startTarget == .venice ? "venice_base_usdc" : "surplus_base_usdc", scheme: startTarget == .venice ? "exact_eip3009" : "upto_permit2", mainEoaAddress: mainEoa, freshEphemeralAddress: eph.address, ephemeralIndex: eph.addressIndex, usedEphemeralAddresses: used, payToAddress: payTo, facilitatorAddress: nil, ppUsdcSharesRaw: micros, liveExchangeRateMicroUsdcPerShare: 1_000_000, maxSlippageBps: 100, x402AmountMicroUsdc: micros, maxTurnCapMicroUsdc: max(micros, 250_000), timeoutSeconds: 300, hasUnsettledX402Guard: false, baseProductionCeremonyVerified: pp.verifierCodehashVerified))
                guard prepareGen == gen, wallet.network == startNet, target == startTarget else { return }
                phase2Plan = p2
            }
            let prep = try await wallet.preparePrivacyPools(PrivacyPoolsPrepareRequest(kind: .relayedWithdraw, assetSymbol: startTarget.asset, amountDecimal: trimmedAmt, recipient: eph.address, noteCommitment: nil, preferYieldRoute: startTarget.isBase))
            guard prepareGen == gen, wallet.network == startNet, target == startTarget else { return }
            nowUnix = Int64(Date().timeIntervalSince1970); prepared = prep
        } catch { if prepareGen == gen { errorMsg = ShieldedWallet.message(for: error) } }
    }
    private func runExecute(_ plan: PrivacyPoolsPreparedPlan) async {
        guard nowUnix < plan.expiresAtUnix else { errorMsg = "Quote expired — click Back to refresh."; return }
        busy = true; errorMsg = nil; defer { busy = false }
        do { executed = try await wallet.executePrivacyPools(plan, explicitRagequitAck: false); prepared = nil; ephemeral = nil } catch { errorMsg = ShieldedWallet.message(for: error) }
    }
}
