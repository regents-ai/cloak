import AppKit
import CloakChat
import SwiftUI

struct ArcFundsSections: View {
    let arc: ArcMode; let veniceAddress: String?; @Bindable var settings: AppSettings
    @State private var bridgeAmountText = "5"; @State private var bridgeRecipient = ""; @State private var bridgeProtocol: BridgeRail = .gateway
    @State private var gatewayDepositText = "5"; @State private var sendRecipient = ""; @State private var sendAmountText = "1"
    @State private var recoveryBurnTxHash = ""; @State private var showRecoveryInput = false
    @State private var confirmingAction: PendingAction?; @State private var mintGasWallet: ArcMode.MintGasWallet = .veniceBase
    @State private var clearingBurnTxHash: String?; @State private var refreshedAt: Date?; @State private var showExistingWallet = false; @State private var burnsLimit = 50

    private enum BridgeRail: String, CaseIterable, Identifiable {
        case gateway, cctpV2
        var id: Self { self }
        var title: String { self == .gateway ? "Circle Gateway (~0.5s)" : "Circle CCTP V2" }
    }

    private enum PendingAction: Identifiable {
        case depositGateway(ArcUSDC), bridgeGateway(recipient: String, amount: ArcUSDC, estimate: CircleGatewayEstimate?), bridgeCCTP(recipient: String, amount: ArcUSDC), sendArc(recipient: String, amount: ArcUSDC)
        var id: String {
            switch self {
            case .depositGateway(let a): "gw-dep-\(a.microUnits)"; case .bridgeGateway(let r, let a, _): "gw-br-\(r)-\(a.microUnits)"
            case .bridgeCCTP(let r, let a): "cctp-\(r)-\(a.microUnits)"; case .sendArc(let r, let a): "send-\(r)-\(a.microUnits)"
            }
        }
        var title: String {
            switch self {
            case .depositGateway(let a): "Deposit \(a.formattedUSD) USDC to Circle Gateway?"
            case .bridgeGateway(_, let a, _): "Bridge \(a.formattedUSD) USDC (Arc → Base) via Gateway?"
            case .bridgeCCTP(_, let a): "Burn \(a.formattedUSD) USDC (Arc → Base) via CCTP V2?"
            case .sendArc(_, let a): "Send \(a.formattedUSD) USDC on Arc?"
            }
        }
        var message: String {
            switch self {
            case .depositGateway(let a): return "Approves and deposits \(a.formattedUSD) USDC into Circle's non-custodial GatewayWallet on Arc Mainnet (chainID 5042). Gas is paid in Arc USDC."
            case .bridgeGateway(let r, let a, let e):
                let base = "Signs an EIP-712 BurnIntent for \(a.formattedUSD) USDC from your unified Circle Gateway balance on Arc (domain 26) to \(r) on Base (domain 6)."
                return e.map { "\(base)\n\nLive Circle quote: \($0.totalFeeUSDC) USDC total fee (base \($0.baseFeeUSDC)\($0.forwardingFeeUSDC.map { " + forwarder \($0)" } ?? "") USDC; max fee cap \($0.recommendedMaxFee.formattedUSD))." } ?? base
            case .bridgeCCTP(let r, let a): return "Burns \(a.formattedUSD) USDC on Arc Mainnet via TokenMessengerV2 for \(r) on Base (domain 6). Your burn hash is saved locally so you can poll IRIS v2 and mint on Base even after restart."
            case .sendArc(let r, let a): return "Transfers \(a.formattedUSD) ERC-20 USDC on Arc Mainnet (chainID 5042) to \(r). Public ledger transaction — irreversible once broadcast."
            }
        }
    }

    private static let onlyArcUSDC = "Send USDC on Arc Mainnet (chainID 5042) only — public ledger, not anonymous."

