import CloakChat
import Foundation
import IOKit.hid
import SwiftUI

/// Discovers directly connected USB Ledger & Trezor HID devices on macOS (Bluetooth/BLE explicitly blocked).
@MainActor
enum ShieldedMacUSBHardwareScanner {
    static func scanUSBDevices() -> [HardwareDeviceInfo] {
        let manager = IOHIDManagerCreate(kCFAllocatorDefault, IOOptionBits(kIOHIDOptionsTypeNone))
        let matching: [[String: Any]] = [
            [kIOHIDVendorIDKey as String: ShieldedHardwarePolicy.ledgerUSBVendorID],
            [kIOHIDVendorIDKey as String: 0x1209],
            [kIOHIDVendorIDKey as String: 0x534C],
        ]
        IOHIDManagerSetDeviceMatchingMultiple(manager, matching as CFArray)
        let opened = IOHIDManagerOpen(manager, IOOptionBits(kIOHIDOptionsTypeNone))
        defer { IOHIDManagerClose(manager, IOOptionBits(kIOHIDOptionsTypeNone)) }
        guard opened == kIOReturnSuccess, let deviceSet = IOHIDManagerCopyDevices(manager) as? Set<IOHIDDevice> else { return [] }

        var results: [HardwareDeviceInfo] = [], seen: Set<String> = []
        for device in deviceSet {
            let vid = (IOHIDDeviceGetProperty(device, kIOHIDVendorIDKey as CFString) as? NSNumber)?.intValue ?? 0
            let pid = (IOHIDDeviceGetProperty(device, kIOHIDProductIDKey as CFString) as? NSNumber)?.intValue ?? 0
            let transportRaw = IOHIDDeviceGetProperty(device, kIOHIDTransportKey as CFString) as? String ?? "unknown"
            let serial = IOHIDDeviceGetProperty(device, kIOHIDSerialNumberKey as CFString) as? String ?? "\(vid)-\(pid)"
            let deviceId = "hid-\(String(vid, radix: 16))-\(String(pid, radix: 16))-\(serial)"
            guard seen.insert(deviceId).inserted else { continue }
            let isUSB = transportRaw.caseInsensitiveCompare("USB") == .orderedSame
            let transport = isUSB ? "usb_hid" : transportRaw.lowercased()
            let (vendor, model) = identifyModel(vendorID: vid, productID: pid)
            let decision = ShieldedHardwarePolicy.evaluate(vendor: vendor, model: model, transport: transport, firmwareVersion: "0.0.0", appVersion: nil)
            results.append(HardwareDeviceInfo(
                deviceId: deviceId, vendor: vendor, model: model, transport: transport, firmwareVersion: "unverified",
                appVersion: nil, versionAllowed: false,
                blockReason: isUSB ? "Unlock device and open the Ethereum app over USB to verify firmware & app version." : (decision.blockReason ?? "Non-USB transport blocked.")
            ))
        }
        return results
    }

