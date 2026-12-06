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

    /// The saved secret's bytes, or none when no wallet is saved. The caller
    /// zeroes them once used.
    static func read() throws(ShieldedWalletProblem) -> Data? {
        let result = KeychainStore.readData(matching: item)
        if result.status == errSecItemNotFound { return nil }
        guard result.status == errSecSuccess, let data = result.data else { throw .keychain }
        return data
    }

    /// Whether a wallet is saved, read without touching the secret.
    static func exists() throws(ShieldedWalletProblem) -> Bool {
        let status = KeychainStore.readAttributes(matching: item).status
        if status == errSecItemNotFound { return false }
        guard status == errSecSuccess else { throw .keychain }
        return true
    }

    static func add(_ secret: Data) throws(ShieldedWalletProblem) {
        let status = KeychainStore.addUnique(base: item, label: "Cloak shielded wallet", data: secret)
        if status == errSecDuplicateItem { throw .walletSaved }
        guard status == errSecSuccess else { throw .keychain }
    }

    static func delete() throws(ShieldedWalletProblem) {
        guard KeychainStore.delete(matching: item) == errSecSuccess else { throw .keychain }
    }
}
#endif
