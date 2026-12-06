#if CLOAK_SHIELDED_WALLET_DEV || DEBUG
import CryptoKit
import Foundation
import Security

// MARK: - USB-Only Ledger & Trezor Hardware-Derived Custody Policy & Wire Models

/// Canonical honest disclosure distinguishing hardware-derived software custody
/// from on-device RAILGUN `0zk` signing.
public enum ShieldedHardwareDisclosure {
    public static let custodyModel = "hardware_derived_software"

    public static let summary =
        "Hardware-derived software custody: your Ledger or Trezor signs a one-time USB message to deterministically derive your RAILGUN 0zk wallet. Derived 0zk spending keys are stored encrypted on this device; this is NOT on-device 0zk signing."

    public static let detailedNotice =
        "Because RAILGUN Groth16 zero-knowledge proofs cannot yet execute inside Ledger or Trezor secure elements, Cloak uses your USB hardware wallet to sign a one-time domain-separated message and deterministically derive your 0zk keys. Your hardware wallet's root seed phrase never leaves the device, but derived 0zk spending happens in software on this Mac (protected at rest by Secure Enclave / Touch ID Keychain wrapping)."

    public static func challengeMessage(accountIndex: UInt32) -> String {
        "Cloak Shielded Wallet Key Derivation v1\nAccount: \(accountIndex)\nChain: RAILGUN 0zk\nOnly sign this message in Cloak to derive your shielded wallet viewing and spending keys."
    }

    public static func derivationPath(accountIndex: UInt32) -> String {
        "m/44'/60'/0'/0/\(accountIndex)"
    }
}

/// Strict `major.minor.patch` semantic version (rejects empty, pre-release, malformed, or `0.0.0`).
public struct HardwareSemVer: Equatable, Comparable, Hashable, Sendable, CustomStringConvertible {
    public let major: UInt16
    public let minor: UInt16
    public let patch: UInt16

    public init(major: UInt16, minor: UInt16, patch: UInt16) {
        self.major = major
        self.minor = minor
        self.patch = patch
    }

    public init?(parsing raw: String) {
        var trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.hasPrefix("v") || trimmed.hasPrefix("V") {
            trimmed.removeFirst()
        }
        let parts = trimmed.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 3,
              parts.allSatisfy({ !$0.isEmpty && $0.utf8.allSatisfy({ (48...57).contains($0) }) }),
              let major = UInt16(parts[0]),
              let minor = UInt16(parts[1]),
              let patch = UInt16(parts[2]),
              !(major == 0 && minor == 0 && patch == 0)
        else {
            return nil
        }
        self.major = major
        self.minor = minor
        self.patch = patch
    }

    public var description: String { "\(major).\(minor).\(patch)" }

    public static func < (lhs: Self, rhs: Self) -> Bool {
        if lhs.major != rhs.major { return lhs.major < rhs.major }
        if lhs.minor != rhs.minor { return lhs.minor < rhs.minor }
        return lhs.patch < rhs.patch
    }
}

/// Fail-closed USB-only & minimum-version allowlist matching `wallet/engine/src/hardware.rs`
/// and `windows/src-tauri/src/shielded_hw.rs` byte-for-byte.
public enum ShieldedHardwarePolicy {
    public static let minLedgerEthereumApp = HardwareSemVer(major: 1, minor: 11, patch: 0)
    public static let minLedgerNanoSPlus = HardwareSemVer(major: 1, minor: 1, patch: 0)
    public static let minLedgerNanoX = HardwareSemVer(major: 2, minor: 2, patch: 3)
    public static let minLedgerStax = HardwareSemVer(major: 1, minor: 3, patch: 0)
    public static let minLedgerFlex = HardwareSemVer(major: 1, minor: 1, patch: 0)
    public static let minTrezorOne = HardwareSemVer(major: 1, minor: 12, patch: 1)
    public static let minTrezorModelT = HardwareSemVer(major: 2, minor: 6, patch: 4)
    public static let minTrezorSafe3 = HardwareSemVer(major: 2, minor: 7, patch: 0)
    public static let minTrezorSafe5 = HardwareSemVer(major: 2, minor: 7, patch: 0)

