import Foundation
import Security
import LocalAuthentication

/// Shared macOS Keychain access layer (Data Protection first with non-destructive legacy login keychain fallback).
public enum KeychainStore {
    public static let accessGroup = "367G3Z7G3J.sh.regents.cloak"

    public static func service(_ base: String, isDev: Bool = Places.isDev) -> String {
        if let suffix = Places.walletPreviewSuffix { return "\(base).dev.wallet-preview\(suffix)" }
        return isDev ? "\(base).dev" : base
    }

    public static var usesDataProtection: Bool {
        !Places.isDev && FileManager.default.fileExists(atPath: Bundle.main.bundleURL.appending(path: "Contents/embedded.provisionprofile").path)
    }

    public static func shouldSkipLegacyKeychain(
        isDev: Bool = Places.isDev,
        environment: [String: String] = ProcessInfo.processInfo.environment,
        fileManager: FileManager = .default
    ) -> Bool {
        guard isDev else { return false }
        if environment["CLOAK_DEV_NO_KEYCHAIN"] == "1" { return true }
        let home = [environment["CFFIXED_USER_HOME"], environment["HOME"]].compactMap { $0 }.first { !$0.isEmpty }
        guard let home else { return false }
        let keychains = URL(fileURLWithPath: home).appending(path: "Library/Keychains")
        return !fileManager.fileExists(atPath: keychains.appending(path: "login.keychain-db").path)
            && !fileManager.fileExists(atPath: keychains.appending(path: "login.keychain").path)
    }

    public static func dataProtectionQuery(_ base: [String: Any]) -> [String: Any] {
        var q = base
        q[kSecUseDataProtectionKeychain as String] = true
        q[kSecAttrAccessGroup as String] = accessGroup
        return q
    }

