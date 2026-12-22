import CloakChat
import SwiftUI

/// Human-first Clear-Signing review sheet with Ambire post-review mutation guard,
/// explicit mainnet broadcast opt-in, danger escalation, pre-sign simulation summary,
/// and Touch ID / Safe / USB Hardware signer options.
struct WalletClearSignSheet: View {
    let tx: ClearSignUnsignedTx
    let preview: ClearSignPreviewResponse
    let isOffline: Bool
    var isPreviewOnly: Bool = false
    var initialSigner: WalletSignerMethod = .eoaTouchID
    var onScanUSBDevices: (() async -> [HardwareDeviceInfo])? = nil
    var onConfirm: (WalletSignerMethod, HardwareDeviceInfo?, Bool, Bool) async throws -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var signer: WalletSignerMethod
    @State private var allowMainnet = false
    @State private var riskAcknowledged = false
    @State private var showDetails = false
    @State private var showAllRisks = false
    @State private var usbDevices: [HardwareDeviceInfo] = []
    @State private var scanningUSB = false
    @State private var usbScanSeq = 0
    @State private var working = false
    @State private var errorMessage: String?

    init(
        tx: ClearSignUnsignedTx,
        preview: ClearSignPreviewResponse,
        isOffline: Bool,
        isPreviewOnly: Bool = false,
        initialSigner: WalletSignerMethod = .eoaTouchID,
        onScanUSBDevices: (() async -> [HardwareDeviceInfo])? = nil,
        onConfirm: @escaping (WalletSignerMethod, HardwareDeviceInfo?, Bool, Bool) async throws -> Void
    ) {
        self.tx = tx
        self.preview = preview
        self.isOffline = isOffline
        self.isPreviewOnly = isPreviewOnly
        self.initialSigner = initialSigner
        self.onScanUSBDevices = onScanUSBDevices
        self.onConfirm = onConfirm
        _signer = State(initialValue: initialSigner)
    }

    private var isMutated: Bool {
        WalletClearSignGuard.isMutated(tx: tx, against: preview.binding)
    }

    private var needsRiskAck: Bool {
        preview.requiresExplicitRiskAck || preview.binding.requiresExplicitRiskAck == true
    }

    private var isMainnet: Bool {
        WalletClearSignGuard.isMainnetChain(tx.chainId)
    }

    private var allowedUSBDevice: HardwareDeviceInfo? {
        usbDevices.first(where: { $0.versionAllowed })
    }

    private var disabledReason: String? {
        if working {
            return "Waiting for confirmation…"
        }
        if let baseReason = WalletClearSignGuard.approveDisabledReason(
            preview: preview,
            tx: tx,
            isOffline: isOffline,
            riskAcknowledged: riskAcknowledged,
            allowMainnet: allowMainnet,
            isPreviewOnly: isPreviewOnly
        ) {
            return baseReason
        }
        if signer == .usbHardware {
            guard let dev = allowedUSBDevice else {
                return "Connect an allowed USB Ledger or Trezor device first."
            }
            if dev.deviceAddress?.isEmpty ?? true {
                return "Unlock your USB device and open the Ethereum app so Cloak can verify its hardware signer address."
            }
        }
        return nil
    }

    private var primaryButtonTitle: String {
        if signer == .usbHardware {
            return "Sign on USB Device"
        }
        if isPreviewOnly {
            return "Verify Preview"
        }
        return signer == .safeSecureEnclave ? "Execute Safe Tx" : "Sign & Broadcast"
    }

    private var destinationLabel: String {
        let action = preview.decoded.action
        let isApproval =
            action.localizedCaseInsensitiveContains("Approve")
            || action.localizedCaseInsensitiveContains("Revoke")
        return isApproval ? "Spender" : "Destination"
    }