    /// Known USB Vendor IDs (USB-only — Bluetooth/BLE transport is always rejected).
    public static let ledgerUSBVendorID: Int = 0x2C97
    public static let trezorUSBVendorIDs: Set<Int> = [0x1209, 0x534C]

    public enum Decision: Equatable, Sendable {
        case allowed(vendor: String, model: String, firmware: HardwareSemVer, app: HardwareSemVer?)
        case blocked(reason: String)

        public var isAllowed: Bool {
            if case .allowed = self { return true }
            return false
        }

        public var blockReason: String? {
            if case .blocked(let reason) = self { return reason }
            return nil
        }
    }

    public static func evaluate(
        vendor rawVendor: String,
        model rawModel: String,
        transport rawTransport: String,
        firmwareVersion rawFirmware: String,
        appVersion rawApp: String?
    ) -> Decision {
        let transport = rawTransport.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard transport == "usb_hid" else {
            return .blocked(reason: "Hardware custody requires a direct USB connection. Bluetooth and wireless transports are blocked.")
        }
        let vendor = rawVendor.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let model = rawModel.trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
            .replacingOccurrences(of: "-", with: "_")
            .replacingOccurrences(of: " ", with: "_")
        guard let firmware = HardwareSemVer(parsing: rawFirmware) else {
            return .blocked(reason: "Hardware firmware version could not be verified. Update device firmware and retry.")
        }

        switch vendor {
        case "ledger":
            if model == "nano_s" {
                return .blocked(reason: "Legacy Ledger Nano S firmware is end-of-life and blocked for hardware-derived custody.")
            }
            let minFw: HardwareSemVer
            switch model {
            case "nano_s_plus": minFw = minLedgerNanoSPlus
            case "nano_x": minFw = minLedgerNanoX
            case "stax": minFw = minLedgerStax
            case "flex": minFw = minLedgerFlex
            default:
                return .blocked(reason: "Unsupported or unrecognized Ledger hardware model.")
            }
            guard firmware >= minFw else {
                return .blocked(reason: "Ledger \(model) firmware \(firmware) is below the minimum safe version \(minFw).")
            }
            guard let rawApp = rawApp?.trimmingCharacters(in: .whitespacesAndNewlines), !rawApp.isEmpty else {
                return .blocked(reason: "Ledger Ethereum app version is required and must be >= \(minLedgerEthereumApp).")
            }
            guard let app = HardwareSemVer(parsing: rawApp) else {
                return .blocked(reason: "Ledger Ethereum app version could not be verified.")
            }
            guard app >= minLedgerEthereumApp else {
                return .blocked(reason: "Ledger Ethereum app version \(app) is blocked (minimum safe version is \(minLedgerEthereumApp)).")
            }
            return .allowed(vendor: vendor, model: model, firmware: firmware, app: app)

        case "trezor":
            let canonicalModel: String
            let minFw: HardwareSemVer
            switch model {
            case "trezor_one", "one":
                canonicalModel = "trezor_one"
                minFw = minTrezorOne
            case "trezor_model_t", "model_t":
                canonicalModel = "trezor_model_t"
                minFw = minTrezorModelT
            case "trezor_safe_3", "safe_3":
                canonicalModel = "trezor_safe_3"
                minFw = minTrezorSafe3
            case "trezor_safe_5", "safe_5":
                canonicalModel = "trezor_safe_5"
                minFw = minTrezorSafe5
            default:
                return .blocked(reason: "Unsupported or unrecognized Trezor hardware model.")
            }
            guard firmware >= minFw else {
                return .blocked(reason: "Trezor \(canonicalModel) firmware \(firmware) is below the minimum safe version \(minFw).")
            }
            let app = rawApp.flatMap(HardwareSemVer.init(parsing:))
            return .allowed(vendor: vendor, model: canonicalModel, firmware: firmware, app: app)

        default:
            return .blocked(reason: "Only USB Ledger and Trezor devices are supported for hardware-derived custody.")
        }
    }
}