    private static func addPayload(_ base: [String: Any], label: String?, data: Data) -> [String: Any] {
        var q = base
        if let label { q[kSecAttrLabel as String] = label }
        q[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        q[kSecValueData as String] = data
        return q
    }

    private static let legacyRead = NSLock()

    private static func read(_ query: [String: Any], into result: inout CFTypeRef?, interactive: Bool) -> OSStatus {
        if interactive { return SecItemCopyMatching(query as CFDictionary, &result) }
        if query[kSecUseDataProtectionKeychain as String] != nil {
            let context = LAContext()
            context.interactionNotAllowed = true
            var silent = query
            silent[kSecUseAuthenticationContext as String] = context
            return SecItemCopyMatching(silent as CFDictionary, &result)
        }
        // The file-based login Keychain ignores LAContext. Restore its prior setting before leaving this synchronous read.
        return legacyRead.withLock {
            var prior: DarwinBoolean = false
            guard SecKeychainGetUserInteractionAllowed(&prior) == errSecSuccess,
                  SecKeychainSetUserInteractionAllowed(false) == errSecSuccess else { return errSecInteractionNotAllowed }
            defer { SecKeychainSetUserInteractionAllowed(prior.boolValue) }
            return SecItemCopyMatching(query as CFDictionary, &result)
        }
    }

    public static func readData(
        matching base: [String: Any],
        migrationLabel: String? = nil,
        dataProtection: Bool = usesDataProtection, interactive: Bool = true
    ) -> (status: OSStatus, data: Data?) {
        if dataProtection {
            var dp = dataProtectionQuery(base)
            dp[kSecReturnData as String] = true; dp[kSecMatchLimit as String] = kSecMatchLimitOne
            var result: CFTypeRef?
            let status = read(dp, into: &result, interactive: interactive)
            if status == errSecSuccess { return (errSecSuccess, result as? Data) }
            if status != errSecItemNotFound && status != errSecMissingEntitlement { return (status, nil) }
        }
        if shouldSkipLegacyKeychain() { return (errSecNoSuchKeychain, nil) }
        var legacy = base
        legacy[kSecReturnData as String] = true; legacy[kSecMatchLimit as String] = kSecMatchLimitOne
        if dataProtection { legacy[kSecReturnAttributes as String] = true }
        var result: CFTypeRef?
        let status = read(legacy, into: &result, interactive: interactive)
        guard status == errSecSuccess else { return (status, nil) }
        if dataProtection, let dict = result as? [String: Any], let data = dict[kSecValueData as String] as? Data {
            var add = dataProtectionQuery(base)
            if add[kSecAttrAccount as String] == nil, let acct = dict[kSecAttrAccount as String] as? String { add[kSecAttrAccount as String] = acct }
            _ = SecItemAdd(addPayload(add, label: migrationLabel ?? (dict[kSecAttrLabel as String] as? String), data: data) as CFDictionary, nil)
            return (errSecSuccess, data)
        }
        if let data = (result as? Data) ?? ((result as? [String: Any])?[kSecValueData as String] as? Data) {
            return (errSecSuccess, data)
        }
        return (errSecDecode, nil)
    }

    public static func readAttributes(
        matching base: [String: Any],
        dataProtection: Bool = usesDataProtection, interactive: Bool = true
    ) -> (status: OSStatus, attributes: [String: Any]?) {
        if dataProtection {
            var dp = dataProtectionQuery(base)
            dp[kSecReturnAttributes as String] = true; dp[kSecMatchLimit as String] = kSecMatchLimitOne
            var result: CFTypeRef?
            let status = read(dp, into: &result, interactive: interactive)
            if status == errSecSuccess { return (errSecSuccess, result as? [String: Any]) }
            if status != errSecItemNotFound && status != errSecMissingEntitlement { return (status, nil) }
        }
        if shouldSkipLegacyKeychain() { return (errSecNoSuchKeychain, nil) }
        var legacy = base
        legacy[kSecReturnAttributes as String] = true; legacy[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        let status = read(legacy, into: &result, interactive: interactive)
        return status == errSecSuccess ? (errSecSuccess, result as? [String: Any]) : (status, nil)
    }

    public static func addUnique(base: [String: Any], label: String, data: Data, dataProtection: Bool = usesDataProtection) -> OSStatus {
        let existing = readAttributes(matching: base, dataProtection: dataProtection)
        if existing.status == errSecSuccess { return errSecDuplicateItem }
        if existing.status != errSecItemNotFound { return existing.status }
        if dataProtection {
            let status = SecItemAdd(addPayload(dataProtectionQuery(base), label: label, data: data) as CFDictionary, nil)
            if status != errSecMissingEntitlement { return status }
        }
        if shouldSkipLegacyKeychain() { return errSecNoSuchKeychain }
        return SecItemAdd(addPayload(base, label: label, data: data) as CFDictionary, nil)
    }

    public static func upsert(base: [String: Any], label: String, data: Data, dataProtection: Bool = usesDataProtection) -> OSStatus {
        func apply(_ target: [String: Any]) -> OSStatus {
            let s = SecItemAdd(addPayload(target, label: label, data: data) as CFDictionary, nil)
            return s == errSecDuplicateItem ? SecItemUpdate(target as CFDictionary, [kSecValueData as String: data] as CFDictionary) : s
        }
        if dataProtection {
            let status = apply(dataProtectionQuery(base))
            if status != errSecMissingEntitlement { return status }
        }
        if shouldSkipLegacyKeychain() { return errSecNoSuchKeychain }
        return apply(base)
    }

    public static func resolveDeleteStatus(dpStatus: OSStatus, legacyStatus: OSStatus) -> OSStatus {
        if dpStatus != errSecSuccess && dpStatus != errSecItemNotFound && dpStatus != errSecMissingEntitlement {
            return dpStatus
        }
        if legacyStatus != errSecSuccess && legacyStatus != errSecItemNotFound && legacyStatus != errSecNoSuchKeychain {
            return legacyStatus
        }
        if legacyStatus == errSecNoSuchKeychain {
            return dpStatus == errSecSuccess ? errSecSuccess : errSecNoSuchKeychain
        }
        return errSecSuccess
    }

    public static func delete(matching base: [String: Any], dataProtection: Bool = usesDataProtection) -> OSStatus {
        var dpStatus: OSStatus = errSecItemNotFound
        if dataProtection {
            dpStatus = SecItemDelete(dataProtectionQuery(base) as CFDictionary)
            if dpStatus != errSecSuccess && dpStatus != errSecItemNotFound && dpStatus != errSecMissingEntitlement { return dpStatus }
        }
        let legacyStatus: OSStatus = shouldSkipLegacyKeychain()
            ? errSecNoSuchKeychain
            : SecItemDelete(base as CFDictionary)
        return resolveDeleteStatus(dpStatus: dpStatus, legacyStatus: legacyStatus)
    }
}
