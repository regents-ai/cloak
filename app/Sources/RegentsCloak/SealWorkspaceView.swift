import AppKit
import CloakChat
import SwiftUI

struct SealWorkspaceView: View {
    @State private var session = SealSession.shared
    @State private var expectedBinarySha256 = ""
    @State private var showEarnAndSwaps = false
    @State private var showAdvanced = false

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    @State private var breakUI = BreakUIStore.shared
    private var effBalances: SealBalanceSnapshotDTO? { breakUI.sealFixture?.balances ?? session.balanceSnapshot }
    private var effBackup: SealBackupState { breakUI.sealFixture?.backupState ?? session.backupState }
    private var effPosture: SealNetworkPosture { breakUI.sealFixture?.networkPosture ?? session.networkPosture }
    private var effError: String? { breakUI.sealFixture?.errorMessage ?? session.errorMessage }
    private var effRecipient: String { breakUI.sealFixture?.recipientAddress ?? session.sendRecipient }
    private var effProver: SealProverMemoryDTO? { breakUI.sealFixture?.proverMemory ?? session.registry?.proverMemory }
    #else
    private var effBalances: SealBalanceSnapshotDTO? { session.balanceSnapshot }
    private var effBackup: SealBackupState { session.backupState }
    private var effPosture: SealNetworkPosture { session.networkPosture }
    private var effError: String? { session.errorMessage }
    private var effRecipient: String { session.sendRecipient }
    private var effProver: SealProverMemoryDTO? { session.registry?.proverMemory }
    #endif

    private var hasVerifiedBinary: Bool { session.verifiedBinary != nil }
    private var canRunLive: Bool { !session.isBusy && effPosture.isAllowed && hasVerifiedBinary && session.signerAddress != nil }

    var body: some View {
        Form {
            headerSection
            balancesAndDepositSection
            privateSendSection
            backupSection
            earnWithdrawAndRfqSection
            accountAndWorkerSection
        }
        .formStyle(.grouped)
        .textSelection(.enabled)
        .onChange(of: session.depositAmountInput) { _, _ in
            session.pendingDepositQuote = nil
            session.depositIntent = nil
        }
        .onChange(of: session.depositPositionSpec) { _, _ in
            session.pendingDepositQuote = nil
            session.depositIntent = nil
        }
        .onChange(of: session.convertAmountInput) { _, _ in session.pendingConvertQuote = nil }
        .onChange(of: session.convertSourceSpec) { _, _ in session.pendingConvertQuote = nil }
        .onChange(of: session.withdrawAmountInput) { _, _ in session.pendingWithdrawQuote = nil }
        .onChange(of: session.withdrawPositionSpec) { _, _ in session.pendingWithdrawQuote = nil }
        .onChange(of: session.withdrawRecipient) { _, _ in session.pendingWithdrawQuote = nil }
        .task { await session.loadRegistry() }
    }

