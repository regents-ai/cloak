@testable import CloakChat
@testable import CloakDoor
import Foundation
import Testing

@Suite("v0.9.0 Hardening Contracts")
struct HardeningV090Tests {
    @Test("LocalServerDiscovery rejects URLs with embedded userinfo")
    func loopbackRejectsUserinfo() {
        #expect(LocalServerDiscovery.isLoopback(URL(string: "http://127.0.0.1:11434")!))
        #expect(LocalServerDiscovery.isLoopback(URL(string: "http://localhost:8080")!))
        #expect(!LocalServerDiscovery.isLoopback(URL(string: "http://user:pass@127.0.0.1:11434")!))
        #expect(!LocalServerDiscovery.isLoopback(URL(string: "http://user@localhost:8080")!))
    }

    @Test("PermissionGrant expires on exhausted budget and PermissionCenter holds prevent concurrent overspend")
    @MainActor
    func permissionBudgetHoldsAndExhaustion() throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "cloak-perm-v090-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        let center = PermissionCenter(folder: dir), appID = UUID()
        let grant = center.grant(appID: appID, appName: "Codex", scopes: [.readAIProfile], inferenceBudgetMicroUSD: 100_000)
        #expect(grant.isActive())

        guard case .reserved(let h1, _) = center.reserveInferenceBudget(for: appID, maxMicroUSD: 60_000) else {
            Issue.record("Expected first 60k hold to succeed"); return
        }
        #expect(center.activeInferenceBudgetRemainingMicroUSD(for: appID) == 40_000)
        #expect(center.reserveInferenceBudget(for: appID, maxMicroUSD: 50_000) == .exhausted(remainingMicroUSD: 40_000))

        center.releaseInferenceBudgetHold(h1)
        #expect(center.activeInferenceBudgetRemainingMicroUSD(for: appID) == 100_000)