// MARK: - JSON-RPC DTOs (`hardwareDevices`, `hardwareDeriveWallet`)

public struct HardwareMinimumVersions: Codable, Hashable, Sendable {
    public let ledgerEthereumApp: String
    public let ledgerNanoSPlus: String
    public let ledgerNanoX: String
    public let ledgerStax: String
    public let ledgerFlex: String
    public let trezorOne: String
    public let trezorModelT: String
    public let trezorSafe3: String
    public let trezorSafe5: String

    public static let current = Self(
        ledgerEthereumApp: ShieldedHardwarePolicy.minLedgerEthereumApp.description,
        ledgerNanoSPlus: ShieldedHardwarePolicy.minLedgerNanoSPlus.description,
        ledgerNanoX: ShieldedHardwarePolicy.minLedgerNanoX.description,
        ledgerStax: ShieldedHardwarePolicy.minLedgerStax.description,
        ledgerFlex: ShieldedHardwarePolicy.minLedgerFlex.description,
        trezorOne: ShieldedHardwarePolicy.minTrezorOne.description,
        trezorModelT: ShieldedHardwarePolicy.minTrezorModelT.description,
        trezorSafe3: ShieldedHardwarePolicy.minTrezorSafe3.description,
        trezorSafe5: ShieldedHardwarePolicy.minTrezorSafe5.description
    )
}

public struct HardwareDeviceInfo: Codable, Hashable, Sendable, Identifiable {
    public let deviceId: String
    public let vendor: String
    public let model: String
    public let transport: String
    public let firmwareVersion: String
    public let appVersion: String?
    public let versionAllowed: Bool
    public let blockReason: String?

    public var id: String { deviceId }

    public init(
        deviceId: String,
        vendor: String,
        model: String,
        transport: String,
        firmwareVersion: String,
        appVersion: String? = nil,
        versionAllowed: Bool,
        blockReason: String? = nil
    ) {
        self.deviceId = deviceId
        self.vendor = vendor
        self.model = model
        self.transport = transport
        self.firmwareVersion = firmwareVersion
        self.appVersion = appVersion
        self.versionAllowed = versionAllowed
        self.blockReason = blockReason
    }

    public var displayName: String {
        switch (vendor.lowercased(), model.lowercased()) {
        case ("ledger", "nano_s_plus"): "Ledger Nano S Plus"
        case ("ledger", "nano_x"): "Ledger Nano X"
        case ("ledger", "stax"): "Ledger Stax"
        case ("ledger", "flex"): "Ledger Flex"
        case ("ledger", "nano_s"): "Ledger Nano S (EOL)"
        case ("trezor", "trezor_one"): "Trezor Model One"
        case ("trezor", "trezor_model_t"): "Trezor Model T"
        case ("trezor", "trezor_safe_3"): "Trezor Safe 3"
        case ("trezor", "trezor_safe_5"): "Trezor Safe 5"
        default: "\(vendor.capitalized) \(model)"
        }
    }
}

public struct HardwareDevicesRequest: Codable, Hashable, Sendable {
    public let accountIndex: UInt32

    public init(accountIndex: UInt32 = 0) {
        self.accountIndex = accountIndex
    }

    public func encodeRPC() throws -> Data {
        try ShieldedWalletPhase2Codec.encoder().encode(self)
    }
}

public struct HardwareDevicesResponse: Codable, Hashable, Sendable {
    public let usbOnly: Bool
    public let bluetoothBlocked: Bool
    public let custodyModel: String
    public let challengeMessage: String
    public let derivationPath: String
    public let minimumVersions: HardwareMinimumVersions
    public let devices: [HardwareDeviceInfo]
    public let disclosureSummary: String

