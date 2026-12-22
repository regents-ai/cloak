import CryptoKit
import Foundation
import Security

public enum ShieldedHardwareDisclosure {
    public static let custodyModel = "hardware_derived_software"
    public static let summary = "Hardware-derived software custody: your Ledger or Trezor signs a one-time USB message to deterministically derive your RAILGUN 0zk wallet. Derived 0zk spending keys are stored encrypted on this device; this is NOT on-device 0zk signing. Physical USB signing has not yet been independently verified on real hardware."
    public static let txSigningNotice = "On-device USB HID transaction and typed-data signing is bound to Cloak Clear-Signing review hashes and verified with mock USB HID unit tests. Physical USB Ledger and Trezor transaction signing has NOT yet been independently verified on real hardware devices."
    public static let detailedNotice = "Because RAILGUN Groth16 zero-knowledge proofs cannot yet execute inside Ledger or Trezor secure elements, Cloak uses your USB hardware wallet to sign a one-time domain-separated message and deterministically derive your 0zk keys. Your hardware wallet's root seed phrase never leaves the device, but derived 0zk spending happens in software on this Mac (protected at rest by Secure Enclave / Touch ID Keychain wrapping). Note: physical USB signing flows have not yet been verified on real Ledger/Trezor hardware."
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
    public static let trezorPidCodesProductIDs: Set<Int> = [0x53C0, 0x53C1, 0x53C2]
    private static let ledgerModelBytes: [Int: String] = [0x00: "nano_s", 0x10: "nano_s", 0x40: "nano_x", 0x50: "nano_s_plus", 0x60: "stax", 0x70: "flex"]
    public static func identifyUSBDevice(vendorID: Int, productID: Int, productName: String = "") -> (vendor: String, model: String)? {
        if vendorID == ledgerUSBVendorID { return ("ledger", ledgerModelBytes[(productID >> 8) & 0xFF] ?? "unknown") }
        let low = productName.lowercased()
        if vendorID == 0x534C, productID == 0x0001 || low.contains("trezor") { return ("trezor", "trezor_one") }
        guard vendorID == 0x1209, trezorPidCodesProductIDs.contains(productID) else { return nil }
        return ("trezor", (low.contains("safe 5") || productID == 0x53C2) ? "trezor_safe_5" : (low.contains("safe 3") ? "trezor_safe_3" : "trezor_model_t"))
    }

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
        if vendor == "ledger" && model == "nano_s" { return .blocked(reason: "Legacy Ledger Nano S firmware is end-of-life and blocked for hardware-derived custody.") }
        guard let fw = HardwareSemVer(parsing: rawFirmware) else { return .blocked(reason: "Hardware firmware version could not be verified. Update device firmware and retry.") }
        switch vendor {
        case "ledger":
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
    public let deviceId: String
    public let vendor: String
    public let model: String
    public let transport: String
    public let firmwareVersion: String
    public let appVersion: String?
    public let versionAllowed: Bool
    public let blockReason: String?
    public let deviceAddress: String?
    public var id: String { deviceId }
    public init(
        deviceId: String,
        vendor: String,
        model: String,
        transport: String,
        firmwareVersion: String,
        appVersion: String? = nil,
        versionAllowed: Bool,
        blockReason: String? = nil,
        deviceAddress: String? = nil
    ) {
        self.deviceId = deviceId
        self.vendor = vendor
        self.model = model
        self.transport = transport
        self.firmwareVersion = firmwareVersion
        self.appVersion = appVersion
        self.versionAllowed = versionAllowed
        self.blockReason = blockReason
        self.deviceAddress = deviceAddress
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

public enum HardwareHIDUXState: Equatable, Sendable {
    case ready, disconnected, deviceLocked, wrongApp, userRejected, blindSigningDisabled, wirelessBlocked, unknownFailure
    public var userMessage: String {
        switch self {
        case .ready: "USB hardware wallet is ready."
        case .disconnected: "Your USB hardware wallet was disconnected. Reconnect it directly by USB cable and click Rescan USB."
        case .deviceLocked: "Your hardware wallet is locked. Enter your PIN on the device and try again."
        case .wrongApp: "Open the Ethereum app on your Ledger device, then try again."
        case .userRejected: "Signing was cancelled on your hardware wallet. Try again when ready."
        case .blindSigningDisabled: "Enable blind signing or contract data in your Ledger Ethereum app settings, then retry."
        case .wirelessBlocked: "Hardware custody requires a direct USB cable. Bluetooth and NFC connections are blocked."
        case .unknownFailure: "Your USB hardware wallet couldn’t complete the request. Reconnect by USB and retry."
        }
    }
    public static func classify(statusWord sw: UInt16) -> Self {
        switch sw {
        case 0x9000: .ready
        case 0x6B0C, 0x5515, 0x6982: .deviceLocked
        case 0x6985: .userRejected
        case 0x6D00, 0x6E00, 0x6511, 0x6700: .wrongApp
        case 0x6A80: .blindSigningDisabled
        default: .unknownFailure
        }
    }
    public static func classify(apduResponse response: Data?) -> Self {
        guard let response, response.count >= 2 else { return .disconnected }
        return classify(statusWord: (UInt16(response[response.count - 2]) << 8) | UInt16(response[response.count - 1]))
    }
    public static func friendlyMessage(for rawMessage: String) -> String {
        let low = rawMessage.lowercased()
        let hasApduContext = low.range(of: #"\b(?:apdu|status|sw|ledger|hid|error)\b"#, options: .regularExpression) != nil
        if hasApduContext,
           let r = low.range(of: #"\b0x[0-9a-f]{4}\b"#, options: .regularExpression),
           let sw = UInt16(low[r].dropFirst(2), radix: 16) {
            let state = classify(statusWord: sw)
            if state != .unknownFailure && state != .ready { return state.userMessage }
        }
        let rules: [(String, Self)] = [
            (#"\b(?:bluetooth|ble|nfc)\b"#, .wirelessBlocked),
            (#"\blocked\b"#, .deviceLocked),
            (#"\brejected\b|denied by user"#, .userRejected),
            (#"wrong app"#, .wrongApp),
            (#"blind signing"#, .blindSigningDisabled),
            (#"\b(?:disconnect\w*|unplug\w*)\b|no such device"#, .disconnected),
        ]
        return rules.first { low.range(of: $0.0, options: .regularExpression) != nil }?.1.userMessage ?? rawMessage
    }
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

    private static func chunkAPDUs(ins: UInt8, payload: Data) -> [Data] {
        var apdus: [Data] = []
        var offset = 0
        var idx = 0
        while offset < payload.count {
            let end = min(offset + 255, payload.count)
            let chunk = payload[offset..<end]
            let p1: UInt8 = idx == 0 ? 0x00 : 0x80
            apdus.append(Data([0xE0, ins, p1, 0x00, UInt8(chunk.count)]) + chunk)
            offset = end
            idx += 1
        }
        return apdus
    }

    public static func signPersonalMessageAPDUs(accountIndex: UInt32, message: String) -> [Data] {
        let msg = Data(message.utf8)
        var payload = encodeEthBip32Path(accountIndex: accountIndex)
        var lenBE = UInt32(msg.count).bigEndian
        withUnsafeBytes(of: &lenBE) { payload.append(contentsOf: $0) }
        payload.append(msg)
        return chunkAPDUs(ins: 0x08, payload: payload)
    }

    public static func signTransactionAPDUs(accountIndex: UInt32, unsignedEip1559: Data) -> [Data]? {
        guard unsignedEip1559.first == 0x02 else {
            return nil
        }
        let payload = encodeEthBip32Path(accountIndex: accountIndex) + unsignedEip1559
        return chunkAPDUs(ins: 0x04, payload: payload)
    }

    public static func signEIP712APDU(
        accountIndex: UInt32,
        domainHash: Data,
        messageHash: Data
    ) -> Data? {
        guard domainHash.count == 32, messageHash.count == 32 else {
            return nil
        }
        let payload = encodeEthBip32Path(accountIndex: accountIndex) + domainHash + messageHash
        return chunkAPDUs(ins: 0x0C, payload: payload).first
    }

    public static func parseSignatureResponse(_ response: Data) -> Data? {
        guard response.count == 67, response[65] == 0x90, response[66] == 0x00 else {
            return nil
        }
        let rs = response[1..<65]
        let hasNonZeroR = rs.prefix(32).contains(where: { $0 != 0 })
        let hasNonZeroS = rs.suffix(32).contains(where: { $0 != 0 })
        guard hasNonZeroR, hasNonZeroS else {
            return nil
        }
        let v = response[0] < 27 ? response[0] &+ 27 : response[0]
        guard v == 27 || v == 28 else {
            return nil
        }
        return Data(rs) + Data([v])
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
        let channelHi = UInt8((channel >> 8) & 0xFF)
        let channelLo = UInt8(channel & 0xFF)
        guard let first = packets.first,
              first.count == packetSize,
              first[0] == channelHi,
              first[1] == channelLo,
              first[2] == tagAPDU,
              first[3] == 0,
              first[4] == 0
        else {
            return nil
        }

        let total = (Int(first[5]) << 8) | Int(first[6])
        var out = Data()
        out.reserveCapacity(total)

        for (index, pkt) in packets.enumerated() {
            let seq = (Int(pkt[3]) << 8) | Int(pkt[4])
            guard pkt.count == packetSize,
                  pkt[0] == channelHi,
                  pkt[1] == channelLo,
                  pkt[2] == tagAPDU,
                  seq == index
            else {
                return nil
            }
            let start = index == 0 ? 7 : 5
            let take = min(packetSize - start, total - out.count)
            if take > 0 {
                out.append(pkt[start..<(start + take)])
            }
            if out.count == total {
                break
            }
        }
        return out.count == total ? out : nil
    }
}

public enum TrezorWireFramer {
    public static let packetSize = 64
    public static let msgEthereumSignTx: UInt16 = 58
    public static let msgEthereumSignTxEIP1559: UInt16 = 452
    public static let msgEthereumSignTypedHash: UInt16 = 464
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

    public struct SafePasskeyStatus: Equatable, Sendable {
        public let available: Bool
        public let keyEnrolled: Bool
        public let hardwareEnclave: Bool
        public let keyTag: String
        public let qxHex: String?
        public let qyHex: String?
        public let detail: String
    }

    public struct SafeWebAuthnAssertion: Equatable, Sendable {
        public let qxHex: String
        public let qyHex: String
        public let rHex: String
        public let sHex: String
        public let hardwareEnclave: Bool
        public let signatureDataHex: String
    }

    public static let defaultSafePasskeyTag = "sh.regents.cloak.safe.webauthn.p256.v1"
    public static let safeWebAuthnSignerFactoryV021 = "0x1d31F259eE307358a26dFb23EB365939E8641195"
    private static let safeWebAuthnRpId = "cloak.regents.sh"
    private static let safeWebAuthnOrigin = "https://cloak.regents.sh"

    private static let p256Order: [UInt8] = [
        0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        0xBC, 0xE6, 0xFA, 0xAD, 0xA7, 0x17, 0x9E, 0x84, 0xF3, 0xB9, 0xCA, 0xC2, 0xFC, 0x63, 0x25, 0x51,
    ]
    private static let p256HalfOrder: [UInt8] = [
        0x7F, 0xFF, 0xFF, 0xFF, 0x80, 0x00, 0x00, 0x00, 0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        0xDE, 0x73, 0x7D, 0x56, 0xD3, 0x8B, 0xCF, 0x42, 0x79, 0xDC, 0xE5, 0x61, 0x7E, 0x31, 0x92, 0xA8,
    ]

    public static func safePasskeyStatus(tag: String = defaultSafePasskeyTag) -> SafePasskeyStatus {
        guard isHardwareSecureEnclaveAvailable else {
            return SafePasskeyStatus(
                available: false,
                keyEnrolled: false,
                hardwareEnclave: false,
                keyTag: tag,
                qxHex: nil,
                qyHex: nil,
                detail: "Apple Secure Enclave is unavailable on this Mac."
            )
        }
        if let priv = loadExistingSecureEnclaveKey(tag: tag),
           let (qx, qy) = extractP256Coords(from: priv)
        {
            return SafePasskeyStatus(
                available: true,
                keyEnrolled: true,
                hardwareEnclave: true,
                keyTag: tag,
                qxHex: hex0x(qx),
                qyHex: hex0x(qy),
                detail: "Apple Secure Enclave P-256 passkey enrolled (Touch ID protected)."
            )
        }
        return SafePasskeyStatus(
            available: true,
            keyEnrolled: false,
            hardwareEnclave: true,
            keyTag: tag,
            qxHex: nil,
            qyHex: nil,
            detail: "Secure Enclave ready. Click Enroll Passkey to create your Safe P-256 owner key."
        )
    }

    public static func ensureSafePasskey(tag: String = defaultSafePasskeyTag) throws -> SafePasskeyStatus {
        guard isHardwareSecureEnclaveAvailable else {
            throw ShieldedWalletProblem(message: "Apple Secure Enclave is unavailable on this Mac.")
        }
        let priv = try loadOrCreateSecureEnclaveKey(tag: tag)
        guard let (qx, qy) = extractP256Coords(from: priv) else {
            throw ShieldedWalletProblem(message: "Could not read P-256 public coordinates from Secure Enclave.")
        }
        return SafePasskeyStatus(
            available: true,
            keyEnrolled: true,
            hardwareEnclave: true,
            keyTag: tag,
            qxHex: hex0x(qx),
            qyHex: hex0x(qy),
            detail: "Apple Secure Enclave P-256 passkey enrolled (Touch ID protected)."
        )
    }

    public static func signSafeTxHashWithPasskey(
        safeTxHashHex: String,
        tag: String = defaultSafePasskeyTag
    ) throws -> SafeWebAuthnAssertion {
        guard let hashBytes = WalletClearSignGuard.decodeHex(safeTxHashHex), hashBytes.count == 32 else {
            throw ShieldedWalletProblem(message: "Safe transaction hash must be exactly 32 bytes.")
        }
        guard isHardwareSecureEnclaveAvailable else {
            throw ShieldedWalletProblem(message: "Apple Secure Enclave is unavailable on this Mac.")
        }
        let priv = try loadOrCreateSecureEnclaveKey(tag: tag)
        guard let (qx, qy) = extractP256Coords(from: priv) else {
            throw ShieldedWalletProblem(message: "Could not read P-256 public key coordinates.")
        }
        var authData = Data(SHA256.hash(data: Data(safeWebAuthnRpId.utf8)))
        authData.append(0x05)
        authData.append(contentsOf: [0, 0, 0, 0])
        let challenge = Data(hashBytes)
            .base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
        let clientDataFields = "\"origin\":\"\(safeWebAuthnOrigin)\""
        let clientDataJSON = "{\"type\":\"webauthn.get\",\"challenge\":\"\(challenge)\",\(clientDataFields)}"
        let clientHash = Data(SHA256.hash(data: Data(clientDataJSON.utf8)))
        var preimage = authData
        preimage.append(clientHash)
        let digest = Data(SHA256.hash(data: preimage))
        var err: Unmanaged<CFError>?
        guard let der = SecKeyCreateSignature(
            priv,
            .ecdsaSignatureDigestX962SHA256,
            digest as CFData,
            &err
        ) as Data? else {
            throw ShieldedWalletProblem.authenticationCancelled
        }
        let (r, s) = try parseDerP256LowS(der)
        let encoded = abiEncodeSafeWebAuthnSig(
            authData: authData,
            clientDataFields: clientDataFields,
            r: r,
            s: s
        )
        return SafeWebAuthnAssertion(
            qxHex: hex0x(qx),
            qyHex: hex0x(qy),
            rHex: hex0x(r),
            sHex: hex0x(s),
            hardwareEnclave: true,
            signatureDataHex: hex0x(encoded)
        )
    }

    private static func extractP256Coords(from priv: SecKey) -> ([UInt8], [UInt8])? {
        guard let pub = SecKeyCopyPublicKey(priv) else { return nil }
        var err: Unmanaged<CFError>?
        guard let raw = SecKeyCopyExternalRepresentation(pub, &err) as Data?,
              raw.count == 65,
              raw[0] == 0x04
        else {
            return nil
        }
        return (Array(raw[1..<33]), Array(raw[33..<65]))
    }

    private static func parseDerP256LowS(_ der: Data) throws -> ([UInt8], [UInt8]) {
        let bytes = Array(der)
        guard bytes.count >= 8, bytes[0] == 0x30 else {
            throw ShieldedWalletProblem(message: "Invalid P-256 signature header.")
        }
        var pos = 2
        if bytes[1] & 0x80 != 0 {
            let lenBytes = Int(bytes[1] & 0x7F)
            guard lenBytes > 0, lenBytes <= 2, 2 + lenBytes < bytes.count else {
                throw ShieldedWalletProblem(message: "Invalid P-256 signature length.")
            }
            pos = 2 + lenBytes
        }
        func readScalar() throws -> [UInt8] {
            guard pos + 2 <= bytes.count, bytes[pos] == 0x02 else {
                throw ShieldedWalletProblem(message: "Missing P-256 signature integer.")
            }
            let len = Int(bytes[pos + 1])
            pos += 2
            guard len > 0, pos + len <= bytes.count else {
                throw ShieldedWalletProblem(message: "Truncated P-256 signature integer.")
            }
            var slice = bytes[pos..<(pos + len)]
            pos += len
            while slice.count > 32, slice.first == 0 {
                slice = slice.dropFirst()
            }
            guard slice.count <= 32 else {
                throw ShieldedWalletProblem(message: "P-256 signature integer exceeds 32 bytes.")
            }
            var out = [UInt8](repeating: 0, count: 32)
            out.replaceSubrange((32 - slice.count)..<32, with: slice)
            return out
        }
        let r = try readScalar()
        let rawS = try readScalar()
        let s = normalizeP256LowS(rawS)
        guard r.contains(where: { $0 != 0 }), s.contains(where: { $0 != 0 }) else {
            throw ShieldedWalletProblem(message: "Secure Enclave returned a zero P-256 scalar.")
        }
        return (r, s)
    }

    private static func normalizeP256LowS(_ s: [UInt8]) -> [UInt8] {
        guard !s.lexicographicallyPrecedes(p256HalfOrder), s != p256HalfOrder else {
            return s
        }
        var out = [UInt8](repeating: 0, count: 32)
        var borrow: UInt16 = 0
        for i in stride(from: 31, through: 0, by: -1) {
            let nVal = UInt16(p256Order[i])
            let sVal = UInt16(s[i]) + borrow
            if nVal >= sVal {
                out[i] = UInt8(nVal - sVal)
                borrow = 0
            } else {
                out[i] = UInt8(nVal + 256 - sVal)
                borrow = 1
            }
        }
        return out
    }

    private static func abiEncodeSafeWebAuthnSig(
        authData: Data,
        clientDataFields: String,
        r: [UInt8],
        s: [UInt8]
    ) -> [UInt8] {
        func pad32(_ n: Int) -> Int { ((n + 31) / 32) * 32 }
        func appendU64(_ out: inout [UInt8], _ value: UInt64) {
            var word = [UInt8](repeating: 0, count: 32)
            var be = value.bigEndian
            withUnsafeBytes(of: &be) { bytes in
                word.replaceSubrange(24..<32, with: bytes)
            }
            out.append(contentsOf: word)
        }
        let cdfBytes = Array(clientDataFields.utf8)
        let authPad = pad32(authData.count)
        let cdfPad = pad32(cdfBytes.count)
        var out: [UInt8] = []
        out.reserveCapacity(128 + 64 + authPad + cdfPad)
        appendU64(&out, 128)
        appendU64(&out, UInt64(128 + 32 + authPad))
        out.append(contentsOf: r)
        out.append(contentsOf: s)
        appendU64(&out, UInt64(authData.count))
        out.append(contentsOf: authData)
        out.append(contentsOf: [UInt8](repeating: 0, count: authPad - authData.count))
        appendU64(&out, UInt64(cdfBytes.count))
        out.append(contentsOf: cdfBytes)
        out.append(contentsOf: [UInt8](repeating: 0, count: cdfPad - cdfBytes.count))
        return out
    }

    private static func hex0x(_ bytes: [UInt8]) -> String {
        "0x" + bytes.map { String(format: "%02x", $0) }.joined()
    }
}
