import AppKit
import CloakChat
import SwiftUI

/// Live Arc Mainnet (`chainID: 5042`, Circle domain `26`) & Circle CCTP V2 /
/// Circle Gateway wallet and cross-chain funding sections for Settings → Wallets
/// and the Funds sheet.
struct ArcFundsSections: View {
    let arc: ArcMode
    let veniceAddress: String?
    @Bindable var settings: AppSettings

    @State private var bridgeAmountText = "5"
    @State private var bridgeRecipient = ""
    @State private var bridgeProtocol: BridgeRail = .gateway
    @State private var gatewayDepositText = "5"
    @State private var sendRecipient = ""
    @State private var sendAmountText = "1"
    @State private var recoveryBurnTxHash = ""
    @State private var showRecoveryInput = false
    @State private var confirmingAction: PendingAction?
    @State private var mintGasWallet: ArcMode.MintGasWallet = .veniceBase

    private enum BridgeRail: String, CaseIterable, Identifiable {
        case gateway
        case cctpV2

        var id: Self { self }
        var title: String {
            switch self {
            case .gateway: "Circle Gateway (~0.5s)"
            case .cctpV2: "Circle CCTP V2"
            }
        }
    }

    private enum PendingAction: Identifiable {
        case depositGateway(ArcUSDC)
        case bridgeGateway(recipient: String, amount: ArcUSDC, estimate: CircleGatewayEstimate?)
        case bridgeCCTP(recipient: String, amount: ArcUSDC)
        case sendArc(recipient: String, amount: ArcUSDC)

        var id: String {
            switch self {
            case .depositGateway(let a): "gw-dep-\(a.microUnits)"
            case .bridgeGateway(let r, let a, _): "gw-br-\(r)-\(a.microUnits)"
            case .bridgeCCTP(let r, let a): "cctp-\(r)-\(a.microUnits)"
            case .sendArc(let r, let a): "send-\(r)-\(a.microUnits)"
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
            case .depositGateway(let a):
                "Approves and deposits \(a.formattedUSD) USDC into Circle's non-custodial GatewayWallet on Arc Mainnet (chainID 5042). Gas is paid in Arc USDC."
            case .bridgeGateway(let r, let a, let estimate):
                if let estimate {
                    "Signs an EIP-712 BurnIntent for \(a.formattedUSD) USDC from your unified Circle Gateway balance on Arc (domain 26) to \(r) on Base (domain 6).\n\nLive Circle quote: \(estimate.totalFeeUSDC) USDC total fee (base \(estimate.baseFeeUSDC)\(estimate.forwardingFeeUSDC.map { " + forwarder \($0)" } ?? "") USDC; max fee cap \(estimate.recommendedMaxFee.formattedUSD))."
                } else {
                    "Signs an EIP-712 BurnIntent for \(a.formattedUSD) USDC from your unified Circle Gateway balance on Arc (domain 26) to \(r) on Base (domain 6)."
                }
            case .bridgeCCTP(let r, let a):
                "Burns \(a.formattedUSD) USDC on Arc Mainnet via TokenMessengerV2 for \(r) on Base (domain 6). Your burn hash is saved locally so you can poll IRIS v2 and mint on Base even after restart."
            case .sendArc(let r, let a):
                "Transfers \(a.formattedUSD) ERC-20 USDC on Arc Mainnet (chainID 5042) to \(r). Public ledger transaction — irreversible once broadcast."
            }
        }
    }

    private static let onlyArcUSDC =
        "Send USDC on Arc Mainnet (chainID 5042) only — public ledger, not anonymous."

