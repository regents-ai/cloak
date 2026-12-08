import CryptoKit
import Foundation
import Security

public enum ShieldedHardwareDisclosure {
    public static let custodyModel = "hardware_derived_software"
    public static let summary = "Hardware-derived software custody: your Ledger or Trezor signs a one-time USB message to deterministically derive your RAILGUN 0zk wallet. Derived 0zk spending keys are stored encrypted on this device; this is NOT on-device 0zk signing."
    public static let detailedNotice = "Because RAILGUN Groth16 zero-knowledge proofs cannot yet execute inside Ledger or Trezor secure elements, Cloak uses your USB hardware wallet to sign a one-time domain-separated message and deterministically derive your 0zk keys. Your hardware wallet's root seed phrase never leaves the device, but derived 0zk spending happens in software on this Mac (protected at rest by Secure Enclave / Touch ID Keychain wrapping)."
    public static func challengeMessage(accountIndex: UInt32) -> String { "Cloak Shielded Wallet Key Derivation v1\nAccount: \(accountIndex)\nChain: RAILGUN 0zk\nOnly sign this message in Cloak to derive your shielded wallet viewing and spending keys." }
    public static func derivationPath(accountIndex: UInt32) -> String { "m/44'/60'/0'/0/\(accountIndex)" }
}

public struct HardwareSemVer: Equatable, Comparable, Hashable, Sendable, CustomStringConvertible {
    public let major, minor, patch: UInt16
    public init(major: UInt16, minor: UInt16, patch: UInt16) { self.major = major; self.minor = minor; self.patch = patch }

    public init?(parsing raw: String) {
        var s = raw.trimmingCharacters(in: .whitespacesAndNewlines); if s.hasPrefix("v") || s.hasPrefix("V") { s.removeFirst() }
        let p = s.split(separator: ".", omittingEmptySubsequences: false)
        guard p.count == 3, p.allSatisfy({ !$0.isEmpty && $0.utf8.allSatisfy((48...57).contains) }),
              let ma = UInt16(p[0]), let mi = UInt16(p[1]), let pa = UInt16(p[2]), !(ma == 0 && mi == 0 && pa == 0) else { return nil }
        major = ma; minor = mi; patch = pa
    }
    public var description: String { "\(major).\(minor).\(patch)" }
    public static func < (lhs: Self, rhs: Self) -> Bool { (lhs.major, lhs.minor, lhs.patch) < (rhs.major, rhs.minor, rhs.patch) }
}

public enum ShieldedHardwarePolicy {
    public static let minLedgerEthereumApp = HardwareSemVer(major: 1, minor: 11, patch: 0), minLedgerNanoSPlus = HardwareSemVer(major: 1, minor: 1, patch: 0)
    public static let minLedgerNanoX = HardwareSemVer(major: 2, minor: 2, patch: 3), minLedgerStax = HardwareSemVer(major: 1, minor: 3, patch: 0), minLedgerFlex = HardwareSemVer(major: 1, minor: 1, patch: 0)
    public static let minTrezorOne = HardwareSemVer(major: 1, minor: 12, patch: 1), minTrezorModelT = HardwareSemVer(major: 2, minor: 6, patch: 4)
    public static let minTrezorSafe3 = HardwareSemVer(major: 2, minor: 7, patch: 0), minTrezorSafe5 = HardwareSemVer(major: 2, minor: 7, patch: 0)
    public static let ledgerUSBVendorID: Int = 0x2C97
    public static let trezorUSBVendorIDs: Set<Int> = [0x1209, 0x534C]

    public enum Decision: Equatable, Sendable {
        case allowed(vendor: String, model: String, firmware: HardwareSemVer, app: HardwareSemVer?), blocked(reason: String)
        public var isAllowed: Bool { if case .allowed = self { true } else { false } }
        public var blockReason: String? { if case .blocked(let r) = self { r } else { nil } }
    }

