import CloakChat
import Foundation
import SwiftUI

/// Native macOS setup sheet for USB-only Ledger & Trezor hardware-derived custody.
struct ShieldedWalletHardwareSheet: View {
    let wallet: ShieldedWallet
    @Environment(\.dismiss) private var dismiss

    @State private var policyResponse: HardwareDevicesResponse?
    @State private var usbDevices: [HardwareDeviceInfo] = []
    @State private var vendor = "ledger"
    @State private var model = "nano_x"
    @State private var firmwareVersion = ""
    @State private var appVersion = ""
    @State private var accountIndex: UInt32 = 0
    @State private var deviceAddress = ""
    @State private var signatureHex = ""
    @State private var disclosureAcknowledged = false
    @State private var isScanning = false
    @State private var scanSeq = 0
    @State private var lastScannedAt: Date?
    @State private var isDeriving = false
    @State private var errorMessage: String?
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    private let previewOnly: Bool
    init(
        wallet: ShieldedWallet,
        previewDevices: [HardwareDeviceInfo] = [],
        previewVendor: String = "ledger",
        previewModel: String = "nano_x",
        previewFirmware: String = "",
        previewApp: String = ""
    ) {
        self.wallet = wallet
        _usbDevices = State(initialValue: previewDevices)
        _vendor = State(initialValue: previewVendor)
        _model = State(initialValue: previewModel)
        _firmwareVersion = State(initialValue: previewFirmware)
        _appVersion = State(initialValue: previewApp)
        self.previewOnly = !previewDevices.isEmpty
    }
    #endif

    private var availableModels: [(id: String, title: String)] {
        vendor == "ledger"
            ? [("nano_x", "Ledger Nano X (USB only)"), ("nano_s_plus", "Ledger Nano S Plus"), ("stax", "Ledger Stax"), ("flex", "Ledger Flex"), ("nano_s", "Ledger Nano S (Blocked · EOL)")]
            : [("trezor_safe_5", "Trezor Safe 5"), ("trezor_safe_3", "Trezor Safe 3"), ("trezor_model_t", "Trezor Model T"), ("trezor_one", "Trezor Model One")]
    }
    private var policyDecision: ShieldedHardwarePolicy.Decision {
        ShieldedHardwarePolicy.evaluate(vendor: vendor, model: model, transport: "usb_hid", firmwareVersion: firmwareVersion, appVersion: vendor == "ledger" ? appVersion : nil)
    }
    private func isVerifiedUSBDevice(_ dev: HardwareDeviceInfo, vendor: String? = nil) -> Bool {
        dev.versionAllowed && dev.transport == "usb_hid" && dev.firmwareVersion != "unverified"
            && (vendor == nil || dev.vendor.caseInsensitiveCompare(vendor!) == .orderedSame)
    }
    private var matchedVerifiedDevice: HardwareDeviceInfo? {
        let fw = firmwareVersion.trimmingCharacters(in: .whitespacesAndNewlines), app = appVersion.trimmingCharacters(in: .whitespacesAndNewlines)
        return usbDevices.first {
            isVerifiedUSBDevice($0, vendor: vendor) && $0.model.caseInsensitiveCompare(model) == .orderedSame
                && $0.firmwareVersion == fw && (vendor != "ledger" || $0.appVersion == app)
        }
    }
    private var challengeText: String {
        policyResponse?.challengeMessage ?? ShieldedHardwareDisclosure.challengeMessage(accountIndex: accountIndex)
    }