    public static func decodeRPC(_ data: Data) throws -> HardwareDevicesResponse {
        try ShieldedWalletPhase2Codec.decoder().decode(HardwareDevicesResponse.self, from: data)
    }
}

public struct HardwareDeriveWalletRequest: Codable, Hashable, Sendable {
    public let vendor: String
    public let model: String
    public let transport: String
    public let firmwareVersion: String
    public let appVersion: String?
    public let accountIndex: UInt32
    public let deviceAddress: String
    public let signatureHex: String
    public let disclosureAcknowledged: Bool

    public init(
        vendor: String,
        model: String,
        transport: String,
        firmwareVersion: String,
        appVersion: String? = nil,
        accountIndex: UInt32 = 0,
        deviceAddress: String,
        signatureHex: String,
        disclosureAcknowledged: Bool
    ) {
        self.vendor = vendor
        self.model = model
        self.transport = transport
        self.firmwareVersion = firmwareVersion
        self.appVersion = appVersion
        self.accountIndex = accountIndex
        self.deviceAddress = deviceAddress
        self.signatureHex = signatureHex
        self.disclosureAcknowledged = disclosureAcknowledged
    }

    public func encodeRPC() throws -> Data {
        try ShieldedWalletPhase2Codec.encoder().encode(self)
    }
}

public struct HardwareDeriveWalletResponse: Codable, Hashable, Sendable {
    public let phrase: String
    public let walletID: String
    public let privateAddress: String
    public let publicAddress: String
    public let custodyModel: String
    public let vendor: String
    public let model: String
    public let transport: String
    public let firmwareVersion: String
    public let appVersion: String?
    public let accountIndex: UInt32
    public let derivationPath: String
    public let deviceAddress: String
    public let disclosureSummary: String

    public static func decodeRPC(_ data: Data) throws -> HardwareDeriveWalletResponse {
        try ShieldedWalletPhase2Codec.decoder().decode(HardwareDeriveWalletResponse.self, from: data)
    }
}

/// Non-secret custody metadata persisted alongside a hardware-derived wallet so the
/// UI can honestly display its custody posture and hardware derivation details.
public struct HardwareCustodyMetadata: Codable, Hashable, Sendable {
    public let custodyModel: String
    public let vendor: String
    public let model: String
    public let transport: String
    public let firmwareVersion: String
    public let appVersion: String?
    public let accountIndex: UInt32
    public let derivationPath: String
    public let deviceAddress: String
    public let secureEnclaveWrapped: Bool

    public init(
        custodyModel: String = ShieldedHardwareDisclosure.custodyModel,
        vendor: String,
        model: String,
        transport: String = "usb_hid",
        firmwareVersion: String,
        appVersion: String?,
        accountIndex: UInt32,
        derivationPath: String,
        deviceAddress: String,
        secureEnclaveWrapped: Bool
    ) {
        self.custodyModel = custodyModel
        self.vendor = vendor
        self.model = model
        self.transport = transport
        self.firmwareVersion = firmwareVersion
        self.appVersion = appVersion
        self.accountIndex = accountIndex
        self.derivationPath = derivationPath
        self.deviceAddress = deviceAddress
        self.secureEnclaveWrapped = secureEnclaveWrapped
    }

    public var badgeLabel: String {
        let wrap = secureEnclaveWrapped ? "Secure Enclave" : "Touch ID Keychain"
        return "USB \(vendor.capitalized)-Derived · \(wrap)"
    }
}

// MARK: - Ledger USB HID 64-Byte APDU Framing & Trezor Wire Framing

public enum LedgerHIDFramer {
    public static let channel: UInt16 = 0x0101
    public static let tagAPDU: UInt8 = 0x05
    public static let packetSize = 64

    /// Ledger Ethereum `GET_APP_CONFIGURATION` APDU (`E0 06 00 00 00`).
    public static var getAppConfigurationAPDU: Data {
        Data([0xE0, 0x06, 0x00, 0x00, 0x00])
    }