    public static func evaluate(vendor rawVendor: String, model rawModel: String, transport rawTransport: String, firmwareVersion rawFirmware: String, appVersion rawApp: String?) -> Decision {
        guard rawTransport.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "usb_hid" else {
            return .blocked(reason: "Hardware custody requires a direct USB connection. Bluetooth and wireless transports are blocked.")
        }
        let vendor = rawVendor.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let model = rawModel.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().replacingOccurrences(of: "-", with: "_").replacingOccurrences(of: " ", with: "_")
        guard let fw = HardwareSemVer(parsing: rawFirmware) else { return .blocked(reason: "Hardware firmware version could not be verified. Update device firmware and retry.") }
        switch vendor {
        case "ledger":
            if model == "nano_s" { return .blocked(reason: "Legacy Ledger Nano S firmware is end-of-life and blocked for hardware-derived custody.") }
            guard let minFw = ["nano_s_plus": minLedgerNanoSPlus, "nano_x": minLedgerNanoX, "stax": minLedgerStax, "flex": minLedgerFlex][model] else { return .blocked(reason: "Unsupported or unrecognized Ledger hardware model.") }
            guard fw >= minFw else { return .blocked(reason: "Ledger \(model) firmware \(fw) is below the minimum safe version \(minFw).") }
            guard let appStr = rawApp?.trimmingCharacters(in: .whitespacesAndNewlines), !appStr.isEmpty else { return .blocked(reason: "Ledger Ethereum app version is required and must be >= \(minLedgerEthereumApp).") }
            guard let app = HardwareSemVer(parsing: appStr) else { return .blocked(reason: "Ledger Ethereum app version could not be verified.") }
            guard app >= minLedgerEthereumApp else { return .blocked(reason: "Ledger Ethereum app version \(app) is blocked (minimum safe version is \(minLedgerEthereumApp)).") }
            return .allowed(vendor: vendor, model: model, firmware: fw, app: app)
        case "trezor":
            let trezorMap: [String: (String, HardwareSemVer)] = [
                "trezor_one": ("trezor_one", minTrezorOne), "one": ("trezor_one", minTrezorOne), "trezor_model_t": ("trezor_model_t", minTrezorModelT), "model_t": ("trezor_model_t", minTrezorModelT),
                "trezor_safe_3": ("trezor_safe_3", minTrezorSafe3), "safe_3": ("trezor_safe_3", minTrezorSafe3), "trezor_safe_5": ("trezor_safe_5", minTrezorSafe5), "safe_5": ("trezor_safe_5", minTrezorSafe5),
            ]
            guard let (canon, minFw) = trezorMap[model] else { return .blocked(reason: "Unsupported or unrecognized Trezor hardware model.") }
            guard fw >= minFw else { return .blocked(reason: "Trezor \(canon) firmware \(fw) is below the minimum safe version \(minFw).") }
            return .allowed(vendor: vendor, model: canon, firmware: fw, app: rawApp.flatMap(HardwareSemVer.init(parsing:)))
        default: return .blocked(reason: "Only USB Ledger and Trezor devices are supported for hardware-derived custody.")
        }
    }
}

public struct HardwareMinimumVersions: Codable, Hashable, Sendable {
    public let ledgerEthereumApp, ledgerNanoSPlus, ledgerNanoX, ledgerStax, ledgerFlex, trezorOne, trezorModelT, trezorSafe3, trezorSafe5: String
    public static let current = Self(
        ledgerEthereumApp: ShieldedHardwarePolicy.minLedgerEthereumApp.description, ledgerNanoSPlus: ShieldedHardwarePolicy.minLedgerNanoSPlus.description,
        ledgerNanoX: ShieldedHardwarePolicy.minLedgerNanoX.description, ledgerStax: ShieldedHardwarePolicy.minLedgerStax.description,
        ledgerFlex: ShieldedHardwarePolicy.minLedgerFlex.description, trezorOne: ShieldedHardwarePolicy.minTrezorOne.description,
        trezorModelT: ShieldedHardwarePolicy.minTrezorModelT.description, trezorSafe3: ShieldedHardwarePolicy.minTrezorSafe3.description, trezorSafe5: ShieldedHardwarePolicy.minTrezorSafe5.description)
}

public struct HardwareDeviceInfo: Codable, Hashable, Sendable, Identifiable {
    public let deviceId, vendor, model, transport, firmwareVersion: String; public let appVersion: String?; public let versionAllowed: Bool; public let blockReason: String?
    public var id: String { deviceId }
    public init(deviceId: String, vendor: String, model: String, transport: String, firmwareVersion: String, appVersion: String? = nil, versionAllowed: Bool, blockReason: String? = nil) {
        self.deviceId = deviceId; self.vendor = vendor; self.model = model; self.transport = transport
        self.firmwareVersion = firmwareVersion; self.appVersion = appVersion; self.versionAllowed = versionAllowed; self.blockReason = blockReason
    }
    public var displayName: String {
        switch (vendor.lowercased(), model.lowercased()) {
        case ("ledger", "nano_s_plus"): "Ledger Nano S Plus"; case ("ledger", "nano_x"): "Ledger Nano X"; case ("ledger", "stax"): "Ledger Stax"; case ("ledger", "flex"): "Ledger Flex"; case ("ledger", "nano_s"): "Ledger Nano S (EOL)"
        case ("trezor", "trezor_one"): "Trezor Model One"; case ("trezor", "trezor_model_t"): "Trezor Model T"; case ("trezor", "trezor_safe_3"): "Trezor Safe 3"; case ("trezor", "trezor_safe_5"): "Trezor Safe 5"
        default: "\(vendor.capitalized) \(model)"
        }
    }
}

