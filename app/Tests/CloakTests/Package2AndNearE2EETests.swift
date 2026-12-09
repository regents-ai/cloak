import CloakChat
import CloakDoor
import CloakSupervisor
import CryptoKit
import Foundation
import Testing

@Suite("Package 2 Connected Apps & NEAR E2EE v4 Continuation")
struct Package2AndNearE2EETests {
    @Test("Per-app routing, project private terms, What Cloak sent receipts, and policy persistence")
    @MainActor
    func perAppRoutingAndReceipts() async throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "cloak-pkg2-routing-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true); defer { try? FileManager.default.removeItem(at: dir) }
        let symmetric = SymmetricKey(data: Data(repeating: 0x33, count: 32)), projectAlphaID = UUID()
        actor HitCounter {
            var localCalls = 0, nearCalls = 0, lastNearBody = ""
            func hitLocal() { localCalls += 1 }
            func hitNear(_ body: Data) { nearCalls += 1; lastNearBody = String(decoding: body, as: UTF8.self) }
        }
        let hits = HitCounter()
        let parts = Door.Parts(
            reword: { texts throws(RewriteStop) in texts }, queue: PayQueue(line: { _, _ in throw POSIXError(.EIO) }), exchange: { _, _ in throw POSIXError(.EIO) },
            wallet: { nil }, key: { Data() }, sealing: { symmetric }, macRoute: { .local },
            localModels: { Data(#"{"object":"list","data":[{"id":"inkling-local","object":"model"},{"id":"qwen-local","object":"model"}]}"#.utf8) },
            localComplete: { body in
                await hits.hitLocal()
                let model = ((try JSONSerialization.jsonObject(with: body) as? [String: Any])?["model"] as? String) ?? "unknown"
                return Data(#"{"id":"chatcmpl-local","object":"chat.completion","model":"\#(model)","choices":[{"index":0,"message":{"role":"assistant","content":"local:\#(model)"},"finish_reason":"stop"}]}"#.utf8)
            },
            nearModels: { Data(#"{"object":"list","data":[{"id":"Qwen/Qwen3.8-27B","object":"model","owned_by":"near-ai"}]}"#.utf8) },
            nearComplete: { body in
                await hits.hitNear(body)
                let replyText = String(decoding: body, as: UTF8.self).contains("[ENTITY_1]") ? "Reviewed project [ENTITY_1] inside NEAR enclave." : "Reviewed inside NEAR enclave."
                let escaped = replyText.replacingOccurrences(of: "\"", with: "\\\"")
                return Data(#"{"id":"chatcmpl-near","object":"chat.completion","model":"Qwen/Qwen3.8-27B","choices":[{"index":0,"message":{"role":"assistant","content":"\#(escaped)"},"finish_reason":"stop"}]}"#.utf8)
            },
            privacyPolicyForProject: { projectID in
                projectID == projectAlphaID
                    ? (PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, neuralPII: false, privateTerms: ["CedarRelay"]), "Project Alpha")
                    : (PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, neuralPII: false, privateTerms: []), nil)
            },
            routeTransportDescription: { $0 == .near ? "Direct HTTPS · hardware-attested NEAR enclave · \(Near.encryptionLabel)" : "On this Mac" })

        let appsFile = dir.appending(path: "apps.sealed"), door = Door(file: appsFile, wallet: dir, parts: parts, port: { 0 })
        await door.open(); for _ in 0..<40 where door.state == .closed { try? await Task.sleep(for: .milliseconds(25)) }; try #require(door.state == .open)
        let passLocal = try #require(await door.add("OpenCode")), passNear = try #require(await door.add("Claude Code"))
        let appLocal = try #require(door.apps.first { $0.name == "OpenCode" }), appNear = try #require(door.apps.first { $0.name == "Claude Code" })
        #expect(door.updateAppPolicy(appLocal.id) { $0.route = .local; $0.modelOverride = "qwen-local" })
        #expect(door.updateAppPolicy(appNear.id) { $0.route = .near; $0.projectID = projectAlphaID })

        var reqLocal = URLRequest(url: URL(string: "\(door.baseURL)/v1/chat/completions")!); reqLocal.httpMethod = "POST"
        reqLocal.setValue("Bearer \(passLocal)", forHTTPHeaderField: "Authorization"); reqLocal.setValue("application/json", forHTTPHeaderField: "Content-Type")
        reqLocal.httpBody = Data(#"{"model":"inkling-local","messages":[{"role":"user","content":"ping"}]}"#.utf8)
        let (localData, localResp) = try await URLSession.shared.data(for: reqLocal)
        #expect((localResp as? HTTPURLResponse)?.statusCode == 200); #expect(String(decoding: localData, as: UTF8.self).contains("local:qwen-local"))

        var reqNear = URLRequest(url: URL(string: "\(door.baseURL)/v1/chat/completions")!); reqNear.httpMethod = "POST"
        reqNear.setValue("Bearer \(passNear)", forHTTPHeaderField: "Authorization"); reqNear.setValue("application/json", forHTTPHeaderField: "Content-Type")
        reqNear.httpBody = Data(#"{"model":"Qwen/Qwen3.8-27B","messages":[{"role":"user","content":"Audit CedarRelay architecture"}]}"#.utf8)
        let (nearData, nearResp) = try await URLSession.shared.data(for: reqNear)
        #expect((nearResp as? HTTPURLResponse)?.statusCode == 200)
        let nearReplyText = String(decoding: nearData, as: UTF8.self); #expect(nearReplyText.contains("CedarRelay")); #expect(!nearReplyText.contains("[ENTITY_1]"))

        let outboundNear = await hits.lastNearBody; #expect(!outboundNear.contains("CedarRelay")); #expect(outboundNear.contains("[ENTITY_1]"))
        #expect(await hits.localCalls == 1); #expect(await hits.nearCalls == 1)

        let nearRequest = try #require(door.requests.first { $0.route == .near })
        #expect(nearRequest.destination == "NEAR AI · Qwen3.8-27B"); #expect(nearRequest.projectName == "Project Alpha"); #expect(nearRequest.restoredPlaceholderCount == 1)
        let receipt = try #require(nearRequest.sentReceipt)
        #expect(receipt.destination == "NEAR AI · Qwen3.8-27B"); #expect(receipt.transport.contains("E2EE v4")); #expect(receipt.replacementCount >= 1)
        #expect(receipt.replacements.contains(where: { $0.original == "CedarRelay" })); #expect(receipt.restoredPlaceholderCount == 1); #expect(receipt.includedContext.projectName == "Project Alpha")
        await door.close()

        let reloaded = Door(file: appsFile, wallet: dir, parts: parts, port: { 0 }); await reloaded.load()
        let reloadedLocal = try #require(reloaded.apps.first { $0.id == appLocal.id }), reloadedNear = try #require(reloaded.apps.first { $0.id == appNear.id })
        #expect(reloadedLocal.policy.route == .local); #expect(reloadedLocal.policy.modelOverride == "qwen-local")
        #expect(reloadedNear.policy.route == .near); #expect(reloadedNear.policy.projectID == projectAlphaID)
    }

    @Test("Per-app pause isolates one app and allowedAlternatives fails over only on route unavailability")
    @MainActor
    func perAppPauseAndAlternatives() async throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "cloak-pkg2-pause-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true); defer { try? FileManager.default.removeItem(at: dir) }
        let symmetric = SymmetricKey(data: Data(repeating: 0x55, count: 32))
        let parts = Door.Parts(
            reword: { texts throws(RewriteStop) in texts }, queue: PayQueue(line: { _, _ in throw POSIXError(.EIO) }), exchange: { _, _ in throw POSIXError(.EIO) },
            wallet: { nil }, key: { Data() }, sealing: { symmetric }, macRoute: { .local },
            localModels: { Data(#"{"object":"list","data":[{"id":"cloak-local","object":"model"}]}"#.utf8) },
            localComplete: { _ in Data(#"{"id":"chatcmpl-local","object":"chat.completion","choices":[{"index":0,"message":{"role":"assistant","content":"ok-local"},"finish_reason":"stop"}]}"#.utf8) },
            nearModels: { throw NSError(domain: "test", code: 1, userInfo: [NSLocalizedDescriptionKey: "NEAR temporarily unreachable"]) },
            privacyPolicy: { PrivacyShieldPolicy(blockSecrets: true, maskEntities: false, neuralPII: false) })

        let door = Door(file: dir.appending(path: "apps.sealed"), wallet: dir, parts: parts, port: { 0 })
        await door.open(); for _ in 0..<40 where door.state == .closed { try? await Task.sleep(for: .milliseconds(25)) }; try #require(door.state == .open)
        let passA = try #require(await door.add("AppA")), passB = try #require(await door.add("AppB"))
        let appA = try #require(door.apps.first { $0.name == "AppA" }), appB = try #require(door.apps.first { $0.name == "AppB" })
        #expect(door.setAppPaused(appA.id, paused: true))

        func sendChat(pass: String, prompt: String) async throws -> (Int, String) {
            var req = URLRequest(url: URL(string: "\(door.baseURL)/v1/chat/completions")!); req.httpMethod = "POST"
            req.setValue("Bearer \(pass)", forHTTPHeaderField: "Authorization"); req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            req.httpBody = Data(#"{"model":"cloak-local","messages":[{"role":"user","content":"\#(prompt)"}]}"#.utf8)
            let (data, resp) = try await URLSession.shared.data(for: req)
            return ((resp as? HTTPURLResponse)?.statusCode ?? 0, String(decoding: data, as: UTF8.self))
        }
        let (aCode, aBody) = try await sendChat(pass: passA, prompt: "hello"); #expect(aCode == 503); #expect(aBody.contains("app_paused"))
        let (bCode, bBody) = try await sendChat(pass: passB, prompt: "hello"); #expect(bCode == 200); #expect(bBody.contains("ok-local"))

        #expect(door.updateAppPolicy(appB.id) { $0.route = .near; $0.allowedAlternatives = [.local] })
        let (fallbackCode, fallbackBody) = try await sendChat(pass: passB, prompt: "hello")
        #expect(fallbackCode == 200); #expect(fallbackBody.contains("ok-local")); #expect(door.requests.first?.route == .local)

        let (secretCode, secretBody) = try await sendChat(pass: passB, prompt: "token ghp_1234567890abcdef1234567890abcdef1234")
        #expect(secretCode == 400); #expect(secretBody.contains("secret_blocked"))
        await door.close()
    }

    @Test("Per-app daily/per-request spending limits and pending reservations enforce deterministically")
    func perAppSpendLimitsAndPendingFormatting() async {
        #expect(SpendSnapshot.formatTodayLine(spentMicroUSD: 320_000, limitMicroUSD: 2_000_000, pendingMicroUSD: 50_000) == "Today: $0.32 of $2.00 · $0.05 pending")
        #expect(SpendSnapshot.formatTodayLine(spentMicroUSD: 320_000, limitMicroUSD: 2_000_000, pendingMicroUSD: 0) == "Today: $0.32 of $2.00")
        let ledger = SpendLedger(), appA = UUID(), appB = UUID()
        let globalPolicy = SpendPolicy(enabled: true, dailyLimitMicroUSD: 5_000_000, perCallLimitMicroUSD: 1_000_000, allowedNetworks: [.base])
        let quoteA1 = SpendQuote(idempotencyKey: "a-1", appID: appA, service: "Connected App · AppA", provider: "venice", network: .base, expectedChainID: 8453, asset: "USDC", maxMicroUSD: 40_000, leavesThisMac: "Shielded prompt")
        let rejectedPerCall = await ledger.authorize(quoteA1, policy: globalPolicy, appDailyLimitMicroUSD: 60_000, appPerCallLimitMicroUSD: 30_000)
        guard case .rejected(.exceedsPerCallLimit(requested: 40_000, limit: 30_000)) = rejectedPerCall else { Issue.record("Expected per-app per-call limit rejection, got \(rejectedPerCall)"); return }
        guard case .approved(let resA1) = await ledger.authorize(quoteA1, policy: globalPolicy, appDailyLimitMicroUSD: 60_000, appPerCallLimitMicroUSD: 50_000) else { Issue.record("Expected approval for quoteA1"); return }
        #expect((await ledger.snapshot()).spendSummary(for: appA).reservedMicroUSD == 40_000)
        let quoteA2 = SpendQuote(idempotencyKey: "a-2", appID: appA, service: "Connected App · AppA", provider: "venice", network: .base, expectedChainID: 8453, asset: "USDC", maxMicroUSD: 30_000, leavesThisMac: "Shielded prompt")
        guard case .rejected(.exceedsDailyLimit) = await ledger.authorize(quoteA2, policy: globalPolicy, appDailyLimitMicroUSD: 60_000, appPerCallLimitMicroUSD: 50_000) else { Issue.record("Expected pending reservation to enforce AppA daily cap"); return }
        let quoteB1 = SpendQuote(idempotencyKey: "b-1", appID: appB, service: "Connected App · AppB", provider: "venice", network: .base, expectedChainID: 8453, asset: "USDC", maxMicroUSD: 200_000, leavesThisMac: "Shielded prompt")
        guard case .approved(let resB1) = await ledger.authorize(quoteB1, policy: globalPolicy, appDailyLimitMicroUSD: 1_000_000, appPerCallLimitMicroUSD: 500_000) else { Issue.record("Expected independent AppB approval"); return }
        await ledger.settle(reservationID: resA1, actualMicroUSD: 25_000); await ledger.settle(reservationID: resB1, actualMicroUSD: 150_000)
        let settledSnap = await ledger.snapshot()
        #expect(settledSnap.spendSummary(for: appA).spentTodayMicroUSD == 25_000); #expect(settledSnap.spendSummary(for: appA).reservedMicroUSD == 0); #expect(settledSnap.spendSummary(for: appB).spentTodayMicroUSD == 150_000)
        guard case .approved = await ledger.authorize(quoteA2, policy: globalPolicy, appDailyLimitMicroUSD: 60_000, appPerCallLimitMicroUSD: 50_000) else { Issue.record("Expected quoteA2 to fit after A1 settled below reservation"); return }
    }

    @Test("NEAR E2EE v4 constants and linked cloud continuation isolate local files, memory, and prior turns")
    func nearE2EEv4AndLinkedContinuation() throws {
        #expect(Near.encryptionVersion == 4); #expect(Near.encryptionLabel == "E2EE v4")
        let turn1 = Turn(original: "Secret local note from USER.md", reworded: nil, answer: "Local reply 1")
        let turn2 = Turn(original: "Compare Q4 unit economics", reworded: nil, answer: "Local draft answer", attachments: [AttachedFile(name: "board-deck.pdf", kind: "PDF", detail: "12 pages · 3 tables")])
        var localChat = Conversation(turns: [turn1, turn2]); localChat.llama = true
        let built = CloudRequestInspector.buildLinkedContinuation(question: turn2.original, localAnswerExcerpt: nil, sourceConversation: localChat, sourceTurn: turn2)
        #expect(localChat.isLlama); #expect(built.conversation.id != localChat.id); #expect(built.conversation.turns.isEmpty)
        #expect(built.conversation.continuedFromLocalID == localChat.id); #expect(built.conversation.continuedFromTitle == localChat.title)
        #expect(built.draft == "Compare Q4 unit economics"); #expect(!built.draft.contains("USER.md")); #expect(!built.draft.contains("board-deck.pdf")); #expect(!built.draft.contains("Local draft answer"))
        #expect(built.includedContext.priorTurnCount == 0); #expect(built.includedContext.localContextExcludedNote.contains("local attachments"))
        #expect(built.includedContext.localContextExcludedNote.contains("earlier local turns")); #expect(built.includedContext.localContextExcludedNote.contains("USER.md"))
        let decoded = try JSONDecoder().decode(Conversation.self, from: Data(#"{"id":"00000000-0000-0000-0000-000000000099","created":0,"turns":[],"near":true}"#.utf8))
        #expect(decoded.isNear); #expect(decoded.continuedFromLocalID == nil)
    }
}