    /// Parses `[flags, major, minor, patch, 0x90, 0x00]` into a verified `HardwareSemVer`.
    public static func parseAppConfigurationResponse(_ response: Data) -> HardwareSemVer? {
        guard response.count >= 6 else { return nil }
        let sw1 = response[response.count - 2]
        let sw2 = response[response.count - 1]
        guard sw1 == 0x90, sw2 == 0x00 else { return nil }
        let ver = HardwareSemVer(
            major: UInt16(response[1]),
            minor: UInt16(response[2]),
            patch: UInt16(response[3])
        )
        return (ver.major == 0 && ver.minor == 0 && ver.patch == 0) ? nil : ver
    }

    /// Encodes BIP-32 path `m/44'/60'/0'/0/<accountIndex>` in Ledger Ethereum format.
    public static func encodeEthBip32Path(accountIndex: UInt32) -> Data {
        let path: [UInt32] = [44 | 0x8000_0000, 60 | 0x8000_0000, 0x8000_0000, 0, accountIndex]
        var out = Data([UInt8(path.count)])
        for component in path {
            var big = component.bigEndian
            withUnsafeBytes(of: &big) { out.append(contentsOf: $0) }
        }
        return out
    }

    /// Builds Ledger Ethereum `GET_PUBLIC_KEY` (`INS=0x02`) APDU.
    public static func getPublicKeyAPDU(accountIndex: UInt32, displayOnDevice: Bool = false) -> Data {
        let payload = encodeEthBip32Path(accountIndex: accountIndex)
        var apdu = Data([0xE0, 0x02, displayOnDevice ? 0x01 : 0x00, 0x00, UInt8(payload.count)])
        apdu.append(payload)
        return apdu
    }

    /// Builds Ledger Ethereum `SIGN_PERSONAL_MESSAGE` (`INS=0x08`) APDU chunk(s).
    public static func signPersonalMessageAPDUs(accountIndex: UInt32, message: String) -> [Data] {
        let msgBytes = Data(message.utf8)
        var payload = encodeEthBip32Path(accountIndex: accountIndex)
        var lenBE = UInt32(msgBytes.count).bigEndian
        withUnsafeBytes(of: &lenBE) { payload.append(contentsOf: $0) }
        payload.append(msgBytes)

        var apdus: [Data] = []
        var offset = 0
        var idx = 0
        while offset < payload.count {
            let end = min(offset + 255, payload.count)
            let chunk = payload[offset..<end]
            let p1: UInt8 = idx == 0 ? 0x00 : 0x80
            var apdu = Data([0xE0, 0x08, p1, 0x00, UInt8(chunk.count)])
            apdu.append(chunk)
            apdus.append(apdu)
            offset = end
            idx += 1
        }
        return apdus
    }

    /// Frames an APDU into canonical 64-byte Ledger USB HID packets.
    public static func frameHIDPackets(apdu: Data) -> [Data] {
        var packets: [Data] = []
        var seq: UInt16 = 0
        var offset = 0
        while offset < apdu.count || seq == 0 {
            var pkt = Data(repeating: 0, count: packetSize)
            pkt[0] = UInt8((channel >> 8) & 0xFF)
            pkt[1] = UInt8(channel & 0xFF)
            pkt[2] = tagAPDU
            pkt[3] = UInt8((seq >> 8) & 0xFF)
            pkt[4] = UInt8(seq & 0xFF)
            let start: Int
            if seq == 0 {
                let len = UInt16(apdu.count)
                pkt[5] = UInt8((len >> 8) & 0xFF)
                pkt[6] = UInt8(len & 0xFF)
                start = 7
            } else {
                start = 5
            }
            let take = min(packetSize - start, max(0, apdu.count - offset))
            if take > 0 {
                pkt.replaceSubrange(start..<(start + take), with: apdu[offset..<(offset + take)])
            }
            packets.append(pkt)
            offset += take
            seq += 1
            if offset >= apdu.count { break }
        }
        return packets
    }