    var body: some View {
        ActionSheetChrome(title: "USB Hardware-Derived Custody", symbol: "cable.connector", width: 560, minWidth: 340, height: 620, onDismissRequest: { if !isDeriving { dismiss() } }) {
            HStack(spacing: 6) {
                if isScanning { ProgressView().controlSize(.mini) }
                Button(isScanning ? "Scanning…" : "Rescan USB") { Task { await refreshDevices() } }.controlSize(.small).disabled(isScanning || isDeriving).fixedSize()
                    .tip(lastScannedAt.map { "Last scanned \($0.formatted(date: .omitted, time: .standard)). Click to rescan USB HID." } ?? "Scan directly connected USB Ledger or Trezor hardware wallets.")
            }
        } content: {
            Form {
                Section("Important Custody Disclosure") {
                    VStack(alignment: .leading, spacing: 8) {
                        TMFlowLayout(spacing: 6) {
                            ShieldedWalletPill(words: "USB Only", color: .green, flexible: true)
                            ShieldedWalletPill(words: "Bluetooth Blocked", color: .red, flexible: true, sep: true)
                            ShieldedWalletPill(words: ShieldedSecureEnclaveWrapper.isHardwareSecureEnclaveAvailable ? "Secure Enclave Wrap" : "Touch ID Keychain", color: .blue, flexible: true, sep: true)
                        }
                        Label("Hardware-Derived Software Custody (Not On-Device 0zk Signing)", systemImage: "exclamationmark.shield.fill")
                            .font(.callout.weight(.semibold)).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                        Text(ShieldedHardwareDisclosure.detailedNotice).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        Toggle(isOn: $disclosureAcknowledged) {
                            Text("I understand derived 0zk spending keys are stored encrypted on this Mac (not signed on-device).").fixedSize(horizontal: false, vertical: true)
                        }.toggleStyle(.checkbox).disabled(isDeriving)
                    }.padding(.vertical, 2)
                }

                Section("USB Device & Version Check") {
                    if !usbDevices.isEmpty {
                        ForEach(usbDevices) { dev in
                            HStack(alignment: .top, spacing: 8) {
                                Image(systemName: dev.versionAllowed ? "checkmark.circle.fill" : "xmark.shield.fill")
                                    .foregroundStyle(dev.versionAllowed ? .green : .red).padding(.top, 2).accessibilityHidden(true)
                                VStack(alignment: .leading, spacing: 2) {
                                    let transportLabel = Self.formattedTransport(dev.transport)
                                    let headerText = [dev.displayName, transportLabel].filter { !$0.isEmpty }.joined(separator: " · ")
                                    Text(verbatim: headerText).font(.callout.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                                    let detailText = Self.deviceDetailText(for: dev)
                                    if !detailText.isEmpty {
                                        Text(verbatim: detailText).font(.caption).monospacedDigit().foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                    }
                                }
                                Spacer(minLength: 4)
                            }
                        }
                    } else {
                        Text("No USB Ledger or Trezor detected yet. Connect directly via USB cable (never Bluetooth) and unlock your device (open the Ethereum app on Ledger).")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    Picker("Hardware vendor", selection: $vendor) {
                        Text("Ledger (USB HID)").tag("ledger"); Text("Trezor (USB HID)").tag("trezor")
                    }.disabled(isDeriving).onChange(of: vendor) { applyVendorSelection() }
                    Picker("Device model", selection: $model) { ForEach(availableModels, id: \.id) { Text($0.title).tag($0.id) } }.disabled(isDeriving)
                    TextField("Firmware version", text: $firmwareVersion, prompt: Text(vendor == "ledger" ? "e.g. 2.2.4" : "e.g. 2.8.0")).monospacedDigit().disabled(isDeriving)
                    if vendor == "ledger" { TextField("Ethereum App version", text: $appVersion, prompt: Text("e.g. 1.12.0")).monospacedDigit().disabled(isDeriving) }
                    if firmwareVersion.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && matchedVerifiedDevice == nil {
                        let prompt = "Enter your device’s firmware version (or connect via USB and click Rescan) "
                            + "to verify against the minimum safe allowlist."
                        Text(prompt)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    } else if let reason = policyDecision.blockReason { ShieldedWalletProblemText(message: reason) }
                    else if matchedVerifiedDevice != nil { Label("Device version verified against Cloak minimum safe allowlist.", systemImage: "checkmark.seal.fill").font(.caption).foregroundStyle(.green).fixedSize(horizontal: false, vertical: true) }
                    else { Label("Unverified (not queried from device) — manually entered version meets minimum allowlist. Confirm on your device screen.", systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
                }

                Section {
                    LabeledContent("Path") { Text(ShieldedHardwareDisclosure.derivationPath(accountIndex: accountIndex)).font(.caption.monospaced()) }
                    HStack(alignment: .top, spacing: 8) {
                        Text(verbatim: challengeText).font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 6)
                        ShieldedCopyButton(text: challengeText, sensitive: false, label: "Copy").fixedSize()
                    }
                    hexInputField("USB device Ethereum address", prompt: "0x… (Ethereum address)", text: $deviceAddress, maxLength: 42, secure: false)
                    hexInputField("Signed challenge from USB device", prompt: "0x… (132-character signature)", text: $signatureHex, maxLength: 132, secure: true)
                } header: { Text("One-Time USB Signature Challenge") } footer: {
                    Text("Minimum versions strictly enforced: Ledger Eth App >= \(ShieldedHardwarePolicy.minLedgerEthereumApp.description), Nano X >= \(ShieldedHardwarePolicy.minLedgerNanoX.description), Trezor Safe 3/5 >= \(ShieldedHardwarePolicy.minTrezorSafe3.description).")
                }

                if let errorMessage { Section { ShieldedWalletProblemText(message: errorMessage) } }
            }.formStyle(.grouped).textSelection(.enabled)
        } footer: {
            let reason = deriveDisabledReason
            let cancelBtn = Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).disabled(isDeriving).fixedSize()
            let deriveBtn = Button("Verify & Derive 0zk Wallet", action: deriveAndSave).buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction)
                .disabled(reason != nil).fixedSize()
                .tip(reason ?? "Verify the USB hardware signature and derive your local 0zk wallet.")
            let statusView = HStack(spacing: 6) {
                ProgressView().controlSize(.small)
                Text("Deriving 0zk wallet…").font(.caption).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.85)
            }
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: 4, trailingWrap: .trailing) {
                if isDeriving { statusView }
            } trailing: {
                TMFlowLayout(spacing: 8, lineSpacing: 6) { cancelBtn; deriveBtn }
            }
        }
        .modalEditingGuard(isDeriving || !deviceAddress.isEmpty || !signatureHex.isEmpty)
        .onChange(of: accountIndex) {
            policyResponse = nil
            Task { await refreshDevices() }
        }
        .onDisappear {
            signatureHex = ""
            deviceAddress = ""
        }
        .task { await refreshDevices() }
    }

    private static func formattedTransport(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        return trimmed.lowercased() == "usb_hid" ? "USB HID" : trimmed
    }

    private static func deviceDetailText(for dev: HardwareDeviceInfo) -> String {
        if let reason = dev.blockReason?.trimmingCharacters(in: .whitespacesAndNewlines), !reason.isEmpty { return reason }
        let fw = dev.firmwareVersion.trimmingCharacters(in: .whitespacesAndNewlines)
        let app = dev.appVersion?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return [fw.isEmpty ? nil : "Firmware \(fw)", app.isEmpty ? nil : "Eth App \(app)"].compactMap { $0 }.joined(separator: " · ")
    }

    private var deriveDisabledReason: String? {
        if isDeriving { return "Deriving wallet…" }
        if !disclosureAcknowledged { return "Check the custody disclosure box above first." }
        if firmwareVersion.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return "Enter the firmware version shown on your USB device." }
        if vendor == "ledger" && appVersion.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return "Enter the Ledger Ethereum App version shown on your device." }
        if !policyDecision.isAllowed { return policyDecision.blockReason ?? "Hardware firmware/app version below minimum safe version." }
        let addrTrim = deviceAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        if !EthereumAddressValidator.isValidAddress(addrTrim) { return "Enter a valid 42-character EIP-55 0x Ethereum address from your USB device." }
        let sigTrim = signatureHex.trimmingCharacters(in: .whitespacesAndNewlines)
        if !(sigTrim.hasPrefix("0x") && sigTrim.count == 132 && sigTrim.dropFirst(2).allSatisfy { $0.isASCII && $0.isHexDigit }) {
            return "Paste the 132-character 0x… signature returned by your USB hardware wallet."
        }
        return nil
    }

    private func hexInputField(_ title: String, prompt: String, text: Binding<String>, maxLength: Int, secure: Bool) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.caption).foregroundStyle(.secondary)
            Group {
                if secure {
                    SecureField("", text: text, prompt: Text(prompt)).privacySensitive()
                } else {
                    TextField("", text: text, prompt: Text(prompt))
                }
            }
            .labelsHidden().font(.callout.monospaced()).textFieldStyle(.roundedBorder)
            .accessibilityLabel(title).disabled(isDeriving)
            .onChange(of: text.wrappedValue) { _, next in
                if next.count > maxLength { text.wrappedValue = String(next.trimmingCharacters(in: .whitespacesAndNewlines).prefix(maxLength)) }
            }
        }
    }

    private func applyDevice(_ dev: HardwareDeviceInfo) {
        vendor = dev.vendor; model = dev.model; firmwareVersion = dev.firmwareVersion; appVersion = dev.appVersion ?? ""
    }

    private func applyVendorSelection() {
        if let v = usbDevices.first(where: { isVerifiedUSBDevice($0, vendor: vendor) }) {
            applyDevice(v)
        } else {
            model = vendor == "ledger" ? "nano_x" : "trezor_safe_3"; firmwareVersion = ""; appVersion = ""
        }
    }

    private func refreshDevices() async {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if previewOnly { return }
        #endif
        scanSeq += 1
        let seq = scanSeq
        errorMessage = nil
        isScanning = true
        defer {
            if scanSeq == seq {
                isScanning = false
                lastScannedAt = .now
            }
        }
        do {
            let engineResp = try await wallet.queryHardwareDevices(accountIndex: accountIndex)
            guard scanSeq == seq else { return }
            policyResponse = engineResp
            usbDevices = engineResp.devices
            if let verified = usbDevices.first(where: { isVerifiedUSBDevice($0) }) { applyDevice(verified) }
        } catch {
            guard scanSeq == seq else { return }
            usbDevices = []
            errorMessage = "Couldn’t check connected USB hardware: \(displayError(error))"
        }
    }

    private func displayError(_ error: any Error) -> String {
        HardwareHIDUXState.friendlyMessage(for: ShieldedWallet.message(for: error) ?? error.localizedDescription)
    }

    private func deriveAndSave() {
        errorMessage = nil; isDeriving = true
        let req = HardwareDeriveWalletRequest(
            vendor: vendor, model: model, transport: "usb_hid",
            firmwareVersion: firmwareVersion.trimmingCharacters(in: .whitespacesAndNewlines),
            appVersion: vendor == "ledger" ? appVersion.trimmingCharacters(in: .whitespacesAndNewlines) : nil,
            accountIndex: accountIndex,
            deviceAddress: deviceAddress.trimmingCharacters(in: .whitespacesAndNewlines),
            signatureHex: signatureHex.trimmingCharacters(in: .whitespacesAndNewlines),
            disclosureAcknowledged: disclosureAcknowledged
        )
        Task {
            defer { isDeriving = false }
            do { try await wallet.deriveAndSaveHardwareWallet(req); dismiss() }
            catch { errorMessage = displayError(error) }
        }
    }
}
