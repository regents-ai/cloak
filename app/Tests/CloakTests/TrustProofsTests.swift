@testable import CloakChat
@testable import CloakControl
import CryptoKit
import Foundation
import Testing

@Suite
struct TrustProofsTests {
    @Test func releaseVerificationInspectsUnsignedAdhocAndTamperedBundles() async throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent("cloak-tp-test-\(UUID().uuidString)")
        defer { try? fm.removeItem(at: root) }

        let appURL = root.appendingPathComponent("TestCloak.app")
        let macOSDir = appURL.appendingPathComponent("Contents/MacOS")
        try fm.createDirectory(at: macOSDir, withIntermediateDirectories: true)

        let plist: [String: Any] = [
            "CFBundleIdentifier": "sh.regents.cloak.test",
            "CFBundleName": "TestCloak",
            "CFBundleExecutable": "RegentsCloak",
            "CFBundlePackageType": "APPL",
            "CFBundleShortVersionString": "0.6.11",
            "CFBundleVersion": "381",
        ]
        let plistData = try PropertyListSerialization.data(fromPropertyList: plist, format: .xml, options: 0)
        try plistData.write(to: appURL.appendingPathComponent("Contents/Info.plist"))

        let binURL = macOSDir.appendingPathComponent("RegentsCloak")
        try fm.copyItem(at: URL(fileURLWithPath: "/bin/echo"), to: binURL)

        // Unsigned binary / bundle reports `.unsigned`.
        let unsigned = await ReleaseVerification.inspectBundle(at: appURL)
        #expect(unsigned.releaseVersion == "0.6.11")
        #expect(unsigned.buildNumber == "381")
        #expect(unsigned.releaseTag == "0.6.11-381")
        #expect(!unsigned.hasEmbeddedCLI)
        #expect(unsigned.binarySHA256 == ReleaseVerification.sha256Hex(of: binURL))

        // Add embedded `cloak` CLI binary and ad-hoc sign the app bundle.
        let cliURL = macOSDir.appendingPathComponent("cloak")
        try fm.copyItem(at: URL(fileURLWithPath: "/bin/echo"), to: cliURL)
        try runCodesign(args: ["--force", "--sign", "-", cliURL.path])
        try runCodesign(args: ["--force", "--sign", "-", appURL.path])

        let adhoc = await ReleaseVerification.inspectBundle(at: appURL)
        #expect(adhoc.signaturePosture == .adhoc)
        #expect(adhoc.signaturePosture.isSignedAndValid)
        #expect(!adhoc.signaturePosture.isTrustedDeveloperID)
        #expect(adhoc.signaturePosture.pillTitle == "Ad-hoc (Dev)")
        #expect(adhoc.cdHash != nil)
        #expect(adhoc.teamID == nil)
        #expect(adhoc.hasEmbeddedCLI)
        let dmgCmd = adhoc.verificationCommands.first { $0.label == "Download fingerprint" }?.command
        #expect(dmgCmd == "shasum -a 256 ~/Downloads/Regents-Cloak-0.6.11-381.dmg")
        let relCmd = adhoc.verificationCommands.first { $0.label.hasPrefix("Release signature") }?.command
        #expect(relCmd?.contains("--public-key <RELEASE_KEY_BASE64>") == true)
        #expect(relCmd?.contains("Regents-Cloak-0.6.11-381.dmg") == true)

        // Tampering with Info.plist invalidates the sealed signature on disk.
        var tamperedPlist = plist
        tamperedPlist["CFBundleName"] = "TamperedCloak"
        let tamperedData = try PropertyListSerialization.data(fromPropertyList: tamperedPlist, format: .xml, options: 0)
        try tamperedData.write(to: appURL.appendingPathComponent("Contents/Info.plist"))

