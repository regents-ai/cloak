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
                    Text("Arc & Circle Bridge is disabled with the '\(settings.securityProfile.title)' security profile because Arc is a transparent public ledger. Switch to Cloud allowed in General to enable it.")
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
                VStack(alignment: .leading, spacing: 3) {
                    Text("Public Ledger — Arc Privacy Sector Not Yet Live")
                        .font(.callout.weight(.semibold))
                    Text("Arc (chainID 5042, USDC gas, ~0.5s finality) is currently a transparent EVM ledger. Cloak isolates this wallet key from Tempo, Base, and zkAPI, and uses Circle Gateway / CCTP V2 to move USDC into Base (e.g. to fund Venice AI).")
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
            absentHeader: "Arc Mainnet Wallet (chainID 5042)",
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
                LabeledContent("Arc Wallet USDC") {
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
                        Button("Check Live RPC") { Task { await arc.refresh() } }
                            .controlSize(.small)
                    }
                }
                LabeledContent("Circle Gateway Unified") {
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
                        title: "Arc Mainnet Wallet",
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
                Text("Arc Mainnet Wallet")
            } footer: {
                Text("Gas on Arc is paid natively in USDC (18-dec native / 6-dec ERC-20 at 0x3600…0000). Keys stay strictly in this Mac's Keychain (never synced to iCloud).")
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

                if let pending = arc.pendingCCTPBurn {
                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            let labelAmount = pending.amount.microUnits > 0 ? "\(pending.amount.formattedUSD) " : ""
                            Text("Pending CCTP V2 Burn: \(labelAmount)USDC → Base")
                                .font(.caption.weight(.semibold))
                            Spacer()
                            Button("Clear") { arc.dismissPendingCCTPBurn() }
                                .buttonStyle(.borderless)
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                        Text(pending.burnTxHash)
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                        HStack(spacing: 8) {
                            Button(arc.activeAction == .pollingAttestation ? "Checking IRIS…" : "Check IRIS v2 Attestation") {
                                Task { await arc.pollPendingCCTPAttestation() }
                            }
                            .controlSize(.small)
                            .disabled(arc.working)
                            if pending.attestation?.isReady == true {
                                Button(arc.activeAction == .mintingCCTP ? "Minting…" : "Complete Base Mint") {
                                    Task { await arc.completePendingCCTPMint() }
                                }
                                .buttonStyle(.borderedProminent)
                                .controlSize(.small)
                                .disabled(arc.working)
                            }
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

                if bridgeProtocol == .cctpV2 && arc.pendingCCTPBurn == nil {
                    DisclosureGroup("Resume prior CCTP V2 burn by txHash", isExpanded: $showRecoveryInput) {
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
                Text("Circle Bridge · Arc → Base USDC")
            } footer: {
                let feeNote = arc.status?.cctpArcToBaseFastFeeBps.map { "Live IRIS v2 Arc → Base fast fee: \($0) bps." }
                    ?? "Circle Gateway settles Arc deposits in ~0.5s and mints on Base via EIP-712 BurnIntent."
                Text("\(feeNote) Leave a small amount of Arc USDC for gas (~$0.01). No Private Cloud AI settles natively on Arc yet — bridge Arc USDC directly into your Venice Base Wallet to pay per prompt.")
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
                Text("Direct Arc Transfer")
            }
        }
    }
}
