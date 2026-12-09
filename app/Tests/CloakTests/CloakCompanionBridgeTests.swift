import CloakChat
import CryptoKit
import Foundation
import Testing
@Suite("Cloak Mac Companion Bridge v2")
struct CloakCompanionBridgeTests {
    @Test("Bonjour TXT record round-trips metadata and rejects invalid records")
    func bonjourTXTRecordRoundTrip() throws {
        let meta = CloakBonjourMetadata(deviceName: "Sean MacBook Pro", fingerprint: "0123456789abcdef", tailscaleOrigin: "https://sean-mbp.tailnet.ts.net:8443")
        let txt = meta.txtRecordDictionary(), decoded = try #require(CloakBonjourMetadata(txtRecord: txt))
        #expect(decoded.version == 2); #expect(decoded.proto == "cloak-handoff"); #expect(decoded.deviceName == "Sean MacBook Pro")
        #expect(decoded.fingerprint == "0123456789abcdef"); #expect(decoded.tailscaleOrigin == "https://sean-mbp.tailnet.ts.net:8443")
        #expect(decoded.capabilities.contains("wallets")); #expect(decoded.capabilities.contains("guardian"))
        var tampered = txt; tampered["fp"] = Data("bad-fp".utf8)
        #expect(CloakBonjourMetadata(txtRecord: tampered) == nil)
    }
    @Test("Pairing payload parses dual LAN + Tailscale URL and JSON formats cleanly")
    func pairingPayloadDualURLAndJSON() throws {
        let parsed = try CloakPairingPayload.parse("regentsmobile://cloak-pair?v=2&invite=abc123token&lan=http://192.168.1.42:17654&server=https://mac.tailnet.ts.net:8443&bonjour=MacBook%20Pro&name=MacBook%20Pro&fp=abcdef0123456789")
        #expect(parsed.version == 2); #expect(parsed.invite == "abc123token"); #expect(parsed.lanOrigin?.absoluteString == "http://192.168.1.42:17654")
        #expect(parsed.tailscaleOrigin?.absoluteString == "https://mac.tailnet.ts.net:8443"); #expect(parsed.bonjourServiceName == "MacBook Pro"); #expect(parsed.fingerprint == "abcdef0123456789")
        #expect(try CloakPairingPayload.parse(parsed.pairingURL().absoluteString) == parsed)
        let fromJSON = try CloakPairingPayload.parse(#"{"v":2,"type":"cloak-pair","invite":"abc123token","lan":"http://studio.local:17654","server":"https://mac.tailnet.ts.net:8443","bonjour":"Studio","name":"Studio","fp":"abcdef0123456789"}"#)
        #expect(fromJSON.lanOrigin?.host == "studio.local"); #expect(fromJSON.tailscaleOrigin?.host == "mac.tailnet.ts.net")
    }
    @Test("Pairing payload rejects public HTTP LAN hosts, non-ts.net servers, and missing endpoints")
    func pairingPayloadValidationRejections() {
        #expect(throws: CloakPairingPayload.ParseError.invalidLANOrigin) { try CloakPairingPayload.parse("regentsmobile://cloak-pair?v=2&invite=tok&lan=http://8.8.8.8:17654") }
        #expect(throws: CloakPairingPayload.ParseError.invalidTailscaleOrigin) { try CloakPairingPayload.parse("regentsmobile://cloak-pair?v=2&invite=tok&server=https://evil.example.com:8443") }
        #expect(throws: CloakPairingPayload.ParseError.missingEndpoint) { try CloakPairingPayload.parse("regentsmobile://cloak-pair?v=2&invite=tok") }
        #expect(throws: CloakPairingPayload.ParseError.invalidFingerprint) { try CloakPairingPayload.parse("regentsmobile://cloak-pair?v=2&invite=tok&lan=http://10.0.0.2:17654&fp=ZZZZ") }
    }
    @Test("X-Cloak-Signature HMAC-SHA256 verifies valid payloads and rejects tampering")
    func companionSignatureVerification() {
        let bearer = "test-device-bearer-token-32-bytes-0001", deviceHash = CloakCompanionSignature.sha256Hex(bearer)
        let body = Data("{\"version\":1,\"totalSpendableMicroUSD\":16000000}".utf8)
        let header = CloakCompanionSignature.sign(body: body, deviceHashHex: deviceHash)
        #expect(header.hasPrefix("hmac-sha256="))
        #expect(CloakCompanionSignature.verify(header: header, body: body, bearerToken: bearer))
        #expect(!CloakCompanionSignature.verify(header: header, body: Data("{\"version\":1,\"totalSpendableMicroUSD\":99}".utf8), bearerToken: bearer))
        #expect(!CloakCompanionSignature.verify(header: header, body: body, bearerToken: "wrong-token"))
    }
    private func makeValidSummary(profile: SecurityProfile = .privateCloud) -> CloakCompanionWalletsSummary {
        let on = profile == .privateCloud
        return CloakCompanionWalletsSummary(
            generatedAt: "2026-12-06T23:30:00Z", deviceName: "Sean MacBook Pro", securityProfile: profile,
            totalSpendableMicroUSD: on ? 16_000_000 : 0, formattedTotalUSD: on ? "$16.00" : "$0.00", isLowBalance: false,
            boundless: .init(status: on ? .ready : .disabled, depositAddress: on ? "0x1111111111111111111111111111111111111111" : nil, walletBalanceMicroUSD: on ? 1_000_000 : 0, activeDepositMicroUSD: on ? 4_250_000 : 0, totalMicroUSD: on ? 5_250_000 : 0, canRefill: on),
            surplus: .init(status: on ? .ready : .disabled, billingMode: .wallet, depositAddress: on ? "0x2222222222222222222222222222222222222222" : nil, walletBalanceMicroUSD: on ? 2_500_000 : 0, apiCreditMicroUSD: 0, totalMicroUSD: on ? 2_500_000 : 0, canRefill: on),
            venice: .init(status: on ? .ready : .disabled, billingMode: .wallet, depositAddress: on ? "0x3333333333333333333333333333333333333333" : nil, walletBalanceMicroUSD: on ? 2_250_000 : 0, usdCreditMicroUSD: on ? 3_500_000 : 0, diemCreditMicroUSD: 0, totalMicroUSD: on ? 5_750_000 : 0, canRefill: on),
            arc: .init(status: on ? .idle : .disabled, depositAddress: on ? "0x4444444444444444444444444444444444444444" : nil, erc20BalanceMicroUSD: on ? 2_500_000 : 0, gatewayBalanceMicroUSD: 0, totalMicroUSD: on ? 2_500_000 : 0, pendingCCTPBurns: 0, bridgeAvailable: on, canRefill: on),
            shielded: .init(status: .locked, network: "Ethereum", chainID: 1, torPosture: .offline, noteCount: 0, shieldedBalanceText: nil, isAvailable: false)
        )
    }
    @Test("Wallet summary redactor allows clean summaries and blocks secrets, paths, and profile leaks")
    func walletSummaryRedaction() throws {
        #expect(!(try CloakCompanionRedactor.validatedSummaryData(makeValidSummary(profile: .privateCloud))).isEmpty)
        #expect(!(try CloakCompanionRedactor.validatedSummaryData(makeValidSummary(profile: .localOnly))).isEmpty)
        let priv = makeValidSummary(), loc = makeValidSummary(profile: .localOnly)
        let leakedKey = CloakCompanionWalletsSummary(generatedAt: "2026-12-06T23:30:00Z", deviceName: "Mac", securityProfile: .privateCloud, totalSpendableMicroUSD: 0, formattedTotalUSD: "$0.00", isLowBalance: false, boundless: priv.boundless, surplus: priv.surplus, venice: priv.venice, arc: priv.arc, shielded: .init(status: .ready, shieldedBalanceText: "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef", isAvailable: true))
        #expect(throws: CloakCompanionRedactor.RedactionError.forbiddenSecretOrPathDetected) { try CloakCompanionRedactor.validatedSummaryData(leakedKey) }
        let leakedPath = CloakCompanionWalletsSummary(generatedAt: "2026-12-06T23:30:00Z", deviceName: "/Users/sean/Library/Cloak", securityProfile: .localOnly, totalSpendableMicroUSD: 0, formattedTotalUSD: "$0.00", isLowBalance: false, boundless: loc.boundless, surplus: loc.surplus, venice: loc.venice, arc: loc.arc, shielded: loc.shielded)
        #expect(throws: CloakCompanionRedactor.RedactionError.forbiddenSecretOrPathDetected) { try CloakCompanionRedactor.validatedSummaryData(leakedPath) }
        let profileLeak = CloakCompanionWalletsSummary(generatedAt: "2026-12-06T23:30:00Z", deviceName: "Mac", securityProfile: .localOnly, totalSpendableMicroUSD: 16_000_000, formattedTotalUSD: "$16.00", isLowBalance: false, boundless: priv.boundless, surplus: priv.surplus, venice: priv.venice, arc: priv.arc, shielded: loc.shielded)
        #expect(throws: CloakCompanionRedactor.RedactionError.securityProfileViolation) { try CloakCompanionRedactor.validatedSummaryData(profileLeak) }
    }
    @Test("Remote approval policy enforces shielded, large Arc bridge, daily cap, and overflow safety")
    func remoteApprovalPolicyEvaluation() {
        let policy = CloakRemoteApprovalPolicy(dailyAutoApproveCapMicroUSD: 50_000_000, largeArcBridgeThresholdMicroUSD: 25_000_000)
        #expect(policy.evaluate(kind: .walletTransfer, amountMicroUSD: 10_000_000, spentTodayMicroUSD: 5_000_000, isPhonePaired: true) == .autoApprove)
        if case .requireRemoteFaceID = policy.evaluate(kind: .shieldedWithdrawal, amountMicroUSD: 1_000_000, spentTodayMicroUSD: 0, isPhonePaired: true) {} else { Issue.record("Shielded withdrawal must always require Face ID co-sign when paired") }
        if case .requireLocalConfirmation = policy.evaluate(kind: .shieldedWithdrawal, amountMicroUSD: 1_000_000, spentTodayMicroUSD: 0, isPhonePaired: false) {} else { Issue.record("Shielded withdrawal must fall back to local confirmation when unpaired") }
        if case .requireRemoteFaceID = policy.evaluate(kind: .arcBridge, amountMicroUSD: 30_000_000, spentTodayMicroUSD: 0, isPhonePaired: true) {} else { Issue.record("Large Arc bridge above threshold must require Face ID co-sign") }
        if case .requireRemoteFaceID = policy.evaluate(kind: .walletTransfer, amountMicroUSD: 10, spentTodayMicroUSD: UInt64.max - 5, isPhonePaired: true) {} else { Issue.record("Overflowing daily spend must fail closed to Face ID co-sign") }
        for kind in [CloakRemoteApprovalKind.railgunShielded, .privacyPoolsV2, .zkapiCredential, .pqFrameTx] {
            #expect(kind.isPrivateMoneyRail)
            if case .requireRemoteFaceID = policy.evaluate(kind: kind, amountMicroUSD: 1_000, spentTodayMicroUSD: 0, isPhonePaired: true) {} else { Issue.record("\(kind.rawValue) must always require Face ID co-sign when paired") }
            if case .requireLocalConfirmation = policy.evaluate(kind: kind, amountMicroUSD: 1_000, spentTodayMicroUSD: 0, isPhonePaired: false) {} else { Issue.record("\(kind.rawValue) must require local confirmation when unpaired") }
        }
    }
    @Test("Guardian bundle wraps encrypted .cloakvault envelope without exposing plaintext keys")
    func guardianBundleIntegrity() throws {
        let secretKeyHex = "0x1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef"
        let tempoKeyHex = "0xfedcba0987654321fedcba0987654321fedcba0987654321fedcba0987654321"
        let veniceAddr = try #require(WalletRecoveryVault.Entry(kind: .venice, address: "0x0", privateKeyHex: secretKeyHex).keyData.flatMap { WalletRecoveryVault.deriveEVMAddress(privateKey: $0) })
        let tempoAddr = try #require(WalletRecoveryVault.Entry(kind: .tempo, address: "0x0", privateKeyHex: tempoKeyHex).keyData.flatMap { WalletRecoveryVault.deriveEVMAddress(privateKey: $0) })
        let vaultData = try WalletRecoveryVault.seal(entries: [.init(kind: .venice, address: veniceAddr, privateKeyHex: secretKeyHex), .init(kind: .tempo, address: tempoAddr, privateKeyHex: tempoKeyHex)], passphrase: "correct-horse-battery-staple", rounds: 100_000)
        let bundle = try CloakGuardianBuilder.build(fromEncryptedVaultData: vaultData, walletAddresses: [.venice: veniceAddr, .tempo: tempoAddr], deviceName: "Sean MacBook Pro")
        try CloakGuardianBuilder.verifyIntegrity(bundle)
        let jsonString = try #require(String(data: try JSONEncoder().encode(bundle), encoding: .utf8))
        #expect(!jsonString.contains(secretKeyHex)); #expect(!jsonString.contains("privateKeyHex"))
        let tampered = CloakGuardianBundle(schemaVersion: bundle.schemaVersion, bundleID: bundle.bundleID, deviceName: bundle.deviceName, createdAt: bundle.createdAt, walletKinds: bundle.walletKinds, walletAddresses: bundle.walletAddresses, envelopeSHA256: String(repeating: "0", count: 64), envelope: bundle.envelope)
        #expect(throws: CloakGuardianBuilder.GuardianError.checksumMismatch) { try CloakGuardianBuilder.verifyIntegrity(tampered) }
        #expect(try WalletRecoveryVault.open(data: try JSONEncoder().encode(bundle.envelope), passphrase: "correct-horse-battery-staple").entries.count == 2)
    }
    @Test("Remote chat turn folder policy authorizes only folders both approved on Mac and shared with iPhone")
    func remoteChatTurnFolderPolicy() throws {
        let dirA = FileManager.default.temporaryDirectory.appendingPathComponent("cloak-test-a-\(UUID().uuidString)")
        let dirB = FileManager.default.temporaryDirectory.appendingPathComponent("cloak-test-b-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dirA, withIntermediateDirectories: true); try FileManager.default.createDirectory(at: dirB, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dirA); try? FileManager.default.removeItem(at: dirB) }
        let folderA = try #require(PhoneScreenshotFolder(path: dirA.path, scope: "test")), folderB = try #require(PhoneScreenshotFolder(path: dirB.path, scope: "test"))
        #expect(CloakRemoteChatPolicy.authorizeFolders(requestedIDs: [folderA.id], sharedIDs: [folderA.id], approvedFolders: [folderA, folderB])?.map(\.id) == [folderA.id])
        #expect(CloakRemoteChatPolicy.authorizeFolders(requestedIDs: [folderA.id, folderB.id], sharedIDs: [folderA.id], approvedFolders: [folderA, folderB]) == nil)
    }
    @Test("Bonjour metadata carries cross-platform os key and control/earn capabilities")
    func bonjourCrossPlatformMetadata() throws {
        let txt = CloakBonjourMetadata(deviceName: "Sean Workstation", fingerprint: "0123456789abcdef", platform: .linux).txtRecordDictionary()
        let parsed = try #require(CloakBonjourMetadata(txtRecord: txt))
        #expect(parsed.platform == .linux); #expect(parsed.capabilities.contains("control")); #expect(parsed.capabilities.contains("earn"))
    }
    @Test("Control status redactor allows clean Darkbloom/Antseed status and rejects local path leaks")
    func controlStatusRedaction() throws {
        let clean = CloakCompanionControlStatus(platform: .macos, deviceName: "Sean Mac Studio", securityProfile: .privateCloud, appsPaused: false, connectedAppCount: 2, earn: .init(providers: [
            .init(id: "darkbloom", name: "Darkbloom", status: "serving", canControl: true, activeModel: "Qwen 3.8 27B", requestsServed: 14, settlement: "0% Regents cut", detail: "Serving"),
            .init(id: "antseed", name: "Antseed", status: "coming_soon", canControl: false, settlement: "P2P USDC on Base", detail: "Peer-to-peer inference marketplace"),
        ]), updatedAt: "2026-12-07T19:00:00Z")
        #expect(!(try CloakCompanionRedactor.validatedControlStatusData(clean)).isEmpty)
        let leaked = CloakCompanionControlStatus(platform: .macos, deviceName: "/Users/sean/MacStudio", securityProfile: .localOnly, appsPaused: true, connectedAppCount: 0, earn: .init(providers: []), updatedAt: "2026-12-07T19:00:00Z")
        #expect(throws: CloakCompanionRedactor.RedactionError.forbiddenSecretOrPathDetected) { try CloakCompanionRedactor.validatedControlStatusData(leaked) }
        let withPresence = CloakCompanionControlStatus(platform: .macos, deviceName: "Studio", securityProfile: .privateCloud, appsPaused: false, connectedAppCount: 1, activeAtKeyboard: true, idleSeconds: 12, earn: .init(providers: []), updatedAt: "2026-12-09T12:00:00Z")
        let encoded = try CloakCompanionRedactor.validatedControlStatusData(withPresence)
        let decoded = try JSONDecoder().decode(CloakCompanionControlStatus.self, from: encoded)
        #expect(decoded.activeAtKeyboard && decoded.idleSeconds == 12)
        let policy = CloakRemoteApprovalPolicy()
        for kind in [CloakRemoteApprovalKind.secretTripwire, .permissionCenter] {
            #expect(!kind.isPrivateMoneyRail)
            if case .requireRemoteFaceID = policy.evaluate(kind: kind, amountMicroUSD: 0, spentTodayMicroUSD: 0, isPhonePaired: true) {} else { Issue.record("\(kind.rawValue) must require Face ID when paired") }
        }
    }
}