    var body: some View {
        if !arc.isAllowedByProfile {
            Section {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: settings.securityProfile.symbol).foregroundStyle(.orange).accessibilityHidden(true)
                    Text("\(settings.securityProfile.title) turns off Arc and Circle Bridge, because Arc is a public ledger. Choose \(SecurityProfile.privateCloud.title) in Settings → General to use them.")
                        .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
        } else {
            Section {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "eye").foregroundStyle(.orange).padding(.top, 1).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(spacing: 2) {
                            Text("Public Ledger").font(.callout.weight(.semibold))
                            InfoButton("Public Ledger", note: "Arc (chain ID 5042) uses USDC for gas and settles in about 0.5 s. Cloak keeps this key apart from Tempo, Base and \(Chat.Kind.v.name), and moves USDC to Base through Circle Gateway and CCTP V2, for example to fund Venice.")
                        }
                        Text("Arc is a public ledger for now, so anyone can see this wallet's transfers. Its key is kept apart from your other wallets.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }.padding(.vertical, 2)
            }
            if let stop = arc.stop { Section { InlineNoticeBanner(stop.detail, tone: .attention, onDismiss: { arc.dismissStop() }) } }
            if let notice = arc.lastNotice { Section { InlineNoticeBanner(notice, tone: .ready) } }
            walletBody
                .confirmationDialog(confirmingAction?.title ?? "", isPresented: Binding(get: { confirmingAction != nil }, set: { if !$0 { confirmingAction = nil } }), presenting: confirmingAction) { action in
                    Button("Confirm & Sign", role: .none) {
                        Task {
                            switch action {
                            case .depositGateway(let a): await arc.depositToGateway(amount: a)
                            case .bridgeGateway(let r, let a, let e): await arc.bridgeArcToBaseViaGateway(recipient: r, amount: a, maxFee: e?.recommendedMaxFee ?? ArcUSDC(microUnits: 250_000))
                            case .bridgeCCTP(let r, let a): await arc.bridgeArcToBaseViaCCTP(recipient: r, amount: a)
                            case .sendArc(let r, let a): await arc.transferUSDC(to: r, amount: a)
                            }
                        }
                    }
                    Button("Cancel", role: .cancel) {}
                } message: { Text($0.message) }
                .onAppear { if bridgeRecipient.isEmpty, let veniceAddress { bridgeRecipient = veniceAddress } }
                .sheet(isPresented: $showExistingWallet) {
                    ExistingWalletSheet(targetName: "Arc", excludeSlot: "Arc", onImportHex: { try await arc.importWallet(privateKeyHex: $0) }, onImportData: { try await arc.importWallet(keyData: $0) })
                }
                .confirmationDialog("Clear pending CCTP V2 burn from list?", isPresented: Binding(get: { clearingBurnTxHash != nil }, set: { if !$0 { clearingBurnTxHash = nil } }), presenting: clearingBurnTxHash) { txHash in
                    Button("Clear Entry", role: .destructive) { arc.dismissCCTPBurn(txHash: txHash) }
                    Button("Cancel", role: .cancel) {}
                } message: { txHash in
                    Text("This removes \(txHash) from Cloak's local tracker only. Copy the tx hash first if you have not yet completed the Base mint via Resume Burn.")
                }
        }
    }