public struct HardwareDevicesRequest: ShieldedRPCModel, Hashable, Sendable { public let accountIndex: UInt32; public init(accountIndex: UInt32 = 0) { self.accountIndex = accountIndex } }

public struct HardwareDevicesResponse: ShieldedRPCModel, Hashable, Sendable {
    public let usbOnly, bluetoothBlocked: Bool; public let custodyModel, challengeMessage, derivationPath: String
    public let minimumVersions: HardwareMinimumVersions; public let devices: [HardwareDeviceInfo]; public let disclosureSummary: String
}

public struct HardwareDeriveWalletRequest: ShieldedRPCModel, Hashable, Sendable {
    public let vendor, model, transport, firmwareVersion: String; public let appVersion: String?; public let accountIndex: UInt32
    public let deviceAddress, signatureHex: String; public let disclosureAcknowledged: Bool
    public init(vendor: String, model: String, transport: String, firmwareVersion: String, appVersion: String? = nil, accountIndex: UInt32 = 0, deviceAddress: String, signatureHex: String, disclosureAcknowledged: Bool) {
        self.vendor = vendor; self.model = model; self.transport = transport; self.firmwareVersion = firmwareVersion; self.appVersion = appVersion
        self.accountIndex = accountIndex; self.deviceAddress = deviceAddress; self.signatureHex = signatureHex; self.disclosureAcknowledged = disclosureAcknowledged
    }
}

public struct HardwareDeriveWalletResponse: ShieldedRPCModel, Hashable, Sendable {
    public let phrase, walletID, privateAddress, publicAddress, custodyModel, vendor, model, transport, firmwareVersion: String
    public let appVersion: String?; public let accountIndex: UInt32; public let derivationPath, deviceAddress, disclosureSummary: String
}

public struct HardwareCustodyMetadata: Codable, Hashable, Sendable {
    public let custodyModel, vendor, model, transport, firmwareVersion: String; public let appVersion: String?
    public let accountIndex: UInt32; public let derivationPath, deviceAddress: String; public let secureEnclaveWrapped: Bool
    public init(custodyModel: String = ShieldedHardwareDisclosure.custodyModel, vendor: String, model: String, transport: String = "usb_hid", firmwareVersion: String, appVersion: String?, accountIndex: UInt32, derivationPath: String, deviceAddress: String, secureEnclaveWrapped: Bool) {
        self.custodyModel = custodyModel; self.vendor = vendor; self.model = model; self.transport = transport; self.firmwareVersion = firmwareVersion
        self.appVersion = appVersion; self.accountIndex = accountIndex; self.derivationPath = derivationPath; self.deviceAddress = deviceAddress; self.secureEnclaveWrapped = secureEnclaveWrapped
    }
    public var badgeLabel: String { "USB \(vendor.capitalized)-Derived · \(secureEnclaveWrapped ? "Secure Enclave" : "Touch ID Keychain")" }
}

public enum LedgerHIDFramer {
    public static let channel: UInt16 = 0x0101; public static let tagAPDU: UInt8 = 0x05; public static let packetSize = 64
    public static var getAppConfigurationAPDU: Data { Data([0xE0, 0x06, 0x00, 0x00, 0x00]) }

    public static func parseAppConfigurationResponse(_ r: Data) -> HardwareSemVer? {
        guard r.count >= 6, r[r.count - 2] == 0x90, r[r.count - 1] == 0x00 else { return nil }
        let v = HardwareSemVer(major: UInt16(r[1]), minor: UInt16(r[2]), patch: UInt16(r[3]))
        return (v.major == 0 && v.minor == 0 && v.patch == 0) ? nil : v
    }