    var body: some View {
        if !arc.isAllowedByProfile {
            Section {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: settings.securityProfile.symbol)
                        .foregroundStyle(.orange)
                        .accessibilityHidden(true)
                    Text("\(settings.securityProfile.title) turns off Arc and Circle Bridge, because Arc is a public ledger. Choose \(SecurityProfile.privateCloud.title) in Settings → General to use them.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        } else {
        Section {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: "eye")
                    .foregroundStyle(.orange)
                    .padding(.top, 1)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 2) {
                        Text("Public Ledger")
                            .font(.callout.weight(.semibold))
                        InfoButton(
                            "Public Ledger",
                            note: "Arc (chain ID 5042) uses USDC for gas and settles in about 0.5 s. Cloak keeps this key apart from Tempo, Base and \(Chat.Kind.v.name), and moves USDC to Base through Circle Gateway and CCTP V2, for example to fund Venice."
                        )
                    }
                    Text("Arc is a public ledger for now, so anyone can see this wallet's transfers. Its key is kept apart from your other wallets.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(.vertical, 2)
        }

        if let stop = arc.stop {
            Section {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(.orange)
                        .accessibilityHidden(true)
                    Text(stop.detail)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button("Dismiss") { arc.dismissStop() }
                        .controlSize(.small)
                }
            }
        }

        if let notice = arc.lastNotice {
            Section {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "checkmark.circle.fill")
                        .foregroundStyle(.green)
                        .accessibilityHidden(true)
                    Text(notice)
                        .font(.callout)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }

        walletBody
            .confirmationDialog(
                confirmingAction?.title ?? "",
                isPresented: Binding(get: { confirmingAction != nil }, set: { if !$0 { confirmingAction = nil } }),
                presenting: confirmingAction
            ) { action in
                Button("Confirm & Sign", role: .none) {
                    Task {
                        switch action {
                        case .depositGateway(let amount):
                            await arc.depositToGateway(amount: amount)
                        case .bridgeGateway(let recipient, let amount, let estimate):
                            await arc.bridgeArcToBaseViaGateway(
                                recipient: recipient,
                                amount: amount,
                                maxFee: estimate?.recommendedMaxFee ?? ArcUSDC(microUnits: 250_000))
                        case .bridgeCCTP(let recipient, let amount):
                            await arc.bridgeArcToBaseViaCCTP(recipient: recipient, amount: amount)
                        case .sendArc(let recipient, let amount):
                            await arc.transferUSDC(to: recipient, amount: amount)
                        }
                    }
                }
                Button("Cancel", role: .cancel) {}
            } message: { action in
                Text(action.message)
            }
            .onAppear {
                if bridgeRecipient.isEmpty, let veniceAddress {
                    bridgeRecipient = veniceAddress
                }
            }
        }
    }

    @ViewBuilder
    private var walletBody: some View {
        WalletPresenceGate(
            presence: arc.presence,
            readingLabel: "Reading Arc wallet…",
            unreadableLabel: "Cloak couldn't read the Arc wallet from Keychain.",
            absentHeader: "Arc Wallet",
            absentDescription: "Creates an isolated self-custodial Arc wallet in this Mac's Keychain (USDC gas, Circle Gateway & CCTP V2).",
            createButtonLabel: "Create Arc Wallet",
            canCreate: true,
            retry: { Task { await arc.findWallet() } },
            create: { Task { await arc.createWallet() } }
        ) { address in
            Section {
                WalletAddressRow(address: address, qrWarning: Self.onlyArcUSDC)
                LabeledContent("Network") {
                    HStack(spacing: 6) {
                        Text("Arc Mainnet · chainID 5042 · Circle domain 26")
                            .font(.callout)
                        if let block = arc.status?.blockNumber {
                            Text("#\(block)")
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(.secondary)
                        }
                    }
                }
                LabeledContent("Balance") {
                    if let st = arc.status {
                        VStack(alignment: .trailing, spacing: 2) {
                            Text("\(st.erc20USDC.formattedUSD) USDC")
                                .fontWeight(.medium)
                                .monospacedDigit()
                            if st.nativeUSDC != st.erc20USDC {
                                Text("Native 18-dec: \(st.nativeUSDC.formattedUSD)")
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                                    .monospacedDigit()
                            }
                        }
                    } else if arc.reading {
                        ProgressView().controlSize(.small)
                    } else {
                        Button("Check Balance") { Task { await arc.refresh() } }
                            .controlSize(.small)
                    }
                }
                LabeledContent("Gateway") {
                    if let st = arc.status {
                        VStack(alignment: .trailing, spacing: 2) {
                            Text("\(st.gatewayTotalUSDC.formattedUSD) USDC")
                                .monospacedDigit()
                            let ethPart = st.gatewayEthUnits.units > 0
                                ? " · Eth \(ArcUSDC(microUnits: st.gatewayEthUnits.units).formattedUSD)"
                                : ""
                            Text("Arc \(ArcUSDC(microUnits: st.gatewayArcUnits.units).formattedUSD) · Base \(ArcUSDC(microUnits: st.gatewayBaseUnits.units).formattedUSD)\(ethPart)")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                                .monospacedDigit()
                        }
                    } else {
                        Text("—")
                            .foregroundStyle(.secondary)
                    }
                }
                HStack(spacing: 8) {
                    ExportPrivateKeyButton(
                        title: "Arc Wallet",
                        address: address,
                        loadKey: { try ArcWalletKeychain.key() })
                    Spacer()
                    Button {
                        Task { await arc.refresh() }
                    } label: {
                        Label("Refresh Arc", systemImage: "arrow.clockwise")
                    }
                    .controlSize(.small)
                    .disabled(arc.working)
                }
            } header: {
                HStack(spacing: 2) {
                    Text("Arc Wallet")
                    InfoButton(
                        "Arc Wallet",
                        note: "Arc's native USDC uses 18 decimals. The ERC-20 USDC at 0x3600…0000 uses 6."
                    )
                }
            } footer: {
                Text("Arc gas is paid in USDC. Keys stay in this Mac's Keychain and never sync to iCloud.")
                    .foregroundStyle(.secondary)
            }

            // Circle Gateway & CCTP V2 Bridge (Arc → Base USDC, e.g. to fund Venice AI)
            Section {
                Picker("Protocol", selection: $bridgeProtocol) {
                    ForEach(BridgeRail.allCases) { rail in
                        Text(rail.title).tag(rail)
                    }
                }
                .pickerStyle(.segmented)

                if bridgeProtocol == .gateway {
                    HStack(spacing: 8) {
                        Text("Deposit to Gateway")
                        Spacer()
                        Text("$").foregroundStyle(.secondary)
                        TextField("Amount", text: $gatewayDepositText)
                            .labelsHidden()
                            .textFieldStyle(.roundedBorder)
                            .font(.callout.monospaced())
                            .frame(width: 80)
                        Button(arc.activeAction == .depositingGateway ? "Depositing…" : "Deposit") {
                            if let parsed = ArcUSDC.parseUSD(gatewayDepositText), parsed.microUnits > 0 {
                                confirmingAction = .depositGateway(parsed)
                            }
                        }
                        .controlSize(.small)
                        .disabled(arc.working || (ArcUSDC.parseUSD(gatewayDepositText)?.microUnits ?? 0) == 0)
                    }
                }

                LabeledContent("Base Recipient") {
                    HStack(spacing: 6) {
                        TextField("0x… Base address", text: $bridgeRecipient)
                            .labelsHidden()
                            .textFieldStyle(.roundedBorder)
                            .font(.caption.monospaced())
                            .frame(maxWidth: 230)
                        if let veniceAddress, bridgeRecipient.lowercased() != veniceAddress.lowercased() {
                            Button("Use Venice Wallet") {
                                bridgeRecipient = veniceAddress
                            }
                            .controlSize(.small)
                        }
                    }
                }

                HStack(spacing: 8) {
                    Text("Bridge Arc → Base")
                    Spacer()
                    Text("$").foregroundStyle(.secondary)
                    TextField("Amount", text: $bridgeAmountText)
                        .labelsHidden()
                        .textFieldStyle(.roundedBorder)
                        .font(.callout.monospaced())
                        .frame(width: 80)
                    Button(
                        arc.activeAction == .estimatingGateway
                            ? "Quoting Fee…"
                            : (arc.activeAction == .bridgingGateway || arc.activeAction == .bridgingCCTP)
                                ? "Signing…"
                                : (bridgeProtocol == .gateway ? "Bridge (Gateway)" : "Burn (CCTP V2)")
                    ) {
                        guard let parsed = ArcUSDC.parseUSD(bridgeAmountText), parsed.microUnits > 0 else { return }
                        let dest = bridgeRecipient.trimmingCharacters(in: .whitespacesAndNewlines)
                        guard ArcClient.isValidEVMAddress(dest) else { return }
                        if bridgeProtocol == .gateway {
                            Task {
                                let quote = await arc.estimateGatewayBridge(recipient: dest, amount: parsed)
                                if arc.stop == nil {
                                    confirmingAction = .bridgeGateway(recipient: dest, amount: parsed, estimate: quote)
                                }
                            }
                        } else {
                            confirmingAction = .bridgeCCTP(recipient: dest, amount: parsed)
                        }
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    .disabled(
                        arc.working
                            || !ArcClient.isValidEVMAddress(bridgeRecipient)
                            || (ArcUSDC.parseUSD(bridgeAmountText)?.microUnits ?? 0) == 0
                    )
                }

                if let corruption = arc.journalCorruption {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .foregroundStyle(.orange)
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 3) {
                                Text("Arc Bridge Journal Quarantined")
                                    .font(.caption.weight(.semibold))
                                Text(
                                    "Cloak couldn't read your saved Arc bridge journal (\(corruption.reason)). "
                                        + (corruption.quarantinedFile.map { "The unreadable file was kept as \($0.lastPathComponent). " } ?? "")
                                        + "New CCTP burns stay blocked until you reset the journal."
                                )
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        HStack(spacing: 8) {
                            if let backup = corruption.quarantinedFile {
                                Button("Reveal Backup") {
                                    NSWorkspace.shared.activateFileViewerSelecting([backup])
                                }
                                .controlSize(.small)
                            }
                            Button("Reset Journal & Resume") {
                                arc.acknowledgeAndResetCorruptJournal()
                            }
                            .controlSize(.small)
                            .buttonStyle(.borderedProminent)
                        }
                    }
                    .padding(10)
                    .background(.orange.opacity(0.10), in: RoundedRectangle(cornerRadius: 8))
                }

                if !arc.queuedCCTPBurns.isEmpty {
                    VStack(alignment: .leading, spacing: 10) {
                        HStack(spacing: 8) {
                            Text("Pending CCTP V2 Burns (\(arc.queuedCCTPBurns.count))")
                                .font(.caption.weight(.semibold))
                            Spacer()
                            Picker("Base mint gas wallet", selection: $mintGasWallet) {
                                ForEach(ArcMode.MintGasWallet.allCases) { wallet in
                                    Text(wallet.title).tag(wallet)
                                }
                            }
                            .labelsHidden()
                            .controlSize(.small)
                            .frame(maxWidth: 180)
                            .help("Choose which local wallet pays Base ETH gas for MessageTransmitterV2.receiveMessage (USDC always mints to the burn's recipient).")
                        }
                        ForEach(arc.queuedCCTPBurns, id: \.burnTxHash) { record in
                            let att = arc.attestation(for: record.burnTxHash)
                            VStack(alignment: .leading, spacing: 6) {
                                HStack {
                                    let labelAmount = record.amount.microUnits > 0 ? "\(record.amount.formattedUSD) " : ""
                                    Text("Burn: \(labelAmount)USDC → Base")
                                        .font(.caption.weight(.medium))
                                    Spacer()
                                    Button("Clear") { arc.dismissCCTPBurn(txHash: record.burnTxHash) }
                                        .buttonStyle(.borderless)
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                }
                                Text(record.burnTxHash)
                                    .font(.caption2.monospaced())
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                HStack(spacing: 8) {
                                    Button(arc.activeAction == .pollingAttestation ? "Checking IRIS…" : "Check IRIS v2 Attestation") {
                                        Task { await arc.pollCCTPAttestation(for: record.burnTxHash) }
                                    }
                                    .controlSize(.small)
                                    .disabled(arc.working)
                                    if att?.isReady == true {
                                        Button(arc.activeAction == .mintingCCTP ? "Minting…" : "Complete Base Mint") {
                                            Task { await arc.completeCCTPMint(for: record.burnTxHash, gasWallet: mintGasWallet) }
                                        }
                                        .buttonStyle(.borderedProminent)
                                        .controlSize(.small)
                                        .disabled(arc.working)
                                    }
                                }
                            }
                            .padding(8)
                            .background(.quaternary.opacity(0.4), in: RoundedRectangle(cornerRadius: 6))
                        }
                    }
                    .padding(.vertical, 4)
                }

                if !arc.recentGatewayTransfers.isEmpty {
                    ForEach(arc.recentGatewayTransfers.prefix(3)) { record in
                        HStack(spacing: 8) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Gateway \(record.amount.formattedUSD) USDC → Base · \(record.status.capitalized)")
                                    .font(.caption.weight(.medium))
                                Text(record.mintTxHash ?? record.transferId)
                                    .font(.caption2.monospaced())
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                            }
                            Spacer()
                            Button(arc.activeAction == .checkingGatewayStatus ? "Checking…" : "Check Status") {
                                Task { await arc.checkGatewayTransferStatus(transferId: record.transferId) }
                            }
                            .controlSize(.small)
                            .disabled(arc.working)
                        }
                    }
                }

                if bridgeProtocol == .cctpV2 {
                    DisclosureGroup("Resume Burn", isExpanded: $showRecoveryInput) {
                        HStack(spacing: 6) {
                            TextField("0x… 66-char Arc burn txHash", text: $recoveryBurnTxHash)
                                .labelsHidden()
                                .textFieldStyle(.roundedBorder)
                                .font(.caption.monospaced())
                            Button("Check IRIS") {
                                Task { await arc.recoverCCTPBurn(txHash: recoveryBurnTxHash) }
                            }
                            .controlSize(.small)
                            .disabled(arc.working || !ArcClient.isValidTxHash(recoveryBurnTxHash))
                        }
                        .padding(.top, 4)
                    }
                    .font(.caption)
                    .foregroundStyle(.secondary)
                }
            } header: {
                Text("Circle Bridge")
            } footer: {
                let feeNote = arc.status?.cctpArcToBaseFastFeeBps.map { "Fast bridge fee to Base right now: \($0) bps." }
                    ?? "Circle settles Arc deposits in about 0.5 s and sends the USDC to Base."
                Text("\(feeNote) Leave a little Arc USDC for gas (about $0.01). Private Cloud can't pay on Arc yet, so bridge Arc USDC to your Venice Wallet to pay per prompt.")
                    .foregroundStyle(.secondary)
            }

            // Direct Arc ERC-20 USDC Transfer
            Section {
                LabeledContent("Recipient") {
                    TextField("0x… Arc address", text: $sendRecipient)
                        .labelsHidden()
                        .textFieldStyle(.roundedBorder)
                        .font(.caption.monospaced())
                        .frame(maxWidth: 260)
                }
                HStack(spacing: 8) {
                    Text("Send Arc USDC")
                    Spacer()
                    Text("$").foregroundStyle(.secondary)
                    TextField("Amount", text: $sendAmountText)
                        .labelsHidden()
                        .textFieldStyle(.roundedBorder)
                        .font(.callout.monospaced())
                        .frame(width: 80)
                    Button(arc.activeAction == .transferring ? "Sending…" : "Send") {
                        guard let parsed = ArcUSDC.parseUSD(sendAmountText), parsed.microUnits > 0 else { return }
                        let dest = sendRecipient.trimmingCharacters(in: .whitespacesAndNewlines)
                        guard ArcClient.isValidEVMAddress(dest) else { return }
                        confirmingAction = .sendArc(recipient: dest, amount: parsed)
                    }
                    .controlSize(.small)
                    .disabled(
                        arc.working
                            || !ArcClient.isValidEVMAddress(sendRecipient)
                            || (ArcUSDC.parseUSD(sendAmountText)?.microUnits ?? 0) == 0
                    )
                }
            } header: {
                Text("Transfer")
            }
        }
    }
}
