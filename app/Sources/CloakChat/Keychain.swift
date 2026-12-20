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
    public static let boundless = ProviderKeychain(
        service: KeychainStore.service("sh.regents.cloak.boundless.key"),
        account: "boundless_key",
        label: "Regents Cloak Boundless API key"
    )
    public static let deepinfra = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.deepinfra"), account: "deepinfra", label: "Regents Cloak DeepInfra key")
    public static let akashml = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.akashml"), account: "akashml", label: "Regents Cloak AkashML key")
    public static let malibu = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.malibu"), account: "malibu", label: "Regents Cloak Malibu API key")
    public static let malibuInvite = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.malibu.invite"), account: "malibu_invite", label: "Regents Cloak Malibu provider invite key")
    public static let phala = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.phala"), account: "phala", label: "Regents Cloak Phala key")
    public static let chutes = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.chutes"), account: "chutes", label: "Regents Cloak Chutes key")
    public static let pearl = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.pearl"), account: "pearl", label: "Regents Cloak Pearl Inference key")
    public static let blackthorn = ProviderKeychain(
        service: KeychainStore.service("sh.regents.cloak.blackthorn"),
        account: "blackthorn",
        label: "Regents Cloak Arcium Blackthorn key"
    )
    public static let gray = ProviderKeychain(
        service: KeychainStore.service("sh.regents.cloak.gray"),
        account: "gray",
        label: "Regents Cloak MegaETH Gray.ai key"
    )
    public static let marimoHub = ProviderKeychain(service: KeychainStore.service("sh.regents.cloak.marimohub"), account: "marimohub", label: "Regents Cloak self-hosted marimoHub token")

    private var item: [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: account]
    }

    public func hasSync() -> Bool {
        KeychainStore.readAttributes(matching: item).status == errSecSuccess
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