    public static func encodeEthBip32Path(accountIndex: UInt32) -> Data {
        let path: [UInt32] = [44 | 0x8000_0000, 60 | 0x8000_0000, 0x8000_0000, 0, accountIndex]; var out = Data([UInt8(path.count)])
        for c in path { var big = c.bigEndian; withUnsafeBytes(of: &big) { out.append(contentsOf: $0) } }
        return out
    }

    public static func getPublicKeyAPDU(accountIndex: UInt32, displayOnDevice: Bool = false) -> Data {
        let p = encodeEthBip32Path(accountIndex: accountIndex); return Data([0xE0, 0x02, displayOnDevice ? 0x01 : 0x00, 0x00, UInt8(p.count)]) + p
    }

    public static func signPersonalMessageAPDUs(accountIndex: UInt32, message: String) -> [Data] {
        let msg = Data(message.utf8); var payload = encodeEthBip32Path(accountIndex: accountIndex), lenBE = UInt32(msg.count).bigEndian
        withUnsafeBytes(of: &lenBE) { payload.append(contentsOf: $0) }; payload.append(msg)
        var apdus: [Data] = [], offset = 0, idx = 0
        while offset < payload.count {
            let end = min(offset + 255, payload.count), chunk = payload[offset..<end]
            apdus.append(Data([0xE0, 0x08, idx == 0 ? 0x00 : 0x80, 0x00, UInt8(chunk.count)]) + chunk); offset = end; idx += 1
        }
        return apdus
    }

    public static func frameHIDPackets(apdu: Data) -> [Data] {
        var packets: [Data] = [], seq: UInt16 = 0, offset = 0
        while offset < apdu.count || seq == 0 {
            var pkt = Data(repeating: 0, count: packetSize)
            pkt[0] = UInt8((channel >> 8) & 0xFF); pkt[1] = UInt8(channel & 0xFF); pkt[2] = tagAPDU; pkt[3] = UInt8((seq >> 8) & 0xFF); pkt[4] = UInt8(seq & 0xFF)
            let start = seq == 0 ? 7 : 5; if seq == 0 { let l = UInt16(apdu.count); pkt[5] = UInt8((l >> 8) & 0xFF); pkt[6] = UInt8(l & 0xFF) }
            let take = min(packetSize - start, max(0, apdu.count - offset))
            if take > 0 { pkt.replaceSubrange(start..<(start + take), with: apdu[offset..<(offset + take)]) }
            packets.append(pkt); offset += take; seq += 1; if offset >= apdu.count { break }
        }
        return packets
    }

    public static func unframeHIDPackets(_ packets: [Data]) -> Data? {
        guard let first = packets.first, first.count == packetSize, first[0] == UInt8((channel >> 8) & 0xFF), first[1] == UInt8(channel & 0xFF),
              first[2] == tagAPDU, first[3] == 0, first[4] == 0 else { return nil }
        let total = (Int(first[5]) << 8) | Int(first[6]); var out = Data(); out.reserveCapacity(total)
        for (i, pkt) in packets.enumerated() {
            guard pkt.count == packetSize, ((Int(pkt[3]) << 8) | Int(pkt[4])) == i else { return nil }
            let start = i == 0 ? 7 : 5, take = min(packetSize - start, total - out.count)
            if take > 0 { out.append(pkt[start..<(start + take)]) }; if out.count == total { break }
        }
        return out.count == total ? out : nil
    }
}

public enum TrezorWireFramer {
    public static let packetSize = 64
    public static func frameWireMessage(messageType: UInt16, payload: Data) -> [Data] {
        var wire = Data([0x23, 0x23]), tBE = messageType.bigEndian, lBE = UInt32(payload.count).bigEndian
        withUnsafeBytes(of: &tBE) { wire.append(contentsOf: $0) }; withUnsafeBytes(of: &lBE) { wire.append(contentsOf: $0) }; wire.append(payload)
        var packets: [Data] = [], offset = 0
        while offset < wire.count {
            var pkt = Data(repeating: 0, count: packetSize); pkt[0] = 0x3F
            let take = min(packetSize - 1, wire.count - offset)
            pkt.replaceSubrange(1..<(1 + take), with: wire[offset..<(offset + take)]); packets.append(pkt); offset += take
        }
        return packets
    }
}