        let tampered = await ReleaseVerification.inspectBundle(at: appURL)
        if case .invalid = tampered.signaturePosture {
            #expect(!tampered.signaturePosture.isSignedAndValid)
        } else {
            Issue.record("Expected `.invalid` signature posture after tampering Info.plist, got \(tampered.signaturePosture)")
        }
    }

    @Test func receiptBundleExportIsOwnerOnlyRedactedAndDetectsTampering() throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("cloak-receipt-test-\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }

        let turnID = UUID()
        let rawSecretValue = "alice.secret@example.org"
        let prepared = PreparedCloudRequest(
            conversationID: UUID(),
            turnID: turnID,
            providerName: "NEAR AI",
            modelName: "zai-org/GLM-4.7",
            destination: "cloud-api.near.ai",
            transport: "Tor + Hybrid PQ TLS",
            outgoingText: "Contact [EMAIL 1]",
            wireMessages: [
                CloudWireMessage(index: 0, role: "user", content: "Contact [EMAIL 1]"),
            ],
            replacements: [
                CloudRequestReplacement(alias: "[EMAIL 1]", original: rawSecretValue, kind: "EMAIL"),
            ],
            replacementCount: 1,
            includedContext: CloudIncludedContext(priorTurnCount: 0),
            spending: CloudSpendingSummary(method: "NEAR Key", detail: "Confidential TEE"),
            rewrittenLocally: true,
            restoresInReply: true)
        let sig = NearResponseSignature(
            status: .verified,
            kind: .providerTee,
            chatId: "chat1",
            signingAlgo: "ed25519",
            signingAddress: "ed25519:abc",
            requestHash: "reqhash",
            responseHash: "resphash")
        var receipt = SentCloudReceipt(from: prepared, sentAt: Date(timeIntervalSince1970: 1_780_000_000))
        receipt.nearSignature = sig

        let bundle = CloudReceiptBundleExporter.makeBundle(
            receipts: [receipt],
            build: CloudReceiptBundle.BuildPosture(
                release: "0.6.11-381",
                securityProfile: "Private Cloud",
                binarySHA256: "deadbeef"),
            teeAttestation: CloudReceiptBundle.AttestationSummary(
                modelID: "zai-org/GLM-4.7",
                checkedAt: Date(timeIntervalSince1970: 1_780_000_000),
                tlsProtocol: "TLSv1.3",
                tlsKeyExchange: "X25519MLKEM768",
                isHybridPostQuantumTLS: true),
            exportedAt: Date(timeIntervalSince1970: 1_780_000_005))

        let outURL = dir.appendingPathComponent("receipts.json")
        try CloudReceiptBundleExporter.saveOwnerOnly(bundle, to: outURL)

        let attrs = try fm.attributesOfItem(atPath: outURL.path)
        let perms = (attrs[.posixPermissions] as? NSNumber)?.intValue
        #expect(perms == 0o600)

        let rawJSON = try String(contentsOf: outURL, encoding: .utf8)
        #expect(!rawJSON.contains(rawSecretValue))
        #expect(rawJSON.contains("cloud-api.near.ai"))

        let verified = try CloudReceiptBundleExporter.verifyFile(at: outURL)
        #expect(verified.isValid)
        #expect(verified.digestMatches)
        #expect(!verified.unsupportedSchemaVersion)
        #expect(verified.verifiedNearSignatureCount == 1)
        #expect(verified.bundle.entries.first?.replacedKinds == ["EMAIL"])

        // Tamper 1 field on disk and ensure SHA-256 verification fails.
        let tamperedJSON = rawJSON.replacingOccurrences(of: "\"replacementCount\" : 1", with: "\"replacementCount\" : 0")
        #expect(tamperedJSON != rawJSON)
        try tamperedJSON.write(to: outURL, atomically: true, encoding: .utf8)

        let tamperedResult = try CloudReceiptBundleExporter.verifyFile(at: outURL)
        #expect(!tamperedResult.isValid)
        #expect(!tamperedResult.digestMatches)
    }

    @Test func formalCatalogReflectsRealRepoSpecsAndZ3Coverage() {
        #expect(FormalVerificationCatalog.stateMachines.count == 19)
        #expect(FormalVerificationCatalog.tlaConfigCount == 89)
        #expect(FormalVerificationCatalog.z3EvaluatedCount == 6)
        #expect(FormalVerificationCatalog.z3UnsupportedCount == 0)
        #expect(FormalVerificationCatalog.stateMachines.contains { $0.id == "GuestFilesystemIsolation" })
        #expect(FormalVerificationCatalog.stateMachines.contains { $0.id == "SpendLedger" })
        #expect(FormalVerificationCatalog.stateMachines.contains { $0.id == "ArcBridgeJournal" })
        #expect(FormalVerificationCatalog.stateMachines.contains { $0.id == "SecurityProfileGate" })
        #expect(FormalVerificationCatalog.stateMachines.contains { $0.id == "ShieldedWallet" })
        #expect(FormalVerificationCatalog.stateMachines.contains { $0.id == "ShieldedWalletBroadcast" })
        #expect(FormalVerificationCatalog.stateMachines.contains { $0.id == "ShieldedWalletPhase3SwapAndAIFund" })
        #expect(FormalVerificationCatalog.stateMachines.contains { $0.id == "ShieldedWalletHardwareCustody" })
        #expect(FormalVerificationCatalog.stateMachines.contains { $0.id == "PrivacyPoolsV2Lifecycle" })
        #expect(FormalVerificationCatalog.stateMachines.contains { $0.id == "RegentsAccountLink" })
        #expect(FormalVerificationCatalog.stateMachines.contains { $0.id == "PqFramesAccountLifecycle" })
        #expect(FormalVerificationCatalog.stateMachines.contains { $0.id == "ShieldedWalletLeanPcs" })
        #expect(FormalVerificationCatalog.stateMachines.contains { $0.id == "SurplusPaymentAndPrivacy" })
        #expect(FormalVerificationCatalog.stateMachines.contains { $0.id == "KeychainKeySafety" })
        #expect(FormalVerificationCatalog.containmentPolicies.count == 2)

        for spec in FormalVerificationCatalog.containmentPolicies {
            #expect(!spec.mappedCode.contains("guest/init "))
            #expect(spec.mappedCode.contains("guest/image/init"))
        }
        #expect(FormalVerificationCatalog.scopeDisclaimer.contains("not executed inside the Mac app"))
        #expect(UnifiedBalanceSummary.formatUSD(.max).hasPrefix("$"))
        #expect(UnifiedBalanceSummary.formatUSD(4_999) == "<$0.01")
    }

    private func runCodesign(args: [String]) throws {
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/codesign")
        proc.arguments = args
        let err = Pipe()
        proc.standardError = err
        try proc.run()
        proc.waitUntilExit()
        if proc.terminationStatus != 0 {
            let msg = String(data: err.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
            struct CodesignError: Error, CustomStringConvertible { let description: String }
            throw CodesignError(description: "codesign failed (\(proc.terminationStatus)): \(msg)")
        }
    }
}