    private static func identifyModel(vendorID: Int, productID: Int) -> (vendor: String, model: String) {
        if vendorID == ShieldedHardwarePolicy.ledgerUSBVendorID {
            let model = switch (productID >> 8) & 0xFF {
            case 0x00, 0x10: "nano_s"; case 0x40: "nano_x"; case 0x50: "nano_s_plus"
            case 0x60: "stax"; case 0x70: "flex"; default: "unknown"
            }
            return ("ledger", model)
        }
        if ShieldedHardwarePolicy.trezorUSBVendorIDs.contains(vendorID) {
            return ("trezor", productID == 0x0001 ? "trezor_one" : (productID == 0x53C1 ? "trezor_model_t" : "trezor_safe_3"))
        }
        return ("unknown", "unknown")
    }
}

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
    @State private var lastScannedAt: Date?
    @State private var isDeriving = false
    @State private var errorMessage: String?

    private var availableModels: [(id: String, title: String)] {
        vendor == "ledger"
            ? [("nano_x", "Ledger Nano X (USB only)"), ("nano_s_plus", "Ledger Nano S Plus"), ("stax", "Ledger Stax"), ("flex", "Ledger Flex"), ("nano_s", "Ledger Nano S (Blocked · EOL)")]
            : [("trezor_safe_5", "Trezor Safe 5"), ("trezor_safe_3", "Trezor Safe 3"), ("trezor_model_t", "Trezor Model T"), ("trezor_one", "Trezor Model One")]
    }
    private var policyDecision: ShieldedHardwarePolicy.Decision {
        ShieldedHardwarePolicy.evaluate(vendor: vendor, model: model, transport: "usb_hid", firmwareVersion: firmwareVersion, appVersion: vendor == "ledger" ? appVersion : nil)
    }
    private var matchedVerifiedDevice: HardwareDeviceInfo? {
        let fw = firmwareVersion.trimmingCharacters(in: .whitespacesAndNewlines), app = appVersion.trimmingCharacters(in: .whitespacesAndNewlines)
        return usbDevices.first {
            $0.versionAllowed && $0.transport == "usb_hid" && $0.firmwareVersion != "unverified"
                && $0.vendor.caseInsensitiveCompare(vendor) == .orderedSame && $0.model.caseInsensitiveCompare(model) == .orderedSame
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
                            ShieldedWalletPill(words: "Bluetooth Blocked", color: .red, flexible: true)
                            ShieldedWalletPill(words: ShieldedSecureEnclaveWrapper.isHardwareSecureEnclaveAvailable ? "Secure Enclave Wrap" : "Touch ID Keychain", color: .blue, flexible: true)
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
                                    Text(headerText).font(.callout.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                                    let detailText = Self.deviceDetailText(for: dev)
                                    if !detailText.isEmpty {
                                        Text(detailText).font(.caption).monospacedDigit().foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                    }
                                }
                                Spacer(minLength: 4)
                            }
                        }
                    } else {
                        Text("No USB Ledger or Trezor detected yet. Connect directly via USB cable (never Bluetooth), unlock your device, and open the Ethereum app.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    Picker("Hardware vendor", selection: $vendor) {
                        Text("Ledger (USB HID)").tag("ledger"); Text("Trezor (USB HID)").tag("trezor")
                    }.disabled(isDeriving).onChange(of: vendor) {
                        if let v = usbDevices.first(where: { $0.versionAllowed && $0.transport == "usb_hid" && $0.firmwareVersion != "unverified" && $0.vendor.caseInsensitiveCompare(vendor) == .orderedSame }) {
                            model = v.model; firmwareVersion = v.firmwareVersion; appVersion = v.appVersion ?? ""
                        } else {
                            model = vendor == "ledger" ? "nano_x" : "trezor_safe_3"; firmwareVersion = ""; appVersion = ""
                        }
                    }
                    Picker("Device model", selection: $model) { ForEach(availableModels, id: \.id) { Text($0.title).tag($0.id) } }.disabled(isDeriving)
                    TextField("Firmware version", text: $firmwareVersion, prompt: Text(vendor == "ledger" ? "e.g. 2.2.4" : "e.g. 2.8.0")).monospacedDigit().disabled(isDeriving)
                    if vendor == "ledger" { TextField("Ethereum App version", text: $appVersion, prompt: Text("e.g. 1.12.0")).monospacedDigit().disabled(isDeriving) }
                    if let reason = policyDecision.blockReason { ShieldedWalletProblemText(message: reason) }
                    else if matchedVerifiedDevice != nil { Label("Device version verified against Cloak minimum safe allowlist.", systemImage: "checkmark.seal.fill").font(.caption).foregroundStyle(.green).fixedSize(horizontal: false, vertical: true) }
                    else { Label("Unverified (not queried from device) — manually entered version meets minimum allowlist. Confirm on your device screen.", systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
                }

                Section {
                    LabeledContent("Path") { Text(ShieldedHardwareDisclosure.derivationPath(accountIndex: accountIndex)).font(.caption.monospaced()) }
                    HStack(alignment: .top, spacing: 8) {
                        Text(challengeText).font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 6)
                        ShieldedCopyButton(text: challengeText, sensitive: false, label: "Copy").fixedSize()
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        Text("USB device Ethereum address").font(.caption).foregroundStyle(.secondary)
                        TextField("", text: $deviceAddress, prompt: Text("0x… (EIP-55)"))
                            .labelsHidden().font(.callout.monospaced()).textFieldStyle(.roundedBorder)
                            .accessibilityLabel("USB device Ethereum address").disabled(isDeriving)
                            .onChange(of: deviceAddress) { _, next in
                                if next.count > 42 { deviceAddress = String(next.trimmingCharacters(in: .whitespacesAndNewlines).prefix(42)) }
                            }
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        Text("USB personal_sign signature").font(.caption).foregroundStyle(.secondary)
                        SecureField("", text: $signatureHex, prompt: Text("0x… (65-byte ECDSA)"))
                            .labelsHidden().font(.callout.monospaced()).textFieldStyle(.roundedBorder)
                            .privacySensitive().accessibilityLabel("USB personal_sign signature").disabled(isDeriving)
                            .onChange(of: signatureHex) { _, next in
                                if next.count > 132 { signatureHex = String(next.trimmingCharacters(in: .whitespacesAndNewlines).prefix(132)) }
                            }
                    }
                } header: { Text("One-Time USB Signature Challenge") } footer: {
                    Text("Minimum versions enforced fail-closed: Ledger Eth App >= \(ShieldedHardwarePolicy.minLedgerEthereumApp.description), Nano X >= \(ShieldedHardwarePolicy.minLedgerNanoX.description), Trezor Safe 3/5 >= \(ShieldedHardwarePolicy.minTrezorSafe3.description).")
                }

                if let errorMessage { Section { ShieldedWalletProblemText(message: errorMessage) } }
            }.formStyle(.grouped)
        } footer: {
            let missingAddr = deviceAddress.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            let missingSig = signatureHex.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            let deriveDisabledReason: String? = isDeriving ? "Deriving wallet…"
                : (!disclosureAcknowledged ? "Check the custody disclosure box above first."
                    : (!policyDecision.isAllowed ? (policyDecision.blockReason ?? "Hardware firmware/app version below minimum safe version.")
                        : (missingAddr ? "Enter your USB device's 0x Ethereum address."
                            : (missingSig ? "Paste the 65-byte USB personal_sign signature." : nil))))
            let cancelBtn = Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).disabled(isDeriving).fixedSize()
            let deriveBtn = Button("Verify & Derive 0zk Wallet", action: deriveAndSave).buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction)
                .disabled(deriveDisabledReason != nil).fixedSize()
                .tip(deriveDisabledReason ?? "Verify the USB hardware signature and derive your local 0zk wallet.")
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    if isDeriving {
                        ProgressView().controlSize(.small)
                        Text("Deriving 0zk wallet…").font(.caption).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.85).fixedSize()
                    }
                    Spacer(minLength: 4)
                    cancelBtn
                    deriveBtn
                }
                VStack(alignment: .trailing, spacing: 6) {
                    if isDeriving {
                        HStack(spacing: 6) {
                            ProgressView().controlSize(.small)
                            Text("Deriving 0zk wallet…").font(.caption).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.85)
                            Spacer(minLength: 0)
                        }
                    }
                    HStack(spacing: 8) { Spacer(minLength: 0); cancelBtn; deriveBtn }
                }
                VStack(alignment: .trailing, spacing: 6) {
                    if isDeriving {
                        HStack(spacing: 6) {
                            ProgressView().controlSize(.small)
                            Text("Deriving 0zk wallet…").font(.caption).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.85)
                        }
                    }
                    cancelBtn
                    deriveBtn
                }.frame(maxWidth: .infinity, alignment: .trailing)
            }
        }.modalEditingGuard(isDeriving).task { await refreshDevices() }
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

    private func refreshDevices() async {
        errorMessage = nil; isScanning = true; defer { isScanning = false; lastScannedAt = .now }
        let hostDevices = ShieldedMacUSBHardwareScanner.scanUSBDevices()
        do {
            let engineResp = try await wallet.queryHardwareDevices(accountIndex: accountIndex)
            policyResponse = engineResp
            var seen: Set<String> = []
            usbDevices = (engineResp.devices + hostDevices).filter { seen.insert($0.deviceId).inserted }
            if let verified = usbDevices.first(where: { $0.versionAllowed && $0.transport == "usb_hid" && $0.firmwareVersion != "unverified" }) {
                vendor = verified.vendor; model = verified.model; firmwareVersion = verified.firmwareVersion; appVersion = verified.appVersion ?? ""
            }
        } catch {
            usbDevices = hostDevices
            errorMessage = "Engine device query failed: \(ShieldedWallet.message(for: error) ?? error.localizedDescription)"
        }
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
            catch { errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription }
        }
    }
}