    @ViewBuilder private var walletBody: some View {
        WalletPresenceGate(
            presence: arc.presence, readingLabel: "Reading Arc wallet…", unreadableLabel: "Cloak couldn't read the Arc wallet from Keychain.",
            absentHeader: "Arc Wallet", absentDescription: "Creates an isolated self-custodial Arc wallet offline in this Mac's Keychain (USDC gas, Circle Gateway & CCTP V2).",
            createButtonLabel: "Create Arc Wallet", canCreate: true, retry: { Task { await arc.findWallet() } }, create: { Task { await arc.createWallet() } }, onUseExisting: { showExistingWallet = true }
        ) { address in
            Section {
                WalletAddressRow(address: address, qrWarning: Self.onlyArcUSDC)
                LabeledContent("Network") {
                    HStack(spacing: 6) {
                        Text("Arc Mainnet · chainID 5042 · Circle domain 26").font(.callout)
                        if let block = arc.status?.blockNumber { Text("#\(block.formatted())").font(.caption.monospacedDigit()).foregroundStyle(.secondary) }
                    }
                }
                LabeledContent("Balance") {
                    if let st = arc.status {
                        VStack(alignment: .trailing, spacing: 2) {
                            Text("\(st.erc20USDC.formattedUSD) USDC").fontWeight(.medium).monospacedDigit()
                            if st.nativeUSDC != st.erc20USDC { Text("Native 18-dec: \(st.nativeUSDC.formattedUSD)").font(.caption2).foregroundStyle(.secondary).monospacedDigit() }
                        }
                    } else if arc.reading { ProgressView().controlSize(.small) }
                    else { Button("Check Balance") { Task { await arc.refresh() } }.controlSize(.small).fixedSize() }
                }
                LabeledContent("Gateway") {
                    if let st = arc.status {
                        if let total = st.gatewayTotalUSDC {
                            VStack(alignment: .trailing, spacing: 2) {
                                Text("\(total.formattedUSD) USDC").monospacedDigit()
                                let ethPart = (st.gatewayEthUnits?.units ?? 0) > 0 ? " · Eth \(ArcUSDC(microUnits: st.gatewayEthUnits?.units ?? 0).formattedUSD)" : ""
                                Text("Arc \(ArcUSDC(microUnits: st.gatewayArcUnits?.units ?? 0).formattedUSD) · Base \(ArcUSDC(microUnits: st.gatewayBaseUnits?.units ?? 0).formattedUSD)\(ethPart)").font(.caption2).foregroundStyle(.secondary).monospacedDigit()
                            }
                        } else {
                            VStack(alignment: .trailing, spacing: 2) {
                                Text("Unavailable").foregroundStyle(.orange)
                                if let err = st.gatewayError, !err.isEmpty { Text(err).font(.caption2).foregroundStyle(.secondary).lineLimit(2).help(err) }
                            }
                        }
                    } else { Text("—").foregroundStyle(.secondary) }
                }
                let refreshTrailing = HStack(spacing: 8) {
                    if let refreshedAt, !arc.reading {
                        Text("Updated \(refreshedAt.formatted(date: .omitted, time: .standard))").font(.caption2.monospacedDigit()).foregroundStyle(.secondary).lineLimit(1)
                    }
                    if arc.reading { ProgressView().controlSize(.mini) }
                    Button { Task { await arc.refresh(); refreshedAt = .now } } label: { Label(arc.reading ? "Refreshing…" : "Refresh Arc", systemImage: "arrow.clockwise") }
                        .controlSize(.small).fixedSize().disabled(arc.working || arc.reading)
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) { ExportPrivateKeyButton(title: "Arc Wallet", address: address, loadKey: { try ArcWalletKeychain.key() }); Spacer(minLength: 8); refreshTrailing }
                    VStack(alignment: .leading, spacing: 8) { ExportPrivateKeyButton(title: "Arc Wallet", address: address, loadKey: { try ArcWalletKeychain.key() }); HStack { Spacer(minLength: 0); refreshTrailing } }
                }
            } header: {
                HStack(spacing: 2) { Text("Arc Wallet"); InfoButton("Arc Wallet", note: "Arc's native USDC uses 18 decimals. The ERC-20 USDC at 0x3600…0000 uses 6.") }
            } footer: { Text("Arc gas is paid in USDC. Keys stay in this Mac's Keychain and never sync to iCloud.").foregroundStyle(.secondary) }

            bridgeSection
            transferSection
        }
    }

    private var bridgeSection: some View {
        Section {
            let railChoices = ForEach(BridgeRail.allCases) { Text($0.title).tag($0) }
            ViewThatFits(in: .horizontal) {
                Picker("Protocol", selection: $bridgeProtocol) { railChoices }.pickerStyle(.segmented)
                Picker("Protocol", selection: $bridgeProtocol) { railChoices }.pickerStyle(.menu)
            }
            if bridgeProtocol == .gateway {
                let depositControls = HStack(spacing: 6) {
                    Text("$").foregroundStyle(.secondary)
                    TextField("Gateway deposit amount", text: $gatewayDepositText, prompt: Text("5")).labelsHidden().textFieldStyle(.roundedBorder).font(.callout.monospacedDigit()).frame(minWidth: 80, maxWidth: 120)
                    Button(arc.activeAction == .depositingGateway ? "Depositing…" : "Deposit") {
                        if let p = ArcUSDC.parseUSD(gatewayDepositText), p.microUnits > 0 { confirmingAction = .depositGateway(p) }
                    }.controlSize(.small).fixedSize().disabled(arc.working || (ArcUSDC.parseUSD(gatewayDepositText)?.microUnits ?? 0) == 0)
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) { Text("Deposit to Gateway").fixedSize(); Spacer(minLength: 8); depositControls }
                    VStack(alignment: .leading, spacing: 6) { Text("Deposit to Gateway"); HStack { Spacer(minLength: 0); depositControls } }
                }
            }
            let recipientField = TextField("Base recipient address", text: $bridgeRecipient, prompt: Text("0x… Base address")).labelsHidden().textFieldStyle(.roundedBorder).font(.caption.monospaced())
            let useVeniceBtn = Group {
                if let veniceAddress, bridgeRecipient.lowercased() != veniceAddress.lowercased() {
                    Button("Use Venice Wallet") { bridgeRecipient = veniceAddress }.controlSize(.small).fixedSize()
                }
            }
            ViewThatFits(in: .horizontal) {
                LabeledContent("Base Recipient") { HStack(spacing: 6) { recipientField.frame(minWidth: 140, maxWidth: 230); useVeniceBtn } }
                VStack(alignment: .leading, spacing: 6) {
                    Text("Base Recipient")
                    HStack(spacing: 6) { recipientField; useVeniceBtn }
                }
            }
            let label = arc.activeAction == .estimatingGateway ? "Quoting Fee…" : ((arc.activeAction == .bridgingGateway || arc.activeAction == .bridgingCCTP) ? "Signing…" : (bridgeProtocol == .gateway ? "Bridge (Gateway)" : "Burn (CCTP V2)"))
            let bridgeDisabledTip: String? = arc.working ? "Another Arc operation is already running." : (!ArcClient.isValidEVMAddress(bridgeRecipient) ? "Enter a valid 0x Base recipient address." : ((ArcUSDC.parseUSD(bridgeAmountText)?.microUnits ?? 0) == 0 ? "Enter a USDC amount greater than 0." : nil))
            let bridgeControls = HStack(spacing: 6) {
                Text("$").foregroundStyle(.secondary)
                TextField("Bridge amount", text: $bridgeAmountText, prompt: Text("5")).labelsHidden().textFieldStyle(.roundedBorder).font(.callout.monospacedDigit()).frame(minWidth: 80, maxWidth: 120)
                Button(label) {
                    guard let p = ArcUSDC.parseUSD(bridgeAmountText), p.microUnits > 0 else { return }
                    let dest = bridgeRecipient.trimmingCharacters(in: .whitespacesAndNewlines); guard ArcClient.isValidEVMAddress(dest) else { return }
                    if bridgeProtocol == .gateway {
                        Task { let q = await arc.estimateGatewayBridge(recipient: dest, amount: p); if arc.stop == nil { confirmingAction = .bridgeGateway(recipient: dest, amount: p, estimate: q) } }
                    } else { confirmingAction = .bridgeCCTP(recipient: dest, amount: p) }
                }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(arc.working || !ArcClient.isValidEVMAddress(bridgeRecipient) || (ArcUSDC.parseUSD(bridgeAmountText)?.microUnits ?? 0) == 0)
                    .tip(bridgeDisabledTip ?? "Bridge USDC from Arc Mainnet to Base.")
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { Text("Bridge Arc → Base").fixedSize(); Spacer(minLength: 8); bridgeControls }
                VStack(alignment: .leading, spacing: 6) { Text("Bridge Arc → Base"); HStack { Spacer(minLength: 0); bridgeControls } }
            }
            if let c = arc.journalCorruption {
                VStack(alignment: .leading, spacing: 8) {
                    InlineNoticeBanner("Cloak couldn't read your saved Arc bridge journal (\(c.reason)). " + (c.quarantinedFile.map { "The unreadable file was kept as \($0.lastPathComponent). " } ?? "") + "New CCTP burns stay blocked until you reset the journal.", title: "Arc Bridge Journal Quarantined", tone: .attention)
                    TMFlowLayout(spacing: 8) {
                        if let b = c.quarantinedFile { Button("Reveal Backup") { NSWorkspace.shared.activateFileViewerSelecting([b]) }.controlSize(.small).fixedSize() }
                        Button("Reset Journal & Resume") { arc.acknowledgeAndResetCorruptJournal() }.controlSize(.small).buttonStyle(.cloakProminent).fixedSize()
                    }
                }
            }
            if !arc.queuedCCTPBurns.isEmpty {
                let shownBurns = Array(arc.queuedCCTPBurns.prefix(burnsLimit)), remBurns = arc.queuedCCTPBurns.count - shownBurns.count
                let burnsTitle = Text("Pending CCTP V2 Burns (\(arc.queuedCCTPBurns.count.formatted()))").font(.caption.weight(.semibold)).monospacedDigit()
                let gasPicker = Picker("Base mint gas wallet", selection: $mintGasWallet) { ForEach(ArcMode.MintGasWallet.allCases) { Text($0.title).tag($0) } }
                    .labelsHidden().controlSize(.small).frame(minWidth: 140, maxWidth: 200)
                    .help("Choose which local wallet pays Base ETH gas for MessageTransmitterV2.receiveMessage (USDC always mints to the burn's recipient).")
                VStack(alignment: .leading, spacing: 10) {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 8) { burnsTitle.fixedSize(); Spacer(minLength: 8); gasPicker }
                        VStack(alignment: .leading, spacing: 6) { burnsTitle; gasPicker }
                    }
                    LazyVStack(alignment: .leading, spacing: 8) {
                        ForEach(shownBurns, id: \.burnTxHash) { rec in
                            let att = arc.attestation(for: rec.burnTxHash)
                            VStack(alignment: .leading, spacing: 6) {
                                HStack {
                                    Text("Burn: \(rec.amount.microUnits > 0 ? "\(rec.amount.formattedUSD) " : "")USDC → Base").font(.caption.weight(.medium)).monospacedDigit(); Spacer()
                                    Button("Clear") { clearingBurnTxHash = rec.burnTxHash }.buttonStyle(.borderless).font(.caption2).foregroundStyle(.secondary).fixedSize()
                                }
                                HStack(spacing: 6) {
                                    Text(rec.burnTxHash).font(.caption2.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(rec.burnTxHash)
                                    Spacer(minLength: 4)
                                    CopyButton("Copy burn tx hash", side: 20, text: rec.burnTxHash)
                                }
                                TMFlowLayout(spacing: 8) {
                                    Button(arc.activeAction == .pollingAttestation ? "Checking IRIS…" : "Check IRIS v2 Attestation") { Task { await arc.pollCCTPAttestation(for: rec.burnTxHash) } }.controlSize(.small).fixedSize().disabled(arc.working)
                                    if att?.isReady == true {
                                        Button(arc.activeAction == .mintingCCTP ? "Minting…" : "Complete Base Mint") { Task { await arc.completeCCTPMint(for: rec.burnTxHash, gasWallet: mintGasWallet) } }
                                            .buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(arc.working)
                                    }
                                }
                            }.padding(8).background(.quaternary.opacity(0.4), in: RoundedRectangle(cornerRadius: 6))
                        }
                    }
                    if remBurns > 0 {
                        Button("Show \(min(50, remBurns)) more (\(remBurns.formatted()) remaining)") { burnsLimit += 50 }
                            .buttonStyle(.cloakPush).controlSize(.small).frame(maxWidth: .infinity)
                    }
                }.padding(.vertical, 4)
            }
            ForEach(arc.recentGatewayTransfers.prefix(3)) { rec in
                let refHash = rec.mintTxHash ?? rec.transferId
                let infoBlock = VStack(alignment: .leading, spacing: 2) {
                    Text("Gateway \(rec.amount.formattedUSD) USDC → Base · \(rec.status.capitalized)").font(.caption.weight(.medium)).monospacedDigit()
                    HStack(spacing: 6) {
                        Text(refHash).font(.caption2.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(refHash)
                        CopyButton("Copy transfer hash", side: 20, text: refHash)
                    }
                }
                let statusBtn = Button(arc.activeAction == .checkingGatewayStatus ? "Checking…" : "Check Status") { Task { await arc.checkGatewayTransferStatus(transferId: rec.transferId) } }.controlSize(.small).fixedSize().disabled(arc.working)
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) { infoBlock.frame(minWidth: 140, idealWidth: 200, maxWidth: .infinity, alignment: .leading); statusBtn }
                    VStack(alignment: .leading, spacing: 6) { infoBlock; HStack { Spacer(minLength: 0); statusBtn } }
                }
            }
            if bridgeProtocol == .cctpV2 {
                DisclosureGroup("Resume Burn", isExpanded: $showRecoveryInput) {
                    HStack(spacing: 6) {
                        TextField("Arc burn transaction hash", text: $recoveryBurnTxHash, prompt: Text("0x… 66-char Arc burn txHash")).labelsHidden().textFieldStyle(.roundedBorder).font(.caption.monospaced())
                        Button("Check IRIS") { Task { await arc.recoverCCTPBurn(txHash: recoveryBurnTxHash) } }.controlSize(.small).fixedSize()
                            .disabled(arc.working || !ArcClient.isValidTxHash(recoveryBurnTxHash))
                            .tip(!ArcClient.isValidTxHash(recoveryBurnTxHash) ? "Paste a valid 66-character 0x Arc burn transaction hash." : "Query Circle IRIS v2 attestation for this burn.")
                    }.padding(.top, 4)
                }.font(.caption).foregroundStyle(.secondary)
            }
        } header: { Text("Circle Bridge") } footer: {
            let feeNote = arc.status?.cctpArcToBaseFastFeeBps.map { "Fast bridge fee to Base right now: \($0.formatted()) bps." } ?? "Circle settles Arc deposits in about 0.5 s and sends the USDC to Base."
            Text("\(feeNote) Leave a little Arc USDC for gas (about $0.01). Private Cloud can't pay on Arc yet, so bridge Arc USDC to your Venice Wallet to pay per prompt.").foregroundStyle(.secondary)
        }
    }

    private var transferSection: some View {
        Section("Transfer") {
            LabeledContent("Recipient") { TextField("Arc recipient address", text: $sendRecipient, prompt: Text("0x… Arc address")).labelsHidden().textFieldStyle(.roundedBorder).font(.caption.monospaced()).frame(maxWidth: 260) }
            let sendDisabledTip: String? = arc.working ? "Another Arc operation is already running." : (!ArcClient.isValidEVMAddress(sendRecipient) ? "Enter a valid 0x Arc recipient address." : ((ArcUSDC.parseUSD(sendAmountText)?.microUnits ?? 0) == 0 ? "Enter an amount greater than 0." : nil))
            let sendControls = HStack(spacing: 6) {
                Text("$").foregroundStyle(.secondary)
                TextField("Send amount", text: $sendAmountText, prompt: Text("1")).labelsHidden().textFieldStyle(.roundedBorder).font(.callout.monospacedDigit()).frame(minWidth: 80, maxWidth: 120)
                Button(arc.activeAction == .transferring ? "Sending…" : "Send") {
                    guard let p = ArcUSDC.parseUSD(sendAmountText), p.microUnits > 0 else { return }
                    let dest = sendRecipient.trimmingCharacters(in: .whitespacesAndNewlines); guard ArcClient.isValidEVMAddress(dest) else { return }
                    confirmingAction = .sendArc(recipient: dest, amount: p)
                }.controlSize(.small).fixedSize().disabled(arc.working || !ArcClient.isValidEVMAddress(sendRecipient) || (ArcUSDC.parseUSD(sendAmountText)?.microUnits ?? 0) == 0)
                    .tip(sendDisabledTip ?? "Send ERC-20 USDC on Arc Mainnet.")
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { Text("Send Arc USDC").fixedSize(); Spacer(minLength: 8); sendControls }
                VStack(alignment: .leading, spacing: 6) { Text("Send Arc USDC"); HStack { Spacer(minLength: 0); sendControls } }
            }
        }
    }
}
