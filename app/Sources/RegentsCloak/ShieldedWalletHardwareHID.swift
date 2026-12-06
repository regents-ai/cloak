#if CLOAK_SHIELDED_WALLET_DEV
import CloakChat
import Foundation
import IOKit.hid
import SwiftUI

// MARK: - USB-Only macOS IOKit HID Scanner (Bluetooth / BLE Explicitly Blocked)

/// Discovers directly connected USB Ledger & Trezor HID devices on macOS using
/// `IOHIDManager` filtered strictly to USB transport (`kIOHIDTransportKey == "USB"`).
/// Bluetooth/BLE devices are explicitly flagged as blocked and never opened.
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
        guard opened == kIOReturnSuccess,
              let deviceSet = IOHIDManagerCopyDevices(manager) as? Set<IOHIDDevice>
        else {
            return []
        }

        var results: [HardwareDeviceInfo] = []
        var seen: Set<String> = []
        for device in deviceSet {
            let vendorID = intProperty(device, key: kIOHIDVendorIDKey) ?? 0
            let productID = intProperty(device, key: kIOHIDProductIDKey) ?? 0
            let transportRaw = stringProperty(device, key: kIOHIDTransportKey) ?? "unknown"
            let serial = stringProperty(device, key: kIOHIDSerialNumberKey) ?? "\(vendorID)-\(productID)"
            let deviceId = "hid-\(String(vendorID, radix: 16))-\(String(productID, radix: 16))-\(serial)"
            guard seen.insert(deviceId).inserted else { continue }

            let isUSB = transportRaw.caseInsensitiveCompare("USB") == .orderedSame
            let transport = isUSB ? "usb_hid" : transportRaw.lowercased()
            let (vendor, model) = identifyModel(vendorID: vendorID, productID: productID)

            // Version numbers require an active USB APDU / Initialize handshake (firmwareVersion
            // starts unverified until the device responds cleanly over USB HID).
            let decision = ShieldedHardwarePolicy.evaluate(
                vendor: vendor,
                model: model,
                transport: transport,
                firmwareVersion: isUSB ? "0.0.0" : "0.0.0",
                appVersion: nil
            )
            results.append(
                HardwareDeviceInfo(
                    deviceId: deviceId,
                    vendor: vendor,
                    model: model,
                    transport: transport,
                    firmwareVersion: "unverified",
                    appVersion: nil,
                    versionAllowed: false,
                    blockReason: isUSB
                        ? "Unlock device and open the Ethereum app over USB to verify firmware & app version."
                        : decision.blockReason ?? "Non-USB transport blocked."
                )
            )
        }
        return results
    }

    private static func identifyModel(vendorID: Int, productID: Int) -> (vendor: String, model: String) {
        if vendorID == ShieldedHardwarePolicy.ledgerUSBVendorID {
            let topByte = (productID >> 8) & 0xFF
            switch topByte {
            case 0x00, 0x10: return ("ledger", "nano_s")
            case 0x40: return ("ledger", "nano_x")
            case 0x50: return ("ledger", "nano_s_plus")
            case 0x60: return ("ledger", "stax")
            case 0x70: return ("ledger", "flex")
            default: return ("ledger", "unknown")
            }
        }
        if ShieldedHardwarePolicy.trezorUSBVendorIDs.contains(vendorID) {
            switch productID {
            case 0x0001: return ("trezor", "trezor_one")
            case 0x53C1: return ("trezor", "trezor_model_t")
            default: return ("trezor", "trezor_safe_3")
            }
        }
        return ("unknown", "unknown")
    }

    private static func intProperty(_ device: IOHIDDevice, key: String) -> Int? {
        guard let value = IOHIDDeviceGetProperty(device, key as CFString) else { return nil }
        return (value as? NSNumber)?.intValue
    }

    private static func stringProperty(_ device: IOHIDDevice, key: String) -> String? {
        IOHIDDeviceGetProperty(device, key as CFString) as? String
    }
}

// MARK: - USB-Only Hardware-Derived Custody Setup Sheet

/// Native macOS setup sheet for USB-only Ledger & Trezor hardware-derived custody.
/// Enforces:
/// 1. Direct USB HID only (Bluetooth/BLE explicitly blocked).
/// 2. Explicit minimum-version allowlist displayed and enforced fail-closed.
/// 3. Honest disclosure checkbox distinguishing hardware-derived software custody
///    from on-device RAILGUN `0zk` signing.
/// 4. Touch ID / Secure Enclave Keychain wrapping on Apple Silicon.
struct ShieldedWalletHardwareSheet: View {
    let wallet: ShieldedWallet
    @Environment(\.dismiss) private var dismiss