    /// Reassembles canonical 64-byte Ledger USB HID packets back into the APDU payload.
    public static func unframeHIDPackets(_ packets: [Data]) -> Data? {
        guard let first = packets.first, first.count == packetSize else { return nil }
        guard first[0] == UInt8((channel >> 8) & 0xFF),
              first[1] == UInt8(channel & 0xFF),
              first[2] == tagAPDU,
              first[3] == 0,
              first[4] == 0
        else { return nil }
        let totalLen = (Int(first[5]) << 8) | Int(first[6])
        var out = Data()
        out.reserveCapacity(totalLen)
        for (idx, pkt) in packets.enumerated() {
            guard pkt.count == packetSize else { return nil }
            let seq = (Int(pkt[3]) << 8) | Int(pkt[4])
            guard seq == idx else { return nil }
            let start = idx == 0 ? 7 : 5
            let remaining = totalLen - out.count
            let take = min(packetSize - start, remaining)
            if take > 0 {
                out.append(pkt[start..<(start + take)])
            }
            if out.count == totalLen { break }
        }
        return out.count == totalLen ? out : nil
    }
}

public enum TrezorWireFramer {
    public static let packetSize = 64

    /// Frames a Trezor protobuf wire message into canonical 64-byte `?##` USB HID packets.
    public static func frameWireMessage(messageType: UInt16, payload: Data) -> [Data] {
        var wire = Data([0x23, 0x23]) // "##"
        var typeBE = messageType.bigEndian
        var lenBE = UInt32(payload.count).bigEndian
        withUnsafeBytes(of: &typeBE) { wire.append(contentsOf: $0) }
        withUnsafeBytes(of: &lenBE) { wire.append(contentsOf: $0) }
        wire.append(payload)

        var packets: [Data] = []
        var offset = 0
        while offset < wire.count {
            var pkt = Data(repeating: 0, count: packetSize)
            pkt[0] = 0x3F // "?"
            let take = min(packetSize - 1, wire.count - offset)
            pkt.replaceSubrange(1..<(1 + take), with: wire[offset..<(offset + take)])
            packets.append(pkt)
            offset += take
        }
        return packets
    }
}

// MARK: - Apple Silicon Touch ID / Secure Enclave Envelope Wrapper

/// Versioned envelope wrapping a hardware-derived shielded wallet secret.
/// When the host Apple Silicon Mac has Secure Enclave available, the plaintext is
/// sealed via `eciesEncryptionCofactorX963SHA256AESGCM` under a Secure Enclave
/// `secp256r1` private key guarded by `biometryCurrentSet | devicePasscode`.
public struct ShieldedSecureEnclaveEnvelope: Codable, Equatable, Sendable {
    public static let formatVersion = 1

    public let version: Int
    public let wrappedWithSecureEnclave: Bool
    public let keyTag: String
    public let ciphertextBase64: String
    public let metadata: HardwareCustodyMetadata

    public init(
        wrappedWithSecureEnclave: Bool,
        keyTag: String,
        ciphertextBase64: String,
        metadata: HardwareCustodyMetadata
    ) {
        self.version = Self.formatVersion
        self.wrappedWithSecureEnclave = wrappedWithSecureEnclave
        self.keyTag = keyTag
        self.ciphertextBase64 = ciphertextBase64
        self.metadata = metadata
    }
}

public enum ShieldedSecureEnclaveWrapper {
    public static let algorithm: SecKeyAlgorithm = .eciesEncryptionCofactorX963SHA256AESGCM

    /// Returns `true` when Apple Secure Enclave P-256 hardware is supported on this Mac.
    public static var isHardwareSecureEnclaveAvailable: Bool {
        CryptoKit.SecureEnclave.isAvailable
    }

