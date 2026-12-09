import CloakChat
import Foundation
import Testing
private final class InMemoryRegentsStorage: RegentsAccountSessionStorage, @unchecked Sendable {
    private let lock = NSLock()
    private var stored: SealedRegentsAccountSession?
    func load() throws(RegentsAccountError) -> SealedRegentsAccountSession? {
        lock.lock()
        defer { lock.unlock() }
        return stored
    }
    func save(_ session: SealedRegentsAccountSession) throws(RegentsAccountError) {
        lock.lock()
        stored = session
        lock.unlock()
    }
    func clear() throws(RegentsAccountError) {
        lock.lock()
        stored = nil
        lock.unlock()
    }
}
private actor MockRegentsTransport: RegentsAccountTransport {
    var requestCount = 0
    var approved = false
    var consumed = false
    var lastChallenge: String?
    var lastPubKey: String?
    var revoked = false
    func setApproved(_ value: Bool) {
        approved = value
    }
    func send(_ request: URLRequest) async throws(RegentsAccountError) -> RegentsHTTPResponse {
        requestCount += 1
        let path = request.url?.path ?? ""
        if path.hasSuffix("/device-link/start") {
            let json = (try? JSONSerialization.jsonObject(with: request.httpBody ?? Data())) as? [String: Any]
            lastChallenge = json?["pkceChallengeS256"] as? String
            lastPubKey = json?["deviceSigningPubKeyB64Url"] as? String
            let payload: [String: Any] = [
                "linkId": "lnk_swift_001",
                "shortCode": "RGT-9021",
                "qrUrl": "https://regents.sh/link?id=lnk_swift_001&c=RGT-9021",
                "pollIntervalSeconds": 1,
                "expiresAtUnix": 2_000_000_300,
            ]
            return RegentsHTTPResponse(
                statusCode: 201,
                body: try! JSONSerialization.data(withJSONObject: payload)
            )
        }
        if path.hasSuffix("/device-link/poll") {
            let json = (try? JSONSerialization.jsonObject(with: request.httpBody ?? Data())) as? [String: Any]
            let linkId = json?["linkId"] as? String ?? ""
            let verifier = json?["pkceVerifier"] as? String ?? ""
            let sig = json?["deviceSignatureB64Url"] as? String ?? ""
            let pkceOK = RegentsAccountCrypto.pkceS256Challenge(for: verifier) == lastChallenge
            let sigOK = RegentsAccountCrypto.verifyPollSignature(
                publicKeyB64Url: lastPubKey ?? "",
                linkId: linkId,
                pkceVerifier: verifier,
                signatureB64Url: sig
            )
            guard pkceOK, sigOK else {
                return RegentsHTTPResponse(statusCode: 403, body: Data("{\"status\":\"denied\"}".utf8))
            }
            if consumed {
                return RegentsHTTPResponse(statusCode: 403, body: Data("{\"status\":\"consumed\"}".utf8))
            }
            if !approved {
                return RegentsHTTPResponse(
                    statusCode: 200,
                    body: Data("{\"status\":\"pending\",\"expiresAtUnix\":2000000300}".utf8)
                )
            }
            consumed = true
            let body = """
            {
              "status": "approved",
              "deviceId": "dev_mac_swift",
              "deviceSessionToken": "clkdev_swift_tok",
              "sessionExpiresAtUnix": 2000086400,
              "account": {
                "privyUserId": "did:privy:swift001",
                "handle": "cloak.regents",
                "displayName": "Cloak Mac",
                "linkedWallets": [
                  {
                    "chainType": "ethereum",
                    "address": "0x2222222222222222222222222222222222222222",
                    "walletClientType": "privy",
                    "readOnly": false
                  }
                ],
                "linkedDevices": [
                  {
                    "deviceId": "dev_ios_swift",
                    "platform": "ios",
                    "label": "iPhone",
                    "boxPubKeyB64Url": "mockIosPubKey",
                    "lastSeenAtUnix": 2000000100
                  }
                ]
              }
            }
            """
            return RegentsHTTPResponse(statusCode: 200, body: Data(body.utf8))
        }
        if path.hasSuffix("/device-link/revoke") {
            revoked = true
            return RegentsHTTPResponse(statusCode: 200, body: Data("{\"revoked\":true}".utf8))
        }
        if path.hasSuffix("/cloak/presence") {
            return RegentsHTTPResponse(statusCode: 200, body: Data("{\"ok\":true}".utf8))
        }
        if path.hasSuffix("/cloak/directory") {
            return RegentsHTTPResponse(statusCode: 200, body: Data(#"{"privyUserId":"did:privy:swift001","desktopActiveAtKeyboard":true,"cloakDesktops":[{"deviceId":"dev_mac_swift","platform":"macos","label":"MacBook Pro","boxPubKeyB64Url":"mockBox","tailscaleOrigin":"https://mbp.tailnet.ts.net:8443","fingerprint":"0123456789abcdef","activeAtKeyboard":true,"lastSeenAtUnix":2000000100}],"cloudSprites":[{"id":7,"spriteName":"dev-sprite","url":"https://dev.sprites.dev","status":"stopped","observedAt":"2026-12-09T14:00:00Z","wakeOnOpenOnly":true}],"siwaAgents":[{"id":"agt_1","name":"Hermes","harness":"hermes","wallet":"0x2222222222222222222222222222222222222222","lastContactAt":null}]}"#.utf8))
        }
        if path.hasSuffix("/cloak/inbox") {
            let item = #"{"id":"inb_1","kind":"cloak_approval","approvalKind":"secret_tripwire","machineId":"dev_mac_swift","machineName":"MacBook Pro","title":"Secret blocked","summary":"API key detected","status":"pending","pushSuppressedReason":"desktop_keyboard_active","createdAt":"2026-12-09T14:00:00Z"}"#
            if request.httpMethod == "POST" {
                return RegentsHTTPResponse(statusCode: 201, body: Data("{\"item\":\(item),\"suppressMobilePush\":true}".utf8))
            }
            return RegentsHTTPResponse(statusCode: 200, body: Data("{\"desktopActiveAtKeyboard\":true,\"items\":[\(item)]}".utf8))
        }
        return RegentsHTTPResponse(statusCode: 404, body: Data("{}".utf8))
    }
}
@Suite("Optional Regents Account (Privy QR/PKCE) — SecurityProfile, Crypto & Isolation")
struct RegentsAccountTests {
    @Test("Blocks all network calls under Local only and Anon only")
    func blocksRestrictedProfilesWithZeroNetwork() async throws {
        let storage = InMemoryRegentsStorage()
        let transport = MockRegentsTransport()
        let client = try RegentsAccountClient(storage: storage, transport: transport, nowUnix: { 2_000_000_000 })
        for restricted in [SecurityProfile.localOnly, SecurityProfile.anonCloud] {
            do {
                _ = try await client.startDeviceLink(
                    profile: restricted,
                    deviceLabel: "Mac",
                    cloakVersion: "0.7.3"
                )
                Issue.record("Expected profileBlocked for \(restricted)")
            } catch RegentsAccountError.profileBlocked {
                // Expected fail-closed behavior.
            }
        }
        #expect(await transport.requestCount == 0)
    }
    @Test("Enforces PKCE S256, Ed25519 signature, read-only Privy wallet, single-use replay, and offline disconnect")
    func fullLifecycleAndCustodyInvariants() async throws {
        let storage = InMemoryRegentsStorage()
        let transport = MockRegentsTransport()
        let client = try RegentsAccountClient(storage: storage, transport: transport, nowUnix: { 2_000_000_000 })
        let pending = try await client.startDeviceLink(
            profile: .privateCloud,
            deviceLabel: "MacBook Pro",
            cloakVersion: "0.7.3"
        )
        #expect(pending.shortCode == "RGT-9021")
        #expect(pending.qrUrl.scheme == "https")
        let before = try await client.pollDeviceLink(profile: .privateCloud, pending: pending)
        #expect(before == .pending(expiresAtUnix: 2_000_000_300))
        await transport.setApproved(true)
        let after = try await client.pollDeviceLink(profile: .privateCloud, pending: pending)
        guard case .approved(let deviceId, let account) = after else {
            Issue.record("Expected approved status, got \(after)")
            return
        }
        #expect(deviceId == "dev_mac_swift")
        #expect(account.privyUserId == "did:privy:swift001")
        #expect(account.linkedWallets.count == 1)
        #expect(account.linkedWallets[0].readOnly == true)
        #expect(account.linkedDevices.first?.platform == "ios")
        // Single-use replay blocked!
        let replay = try await client.pollDeviceLink(profile: .privateCloud, pending: pending)
        #expect(replay == .consumed)
        // Switching to Local only suspends account without deleting user's choice until disconnect.
        let suspended = try client.status(in: .localOnly)
        #expect(suspended.connected)
        #expect(suspended.suspendedByProfile)
        // Disconnect under Local only wipes local Keychain immediately with zero outbound calls.
        let reqsBefore = await transport.requestCount
        let remoteRevoked = try await client.disconnect(profile: .localOnly)
        #expect(!remoteRevoked)
        #expect(await transport.requestCount == reqsBefore)
        #expect(try !client.status(in: .privateCloud).connected)
    }
    @Test("Rejects non-HTTPS remote Regents API base URLs")
    func rejectsPlainHTTP() {
        #expect(throws: RegentsAccountError.httpsRequired) {
            _ = try RegentsAccountClient(apiBase: URL(string: "http://regents.sh")!)
        }
    }
    @Test("Presence, directory, and inbox obey PrivateCloud-only gate and https://*.ts.net validation")
    func presenceDirectoryInboxAndTailscaleGate() async throws {
        let storage = InMemoryRegentsStorage(), transport = MockRegentsTransport()
        let client = try RegentsAccountClient(storage: storage, transport: transport, nowUnix: { 2_000_000_000 })
        do {
            _ = try await client.startDeviceLink(profile: .privateCloud, deviceLabel: "Mac", cloakVersion: "0.7.3", tailscaleOrigin: "https://evil.example.com")
            Issue.record("Expected invalidEndpoint for non-ts.net tailscaleOrigin")
        } catch RegentsAccountError.invalidEndpoint {}
        let pending = try await client.startDeviceLink(profile: .privateCloud, deviceLabel: "Mac", cloakVersion: "0.7.3", tailscaleOrigin: "https://mbp.tailnet.ts.net:8443", fingerprint: "0123456789abcdef")
        await transport.setApproved(true)
        _ = try await client.pollDeviceLink(profile: .privateCloud, pending: pending)
        let reqsBeforeRestricted = await transport.requestCount
        for restricted in [SecurityProfile.localOnly, .anonCloud] {
            do { try await client.reportPresence(profile: restricted, activeAtKeyboard: true, idleSeconds: 2); Issue.record("Expected profileBlocked") } catch RegentsAccountError.profileBlocked {}
            do { _ = try await client.fetchDirectory(profile: restricted); Issue.record("Expected profileBlocked") } catch RegentsAccountError.profileBlocked {}
            do { _ = try await client.fetchInbox(profile: restricted); Issue.record("Expected profileBlocked") } catch RegentsAccountError.profileBlocked {}
            do { _ = try await client.postInboxApproval(profile: restricted, request: .init(approvalKind: "secret_tripwire", title: "T", summary: "S")); Issue.record("Expected profileBlocked") } catch RegentsAccountError.profileBlocked {}
        }
        #expect(await transport.requestCount == reqsBeforeRestricted)
        try await client.reportPresence(profile: .privateCloud, activeAtKeyboard: true, idleSeconds: 5, tailscaleOrigin: "https://mbp.tailnet.ts.net:8443", fingerprint: "0123456789abcdef")
        let dir = try await client.fetchDirectory(profile: .privateCloud)
        #expect(dir.desktopActiveAtKeyboard && dir.cloakDesktops.first?.activeAtKeyboard == true && dir.cloakDesktops.first?.tailscaleOrigin == "https://mbp.tailnet.ts.net:8443" && dir.cloudSprites.first?.id == "7" && dir.siwaAgents.count == 1)
        let posted = try await client.postInboxApproval(profile: .privateCloud, request: .init(approvalKind: "secret_tripwire", machineId: "dev_mac_swift", machineName: "MacBook Pro", title: "Secret blocked", summary: "API key detected"))
        #expect(posted.suppressMobilePush && posted.item.id == "inb_1" && posted.item.kind == "cloak_approval" && posted.item.approvalKind == "secret_tripwire")
        let inbox = try await client.fetchInbox(profile: .privateCloud)
        #expect(inbox.desktopActiveAtKeyboard && inbox.items.count == 1)
    }
}
