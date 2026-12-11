import CloakControl
import CryptoKit
import Foundation
import Security

public enum Keychain {
    static let service = KeychainStore.service("sh.regents.cloak.conversations")

    public struct Failure: Error, CustomStringConvertible {
        public let status: OSStatus
        public var description: String { "keychain status \(status)" }
    }

    private static var item: [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: "conversations"]
    }

    @concurrent
    public static func find() async throws(Failure) -> SymmetricKey? {
        let r = KeychainStore.readData(matching: item, migrationLabel: "Regents Cloak conversations")
        guard r.status != errSecItemNotFound else { return nil }
        guard r.status == errSecSuccess, let data = r.data, data.count == 32 else { throw Failure(status: r.status) }
        return SymmetricKey(data: data)
    }

    @concurrent
    public static func make() async throws(Failure) -> SymmetricKey {
        let key = SymmetricKey(size: .bits256)
        let status = KeychainStore.addUnique(base: item, label: "Regents Cloak conversations", data: key.withUnsafeBytes { Data($0) })
        guard status == errSecSuccess else { throw Failure(status: status) }
        return key
    }
}

public struct ProviderKeychain: Sendable {
    let service, account, label: String

    public static let near = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.near"), account: "near", label: "Regents Cloak NEAR key")
    public static let venice = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.venice"), account: "venice", label: "Regents Cloak Venice key")
    public static let surplus = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.surplus"), account: "surplus", label: "Regents Cloak Surplus key")
    public static let prime = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.prime"), account: "prime_inference", label: "Regents Cloak Prime Inference key")
    public static let openrouter = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.openrouter"), account: "openrouter", label: "Regents Cloak OpenRouter key")
    public static let engy = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.engy"), account: "engy", label: "Regents Cloak Engy key")
    public static let deepinfra = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.deepinfra"), account: "deepinfra", label: "Regents Cloak DeepInfra key")
    public static let akashml = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.akashml"), account: "akashml", label: "Regents Cloak AkashML key")
    public static let phala = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.phala"), account: "phala", label: "Regents Cloak Phala key")
    public static let chutes = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.chutes"), account: "chutes", label: "Regents Cloak Chutes key")

    private var item: [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: account]
    }

    @concurrent
    public func has() async throws(Keychain.Failure) -> Bool {
        let r = KeychainStore.readAttributes(matching: item)
        if r.status == errSecItemNotFound { return false }
        guard r.status == errSecSuccess else { throw Keychain.Failure(status: r.status) }
        return true
    }

    public func key() throws(Keychain.Failure) -> String {
        let r = KeychainStore.readData(matching: item, migrationLabel: label)
        guard r.status == errSecSuccess, let data = r.data, let key = String(data: data, encoding: .utf8) else {
            throw Keychain.Failure(status: r.status)
        }
        return key
    }

    @concurrent
    public func store(_ key: String) async throws(Keychain.Failure) {
        let status = KeychainStore.upsert(base: item, label: label, data: Data(key.utf8))
        guard status == errSecSuccess else { throw Keychain.Failure(status: status) }
    }

    @concurrent
    public func remove() async throws(Keychain.Failure) {
        let status = KeychainStore.delete(matching: item)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw Keychain.Failure(status: status) }
    }
}