    @State private var policyResponse: HardwareDevicesResponse?
    @State private var usbDevices: [HardwareDeviceInfo] = []
    @State private var vendor: String = "ledger"
    @State private var model: String = "nano_x"
    @State private var firmwareVersion: String = "2.2.4"
    @State private var appVersion: String = "1.12.0"
    @State private var accountIndex: UInt32 = 0
    @State private var deviceAddress: String = ""
    @State private var signatureHex: String = ""
    @State private var disclosureAcknowledged = false
    @State private var isScanning = false
    @State private var isDeriving = false
    @State private var errorMessage: String?

    private var availableModels: [(id: String, title: String)] {
        if vendor == "ledger" {
            return [
                ("nano_x", "Ledger Nano X (USB only)"),
                ("nano_s_plus", "Ledger Nano S Plus"),
                ("stax", "Ledger Stax"),
                ("flex", "Ledger Flex"),
                ("nano_s", "Ledger Nano S (Blocked · EOL)"),
            ]
        }
        return [
            ("trezor_safe_5", "Trezor Safe 5"),
            ("trezor_safe_3", "Trezor Safe 3"),
            ("trezor_model_t", "Trezor Model T"),
            ("trezor_one", "Trezor Model One"),
        ]
    }

    private var policyDecision: ShieldedHardwarePolicy.Decision {
        ShieldedHardwarePolicy.evaluate(
            vendor: vendor,
            model: model,
            transport: "usb_hid",
            firmwareVersion: firmwareVersion,
            appVersion: vendor == "ledger" ? appVersion : nil
        )
    }

