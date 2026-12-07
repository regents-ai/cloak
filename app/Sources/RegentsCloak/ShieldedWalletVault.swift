#if CLOAK_SHIELDED_WALLET_DEV
import CloakChat
import CloakControl
import CryptoKit
import Foundation
import Security

enum ShieldedWalletSecret: Codable {
    case phrase(String)
    case viewingKey(String)

    private enum CodingKeys: String, CodingKey { case phrase, viewingKey }

    init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        switch container.allKeys {
        case [.phrase]: self = .phrase(try container.decode(String.self, forKey: .phrase))
        case [.viewingKey]: self = .viewingKey(try container.decode(String.self, forKey: .viewingKey))
        default: throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Not a wallet secret."))
        }
    }

    func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .phrase(let phrase): try container.encode(phrase, forKey: .phrase)
        case .viewingKey(let key): try container.encode(key, forKey: .viewingKey)
        }
    }
}

/// Owner-only, non-synced Keychain storage for the shielded wallet secret
/// (with Secure Enclave wrapping for hardware-derived custody when available).
enum ShieldedWalletVault {
    private static var profileHash: Data {
        Data(SHA256.hash(data: Data(Places.support.standardizedFileURL.path.utf8)))
    }

    private static var item: [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: KeychainStore.service("sh.regents.cloak.shielded-wallet"),
            kSecAttrAccount as String: profileHash.base64EncodedString(),
            kSecAttrSynchronizable as String: false,
        ]
    }

    private static var secureEnclaveKeyTag: String {
        let hex = profileHash.prefix(8).map { String(format: "%02x", $0) }.joined()
        return "\(KeychainStore.service("sh.regents.cloak.shielded-wallet")).se.\(hex)"
    }

    private static var custodyMetadataURL: URL { Places.support.appending(path: "Shielded Wallet/custody-metadata.json") }
    private static var previewVaultURL: URL { Places.support.appending(path: "Shielded Wallet/.preview-vault") }

    static func custodyMetadata() -> HardwareCustodyMetadata? {
        (try? Data(contentsOf: custodyMetadataURL)).flatMap { try? JSONDecoder().decode(HardwareCustodyMetadata.self, from: $0) }
    }

    static func read() throws(ShieldedWalletProblem) -> Data? {
        if Places.isWalletPreview {
            guard FileManager.default.fileExists(atPath: previewVaultURL.path) else { return nil }
            guard let data = try? Data(contentsOf: previewVaultURL) else { throw .keychain }
            return data
        }
        let result = KeychainStore.readData(matching: item)
        if result.status == errSecItemNotFound { return nil }
        guard result.status == errSecSuccess, var data = result.data else { throw .keychain }
        if let envelope = try? JSONDecoder().decode(ShieldedSecureEnclaveEnvelope.self, from: data), envelope.wrappedWithSecureEnclave {
            defer { Places.zeroize(&data) }
            do { return try ShieldedSecureEnclaveWrapper.openWithSecureEnclave(envelope) }
            catch let problem as ShieldedWalletProblem { throw problem }
            catch { throw .keychain }
        }
        return data
    }

    static func exists() throws(ShieldedWalletProblem) -> Bool {
        if Places.isWalletPreview { return FileManager.default.fileExists(atPath: previewVaultURL.path) }
        let status = KeychainStore.readAttributes(matching: item).status
        if status == errSecItemNotFound { return false }
        guard status == errSecSuccess else { throw .keychain }
        return true
    }

    static func add(_ secret: Data) throws(ShieldedWalletProblem) {
        if Places.isWalletPreview {
            if FileManager.default.fileExists(atPath: previewVaultURL.path) { throw .walletSaved }
            do { try Places.writeOwnerOnlyAtomically(secret, to: previewVaultURL) } catch { throw .keychain }
            try? FileManager.default.removeItem(at: custodyMetadataURL)
            return
        }
        let status = KeychainStore.addUnique(base: item, label: "Cloak shielded wallet", data: secret)
        if status == errSecDuplicateItem { throw .walletSaved }
        guard status == errSecSuccess else { throw .keychain }
        try? FileManager.default.removeItem(at: custodyMetadataURL)
    }

    static func addHardwareDerived(_ secret: Data, metadata: HardwareCustodyMetadata) throws(ShieldedWalletProblem) {
        if Places.isWalletPreview {
            if FileManager.default.fileExists(atPath: previewVaultURL.path) { throw .walletSaved }
            do { try Places.writeOwnerOnlyAtomically(secret, to: previewVaultURL) } catch { throw .keychain }
            if let metaBytes = try? JSONEncoder().encode(metadata) { try? Places.writeOwnerOnlyAtomically(metaBytes, to: custodyMetadataURL) }
            return
        }
        var payloadToStore = secret
        var effectiveMeta = metadata
        if ShieldedSecureEnclaveWrapper.isHardwareSecureEnclaveAvailable {
            let metaWithSE = HardwareCustodyMetadata(
                custodyModel: metadata.custodyModel, vendor: metadata.vendor, model: metadata.model,
                transport: metadata.transport, firmwareVersion: metadata.firmwareVersion, appVersion: metadata.appVersion,
                accountIndex: metadata.accountIndex, derivationPath: metadata.derivationPath,
                deviceAddress: metadata.deviceAddress, secureEnclaveWrapped: true)
            if let envelope = try? ShieldedSecureEnclaveWrapper.sealWithSecureEnclave(plaintext: secret, keyTag: secureEnclaveKeyTag, metadata: metaWithSE),
               let encoded = try? JSONEncoder().encode(envelope) {
                payloadToStore = encoded; effectiveMeta = metaWithSE
            }
        }
        defer { Places.zeroize(&payloadToStore) }
        let status = KeychainStore.addUnique(base: item, label: "Cloak shielded wallet (USB hardware-derived)", data: payloadToStore)
        if status == errSecDuplicateItem { throw .walletSaved }
        guard status == errSecSuccess else { throw .keychain }
        if let metaBytes = try? JSONEncoder().encode(effectiveMeta) { try? Places.writeOwnerOnlyAtomically(metaBytes, to: custodyMetadataURL) }
    }

    static func delete() throws(ShieldedWalletProblem) {
        if Places.isWalletPreview {
            try? FileManager.default.removeItem(at: previewVaultURL)
            try? FileManager.default.removeItem(at: custodyMetadataURL)
            return
        }
        guard KeychainStore.delete(matching: item) == errSecSuccess else { throw .keychain }
        ShieldedSecureEnclaveWrapper.deleteSecureEnclaveKey(tag: secureEnclaveKeyTag)
        try? FileManager.default.removeItem(at: custodyMetadataURL)
    }
}
#endif
