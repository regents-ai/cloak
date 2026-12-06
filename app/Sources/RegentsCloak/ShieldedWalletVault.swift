#if CLOAK_SHIELDED_WALLET_DEV
import CloakChat
import CloakControl
import CryptoKit
import Foundation
import Security

/// The wallet's secret, in the shape the engine's `open` takes:
/// `{"phrase": …}` or `{"viewingKey": …}`.
enum ShieldedWalletSecret: Codable {
    case phrase(String)
    case viewingKey(String)

    private enum CodingKeys: String, CodingKey {
        case phrase, viewingKey
    }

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

/// One Keychain item, on this Mac only and never synced, holds the secret's
/// bytes exactly as `open` takes them. One wallet per Mac profile: adding
/// never replaces a saved wallet, so a secret is only ever removed by Forget.
enum ShieldedWalletVault {
    private static var item: [String: Any] {
        let profile = SHA256.hash(data: Data(Places.support.standardizedFileURL.path.utf8))
        return [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: KeychainStore.service("sh.regents.cloak.shielded-wallet"),
            kSecAttrAccount as String: Data(profile).base64EncodedString(),
            kSecAttrSynchronizable as String: false,
        ]
    }

    private static var secureEnclaveKeyTag: String {
        let profile = SHA256.hash(data: Data(Places.support.standardizedFileURL.path.utf8))
        let hex = Data(profile).prefix(8).map { String(format: "%02x", $0) }.joined()
        return "\(KeychainStore.service("sh.regents.cloak.shielded-wallet")).se.\(hex)"
    }

    private static var custodyMetadataURL: URL {
        Places.support.appending(path: "Shielded Wallet/custody-metadata.json")
    }

    /// Ephemeral owner-only (`0o600`) secret file used strictly for throwaway
    /// `sh.regents.cloak.dev.wallet-preview.*` visual QA bundles so QA runs never
    /// touch or pollute macOS Login Keychain. Never used by `Cloak.app` or `Cloak Dev.app`.
    private static var previewVaultURL: URL {
        Places.support.appending(path: "Shielded Wallet/.preview-vault")
    }

    /// Reads optional non-secret hardware-derived custody metadata (nil for standard software wallets).
    static func custodyMetadata() -> HardwareCustodyMetadata? {
        guard let data = try? Data(contentsOf: custodyMetadataURL) else { return nil }
        return try? JSONDecoder().decode(HardwareCustodyMetadata.self, from: data)
    }

    /// The saved secret's bytes, or none when no wallet is saved. Automatically
    /// unwraps Apple Silicon Secure Enclave envelopes when present. The caller
    /// zeroes the returned data once used.
    static func read() throws(ShieldedWalletProblem) -> Data? {
        if Places.isWalletPreview {
            guard FileManager.default.fileExists(atPath: previewVaultURL.path) else { return nil }
            guard let data = try? Data(contentsOf: previewVaultURL) else { throw .keychain }
            return data
        }
        let result = KeychainStore.readData(matching: item)
        if result.status == errSecItemNotFound { return nil }
        guard result.status == errSecSuccess, var data = result.data else { throw .keychain }
        if let envelope = try? JSONDecoder().decode(ShieldedSecureEnclaveEnvelope.self, from: data),
           envelope.wrappedWithSecureEnclave
        {
            defer { Places.zeroize(&data) }
            do {
                return try ShieldedSecureEnclaveWrapper.openWithSecureEnclave(envelope)
            } catch let problem as ShieldedWalletProblem {
                throw problem
            } catch {
                throw .keychain
            }
        }
        return data
    }

    /// Whether a wallet is saved, read without touching the secret.
    static func exists() throws(ShieldedWalletProblem) -> Bool {
        if Places.isWalletPreview {
            return FileManager.default.fileExists(atPath: previewVaultURL.path)
        }
        let status = KeychainStore.readAttributes(matching: item).status
        if status == errSecItemNotFound { return false }
        guard status == errSecSuccess else { throw .keychain }
        return true
    }

    static func add(_ secret: Data) throws(ShieldedWalletProblem) {
        if Places.isWalletPreview {
            if FileManager.default.fileExists(atPath: previewVaultURL.path) { throw .walletSaved }
            do {
                try Places.writeOwnerOnlyAtomically(secret, to: previewVaultURL)
            } catch {
                throw .keychain
            }
            try? FileManager.default.removeItem(at: custodyMetadataURL)
            return
        }
        let status = KeychainStore.addUnique(base: item, label: "Cloak shielded wallet", data: secret)
        if status == errSecDuplicateItem { throw .walletSaved }
        guard status == errSecSuccess else { throw .keychain }
        try? FileManager.default.removeItem(at: custodyMetadataURL)
    }

    /// Saves a hardware-derived shielded wallet secret, sealing it with Apple Silicon
    /// Secure Enclave + Touch ID (`eciesEncryptionCofactorX963SHA256AESGCM`) when available
    /// on the host Mac, and persisting non-secret custody metadata (`0o600`) for honest UI disclosure.
    static func addHardwareDerived(
        _ secret: Data,
        metadata: HardwareCustodyMetadata
    ) throws(ShieldedWalletProblem) {
        if Places.isWalletPreview {
            if FileManager.default.fileExists(atPath: previewVaultURL.path) { throw .walletSaved }
            do {
                try Places.writeOwnerOnlyAtomically(secret, to: previewVaultURL)
            } catch {
                throw .keychain
            }
            if let metaBytes = try? JSONEncoder().encode(metadata) {
                try? Places.writeOwnerOnlyAtomically(metaBytes, to: custodyMetadataURL)
            }
            return
        }
        var payloadToStore = secret
        var effectiveMeta = metadata
        if ShieldedSecureEnclaveWrapper.isHardwareSecureEnclaveAvailable {
            let metaWithSE = HardwareCustodyMetadata(
                custodyModel: metadata.custodyModel,
                vendor: metadata.vendor,
                model: metadata.model,
                transport: metadata.transport,
                firmwareVersion: metadata.firmwareVersion,
                appVersion: metadata.appVersion,
                accountIndex: metadata.accountIndex,
                derivationPath: metadata.derivationPath,
                deviceAddress: metadata.deviceAddress,
                secureEnclaveWrapped: true
            )
            if let envelope = try? ShieldedSecureEnclaveWrapper.sealWithSecureEnclave(
                plaintext: secret,
                keyTag: secureEnclaveKeyTag,
                metadata: metaWithSE
            ),
               let encoded = try? JSONEncoder().encode(envelope)
            {
                payloadToStore = encoded
                effectiveMeta = metaWithSE
            }
        }
        defer { Places.zeroize(&payloadToStore) }
        let status = KeychainStore.addUnique(
            base: item,
            label: "Cloak shielded wallet (USB hardware-derived)",
            data: payloadToStore
        )
        if status == errSecDuplicateItem { throw .walletSaved }
        guard status == errSecSuccess else { throw .keychain }
        if let metaBytes = try? JSONEncoder().encode(effectiveMeta) {
            try? Places.writeOwnerOnlyAtomically(metaBytes, to: custodyMetadataURL)
        }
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
