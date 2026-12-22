import CloakChat
import CloakControl
import CloakFFI
import SwiftUI

/// Native macOS Signer & Local DeFi Hub (zero webview, zero mkcert):
/// 1. Live ERC-20 Token Allowance Scanner & Clear-Signed Broadcast Revoker
/// 2. Gnosis Safe v1.4.1 Vault State, Zodiac Roles Guardrails & `execTransaction`
/// 3. Native Local DeFi Modules: Morpho Earn/Borrow, Stake ETH, CoW Standing Orders, ENS Manager
struct WalletAllowanceView: View {
    let wallet: ShieldedWallet

    private enum ToolTab: String, CaseIterable, Identifiable {
        case allowances = "Allowances"
        case safeVault = "Safe Vault"
        case defi = "DeFi Tools"
        var id: Self { self }
    }

    private enum DefiKind: String, CaseIterable, Identifiable {
        case morpho = "Morpho"
        case stakeEth = "Stake ETH"
        case cowOrders = "CoW Orders"
        case ens = "ENS"
        var id: Self { self }
        var moduleKey: String {
            switch self {
            case .morpho: "morpho"
            case .stakeEth: "stake_eth"
            case .cowOrders: "cow_orders"
            case .ens: "ens"
            }
        }
    }

    private struct OutcomeBanner: Equatable {
        enum Kind { case confirmed, submitted, reverted, preview }
        let kind: Kind
        let title: String
        let detail: String
        let txHash: String?
    }

    private struct ReviewSheetItem: Identifiable {
        enum Mode {
            case allowanceRevoke(WalletAllowanceRevokeBuildResponse)
            case defiEoa(ClearSignUnsignedTx, ClearSignPreviewResponse)
            case safeExec(SafeTxInputModel, SafeTxPreviewResponse)
        }
        let mode: Mode
        let proposalId: String?
        init(mode: Mode, proposalId: String? = nil) {
            self.mode = mode
            self.proposalId = proposalId
        }
        var id: String {
            switch mode {
            case .allowanceRevoke(let r): r.preview.binding.localClearSigningDigestHex
            case .defiEoa(_, let p): p.binding.localClearSigningDigestHex
            case .safeExec(_, let p): p.binding.localClearSigningDigestHex
            }
        }
    }

    private struct AgentWalletProposal: Decodable, Identifiable, Equatable {
        let proposalId: String
        let kind: String
        let chainId: UInt64
        let targetAddress: String
        let spenderAddress: String?
        let safeAddress: String?
        let safeNonce: UInt64?
        let safeOperation: UInt8?
        let valueWei: String?
        let calldataHex: String?
        let summary: String?
        let callerLabel: String?
        var id: String { proposalId }
    }

    @Environment(\.dismiss) private var dismiss
    @State private var tab: ToolTab = .allowances
    @State private var allowances: [WalletAllowanceEntry] = []
    @State private var agentProposals: [AgentWalletProposal] = []
    @State private var proposalSeq = 0
    @State private var scanning = false
    @State private var scannedOnce = false
    @State private var scanSeq = 0
    @State private var customToken = ""
    @State private var customSpender = ""
    @State private var busyActionId: String?
    @State private var reviewItem: ReviewSheetItem?
    @State private var outcome: OutcomeBanner?
    @State private var errorMessage: String?

    // Safe Vault & Secure Enclave P-256 Passkey state
    @State private var safeAddress = ""
    @State private var safeState: SafeStateResponse?
    @State private var safeUseMode = false
    @State private var safePasskeySignerAddress = ""
    @State private var passkeyStatus = ShieldedSecureEnclaveWrapper.safePasskeyStatus()

    // Local DeFi state
    @State private var defiKind: DefiKind = .stakeEth
    @State private var defiState: DefiReadStateResponse?
    @State private var defiAmountRaw = ""
    @State private var defiVaultOrTarget = ""
    @State private var defiTokenA = ""
    @State private var defiTokenB = ""
    @State private var defiMinOutRaw = ""
    @State private var defiParts = "7"
    @State private var defiFreqSecs = "86400"
    @State private var defiEnsName = ""
    @State private var defiAction = "lido_stake"

    private var canRunNetworkChecks: Bool {
        wallet.hasOpenedSession && wallet.canRunTorAllowanceRPC
    }

    private var defiBlockedReason: String? {
        if defiKind == .stakeEth && wallet.network.chainId != 1 && wallet.network.chainId != 31_337 {
            return "Lido and Rocket Pool staking is only available on Ethereum Mainnet (Chain 1) or Local Test Chain (31337)."
        }
        if defiKind == .cowOrders && (!safeUseMode || safeAddress.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) {
            return "CoW standing orders require Gnosis Safe Vault mode (ERC-1271). Enable Safe Vault mode and enter your Safe address first."
        }
        return nil
    }