    private var headerSection: some View {
        Section {
            VStack(alignment: .leading, spacing: 8) {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        Label("SEAL Private Pool", systemImage: "seal.fill").font(.headline)
                        ShieldedWalletPill(words: "Sepolia Testnet Preview", color: .orange, flexible: true)
                        if effBackup.needsExport {
                            ShieldedWalletPill(words: "Backup Required", color: .red, flexible: true)
                        }
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        Label("SEAL Private Pool", systemImage: "seal.fill").font(.headline)
                        TMFlowLayout(spacing: 6, lineSpacing: 4) {
                            ShieldedWalletPill(words: "Sepolia Testnet Preview", color: .orange, flexible: true)
                            if effBackup.needsExport {
                                ShieldedWalletPill(words: "Backup Required", color: .red, flexible: true)
                            }
                        }
                    }
                }
                Text(
                    "Testnet preview only (Ethereum mainnet is locked off). Uses hash-based SNARK proofs with no protocol viewing keys. "
                        + "Deposits, withdrawals, and swap quotes remain visible to on-chain or quote counterparties."
                )
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .help(session.registry?.securityDisclosure ?? "")

                if case .needsTor = effPosture {
                    AdaptiveSplitRow(alignment: .center, verticalSpacing: 6, minSpacer: 8) {
                        Label(effPosture.label, systemImage: "network.slash")
                            .font(.caption)
                            .foregroundStyle(.orange)
                            .fixedSize(horizontal: false, vertical: true)
                    } trailing: {
                        Button(session.torBootstrapping ? "Starting Tor…" : "Turn On Tor") {
                            session.enableTorAndStart()
                        }
                            .controlSize(.small)
                            .disabled(session.torBootstrapping)
                            .fixedSize()
                    }
                } else if !effPosture.isAllowed {
                    Label(effPosture.label, systemImage: "hand.raised.fill")
                        .font(.caption)
                        .foregroundStyle(.red)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if session.workerPhase == .cancelling {
                    Label("Stopping SEAL worker…", systemImage: "stop.circle.fill")
                        .font(.caption)
                        .foregroundStyle(.orange)
                } else if session.isBusy {
                    AdaptiveSplitRow(alignment: .center, verticalSpacing: 6, minSpacer: 8) {
                        HStack(spacing: 6) {
                            ProgressView().controlSize(.small)
                            Text("SEAL worker running…").font(.caption).foregroundStyle(.secondary)
                        }
                    } trailing: {
                        Button("Stop Worker") { session.cancelActiveWorker() }
                            .controlSize(.small)
                            .fixedSize()
                    }
                }
                if let err = effError {
                    Label(err, systemImage: "exclamationmark.triangle.fill")
                        .font(.caption)
                        .foregroundStyle(.red)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let ok = session.statusMessage {
                    Label(ok, systemImage: "checkmark.circle.fill")
                        .font(.caption)
                        .foregroundStyle(.green)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(.vertical, 2)
        }
    }

    private var balancesAndDepositSection: some View {
        Section("Private Balances & Aave Earn") {
            AdaptiveSplitRow(alignment: .center, verticalSpacing: 6, minSpacer: 8, trailingWrap: .flow) {
                if let snap = effBalances {
                    Text("Synced Sepolia block \(snap.block)")
                        .font(.caption)
                        .monospacedDigit()
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                } else {
                    Text("No private Sepolia balance synced yet.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            } trailing: {
                Button("Import Payment…") { Task { await session.importPaymentFile() } }
                    .controlSize(.small)
                    .disabled(!canRunLive)
                    .fixedSize()
                Button("Sync Balances") { Task { await session.refreshBalances() } }
                    .controlSize(.small)
                    .disabled(!canRunLive)
                    .fixedSize()
            }
            if let own = session.ownPaymentAddress {
                HStack {
                    Text("Receive: \(SealAddressFormatter.abbreviated(own))").font(.caption.monospaced()).foregroundStyle(.secondary)
                    Spacer()
                    Button("Copy Receive Address") { copyPublicAddress(own) }.controlSize(.small)
                }
            }
            if let snap = effBalances {
                balanceRows("Private Cash", rows: snap.idleBalances)
                balanceRows("Private Aave Earn", rows: snap.aaveEarnBalances)
                ForEach(snap.payments.prefix(8)) { p in
                    let matchedPos = session.registry?.positions.first {
                        $0.id.caseInsensitiveCompare(p.position) == .orderedSame
                            || $0.cliSpec.caseInsensitiveCompare(p.position) == .orderedSame
                    }
                    let formattedShares = matchedPos.map {
                        SealAmountFormatter.formatBalance(atomic: p.shares, decimals: $0.decimals, symbol: $0.symbol)
                    } ?? "\(p.shares) shares"
                    HStack(spacing: 8) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("\(p.isOutgoing ? "Outgoing" : "Incoming") · \(formattedShares)")
                                .font(.caption.weight(.medium))
                            Text("\(matchedPos?.symbol ?? p.position) · \(p.status)")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        Button(p.isOutgoing ? "Reclaim (7d)" : "Claim") {
                            Task { await session.settlePendingPayment(p, reclaim: p.isOutgoing) }
                        }
                        .controlSize(.small)
                        .disabled(!canRunLive)
                    }
                }
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    depositAssetPicker
                    depositAmountField
                    previewDepositButton
                }
                VStack(alignment: .leading, spacing: 6) {
                    depositAssetPicker
                    HStack(spacing: 8) {
                        depositAmountField
                        previewDepositButton
                    }
                }
            }
            atomicUnitCaption(humanInput: session.depositAmountInput, position: session.selectedDepositPosition)
            if let quote = session.pendingDepositQuote?.review {
                HStack {
                    Text("Quoted shares: \(quote.shares ?? "—") · Min: \(quote.minShares ?? "—") (public Sepolia deposit)")
                        .font(.caption)
                        .foregroundStyle(.blue)
                    Spacer()
                    Button("Confirm Deposit (Touch ID)") { Task { await session.runDeposit(execute: true) } }
                        .buttonStyle(.bordered)
                        .disabled(!canRunLive || quote.minShares == nil)
                }
            } else if let intent = session.depositIntent {
                Label(
                    "Preview ready: Cloak wallet \(ShieldedWalletAddress.short(intent.fundingAddress)) → \(intent.symbol) (\(intent.amountAtomic) atomic units on Sepolia · public deposit)",
                    systemImage: "arrow.down.circle.fill"
                )
                .font(.caption)
                .foregroundStyle(.blue)
                .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var privateSendSection: some View {
        Section("Send Privately") {
            TextField("Recipient SEAL_… address", text: $session.sendRecipient)
                .textFieldStyle(.roundedBorder)
                .onChange(of: session.sendRecipient) { _, _ in
                    Task { await session.validateRecipientAddress() }
                }
            if !effRecipient.isEmpty {
                HStack {
                    Text(SealAddressFormatter.abbreviated(effRecipient)).font(.caption.monospaced()).foregroundStyle(.secondary)
                    Spacer()
                    Button("Copy") { copyPublicAddress(effRecipient) }.controlSize(.small)
                }
            }
            if let check = session.sendAddressCheck {
                Label("Valid recipient (\(check.fingerprint))", systemImage: "checkmark.seal.fill").font(.caption).foregroundStyle(.green)
            } else if let addrErr = session.sendAddressError {
                Label(addrErr, systemImage: "xmark.octagon.fill").font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    sendAssetPicker.frame(maxWidth: 150)
                    sendAmountField
                    sendPrivatelyButton
                }
                VStack(alignment: .leading, spacing: 6) {
                    sendAssetPicker
                    HStack(spacing: 8) {
                        sendAmountField
                        sendPrivatelyButton
                    }
                }
            }
            atomicUnitCaption(humanInput: session.sendAmountInput, position: session.selectedSendPosition)
            Text(session.sendKind.disclosure).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if let filePath = session.lastPaymentFilePath {
                AdaptiveSplitRow(alignment: .center, verticalSpacing: 6, minSpacer: 8) {
                    Text("Payment file (0600): \(URL(filePath: filePath).lastPathComponent)")
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                } trailing: {
                    HStack(spacing: 6) {
                        Button("Copy Path") { copyPublicAddress(filePath) }.controlSize(.small)
                        Button("Reveal") {
                            NSWorkspace.shared.activateFileViewerSelecting([URL(filePath: filePath)])
                        }
                        .controlSize(.small)
                    }
                }
            }
        }
    }

    private var backupSection: some View {
        Section("Encrypted Backup") {
            Label(
                effBackup.statusTitle,
                systemImage: effBackup.needsExport ? "exclamationmark.shield.fill" : "checkmark.shield.fill"
            )
            .foregroundStyle(effBackup.needsExport ? .orange : .green)
            .font(.callout.weight(.semibold))
            Text(SealBackupState.mandatoryWarning).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if let words = session.oneTimeRecoveryWords {
                VStack(alignment: .leading, spacing: 6) {
                    Label("Save these 24 recovery words now (shown once)", systemImage: "key.fill").font(.caption.weight(.semibold)).foregroundStyle(.orange)
                    Text(words).font(.caption.monospaced()).padding(8).background(.quaternary, in: RoundedRectangle(cornerRadius: 6))
                    TMFlowLayout(spacing: 8, lineSpacing: 6) {
                        Button("Copy 24 Words") {
                            ConcealedClipboard.copy(words)
                            session.statusMessage = "Copied 24 recovery words locally (auto-clears in 60s)."
                        }
                        .controlSize(.small)
                        Button("I Saved My Words (Clear)") { session.oneTimeRecoveryWords = nil }.controlSize(.small)
                    }
                }
            }
            TMFlowLayout(spacing: 8, lineSpacing: 6) {
                Button("Export Backup") { Task { await session.exportEncryptedBackup() } }
                    .buttonStyle(.bordered)
                    .disabled(session.isBusy || !hasVerifiedBinary || session.signerAddress == nil)
                Button("Verify Backup…") { Task { await session.verifyBackupFile() } }
                    .buttonStyle(.bordered)
                    .disabled(session.isBusy)
                Button("Import Backup…") { Task { await session.importEncryptedBackup() } }
                    .buttonStyle(.bordered)
                    .disabled(!canRunLive)
            }
        }
    }

    private var earnWithdrawAndRfqSection: some View {
        Section {
            DisclosureGroup("Aave Earn, Withdraw & Private Swaps", isExpanded: $showEarnAndSwaps) {
                HStack(spacing: 8) {
                    Picker("Convert", selection: $session.convertSourceSpec) {
                        ForEach(session.convertiblePositions) { pos in
                            Text("\(pos.symbol): \(pos.isAaveEarn ? "Aave → Cash" : "Cash → Aave")").tag(pos.cliSpec)
                        }
                    }
                    TextField(
                        "Amount in \(session.selectedConvertPosition?.symbol ?? "tokens")",
                        text: $session.convertAmountInput
                    )
                        .textFieldStyle(.roundedBorder)
                    Button("Quote Convert") { Task { await session.runConvert(execute: false) } }
                        .buttonStyle(.bordered)
                        .disabled(!canRunLive)
                }
                atomicUnitCaption(humanInput: session.convertAmountInput, position: session.selectedConvertPosition)
                if let q = session.pendingConvertQuote?.review {
                    HStack {
                        Text("Destination shares: \(q.destinationShares ?? "—") · Min: \(q.minShares ?? "—")").font(.caption).foregroundStyle(.blue)
                        Spacer()
                        Button("Confirm Convert (Touch ID)") { Task { await session.runConvert(execute: true) } }
                            .buttonStyle(.bordered)
                            .disabled(!canRunLive || q.minShares == nil)
                    }
                }
                Divider()
                HStack(spacing: 8) {
                    Picker("Withdraw", selection: $session.withdrawPositionSpec) {
                        ForEach(session.registry?.positions ?? []) { pos in
                            Text("\(pos.symbol) (\(pos.isAaveEarn ? "Aave" : "Cash"))").tag(pos.cliSpec)
                        }
                    }
                    TextField(
                        "Amount in \(session.selectedWithdrawPosition?.symbol ?? "tokens")",
                        text: $session.withdrawAmountInput
                    )
                        .textFieldStyle(.roundedBorder)
                    Button("Quote Withdraw") { Task { await session.runWithdraw(execute: false) } }
                        .buttonStyle(.bordered)
                        .disabled(!canRunLive)
                }
                TextField("Public 0x recipient (blank = Cloak Sepolia wallet)", text: $session.withdrawRecipient)
                    .textFieldStyle(.roundedBorder)
                atomicUnitCaption(humanInput: session.withdrawAmountInput, position: session.selectedWithdrawPosition)
                if let q = session.pendingWithdrawQuote?.review {
                    HStack {
                        Text("Public withdrawal: \(q.assets ?? "—") · Min: \(q.minAssets ?? "—")").font(.caption).foregroundStyle(.orange)
                        Spacer()
                        Button("Confirm Withdraw (Touch ID)") { Task { await session.runWithdraw(execute: true) } }
                            .buttonStyle(.bordered)
                            .disabled(!canRunLive || q.minAssets == nil)
                    }
                }
                Divider()
                HStack(spacing: 8) {
                    Picker("RFQ Receive", selection: $session.rfqBuyPositionSpec) {
                        ForEach(session.registry?.positions ?? []) { pos in
                            Text("\(pos.symbol) (\(pos.isAaveEarn ? "Aave" : "Cash"))").tag(pos.cliSpec)
                        }
                    }
                    Button("New RFQ Precommitment") { Task { await session.createRfqPrecommitment() } }
                        .buttonStyle(.bordered)
                        .disabled(!canRunLive)
                }
                Text(
                    "Generates a real receiving precommitment for hosted RFQ makers. Live hosted quote discovery "
                        + "is not exposed in seal-cli yet. \(SealRfqQuoteSummary.makerVisibilityNote)"
                )
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                if let pre = session.lastRfqPrecommitment {
                    AdaptiveSplitRow(alignment: .center, verticalSpacing: 6, minSpacer: 8) {
                        Text("Precommitment: \(pre)")
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                    } trailing: {
                        Button("Copy") { copyPublicAddress(pre) }.controlSize(.small)
                    }
                }
            }
        }
    }

    private var accountAndWorkerSection: some View {
        Section {
            DisclosureGroup("Account, Signer & Worker Details", isExpanded: $showAdvanced) {
                HStack {
                    if let addr = session.signerAddress {
                        Text("Sepolia Signer: \(ShieldedWalletAddress.short(addr))").font(.caption.monospaced())
                        Spacer()
                        Button("Copy") { copyPublicAddress(addr) }.controlSize(.small)
                    } else {
                        Text("No Cloak Sepolia signer wallet yet.").font(.caption).foregroundStyle(.secondary)
                        Spacer()
                        Button("Create Signer Wallet") { Task { await session.createSignerWallet() } }
                            .buttonStyle(.bordered)
                            .disabled(session.isBusy)
                    }
                }
                TMFlowLayout(spacing: 8, lineSpacing: 6) {
                    Button("New SEAL Account") { Task { await session.createSealAccount() } }
                        .buttonStyle(.bordered)
                        .disabled(!canRunLive)
                    Button("Consolidate Notes") { Task { await session.consolidateSelectedPosition() } }
                        .buttonStyle(.bordered)
                        .disabled(!canRunLive)
                    Button("Dry-Run Plan Check (No Send)") { Task { await session.planPrivateSend(execute: false) } }
                        .buttonStyle(.bordered)
                        .disabled(session.isBusy || !effPosture.isAllowed)
                }
                HStack(spacing: 8) {
                    SecureField("Restore from 24 recovery words", text: $session.importWordsInput).textFieldStyle(.roundedBorder)
                    Button("Restore Words") { Task { await session.importFromRecoveryWords() } }
                        .buttonStyle(.bordered)
                        .disabled(!canRunLive || session.importWordsInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                AdaptiveSegmentedPicker(title: "Payment recovery", selection: $session.sendKind, labelsHidden: false) {
                    ForEach(SealPaymentKind.allCases) { kind in Text(kind.rawValue).tag(kind) }
                }
                if let mem = effProver {
                    LabeledContent("Prover memory headroom") {
                        let readable = ByteCountFormatter.string(fromByteCount: Int64(mem.availableHeadroomBytes), countStyle: .memory)
                        Text("\(readable) · \(mem.sufficient ? "Ready" : "Low — pause local AI")")
                            .monospacedDigit()
                            .foregroundStyle(mem.sufficient ? .green : .orange)
                    }
                }
                let sealPack = Launch.supervisor.manifest.pack(.seal)
                let sealPackState = Launch.supervisor.runtimePacks.state(for: .seal)
                if sealPack != nil || sealPackState.isBusy {
                    RuntimePackInstallCard(
                        title: "SEAL Sepolia worker (anon_funds_seal)",
                        pack: sealPack,
                        state: sealPackState,
                        fallbackURL: URL(string: "https://github.com/regents-ai/cloak/releases")!,
                        summary: "Downloads the signed seal-cli worker binary over Tor and verifies its SHA-256.",
                        offlineNotice: "Switch out of Local Only / Offline Session to download over Tor.",
                        online: AppSettings.standard.effectiveSecurityProfile != .localOnly
                            && !AppSettings.standard.offlineSessionEnforced,
                        routeLabel: "over Tor",
                        errorDetail: session.errorMessage,
                        onStart: { Task { await session.installRuntimePack() } },
                        onCancel: { Launch.supervisor.runtimePacks.cancel(.seal) }
                    )
                }
                HStack(spacing: 8) {
                    TextField("Expected seal SHA-256 (64 hex)", text: $expectedBinarySha256).textFieldStyle(.roundedBorder)
                    Button("Verify SEAL Binary…") {
                        Task { await session.stagePinnedBinary(expectedSha256: expectedBinarySha256) }
                    }
                    .buttonStyle(.bordered)
                }
                if let bin = session.verifiedBinary {
                    let src = session.verifiedBinarySource ?? "Verified binary"
                    Label("\(src) (\(bin.sha256Hex.prefix(16))…)", systemImage: "checkmark.circle.fill")
                        .font(.caption.monospaced())
                        .foregroundStyle(.green)
                }
            }
        }
    }

    private var depositAssetPicker: some View {
        Picker("Asset", selection: $session.depositPositionSpec) {
            ForEach(session.registry?.positions ?? []) { pos in
                Text("\(pos.symbol) (\(pos.isAaveEarn ? "Aave Earn" : "Private Cash"))").tag(pos.cliSpec)
            }
        }
        .frame(minWidth: 0)
    }

    private var depositAmountField: some View {
        let placeholder = "Amount in \(session.selectedDepositPosition?.symbol ?? "tokens") (e.g. 1.5)"
        return TextField(placeholder, text: $session.depositAmountInput, prompt: Text(placeholder))
            .labelsHidden()
            .textFieldStyle(.roundedBorder)
            .frame(minWidth: 110)
    }

    private var previewDepositButton: some View {
        Button("Preview Deposit") {
            if canRunLive { Task { await session.runDeposit(execute: false) } } else { session.prepareDepositBridge() }
        }
        .buttonStyle(.bordered)
        .disabled(session.registry == nil || session.isBusy)
        .fixedSize()
    }

    private var sendAssetPicker: some View {
        Picker("From", selection: $session.sendPositionSpec) {
            ForEach(session.registry?.positions ?? []) { pos in
                Text("\(pos.symbol) (\(pos.isAaveEarn ? "Aave" : "Cash"))").tag(pos.cliSpec)
            }
        }
        .labelsHidden()
    }

    private var sendAmountField: some View {
        let placeholder = "Amount in \(session.selectedSendPosition?.symbol ?? "tokens") (e.g. 1.5)"
        return TextField(placeholder, text: $session.sendAmountInput, prompt: Text(placeholder))
            .labelsHidden()
            .textFieldStyle(.roundedBorder)
            .frame(minWidth: 110)
    }

    private var sendPrivatelyButton: some View {
        Button("Send Privately") { Task { await session.planPrivateSend(execute: true) } }
            .buttonStyle(.borderedProminent)
            .disabled(!canRunLive)
            .fixedSize()
    }

    private func copyPublicAddress(_ value: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
    }

    @ViewBuilder
    private func atomicUnitCaption(humanInput: String, position: SealPositionDTO?) -> some View {
        let trimmed = humanInput.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty, let pos = position {
            if let atomic = SealAmountFormatter.parseDecimalToAtomic(trimmed, decimals: pos.decimals) {
                Text("Base units: \(atomic) atomic \(pos.symbol) (\(pos.decimals) decimals)")
                    .font(.caption)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            } else {
                Text("Enter a positive \(pos.symbol) amount with up to \(pos.decimals) decimals.")
                    .font(.caption)
                    .foregroundStyle(.red)
            }
        }
    }

    @ViewBuilder
    private func balanceRows(_ title: String, rows: [SealBalanceRowDTO]) -> some View {
        if rows.isEmpty {
            LabeledContent(title) { Text("0").monospacedDigit().foregroundStyle(.secondary) }
        } else {
            ForEach(rows.prefix(12)) { row in
                LabeledContent("\(title) · \(row.symbol)") {
                    Text(SealAmountFormatter.formatBalance(atomic: row.assets, decimals: row.decimals, symbol: row.symbol))
                        .font(.caption.monospacedDigit())
                        .help("Assets: \(row.assets) atomic · Shares: \(row.shares)")
                }
            }
        }
    }
}