public struct ShieldedSecureEnclaveEnvelope: Codable, Equatable, Sendable {
    public static let formatVersion = 1
    public let version: Int; public let wrappedWithSecureEnclave: Bool; public let keyTag, ciphertextBase64: String; public let metadata: HardwareCustodyMetadata
    public init(wrappedWithSecureEnclave: Bool, keyTag: String, ciphertextBase64: String, metadata: HardwareCustodyMetadata) {
        self.version = Self.formatVersion; self.wrappedWithSecureEnclave = wrappedWithSecureEnclave
        self.keyTag = keyTag; self.ciphertextBase64 = ciphertextBase64; self.metadata = metadata
    }
}

public enum ShieldedSecureEnclaveWrapper {
    public static let algorithm: SecKeyAlgorithm = .eciesEncryptionCofactorX963SHA256AESGCM
    public static var isHardwareSecureEnclaveAvailable: Bool { CryptoKit.SecureEnclave.isAvailable }

    public static func sealWithSecureEnclave(plaintext: Data, keyTag: String, metadata: HardwareCustodyMetadata) throws -> ShieldedSecureEnclaveEnvelope {
        guard isHardwareSecureEnclaveAvailable else { throw ShieldedWalletProblem(message: "Secure Enclave is unavailable on this Mac.") }
        let priv = try loadOrCreateSecureEnclaveKey(tag: keyTag)
        guard let pub = SecKeyCopyPublicKey(priv), SecKeyIsAlgorithmSupported(pub, .encrypt, algorithm) else { throw ShieldedWalletProblem(message: "Secure Enclave encryption is unavailable.") }
        var err: Unmanaged<CFError>?
        guard let enc = SecKeyCreateEncryptedData(pub, algorithm, plaintext as CFData, &err) as Data? else { throw ShieldedWalletProblem(message: "Secure Enclave failed to wrap the hardware-derived key.") }
        return .init(wrappedWithSecureEnclave: true, keyTag: keyTag, ciphertextBase64: enc.base64EncodedString(), metadata: metadata)
    }

    public static func openWithSecureEnclave(_ envelope: ShieldedSecureEnclaveEnvelope) throws -> Data {
        guard envelope.wrappedWithSecureEnclave, let ct = Data(base64Encoded: envelope.ciphertextBase64) else { throw ShieldedWalletProblem.unreadable }
        guard let priv = loadExistingSecureEnclaveKey(tag: envelope.keyTag) else {
            throw ShieldedWalletProblem(message: "Secure Enclave decryption key is missing or was invalidated on this Mac. Re-derive from your USB hardware device.")
        }
        var err: Unmanaged<CFError>?
        guard let dec = SecKeyCreateDecryptedData(priv, algorithm, ct as CFData, &err) as Data? else { throw ShieldedWalletProblem.authenticationCancelled }
        return dec
    }

    public static func deleteSecureEnclaveKey(tag: String) {
        _ = SecItemDelete([kSecClass as String: kSecClassKey, kSecAttrApplicationTag as String: Data(tag.utf8), kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom] as CFDictionary)
    }

    private static func loadExistingSecureEnclaveKey(tag: String) -> SecKey? {
        var existing: CFTypeRef?
        guard SecItemCopyMatching([kSecClass as String: kSecClassKey, kSecAttrApplicationTag as String: Data(tag.utf8), kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom, kSecReturnRef as String: true] as CFDictionary, &existing) == errSecSuccess, let existing else { return nil }
        return (existing as! SecKey)
    }

    private static func loadOrCreateSecureEnclaveKey(tag: String) throws -> SecKey {
        if let existing = loadExistingSecureEnclaveKey(tag: tag) { return existing }
        let tagData = Data(tag.utf8)
        var accessErr: Unmanaged<CFError>?, createErr: Unmanaged<CFError>?
        guard let access = SecAccessControlCreateWithFlags(kCFAllocatorDefault, kSecAttrAccessibleWhenUnlockedThisDeviceOnly, [.privateKeyUsage, .or, .biometryCurrentSet, .devicePasscode], &accessErr) else { throw ShieldedWalletProblem.keychain }
        let attrs: [String: Any] = [
            kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom, kSecAttrKeySizeInBits as String: 256, kSecAttrTokenID as String: kSecAttrTokenIDSecureEnclave,
            kSecPrivateKeyAttrs as String: [kSecAttrIsPermanent as String: true, kSecAttrApplicationTag as String: tagData, kSecAttrAccessControl as String: access],
        ]
        guard let key = SecKeyCreateRandomKey(attrs as CFDictionary, &createErr) else { throw ShieldedWalletProblem.keychain }
        return key
    }
}
