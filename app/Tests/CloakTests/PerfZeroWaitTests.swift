import CloakChat
import CloakControl
import CloakSupervisor
import Foundation
import Testing

struct PerfZeroWaitTests {
    @Test func localModelCatalogBuiltInLookupMatchesLinearScan() {
        #expect(LocalModelCatalog.builtInRecord(for: nil) == nil)
        #expect(LocalModelCatalog.builtInRecord(for: "") == nil)
        #expect(LocalModelCatalog.builtInRecord(for: "nonexistent-model-id") == nil)

        var seenNames = Set<String>()
        for record in LocalModelCatalog.records {
            guard let builtInName = record.builtInModelName else { continue }
            let expected = LocalModelCatalog.records.first { $0.builtInModelName == builtInName }
            #expect(LocalModelCatalog.builtInRecord(for: builtInName) == expected)
            seenNames.insert(builtInName)
        }
        #expect(!seenNames.isEmpty)
    }

    @Test func cachedMacHardwareProfileIsStable() {
        let first = MacHardwareProfile.current
        let second = MacHardwareProfile.current
        #expect(first == second)
        #expect(first.memoryBytes > 0)
        #expect(!first.brandString.isEmpty)
    }

    @Test func devKeychainGuardAcceptsLegacyLoginKeychainFile() {
        let tempHome = FileManager.default.temporaryDirectory
            .appending(path: "cloak-kc-legacy-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: tempHome) }
        let keychainsDir = tempHome.appending(path: "Library/Keychains")
        try? FileManager.default.createDirectory(at: keychainsDir, withIntermediateDirectories: true)

        #expect(KeychainStore.shouldSkipLegacyKeychain(
            isDev: true,
            environment: ["HOME": tempHome.path]
        ) == true)

        FileManager.default.createFile(
            atPath: keychainsDir.appending(path: "login.keychain").path,
            contents: Data()
        )
        #expect(KeychainStore.shouldSkipLegacyKeychain(
            isDev: true,
            environment: ["HOME": tempHome.path]
        ) == false)
    }
}