    var body: some View {
        ActionSheetChrome(
            title: preview.decoded.action,
            subtitle: preview.decoded.protocol,
            symbol: preview.decoded.blindCalldataWarning
                ? "exclamationmark.triangle.fill"
                : "checkmark.shield.fill",
            symbolTint: isMutated || needsRiskAck ? .red : .accentColor,
            width: 520,
            minWidth: 300,
            height: 560,
            onDismissRequest: {
                if !working {
                    dismiss()
                }
            }
        ) {
            EmptyView()
        } content: {
            Form {
                if isMutated {
                    Section {
                        InlineNoticeBanner(
                            "The transaction details changed after this preview was generated. Close and start again before confirming.",
                            title: "Changed after review",
                            tone: .blocked
                        )
                    }
                }

                if isPreviewOnly {
                    Section {
                        InlineNoticeBanner(
                            "Verifies this clear-signed payload locally without broadcasting on-chain.",
                            title: "Local preview only",
                            tone: .attention
                        )
                    }
                } else if isMainnet {
                    Section("Mainnet broadcast safety") {
                        InlineNoticeBanner(
                            "Local test chain and Sepolia work by default. Broadcasting on mainnet (Chain \(tx.chainId)) spends real funds and requires explicit opt-in below.",
                            title: "Mainnet opt-in required",
                            tone: .attention
                        )
                        Toggle(
                            "Enable live mainnet broadcast on Chain \(tx.chainId)",
                            isOn: $allowMainnet
                        )
                        .toggleStyle(.checkbox)
                        .disabled(working || isMutated)
                    }
                }

                Section("What this will do") {
                    Text(preview.decoded.summary)
                        .font(.body.weight(.medium))
                        .fixedSize(horizontal: false, vertical: true)

                    if let amount = preview.decoded.amountFormatted {
                        LabeledContent("Amount") {
                            Text(amount)
                                .monospacedDigit()
                                .fontWeight(.semibold)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }

                    let destination = preview.decoded.spenderOrRecipient ?? preview.decoded.target
                    LabeledContent(destinationLabel) {
                        HStack(spacing: 6) {
                            VStack(alignment: .trailing, spacing: 2) {
                                if let ens = tx.ensName, !ens.isEmpty {
                                    Text(ens)
                                        .lineLimit(1)
                                        .truncationMode(.middle)
                                        .help(ens)
                                }
                                Text(destination)
                                    .font(.caption.monospaced())
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                    .help(destination)
                            }
                            ShieldedCopyButton(text: destination, sensitive: false, label: "Copy")
                                .fixedSize()
                        }
                    }

                    if let simulation = preview.simulation {
                        let succeeded = simulation.status == "ok"
                        let label =
                            succeeded
                            ? (simulation.routedViaTor
                                ? "Checked over Tor"
                                : "Simulated on local test chain")
                            : (simulation.revertReason ?? "Simulation reverted")
                        LabeledContent("Simulation") {
                            Label(
                                label,
                                systemImage: succeeded
                                    ? "checkmark.circle.fill"
                                    : "xmark.octagon.fill"
                            )
                            .font(.callout)
                            .foregroundStyle(succeeded ? .green : .red)
                            .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }

                if !preview.risks.isEmpty || needsRiskAck {
                    Section("Safety warnings") {
                        if preview.risks.isEmpty {
                            InlineNoticeBanner(
                                "This transaction requires explicit confirmation before signing or broadcasting.",
                                title: "Additional confirmation required",
                                tone: .attention
                            )
                        } else {
                            let shownRisks = showAllRisks ? preview.risks : Array(preview.risks.prefix(3))
                            ForEach(shownRisks) { flag in
                                InlineNoticeBanner(
                                    flag.detail,
                                    title: flag.title,
                                    tone: flag.severity >= .critical ? .blocked : .attention
                                )
                            }
                            if preview.risks.count > 3 {
                                Button(showAllRisks ? "Show fewer warnings" : "Show all \(preview.risks.count.formatted()) warnings") {
                                    showAllRisks.toggle()
                                }
                                .buttonStyle(.borderless)
                                .font(.caption)
                            }
                        }
                        if needsRiskAck {
                            Toggle(
                                "I understand this warning and still want to continue.",
                                isOn: $riskAcknowledged
                            )
                            .toggleStyle(.checkbox)
                            .disabled(working || isMutated)
                        }
                    }
                }

                Section {
                    DisclosureGroup("Signing method & technical details", isExpanded: $showDetails) {
                        Picker("Signer", selection: $signer) {
                            ForEach(WalletSignerMethod.allCases) { method in
                                Text(method.title).tag(method)
                            }
                        }
                        .disabled(working)

                        if signer == .usbHardware {
                            HStack {
                                Text(usbStatusSummary)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                Spacer()
                                Button(scanningUSB ? "Scanning…" : "Rescan USB") {
                                    Task { await rescanUSBDevices() }
                                }
                                .controlSize(.small)
                                .disabled(scanningUSB || working)
                            }
                            if let hwAddr = allowedUSBDevice?.deviceAddress, !hwAddr.isEmpty {
                                LabeledContent("Hardware signer") {
                                    HStack(spacing: 6) {
                                        Text(hwAddr)
                                            .font(.caption2.monospaced())
                                            .lineLimit(1)
                                            .truncationMode(.middle)
                                            .help(hwAddr)
                                        ShieldedCopyButton(text: hwAddr, sensitive: false, label: "Copy")
                                            .fixedSize()
                                    }
                                }
                            }
                            if let dev = usbDevices.first, let reason = dev.blockReason, !dev.versionAllowed {
                                Text(reason)
                                    .font(.caption)
                                    .foregroundStyle(.orange)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            Text(ShieldedHardwareDisclosure.txSigningNotice)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }

                        LabeledContent("Review lock") {
                            HStack(spacing: 6) {
                                Text(preview.binding.localClearSigningDigestHex)
                                    .font(.caption2.monospaced())
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                    .help(preview.binding.localClearSigningDigestHex)
                                ShieldedCopyButton(
                                    text: preview.binding.localClearSigningDigestHex,
                                    sensitive: false,
                                    label: "Copy"
                                )
                                .fixedSize()
                            }
                        }

                        LabeledContent("Network & selector") {
                            Text("Chain \(tx.chainId) · Nonce \(tx.nonce) · \(preview.decoded.selectorHex)")
                                .font(.caption.monospaced())
                                .monospacedDigit()
                        }

                        if let subcalls = preview.decoded.subcalls, !subcalls.isEmpty {
                            ForEach(Array(subcalls.enumerated()), id: \.offset) { index, call in
                                Text("\(index + 1). \(call.summary)")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    }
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
            if working {
                ProgressView().controlSize(.small)
            }
            Spacer()
            Button("Cancel") { dismiss() }
                .keyboardShortcut(.cancelAction)
                .disabled(working)
                .fixedSize()
            Button(primaryButtonTitle) {
                confirm()
            }
            .buttonStyle(.cloakProminent)
            .keyboardShortcut(.defaultAction)
            .disabled(disabledReason != nil)
            .fixedSize()
            .help(disabledReason ?? "Review and confirm this clear-signed transaction.")
        }
        .textSelection(.enabled)
        .onChange(of: signer) { _, next in
            if next == .usbHardware && usbDevices.isEmpty {
                Task { await rescanUSBDevices() }
            }
        }
    }

    private var usbStatusSummary: String {
        if scanningUSB {
            return "Scanning connected USB Ledger / Trezor devices…"
        }
        if let allowed = allowedUSBDevice {
            let appSuffix = allowed.appVersion.map { " · Eth \($0)" } ?? ""
            return "\(allowed.displayName) (fw \(allowed.firmwareVersion)\(appSuffix))"
        }
        if usbDevices.isEmpty {
            return "No USB Ledger or Trezor connected."
        }
        return usbDevices.count == 1
            ? "1 USB device detected (not yet ready)."
            : "\(usbDevices.count.formatted()) USB devices detected."
    }

    private func rescanUSBDevices() async {
        guard let onScanUSBDevices else {
            return
        }
        usbScanSeq += 1
        let seq = usbScanSeq
        scanningUSB = true
        defer {
            if usbScanSeq == seq {
                scanningUSB = false
            }
        }
        let found = await onScanUSBDevices()
        guard usbScanSeq == seq else {
            return
        }
        usbDevices = found
    }

    private func confirm() {
        guard disabledReason == nil else {
            return
        }
        working = true
        errorMessage = nil
        let selectedDevice = signer == .usbHardware ? allowedUSBDevice : nil
        Task {
            defer { working = false }
            do {
                try await onConfirm(signer, selectedDevice, allowMainnet, riskAcknowledged)
                dismiss()
            } catch {
                errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
            }
        }
    }
}