    private var unavailableReason: (title: String, message: String)? {
        if !wallet.hasOpenedSession {
            return ("Wallet not opened", "Open your Private Funds wallet first to inspect allowances, Safe vaults, or live DeFi state over Tor.")
        }
        if !wallet.online {
            return ("Offline mode", "Local only pauses network reads and broadcasts. Switch to Anon Cloud or Private Cloud with Tor to continue.")
        }
        if wallet.isTransportOffline || !wallet.canRunTorAllowanceRPC {
            return ("Tor required", "Live reads, simulation, and broadcasts require Tor routing (except on local test chain).")
        }
        return nil
    }

    var body: some View {
        ActionSheetChrome(
            title: "Signer, Safe & Local DeFi",
            subtitle: "Clear-signed revokes, Safe v1.4.1 execution, and local DeFi over Tor.",
            symbol: "hand.raised.shield.fill",
            width: 640,
            minWidth: 300,
            height: 600,
            onDismissRequest: { dismiss() }
        ) {
            AdaptiveSegmentedPicker(title: "Section", selection: $tab) {
                ForEach(ToolTab.allCases) { item in
                    Text(item.rawValue).tag(item)
                }
            }
            .frame(maxWidth: 280)
        } content: {
            Form {
                if let unavailable = unavailableReason {
                    Section {
                        InlineNoticeBanner(unavailable.message, title: unavailable.title, tone: .off)
                    }
                }

                if let outcome {
                    Section {
                        outcomeBannerView(outcome)
                    }
                }

                switch tab {
                case .allowances:
                    allowancesSections
                case .safeVault:
                    safeVaultSections
                case .defi:
                    defiSections
                }

                if let errorMessage {
                    Section {
                        ShieldedWalletProblemText(message: errorMessage)
                    }
                }
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
        } footer: {
            Text(
                WalletClearSignGuard.isMainnetChain(wallet.network.chainId)
                    ? "Mainnet (Chain \(wallet.network.chainId)): opt-in required per tx"
                    : "Test network (Chain \(wallet.network.chainId)): broadcast enabled"
            )
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
            .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
            Spacer(minLength: 8)
            Button("Done") { dismiss() }
                .keyboardShortcut(.defaultAction)
                .fixedSize()
        }
        .textSelection(.enabled)
        .onChange(of: wallet.network) { _, _ in
            allowances = []
            scannedOnce = false
            safeState = nil
            defiState = nil
            reviewItem = nil
            outcome = nil
            errorMessage = nil
        }
        .onChange(of: defiKind) { _, next in
            defiState = nil
            switch next {
            case .morpho: defiAction = "earn_deposit"
            case .stakeEth: defiAction = "lido_stake"
            case .cowOrders: defiAction = "create_twap"
            case .ens: defiAction = "set_primary_name"
            }
        }
        .sheet(item: $reviewItem) { item in
            reviewSheet(for: item)
        }
        .task {
            await loadAgentProposals()
        }
    }

    @ViewBuilder
    private func outcomeBannerView(_ banner: OutcomeBanner) -> some View {
        let tone: Tone = switch banner.kind {
        case .confirmed: .ready
        case .submitted, .preview: .attention
        case .reverted: .blocked
        }
        VStack(alignment: .leading, spacing: 6) {
            InlineNoticeBanner(banner.detail, title: banner.title, tone: tone)
            if let txHash = banner.txHash {
                HStack(spacing: 6) {
                    Text(txHash)
                        .font(.caption.monospaced())
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .help(txHash)
                    ShieldedCopyButton(text: txHash, sensitive: false, label: "Copy Tx Hash")
                        .fixedSize()
                }
            }
        }
    }

    @ViewBuilder
    private var allowancesSections: some View {
        if !agentProposals.isEmpty {
            Section("Pending Agent Proposals") {
                ForEach(agentProposals) { prop in
                    AdaptiveSplitRow(alignment: .center, verticalSpacing: 6, minSpacer: 8) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(prop.summary ?? "\(prop.kind) on Chain \(prop.chainId)")
                                .font(.callout.weight(.medium))
                                .fixedSize(horizontal: false, vertical: true)
                            Text("\(prop.callerLabel ?? "Connected Agent") · \(prop.targetAddress)")
                                .font(.caption.monospaced())
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                                .truncationMode(.middle)
                        }
                    } trailing: {
                        HStack(spacing: 6) {
                            Button("Dismiss") {
                                Task { await dismissAgentProposal(prop.proposalId) }
                            }
                            .controlSize(.small)
                            .disabled(busyActionId != nil)
                            Button(busyActionId == prop.proposalId ? "Preparing…" : "Review…") {
                                Task { await reviewAgentProposal(prop) }
                            }
                            .controlSize(.small)
                            .buttonStyle(.cloakProminent)
                            .disabled(busyActionId != nil)
                        }
                    }
                }
            }
        }