    /// Creates or loads a non-exportable Secure Enclave P-256 key guarded by
    /// Touch ID / macOS device passcode (`biometryCurrentSet | devicePasscode`)
    /// and seals `plaintext` using ECIES-X963-SHA256-AESGCM.
    public static func sealWithSecureEnclave(
        plaintext: Data,
        keyTag: String,
        metadata: HardwareCustodyMetadata
    ) throws -> ShieldedSecureEnclaveEnvelope {
        guard isHardwareSecureEnclaveAvailable else {
            throw ShieldedWalletProblem(message: "Secure Enclave is unavailable on this Mac.")
        }
        let privateKey = try loadOrCreateSecureEnclaveKey(tag: keyTag)
        guard let publicKey = SecKeyCopyPublicKey(privateKey),
              SecKeyIsAlgorithmSupported(publicKey, .encrypt, algorithm)
        else {
            throw ShieldedWalletProblem(message: "Secure Enclave encryption is unavailable.")
        }
        var cfError: Unmanaged<CFError>?
        guard let encrypted = SecKeyCreateEncryptedData(publicKey, algorithm, plaintext as CFData, &cfError) as Data? else {
            throw ShieldedWalletProblem(message: "Secure Enclave failed to wrap the hardware-derived key.")
        }
        return ShieldedSecureEnclaveEnvelope(
            wrappedWithSecureEnclave: true,
            keyTag: keyTag,
            ciphertextBase64: encrypted.base64EncodedString(),
            metadata: metadata
        )
    }

    /// Unwraps a Secure Enclave ECIES envelope (triggers Touch ID / macOS device passcode).
    public static func openWithSecureEnclave(
        _ envelope: ShieldedSecureEnclaveEnvelope
    ) throws -> Data {
        guard envelope.wrappedWithSecureEnclave,
              let ciphertext = Data(base64Encoded: envelope.ciphertextBase64)
        else {
            throw ShieldedWalletProblem.unreadable
        }
        let privateKey = try loadOrCreateSecureEnclaveKey(tag: envelope.keyTag)
        var cfError: Unmanaged<CFError>?
        guard let decrypted = SecKeyCreateDecryptedData(privateKey, algorithm, ciphertext as CFData, &cfError) as Data? else {
            throw ShieldedWalletProblem.authenticationCancelled
        }
        return decrypted
    }

    /// Removes the Secure Enclave private key for `keyTag` when forgetting the wallet.
    public static func deleteSecureEnclaveKey(tag: String) {
        let query: [String: Any] = [
            kSecClass as String: kSecClassKey,
            kSecAttrApplicationTag as String: Data(tag.utf8),
            kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom,
        ]
        _ = SecItemDelete(query as CFDictionary)
    }

    private static func loadOrCreateSecureEnclaveKey(tag: String) throws -> SecKey {
        let tagData = Data(tag.utf8)
        let query: [String: Any] = [
            kSecClass as String: kSecClassKey,
            kSecAttrApplicationTag as String: tagData,
            kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom,
            kSecReturnRef as String: true,
        ]
        var existing: CFTypeRef?
        if SecItemCopyMatching(query as CFDictionary, &existing) == errSecSuccess, let existing {
            return existing as! SecKey
        }

        var accessError: Unmanaged<CFError>?
        guard let access = SecAccessControlCreateWithFlags(
            kCFAllocatorDefault,
            kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
            [.privateKeyUsage, .or, .biometryCurrentSet, .devicePasscode],
            &accessError
        ) else {
            throw ShieldedWalletProblem.keychain
        }

        let attributes: [String: Any] = [
            kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom,
            kSecAttrKeySizeInBits as String: 256,
            kSecAttrTokenID as String: kSecAttrTokenIDSecureEnclave,
            kSecPrivateKeyAttrs as String: [
                kSecAttrIsPermanent as String: true,
                kSecAttrApplicationTag as String: tagData,
                kSecAttrAccessControl as String: access,
            ],
        ]
        var createError: Unmanaged<CFError>?
        guard let key = SecKeyCreateRandomKey(attributes as CFDictionary, &createError) else {
            throw ShieldedWalletProblem.keychain
        }
        return key
    }
}
#endif