        guard case .reserved(let h2, _) = center.reserveInferenceBudget(for: appID, maxMicroUSD: 100_000) else {
            Issue.record("Expected 100k hold after release"); return
        }
        center.chargeAmbiguousInferenceBudgetHold(h2)
        #expect(center.activeInferenceBudgetRemainingMicroUSD(for: appID) == 0)
        #expect(center.activeGrants(for: appID).isEmpty)
    }

    @Test("Responses translates OpenAI Responses API requests and completions via CloakFFI")
    func responsesBridgeRoundTrip() throws {
        let req = Array(#"{"model":"gpt-5","instructions":"Be concise","input":"Hello","stream":false}"#.utf8)
        let translated = try Responses.translateRequest(req)
        #expect(translated.requestedModel == "gpt-5" && !translated.streaming)
        let completion = Data(#"{"id":"chatcmpl-1","model":"gpt-5","choices":[{"index":0,"message":{"role":"assistant","content":"Hi there"},"finish_reason":"stop"}],"usage":{"prompt_tokens":5,"completion_tokens":2,"total_tokens":7}}"#.utf8)
        let out = try Responses.answer(completion, requestedModel: "gpt-5", streaming: false)
        #expect(out.type.contains("application/json"))
        #expect(String(decoding: out.body, as: UTF8.self).contains("Hi there"))
    }

    @Test("PrivacyShield masks arrays inside metadata and instructions")
    func privacyShieldMasksMetadataArraysAndInstructions() throws {
        let raw = Data(#"{"model":"m","instructions":"Mail bob@corp.example","metadata":{"tags":["alice@corp.example",{"owner":"carol@corp.example"}]},"messages":[{"role":"user","content":"hi"}]}"#.utf8)
        var map = RedactionMap()
        let out = try PrivacyShield.protectRequestJSONWithPolicy(raw, map: &map, policy: PrivacyShieldPolicy(blockSecrets: true, maskEntities: true))
        let text = String(decoding: out.data, as: UTF8.self)
        #expect(out.maskedCount == 3)
        #expect(!text.contains("alice@corp.example") && !text.contains("bob@corp.example") && !text.contains("carol@corp.example"))
    }

    @Test("CloakPairingPayload preserves platform across URL/JSON and WordDiff cache stays deterministic")
    func pairingPlatformAndWordDiffCache() throws {
        let payload = try CloakPairingPayload(invite: "inv1234567890", lanOrigin: URL(string: "http://192.168.1.10:8080"), deviceName: "Mac", platform: .macos)
        let parsedURL = try CloakPairingPayload.parseURL(payload.pairingURL().absoluteString)
        #expect(parsedURL.platform == .macos)
        let legacyJSON = try CloakPairingPayload.parseJSON(#"{"type":"cloak-pair","v":2,"invite":"inv1234567890","lan":"http://192.168.1.10:8080"}"#)
        #expect(legacyJSON.platform == .macos)
        let d1 = WordDiff(original: "hello alice world", reworded: "hello [EMAIL_1] world")
        let d2 = WordDiff(original: "hello alice world", reworded: "hello [EMAIL_1] world")
        #expect(d1 == d2 && !d1.removed.isEmpty && !d1.added.isEmpty)
    }

    @Test("M1: LocalMemoryStore preserves existing Hermes memory and never excludes from Time Machine")
    func hermesMemoryNonDestructiveAndIncludedInBackup() throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appending(path: "cloak-m1-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? fm.removeItem(at: root) }
        let memDir = root.appending(path: "mem", directoryHint: .isDirectory)
        let hermesDir = root.appending(path: "hermes", directoryHint: .isDirectory)
        try fm.createDirectory(at: hermesDir, withIntermediateDirectories: true)
        let existingHermesUser = "# Hermes Profile\n" + String(repeating: "h", count: 2_500)
        try existingHermesUser.write(to: hermesDir.appending(path: "USER.md"), atomically: true, encoding: .utf8)
        let store = LocalMemoryStore(folder: memDir, hermesFolder: hermesDir)
        try store.save(.init(user: "Cloak preference line", memory: "Cloak note"), syncHermes: true)
        let mergedUser = try String(contentsOf: hermesDir.appending(path: "USER.md"), encoding: .utf8)
        #expect(mergedUser.contains(existingHermesUser))
        #expect(mergedUser.contains("Cloak preference line"))
        // Saving empty Cloak memory must never wipe Hermes memory.
        try store.save(.init(user: "", memory: ""), syncHermes: true)
        let afterEmpty = try String(contentsOf: hermesDir.appending(path: "USER.md"), encoding: .utf8)
        #expect(afterEmpty == mergedUser)
        // Neither Hermes nor Cloak memory files may be excluded from Time Machine.
        let hermesExcluded = try hermesDir.appending(path: "USER.md").resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup
        let cloakExcluded = try memDir.appending(path: "USER.md").resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup
        #expect(hermesExcluded != true)
        #expect(cloakExcluded != true)
    }

    @Test("A1/A4 via CloakFFI: PrivacyShield scrubs full PEM body and multiline/numbered/comma seed phrases")
    func privacyShieldScrubsPemBodyAndMultilineSeeds() {
        let pem = "Intro\n-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwSECRETBODY\n-----END PRIVATE KEY-----\nOutro"
        let (scrubbedPem, pemCount) = PrivacyShield.scrubSecrets(in: pem)
        #expect(pemCount >= 1)
        #expect(!scrubbedPem.contains("SECRETBODY"))
        #expect(scrubbedPem.contains("Intro") && scrubbedPem.contains("Outro"))
        let seed = "mnemonic:\n1. abandon\n2. ability\n3. able\n4. about\n5. above\n6. absent\n7. absorb\n8. abstract\n9. absurd\n10. abuse\n11. access\n12. accident"
        let (scrubbedSeed, seedCount) = PrivacyShield.scrubSecrets(in: seed)
        #expect(seedCount >= 1)
        #expect(!scrubbedSeed.contains("abandon") && !scrubbedSeed.contains("accident"))
    }

    @Test("M24: Deeply nested LaTeX falls back cleanly without stack overflow")
    func latexDeepNestingGuard() {
        let deepBraces = String(repeating: "{", count: 40_000) + "x" + String(repeating: "}", count: 40_000)
        let deepRoots = String(repeating: "\\sqrt{", count: 200) + "x" + String(repeating: "}", count: 200)
        #expect(LatexMath.parse(deepBraces) == [.text(deepBraces, style: .roman)] && LatexMath.parse(deepRoots) == [.text(deepRoots, style: .roman)])
        #expect(LatexMath.inlineRuns("\\frac{1}{2}").map(\.text).joined() == "½")
        var deepNode: LatexMath.Node = .symbol("x", italic: true); for _ in 0..<200 { deepNode = .group([deepNode]) }
        #expect(LatexMath.inlineRuns(from: [deepNode]).map(\.text).joined() == "…")
    }

    @Test("M25: Corrupt Inbox, Voice Notes, and AI Profile stores quarantine and fail closed on save")
    func corruptJSONStoresFailClosed() throws {
        let fm = FileManager.default, root = fm.temporaryDirectory.appending(path: "cloak-m25-\(UUID().uuidString)", directoryHint: .isDirectory), bad = Data("{corrupt-json".utf8)
        defer { try? fm.removeItem(at: root) }
        let inboxDir = root.appending(path: "inbox", directoryHint: .isDirectory), voiceDir = root.appending(path: "voice", directoryHint: .isDirectory), profDir = root.appending(path: "profile", directoryHint: .isDirectory)
        for (dir, name) in [(inboxDir, "items.json"), (voiceDir, "notes.json"), (profDir, "profile.json")] { try fm.createDirectory(at: dir, withIntermediateDirectories: true); try bad.write(to: dir.appending(path: name)) }
        let inbox = PrivateInboxStore(folder: inboxDir), voice = VoiceNotesStore(folder: voiceDir), profile = PortableAIProfileStore(folder: profDir)
        #expect(inbox.loadChecked().corruption?.quarantinedFile != nil && voice.loadChecked().corruption?.quarantinedFile != nil && profile.loadChecked().corruption?.quarantinedFile != nil)
        #expect(throws: PrivateStoreError.self) { _ = try inbox.capture(body: "new note", source: .note) }
        #expect(throws: PrivateStoreError.self) { _ = try voice.save(VoiceNote(title: "n", source: .liveMic, transcript: "hi")) }
        #expect(throws: PrivateStoreError.self) { _ = try profile.addManualItem(category: .aboutMe, text: "fact") }
        #expect((try? Data(contentsOf: inboxDir.appending(path: "items.json"))) == bad && (try? Data(contentsOf: voiceDir.appending(path: "notes.json"))) == bad && (try? Data(contentsOf: profDir.appending(path: "profile.json"))) == bad)
    }

    @Test("M20: Quick Bar Apple Intelligence budgeting preserves user question ahead of RAG and profile")
    func quickBarAppleIntelligencePreservesQuestion() {
        let q = "What exact Q3 pricing decision did we approve?", folders = String(repeating: "Folder excerpt context line.\n", count: 160), profile = String(repeating: "Profile preference item.\n", count: 80)
        let b = AppleFoundationEngine.boundedPrompt(userPrompt: q, profileContext: profile, folderContext: folders)
        let rawBound = AppleFoundationEngine.boundRawPrompt("[Local Folder Context (RAG)]\n\(folders)\n[/Local Folder Context]\n\n[Portable AI Profile (Local Only)]\n\(profile)\n[/Portable AI Profile]\n\n\(q)")
        #expect(b.prompt.count <= AppleFoundationEngine.maxGroundedCharacters && b.prompt.contains(q) && b.truncatedContext)
        #expect(rawBound.count <= AppleFoundationEngine.maxGroundedCharacters && rawBound.contains(q))
    }

    @Test("M21/M23/M42/M43/A15: Guarantees honesty, Surplus policy & analytics, and MCP audit folder permissions")
    func guaranteesSurplusAndMCPAuditHardening() throws {
        let ext = ChatGuaranteePosture.local(externalServerName: "Ollama", externalHost: "127.0.0.1")
        #expect(!ChatGuaranteePosture.local(externalServerName: nil).isExternal && ext.isExternal && ext.summaryText == "External local server" && ext.rowDetail.contains("Ollama"))
        #expect(ChatGuaranteePosture.tokenAccount(isVenice: true, venicePays: .key, isSurplus: false, surplusPays: .wallet).usesProviderAccount)
        #expect(ChatGuaranteePosture.tokenAccount(isVenice: false, venicePays: .wallet, isSurplus: true, surplusPays: .key).usesProviderAccount && !ChatGuaranteePosture.tokenAccount(isVenice: false, venicePays: .wallet, isSurplus: true, surplusPays: .wallet).usesProviderAccount)
        #expect(throws: SurplusStop.self) { try Surplus.enforceSpendPolicy(SpendPolicy(enabled: true, allowedNetworks: [.tempo, .arc])) }
        var conv = Conversation(); conv.token = true; conv.tokenProvider = "surplus"; conv.surplus = SurplusChat(model: "claude-sonnet-4.5", pays: .wallet)
        conv.turns = [Turn(original: "hi", reworded: nil, answer: "hello", cloudUsage: .forSurplusCompletion(pays: .wallet, buyerCostMicro: 12_500, promptTokens: 100, answerTokens: 50), answeredAt: .now)]
        let summary = CloudSpendAnalytics.summarize(conversations: [conv], spendReceipts: [], timeframe: .thirtyDays, provider: .surplus)
        #expect(summary.totalRequests == 1 && summary.walletStablecoinMicroUSD == 12_500 && summary.providerBreakdowns.first?.id == "surplus")
        let fm = FileManager.default, dir = fm.temporaryDirectory.appending(path: "cloak-a15-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? fm.removeItem(at: dir) }
        try fm.createDirectory(at: dir, withIntermediateDirectories: true); try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: dir.path)
        let logFile = dir.appending(path: "custom.jsonl")
        MCPAuditLogger(logURL: logFile).append(MCPAuditEntry(timestamp: "2026-12-09T00:00:00Z", serverName: "srv", direction: "request", method: "tools/call", toolName: "read", verdict: "allowed", secretKinds: [], redactionCount: 0, payloadSHA256Prefix: "abc", durationMicros: 1))
        let dirPerm = (try fm.attributesOfItem(atPath: dir.path)[.posixPermissions] as? NSNumber)?.intValue
        let filePerm = (try fm.attributesOfItem(atPath: logFile.path)[.posixPermissions] as? NSNumber)?.intValue
        #expect(dirPerm == 0o755 && filePerm == 0o600)
    }

    @Test("WL10: PermissionCenter reloads external CLI revocations before checking or saving")
    @MainActor
    func permissionCenterExternalRevocationReload() async throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "cloak-wl10-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: dir) }
        let appID = UUID(), otherAppID = UUID(), runningApp = PermissionCenter(folder: dir)
        let g = runningApp.grant(appID: appID, appName: "Codex", scopes: [.readAIProfile], duration: .untilRevoked)
        PermissionCenter(folder: dir).revoke(grantID: g.id)
        #expect(runningApp.activeGrants.isEmpty)
        guard case .denied = await runningApp.authorize(appID: appID, appName: "Codex", scope: .readAIProfile, endpoint: "/v1/context/profile", purpose: "test") else { Issue.record("Expected external revocation to deny access"); return }
        _ = runningApp.grant(appID: otherAppID, appName: "Other", scopes: [.readMemory], duration: .oneHour)
        let reloaded = PermissionCenter(folder: dir); #expect(reloaded.activeGrants(for: appID).isEmpty && reloaded.activeGrants(for: otherAppID).count == 1)
    }
}