        Section {
            ResponsiveActionRow(alignment: .center, minWidth: 160, idealWidth: 200, hSpacing: 10, vSpacing: 6) {
                Text("Check active ERC-20 spending approvals over Tor and broadcast exact zero-allowance revokes.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            } actions: {
                Button(scanning ? "Scanning…" : "Scan Allowances") {
                    Task { await scanAllowances() }
                }
                .controlSize(.small)
                .disabled(!canRunNetworkChecks || scanning)
                .fixedSize()
            }
            TextField("Custom ERC-20 token address (0x…)", text: $customToken)
                .font(.callout.monospaced())
            TextField("Custom spender address (0x…)", text: $customSpender)
                .font(.callout.monospaced())
            HStack {
                Text("Inspect any arbitrary token and spender pair over Tor.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Button(scanning ? "Scanning…" : "Scan Custom Pair") {
                    Task { await scanCustomAllowancePair() }
                }
                .controlSize(.small)
                .disabled(!canRunNetworkChecks || scanning || !hasCustomAllowanceInput)
                .fixedSize()
            }
        } header: {
            Text("Active Token Approvals")
        }

        Section {
            if allowances.isEmpty {
                Text(
                    scannedOnce
                        ? "No active token spending approvals found for your wallet."
                        : "Click Scan Allowances to inspect CoW, Permit2, Uniswap, and Morpho approvals over Tor."
                )
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            } else {
                ForEach(allowances) { entry in
                    AdaptiveSplitRow(alignment: .center, verticalSpacing: 6, minSpacer: 8) {
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(entry.spenderLabel)
                                    .font(.callout.weight(.medium))
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                    .help(entry.spender)
                                if entry.isUnlimited { ShieldedWalletPill(words: "Unlimited", color: .red, sep: true) }
                            }
                            Text(entry.allowanceFormatted)
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    } trailing: {
                        Button(busyActionId == entry.id ? "Preparing…" : "Revoke Access…") {
                            Task { await prepareRevoke(entry) }
                        }
                        .controlSize(.small)
                        .buttonStyle(.cloakProminent)
                        .disabled(!canRunNetworkChecks || busyActionId != nil)
                        .fixedSize()
                    }
                }
            }
        }
    }

    @ViewBuilder
    private var safeVaultSections: some View {
        Section("Gnosis Safe v1.4.1 Vault") {
            TextField("Safe address (0x…)", text: $safeAddress)
                .font(.callout.monospaced())
            ResponsiveActionRow(alignment: .center, minWidth: 160, idealWidth: 200, hSpacing: 10, vSpacing: 6) {
                Toggle("Route DeFi plans through this Safe (atomic MultiSendCallOnly)", isOn: $safeUseMode)
                    .toggleStyle(.checkbox)
                    .disabled(safeAddress.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            } actions: {
                Button(busyActionId == "safe-state" ? "Loading…" : "Inspect Safe") {
                    Task { await loadSafeState() }
                }
                .controlSize(.small)
                .disabled(!canRunNetworkChecks || safeAddress.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || busyActionId != nil)
                .fixedSize()
            }

            if let safeState {
                LabeledContent("On-chain nonce") { Text("\(safeState.nonce)").monospacedDigit() }
                LabeledContent("Threshold") { Text("\(safeState.threshold) of \(safeState.owners.count)").monospacedDigit() }
                ForEach(Array(safeState.owners.enumerated()), id: \.offset) { idx, owner in
                    LabeledContent("Owner \(idx + 1)") {
                        Text(owner).font(.caption.monospaced()).lineLimit(1).truncationMode(.middle)
                    }
                }
            }
        }

        Section("Hardware Passkey Signer (P-256 · EIP-1271)") {
            ResponsiveActionRow(alignment: .center, minWidth: 160, idealWidth: 200, hSpacing: 10, vSpacing: 6) {
                Text(passkeyStatus.detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            } actions: {
                Button(passkeyStatus.keyEnrolled ? "Refresh Passkey" : "Enroll Passkey") {
                    enrollOrRefreshPasskey()
                }
                .controlSize(.small)
                .disabled(!passkeyStatus.available)
                .fixedSize()
            }
            if let qx = passkeyStatus.qxHex, let qy = passkeyStatus.qyHex {
                LabeledContent("P-256 qx") {
                    HStack(spacing: 6) {
                        Text(qx).font(.caption2.monospaced()).lineLimit(1).truncationMode(.middle)
                        ShieldedCopyButton(text: qx, sensitive: false, label: "Copy").fixedSize()
                    }
                }
                LabeledContent("P-256 qy") {
                    HStack(spacing: 6) {
                        Text(qy).font(.caption2.monospaced()).lineLimit(1).truncationMode(.middle)
                        ShieldedCopyButton(text: qy, sensitive: false, label: "Copy").fixedSize()
                    }
                }
            }
            TextField("Deployed SafeWebAuthnSigner owner (optional 0x…)", text: $safePasskeySignerAddress)
                .font(.callout.monospaced())
            Text("Factory v0.2.1: \(ShieldedSecureEnclaveWrapper.safeWebAuthnSignerFactoryV021)")
                .font(.caption2.monospaced())
                .foregroundStyle(.secondary)
        }

        Section("Safe Guardrails & Modules") {
            Text(
                "Safe batches strictly use MultiSendCallOnly (zero inner delegatecall), exact-amount approvals, per-spender Zodiac Roles daily cap accounting, and a 7-day recovery cancel window."
            )
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)

            ForEach(WalletDeFiModuleDescriptor.catalog) { module in
                LabeledContent(module.title) {
                    Text(module.statusLabel)
                        .font(.caption)
                        .foregroundStyle(module.isActive ? .green : .secondary)
                }
                .help(module.summary)
            }
        }
    }

    @ViewBuilder
    private var defiSections: some View {
        Section("Local DeFi Module") {
            AdaptiveSegmentedPicker(title: "Module", selection: $defiKind, labelsHidden: false) {
                ForEach(DefiKind.allCases) { kind in
                    Text(kind.rawValue).tag(kind)
                }
            }

            switch defiKind {
            case .morpho:
                Picker("Action", selection: $defiAction) {
                    Text("Vault Deposit (Earn)").tag("earn_deposit")
                    Text("Vault Withdraw").tag("earn_withdraw")
                }
                TextField("MetaMorpho Vault address (0x…)", text: $defiVaultOrTarget).font(.callout.monospaced())
                TextField("Asset token address for Safe batch (optional 0x…)", text: $defiTokenA).font(.callout.monospaced())
                TextField("Exact amount (raw token units)", text: $defiAmountRaw).font(.callout.monospaced())
            case .stakeEth:
                Picker("Provider", selection: $defiAction) {
                    Text("Lido Stake ETH → stETH").tag("lido_stake")
                    Text("Lido Wrap stETH → wstETH").tag("lido_wrap")
                    Text("Lido Unwrap wstETH → stETH").tag("lido_unwrap")
                    Text("Rocket Pool Stake ETH → rETH").tag("rocketpool_stake")
                }
                TextField("Exact amount (wei)", text: $defiAmountRaw).font(.callout.monospaced())
            case .cowOrders:
                Picker("Order Action", selection: $defiAction) {
                    Text("Create TWAP / Daily DCA").tag("create_twap")
                    Text("Cancel Standing Order").tag("cancel_order")
                }
                if defiAction == "create_twap" {
                    TextField("Sell token (0x…)", text: $defiTokenA).font(.callout.monospaced())
                    TextField("Buy token (0x…)", text: $defiTokenB).font(.callout.monospaced())
                    TextField("Sell amount per part (raw units)", text: $defiAmountRaw).font(.callout.monospaced())
                    TextField("Minimum buy per part (raw units)", text: $defiMinOutRaw).font(.callout.monospaced())
                    HStack {
                        TextField("Parts (1–365)", text: $defiParts).font(.callout.monospaced())
                        TextField("Interval (sec)", text: $defiFreqSecs).font(.callout.monospaced())
                    }
                } else {
                    TextField("Order hash (0x… 32 bytes)", text: $defiVaultOrTarget).font(.callout.monospaced())
                }
            case .ens:
                Picker("ENS Action", selection: $defiAction) {
                    Text("Set Primary Reverse Name").tag("set_primary_name")
                    Text("Set Forward Address").tag("set_addr")
                    Text("Set Text Record").tag("set_text")
                }
                TextField("ENS name (e.g. alice.eth)", text: $defiEnsName)
                if defiAction != "set_primary_name" {
                    TextField("Resolver contract (0x…)", text: $defiVaultOrTarget).font(.callout.monospaced())
                }
                if defiAction == "set_addr" {
                    TextField("Target Ethereum address (0x…)", text: $defiTokenA).font(.callout.monospaced())
                } else if defiAction == "set_text" {
                    TextField("Record key (e.g. url)", text: $defiTokenA)
                    TextField("Record value", text: $defiTokenB)
                }
            }

            if let blocked = defiBlockedReason {
                InlineNoticeBanner(blocked, title: "Module unavailable on current setup", tone: .attention)
            }

            AdaptiveSplitRow(alignment: .center, verticalSpacing: 6, minSpacer: 8) {
                Button(busyActionId == "defi-read" ? "Checking…" : "Check Live State") {
                    Task { await readDefiState() }
                }
                .controlSize(.small)
                .disabled(!canRunNetworkChecks || busyActionId != nil)
                .fixedSize()
            } trailing: {
                Button(busyActionId == "defi-build" ? "Building…" : "Review Clear-Sign Plan…") {
                    Task { await buildDefiPlan() }
                }
                .controlSize(.small)
                .buttonStyle(.cloakProminent)
                .disabled(busyActionId != nil || defiBlockedReason != nil)
                .fixedSize()
            }
        }

        if let defiState {
            Section(defiState.summary) {
                ForEach(defiState.fields) { field in
                    LabeledContent(field.label) {
                        Text(field.value)
                            .font(.caption.monospaced())
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .help(field.value)
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func reviewSheet(for item: ReviewSheetItem) -> some View {
        switch item.mode {
        case .allowanceRevoke(let payload):
            WalletClearSignSheet(
                tx: payload.tx,
                preview: payload.preview,
                isOffline: wallet.isTransportOffline,
                isPreviewOnly: false,
                onScanUSBDevices: { await scanUSBHardwareDevices() }
            ) { signer, usbDevice, allowMainnet, riskAck in
                try await handleEip1559Confirm(
                    tx: payload.tx,
                    preview: payload.preview,
                    isRevoke: true,
                    signer: signer,
                    usbDevice: usbDevice,
                    allowMainnet: allowMainnet,
                    riskAck: riskAck,
                    proposalId: item.proposalId
                )
            }
        case .defiEoa(let tx, let preview):
            WalletClearSignSheet(
                tx: tx,
                preview: preview,
                isOffline: wallet.isTransportOffline,
                isPreviewOnly: false,
                onScanUSBDevices: { await scanUSBHardwareDevices() }
            ) { signer, usbDevice, allowMainnet, riskAck in
                try await handleEip1559Confirm(
                    tx: tx,
                    preview: preview,
                    isRevoke: false,
                    signer: signer,
                    usbDevice: usbDevice,
                    allowMainnet: allowMainnet,
                    riskAck: riskAck,
                    proposalId: item.proposalId
                )
            }
        case .safeExec(let safeTx, let safePreview):
            let displayTx = ClearSignUnsignedTx(
                chainId: safeTx.chainId,
                nonce: safeTx.nonce,
                to: safeTx.to,
                valueWei: safeTx.valueWei,
                dataHex: safeTx.dataHex
            )
            let previewAdapter = safePreview.asClearSignPreview(displayTx: displayTx)
            let hasPasskeyAddr = !safePasskeySignerAddress
                .trimmingCharacters(in: .whitespacesAndNewlines)
                .isEmpty
            WalletClearSignSheet(
                tx: displayTx,
                preview: previewAdapter,
                isOffline: wallet.isTransportOffline,
                isPreviewOnly: false,
                initialSigner: hasPasskeyAddr ? .safeSecureEnclave : .eoaTouchID,
                onScanUSBDevices: { await scanUSBHardwareDevices() }
            ) { signer, usbDevice, allowMainnet, riskAck in
                try await handleSafeConfirm(
                    safeTx: safeTx,
                    safePreview: safePreview,
                    signer: signer,
                    usbDevice: usbDevice,
                    allowMainnet: allowMainnet,
                    riskAck: riskAck,
                    proposalId: item.proposalId
                )
            }
        }
    }

    private func handleEip1559Confirm(
        tx: ClearSignUnsignedTx,
        preview: ClearSignPreviewResponse,
        isRevoke: Bool,
        signer: WalletSignerMethod,
        usbDevice: HardwareDeviceInfo?,
        allowMainnet: Bool,
        riskAck: Bool,
        proposalId: String? = nil
    ) async throws {
        switch signer {
        case .eoaTouchID:
            let req = Eip1559SignAndBroadcastRequest(
                tx: tx,
                binding: preview.binding,
                allowMainnet: allowMainnet,
                riskAcknowledged: riskAck,
                securityProfile: wallet.securityProfile.rawValue
            )
            let resp = isRevoke
                ? try await wallet.broadcastAllowanceRevoke(req)
                : try await wallet.signAndBroadcastEip1559(req)
            setOutcome(status: resp.status, summary: resp.actionSummary, txHash: resp.txHash, viaTor: resp.routedViaTor)
            if let proposalId {
                await markAgentProposal(proposalId, status: "executed")
            }
            if isRevoke && resp.status == "confirmed" {
                await scanAllowances()
            }
        case .usbHardware:
            guard let device = usbDevice, device.versionAllowed else {
                throw WalletToolError.noAllowedHardwareDevice
            }
            guard let hwAddress = device.deviceAddress, !hwAddress.isEmpty else {
                throw WalletToolError.missingHardwareAddress
            }
            let hwResp = try await wallet.hardwareSignTx(
                HardwareSignTxRequest(
                    vendor: device.vendor,
                    model: device.model,
                    transport: device.transport,
                    firmwareVersion: device.firmwareVersion,
                    appVersion: device.appVersion,
                    accountIndex: 0,
                    deviceAddress: hwAddress,
                    binding: preview.binding,
                    tx: tx,
                    deviceId: device.deviceId,
                    executeOverUsb: true
                )
            )
            if hwResp.signatureVerified,
               let sigHex = hwResp.signatureHex,
               let verifiedSigner = hwResp.verifiedSigner
            {
                let req = Eip1559SignAndBroadcastRequest(
                    tx: tx,
                    binding: preview.binding,
                    allowMainnet: allowMainnet,
                    riskAcknowledged: riskAck,
                    hardwareSignatureHex: sigHex,
                    hardwareSignerAddress: verifiedSigner,
                    securityProfile: wallet.securityProfile.rawValue
                )
                let resp = isRevoke
                    ? try await wallet.broadcastAllowanceRevoke(req)
                    : try await wallet.signAndBroadcastEip1559(req)
                setOutcome(status: resp.status, summary: resp.actionSummary, txHash: resp.txHash, viaTor: resp.routedViaTor)
                if let proposalId {
                    await markAgentProposal(proposalId, status: "executed")
                }
                if isRevoke && resp.status == "confirmed" {
                    await scanAllowances()
                }
            } else {
                let detail = "Prepared \(hwResp.hidPacketsHex.count) USB HID packet(s) for \(device.displayName). "
                    + ShieldedHardwareDisclosure.txSigningNotice
                outcome = OutcomeBanner(
                    kind: .preview,
                    title: "USB HID packets prepared (not broadcast)",
                    detail: detail,
                    txHash: nil
                )
            }
        case .safeSecureEnclave:
            throw WalletToolError.useSafeTab
        }
    }

    private func handleSafeConfirm(
        safeTx: SafeTxInputModel,
        safePreview: SafeTxPreviewResponse,
        signer: WalletSignerMethod,
        usbDevice: HardwareDeviceInfo?,
        allowMainnet: Bool,
        riskAck: Bool,
        proposalId: String? = nil
    ) async throws {
        let signatures: [SafeSignatureInputModel]
        switch signer {
        case .eoaTouchID:
            signatures = [.localWallet]
        case .usbHardware:
            guard let device = usbDevice, device.versionAllowed else {
                throw WalletToolError.noAllowedHardwareDevice
            }
            guard let hwAddress = device.deviceAddress, !hwAddress.isEmpty else {
                throw WalletToolError.missingHardwareAddress
            }
            let hwResp = try await wallet.hardwareSignTx(
                HardwareSignTxRequest(
                    vendor: device.vendor,
                    model: device.model,
                    transport: device.transport,
                    firmwareVersion: device.firmwareVersion,
                    appVersion: device.appVersion,
                    accountIndex: 0,
                    deviceAddress: hwAddress,
                    binding: safePreview.binding,
                    safeTx: safeTx,
                    deviceId: device.deviceId,
                    executeOverUsb: true
                )
            )
            if hwResp.signatureVerified,
               let sigHex = hwResp.signatureHex,
               let verifiedSigner = hwResp.verifiedSigner
            {
                signatures = [.eoa(signer: verifiedSigner, signatureHex: sigHex)]
            } else {
                let detail = "Prepared \(hwResp.hidPacketsHex.count) EIP-712 USB HID packet(s) for Safe hash "
                    + "\(safePreview.safeTxHashHex.prefix(14))…. \(ShieldedHardwareDisclosure.txSigningNotice)"
                outcome = OutcomeBanner(
                    kind: .preview,
                    title: "Safe EIP-712 USB HID packets prepared (not broadcast)",
                    detail: detail,
                    txHash: nil
                )
                return
            }
        case .safeSecureEnclave:
            let passkeySigner = safePasskeySignerAddress.trimmingCharacters(in: .whitespacesAndNewlines)
            guard EthereumAddressValidator.isValidAddress(passkeySigner) else {
                throw WalletToolError.missingPasskeySignerAddress
            }
            let assertion = try ShieldedSecureEnclaveWrapper.signSafeTxHashWithPasskey(
                safeTxHashHex: safePreview.safeTxHashHex
            )
            passkeyStatus = ShieldedSecureEnclaveWrapper.safePasskeyStatus()
            signatures = [.contractEip1271(signer: passkeySigner, signatureDataHex: assertion.signatureDataHex)]
        }
        let resp = try await wallet.executeSafeTx(
            SafeTxExecuteRequest(
                safeTx: safeTx,
                binding: safePreview.binding,
                signatures: signatures,
                allowMainnet: allowMainnet,
                riskAcknowledged: riskAck,
                securityProfile: wallet.securityProfile.rawValue
            )
        )
        setOutcome(status: resp.status, summary: resp.actionSummary, txHash: resp.txHash, viaTor: resp.routedViaTor)
        if let proposalId {
            await markAgentProposal(proposalId, status: "executed")
        }
    }

    private func setOutcome(status: String, summary: String, txHash: String, viaTor: Bool) {
        let route = viaTor ? "via Tor" : "on local test chain"
        switch status {
        case "confirmed":
            outcome = OutcomeBanner(kind: .confirmed, title: "Confirmed on-chain", detail: "\(summary) (\(route)).", txHash: txHash)
        case "reverted":
            outcome = OutcomeBanner(kind: .reverted, title: "Transaction reverted on-chain", detail: "\(summary) reverted during execution (\(route)).", txHash: txHash)
        default:
            outcome = OutcomeBanner(kind: .submitted, title: "Broadcast submitted (confirmation pending)", detail: "\(summary) was sent (\(route)). Check your tx hash or sync shortly.", txHash: txHash)
        }
    }

    private enum WalletToolError: LocalizedError {
        case noAllowedHardwareDevice
        case missingHardwareAddress
        case missingPasskeySignerAddress
        case useSafeTab

        var errorDescription: String? {
            switch self {
            case .noAllowedHardwareDevice:
                "Connect an allowed USB Ledger or Trezor device first."
            case .missingHardwareAddress:
                "Unlock your USB device and open the Ethereum app so Cloak can verify its hardware signer address."
            case .missingPasskeySignerAddress:
                "Enter a valid SafeWebAuthnSigner contract address (0x…) in Safe Vault, or choose Touch ID (This Mac) for EOA Safe signing."
            case .useSafeTab:
                "Enable Safe Vault mode in the Safe Vault tab to build and execute a Safe transaction."
            }
        }
    }

    private var hasCustomAllowanceInput: Bool {
        !customToken.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !customSpender.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private func scanUSBHardwareDevices() async -> [HardwareDeviceInfo] {
        (try? await wallet.queryHardwareDevices(accountIndex: 0).devices) ?? []
    }

    private func enrollOrRefreshPasskey() {
        errorMessage = nil
        do {
            passkeyStatus = try ShieldedSecureEnclaveWrapper.ensureSafePasskey()
        } catch {
            errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
            passkeyStatus = ShieldedSecureEnclaveWrapper.safePasskeyStatus()
        }
    }

    private func scanAllowances(targets: [WalletAllowanceTargetSpec] = []) async {
        scanSeq += 1
        let seq = scanSeq
        scanning = true
        errorMessage = nil
        defer {
            if scanSeq == seq {
                scanning = false
                scannedOnce = true
            }
        }
        do {
            let found = try await wallet.scanAllowances(targets: targets).allowances
            guard scanSeq == seq else { return }
            allowances = found
        } catch {
            guard scanSeq == seq else { return }
            errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
        }
    }

    private func scanCustomAllowancePair() async {
        let token = customToken.trimmingCharacters(in: .whitespacesAndNewlines)
        let spender = customSpender.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !token.isEmpty, !spender.isEmpty else { return }
        let target = WalletAllowanceTargetSpec(token: token, spender: spender, spenderLabel: "Custom Spender")
        await scanAllowances(targets: [target])
    }

    private func loadAgentProposals() async {
        struct ListReq: Encodable, Sendable {
            let dataDir: String
        }
        struct ListRes: Decodable, Sendable {
            let proposals: [AgentWalletProposal]
        }
        proposalSeq += 1
        let seq = proposalSeq
        let req = ListReq(dataDir: Launch.layout.support.path)
        let res: ListRes? = try? await CloakFFI.invokeDetached("app_platform.wallet_proposals_list", params: req)
        guard proposalSeq == seq else { return }
        agentProposals = res?.proposals ?? []
    }

    private func markAgentProposal(_ proposalId: String, status: String) async {
        struct UpdateReq: Encodable, Sendable {
            let dataDir: String
            let proposalId: String
            let status: String
        }
        struct UpdateRes: Decodable, Sendable {
            let updated: Bool
        }
        let req = UpdateReq(dataDir: Launch.layout.support.path, proposalId: proposalId, status: status)
        let _: UpdateRes? = try? await CloakFFI.invokeDetached("app_platform.wallet_proposal_update", params: req)
        await loadAgentProposals()
    }

    private func dismissAgentProposal(_ proposalId: String) async {
        busyActionId = proposalId
        defer { busyActionId = nil }
        await markAgentProposal(proposalId, status: "dismissed")
    }

    private func reviewAgentProposal(_ prop: AgentWalletProposal) async {
        guard prop.chainId == wallet.network.chainId else {
            errorMessage = "Switch your wallet network to Chain \(prop.chainId) before reviewing this proposal."
            return
        }
        busyActionId = prop.proposalId
        errorMessage = nil
        defer { busyActionId = nil }
        do {
            if prop.kind == "erc20_revoke", let spender = prop.spenderAddress {
                let built = try await wallet.buildAllowanceRevoke(
                    token: prop.targetAddress,
                    spender: spender,
                    simulate: canRunNetworkChecks,
                    populateLiveParams: canRunNetworkChecks
                )
                reviewItem = ReviewSheetItem(mode: .allowanceRevoke(built), proposalId: prop.proposalId)
            } else if prop.kind == "safe_exec", let safeAddr = prop.safeAddress {
                let stx = SafeTxInputModel(
                    chainId: prop.chainId,
                    safeAddress: safeAddr,
                    to: prop.targetAddress,
                    valueWei: prop.valueWei ?? "0",
                    dataHex: prop.calldataHex ?? "0x",
                    operation: prop.safeOperation ?? 0,
                    nonce: prop.safeNonce ?? 0
                )
                let preview = try await wallet.previewSafeTx(SafeTxPreviewRequest(safeTx: stx))
                reviewItem = ReviewSheetItem(mode: .safeExec(stx, preview), proposalId: prop.proposalId)
            } else {
                let tx = ClearSignUnsignedTx(
                    chainId: prop.chainId,
                    nonce: 0,
                    to: prop.targetAddress,
                    valueWei: prop.valueWei ?? "0",
                    dataHex: prop.calldataHex ?? "0x",
                    from: wallet.openedPublicAddress
                )
                let preview = try await wallet.previewClearSign(
                    ClearSignPreviewRequest(
                        tx: tx,
                        simulate: canRunNetworkChecks,
                        securityProfile: wallet.securityProfile.rawValue
                    )
                )
                reviewItem = ReviewSheetItem(mode: .defiEoa(tx, preview), proposalId: prop.proposalId)
            }
        } catch {
            errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
        }
    }

    private func prepareRevoke(_ entry: WalletAllowanceEntry) async {
        busyActionId = entry.id
        errorMessage = nil
        defer { busyActionId = nil }
        do {
            let built = try await wallet.buildAllowanceRevoke(
                token: entry.token,
                spender: entry.spender,
                simulate: wallet.canRunTorAllowanceRPC,
                populateLiveParams: wallet.canRunTorAllowanceRPC
            )
            reviewItem = ReviewSheetItem(mode: .allowanceRevoke(built))
        } catch {
            errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
        }
    }

    private func loadSafeState() async {
        busyActionId = "safe-state"
        errorMessage = nil
        defer { busyActionId = nil }
        do {
            safeState = try await wallet.fetchSafeState(safeAddress: safeAddress.trimmingCharacters(in: .whitespacesAndNewlines))
        } catch {
            errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
        }
    }

    private func readDefiState() async {
        busyActionId = "defi-read"
        errorMessage = nil
        defer { busyActionId = nil }
        do {
            let trimmedTarget = defiVaultOrTarget.trimmingCharacters(in: .whitespacesAndNewlines)
            let trimmedEns = defiEnsName.trimmingCharacters(in: .whitespacesAndNewlines)
            defiState = try await wallet.readDefiState(
                DefiReadStateRequest(
                    module: defiKind.moduleKey,
                    owner: safeUseMode && !safeAddress.isEmpty ? safeAddress : wallet.openedPublicAddress,
                    vaultAddress: defiKind == .morpho && trimmedTarget.count == 42 ? trimmedTarget : nil,
                    morphoMarketIdHex: defiKind == .morpho && trimmedTarget.count == 66 ? trimmedTarget : nil,
                    ensName: defiKind == .ens && !trimmedEns.isEmpty ? trimmedEns : nil,
                    securityProfile: wallet.securityProfile.rawValue
                )
            )
        } catch {
            errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
        }
    }

    private func buildDefiPlan() async {
        busyActionId = "defi-build"
        errorMessage = nil
        defer { busyActionId = nil }
        do {
            let cleanSafe = safeUseMode ? safeAddress.trimmingCharacters(in: .whitespacesAndNewlines) : ""
            let cleanTarget = defiVaultOrTarget.trimmingCharacters(in: .whitespacesAndNewlines)
            let cleanA = defiTokenA.trimmingCharacters(in: .whitespacesAndNewlines)
            let cleanB = defiTokenB.trimmingCharacters(in: .whitespacesAndNewlines)
            let plan = try await wallet.buildDefiPlan(
                DefiBuildPlanRequest(
                    module: defiKind.moduleKey,
                    action: defiAction,
                    chainId: wallet.network.chainId,
                    from: wallet.openedPublicAddress,
                    safeAddress: cleanSafe.isEmpty ? nil : cleanSafe,
                    safeNonce: safeState?.nonce ?? 0,
                    resetApprovalAfter: true,
                    vaultAddress: defiKind == .morpho && !cleanTarget.isEmpty ? cleanTarget : nil,
                    assetToken: defiKind == .morpho && !cleanA.isEmpty ? cleanA : nil,
                    amountRaw: defiKind != .cowOrders && defiKind != .ens ? defiAmountRaw.trimmingCharacters(in: .whitespacesAndNewlines) : nil,
                    sellToken: defiKind == .cowOrders && !cleanA.isEmpty ? cleanA : nil,
                    buyToken: defiKind == .cowOrders && !cleanB.isEmpty ? cleanB : nil,
                    partSellAmountRaw: defiKind == .cowOrders ? defiAmountRaw.trimmingCharacters(in: .whitespacesAndNewlines) : nil,
                    minPartLimitRaw: defiKind == .cowOrders ? defiMinOutRaw.trimmingCharacters(in: .whitespacesAndNewlines) : nil,
                    numParts: defiKind == .cowOrders ? UInt64(defiParts.trimmingCharacters(in: .whitespacesAndNewlines)) : nil,
                    frequencySeconds: defiKind == .cowOrders ? UInt64(defiFreqSecs.trimmingCharacters(in: .whitespacesAndNewlines)) : nil,
                    orderHashHex: defiKind == .cowOrders && defiAction == "cancel_order" ? cleanTarget : nil,
                    ensName: defiKind == .ens ? defiEnsName.trimmingCharacters(in: .whitespacesAndNewlines) : nil,
                    ensResolver: defiKind == .ens && !cleanTarget.isEmpty ? cleanTarget : nil,
                    ensTargetAddress: defiKind == .ens && defiAction == "set_addr" ? cleanA : nil,
                    ensTextKey: defiKind == .ens && defiAction == "set_text" ? cleanA : nil,
                    ensTextValue: defiKind == .ens && defiAction == "set_text" ? cleanB : nil,
                    simulate: canRunNetworkChecks && cleanSafe.isEmpty,
                    populateLiveParams: canRunNetworkChecks && cleanSafe.isEmpty,
                    securityProfile: wallet.securityProfile.rawValue
                )
            )
            if let tx = plan.tx, let preview = plan.clearSignPreview {
                reviewItem = ReviewSheetItem(mode: .defiEoa(tx, preview))
            } else if let stx = plan.safeTx, let sp = plan.safePreview {
                reviewItem = ReviewSheetItem(mode: .safeExec(stx, sp))
            }
        } catch {
            errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
        }
    }
}