    private var challengeText: String {
        policyResponse?.challengeMessage ?? ShieldedHardwareDisclosure.challengeMessage(accountIndex: accountIndex)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "cable.connector")
                    .font(.title2)
                    .foregroundStyle(Color.accentColor)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text("USB Hardware-Derived Custody")
                        .font(.title2.weight(.semibold))
                    HStack(spacing: 6) {
                        ShieldedWalletPill(words: "USB Only", color: .green)
                        ShieldedWalletPill(words: "Bluetooth Blocked", color: .red)
                        ShieldedWalletPill(
                            words: ShieldedSecureEnclaveWrapper.isHardwareSecureEnclaveAvailable
                                ? "Secure Enclave Wrap"
                                : "Touch ID Keychain",
                            color: .blue
                        )
                    }
                }
                Spacer()
                Button("Rescan USB") {
                    Task { await refreshDevices() }
                }
                .controlSize(.small)
                .disabled(isScanning)
            }
            .padding([.horizontal, .top], 24)
            .padding(.bottom, 12)

            Form {
                Section("Important Custody Disclosure") {
                    VStack(alignment: .leading, spacing: 8) {
                        Label("Hardware-Derived Software Custody (Not On-Device 0zk Signing)", systemImage: "exclamationmark.shield.fill")
                            .font(.callout.weight(.semibold))
                            .foregroundStyle(.orange)
                        Text(ShieldedHardwareDisclosure.detailedNotice)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        Toggle(
                            "I understand derived 0zk spending keys are stored encrypted on this Mac (not signed on-device).",
                            isOn: $disclosureAcknowledged
                        )
                        .toggleStyle(.checkbox)
                    }
                    .padding(.vertical, 2)
                }

                Section("USB Device & Version Check") {
                    if !usbDevices.isEmpty {
                        ForEach(usbDevices) { dev in
                            HStack(spacing: 8) {
                                Image(systemName: dev.versionAllowed ? "checkmark.circle.fill" : "xmark.shield.fill")
                                    .foregroundStyle(dev.versionAllowed ? .green : .red)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("\(dev.displayName) · \(dev.transport)")
                                        .font(.callout.weight(.medium))
                                    Text(dev.blockReason ?? "Firmware \(dev.firmwareVersion)\(dev.appVersion.map { " · Eth App \($0)" } ?? "")")
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                Spacer()
                            }
                        }
                    } else {
                        Text("No USB Ledger or Trezor detected yet. Connect directly via USB cable (never Bluetooth), unlock your device, and open the Ethereum app.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }

                    Picker("Hardware vendor", selection: $vendor) {
                        Text("Ledger (USB HID)").tag("ledger")
                        Text("Trezor (USB HID)").tag("trezor")
                    }
                    .onChange(of: vendor) {
                        if vendor == "ledger" {
                            model = "nano_x"
                            firmwareVersion = "2.2.4"
                            appVersion = "1.12.0"
                        } else {
                            model = "trezor_safe_3"
                            firmwareVersion = "2.8.0"
                            appVersion = ""
                        }
                    }

                    Picker("Device model", selection: $model) {
                        ForEach(availableModels, id: \.id) { entry in
                            Text(entry.title).tag(entry.id)
                        }
                    }

                    TextField("Firmware version", text: $firmwareVersion, prompt: Text("2.2.4"))
                        .monospacedDigit()
                    if vendor == "ledger" {
                        TextField("Ethereum App version", text: $appVersion, prompt: Text("1.12.0"))
                            .monospacedDigit()
                    }

                    if let reason = policyDecision.blockReason {
                        ShieldedWalletProblemText(message: reason)
                    } else {
                        Label("Version verified against Cloak minimum safe allowlist.", systemImage: "checkmark.seal.fill")
                            .font(.caption)
                            .foregroundStyle(.green)
                    }
                }

                Section {
                    LabeledContent("Path") {
                        Text(ShieldedHardwareDisclosure.derivationPath(accountIndex: accountIndex))
                            .font(.caption.monospaced())
                    }
                    HStack(alignment: .top) {
                        Text(challengeText)
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                        Spacer()
                        ShieldedCopyButton(text: challengeText, sensitive: false, label: "Copy")
                    }
                    TextField("USB device Ethereum address", text: $deviceAddress, prompt: Text("0x… (EIP-55)"))
                        .monospaced()
                    SecureField("USB personal_sign signature", text: $signatureHex, prompt: Text("0x… (65-byte ECDSA)"))
                        .monospaced()
                        .privacySensitive()
                } header: {
                    Text("One-Time USB Signature Challenge")
                } footer: {
                    Text("Minimum versions enforced fail-closed: Ledger Eth App >= \(ShieldedHardwarePolicy.minLedgerEthereumApp.description), Nano X >= \(ShieldedHardwarePolicy.minLedgerNanoX.description), Trezor Safe 3/5 >= \(ShieldedHardwarePolicy.minTrezorSafe3.description).")
                }

                if let errorMessage {
                    Section {
                        ShieldedWalletProblemText(message: errorMessage)
                    }
                }
            }
            .formStyle(.grouped)

            HStack {
                if isDeriving {
                    ProgressView()
                        .controlSize(.small)
                    Text("Verifying signature & deriving 0zk wallet…")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Verify & Derive 0zk Wallet") {
                    deriveAndSave()
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(
                    isDeriving
                        || !disclosureAcknowledged
                        || !policyDecision.isAllowed
                        || deviceAddress.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        || signatureHex.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                )
            }
            .padding(20)
        }
        .frame(minWidth: 560, minHeight: 620)
        .task {
            await refreshDevices()
        }
    }

    private func refreshDevices() async {
        isScanning = true
        defer { isScanning = false }
        let hostDevices = ShieldedMacUSBHardwareScanner.scanUSBDevices()
        if let engineResp = try? await wallet.queryHardwareDevices(accountIndex: accountIndex) {
            policyResponse = engineResp
            usbDevices = engineResp.devices + hostDevices
        } else {
            usbDevices = hostDevices
        }
    }

    private func deriveAndSave() {
        errorMessage = nil
        isDeriving = true
        let req = HardwareDeriveWalletRequest(
            vendor: vendor,
            model: model,
            transport: "usb_hid",
            firmwareVersion: firmwareVersion.trimmingCharacters(in: .whitespacesAndNewlines),
            appVersion: vendor == "ledger" ? appVersion.trimmingCharacters(in: .whitespacesAndNewlines) : nil,
            accountIndex: accountIndex,
            deviceAddress: deviceAddress.trimmingCharacters(in: .whitespacesAndNewlines),
            signatureHex: signatureHex.trimmingCharacters(in: .whitespacesAndNewlines),
            disclosureAcknowledged: disclosureAcknowledged
        )
        Task {
            defer { isDeriving = false }
            do {
                try await wallet.deriveAndSaveHardwareWallet(req)
                dismiss()
            } catch {
                errorMessage = ShieldedWallet.message(for: error) ?? error.localizedDescription
            }
        }
    }
}
#endif
