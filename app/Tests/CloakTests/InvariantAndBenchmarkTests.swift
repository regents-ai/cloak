import CloakChat
import CloakControl
@testable import CloakDoor
import CryptoKit
import Foundation
import Testing

/// Seeded splitmix64 PRNG for deterministic property tests.
private struct SeededRNG {
    var state: UInt64
    init(seed: UInt64) { self.state = seed }
    mutating func nextUInt64() -> UInt64 {
        state &+= 0x9E37_79B9_7F4A_7C15; var z = state
        z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9; z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB; return z ^ (z >> 31)
    }
    mutating func nextInt(_ upperBound: Int) -> Int { Int(nextUInt64() % UInt64(upperBound)) }
    mutating func nextBool() -> Bool { (nextUInt64() & 1) == 1 }
    mutating func randomHex(bytes: Int) -> String {
        let digits = Array("0123456789abcdef"); var out = String(); out.reserveCapacity(bytes * 2)
        for _ in 0..<bytes { let b = Int(nextUInt64() & 0xFF); out.append(digits[(b >> 4) & 0xF]); out.append(digits[b & 0xF]) }
        return out
    }
}

@Suite
struct InvariantAndBenchmarkTests {
    @Test func benchmarkPrivacyShieldHotPaths() {
        let clock = ContinuousClock()
        let codeBlock = """
        func processTransactions(records: [Record], limit: Int) -> [Summary] {
            var results: [Summary] = []
            for item in records.prefix(limit) where item.status == "settled" {
                let subtotal = item.amount + item.fee
                results.append(Summary(id: item.id, total: subtotal, note: "verified locally"))
            }
            return results
        }
        // Build log line: compiling target CloakChat with swift-version 6 on arm64-apple-macos26.0
        """
        let clean128KB = String(repeating: codeBlock + "\n", count: 310)
        let t1 = clock.measure { for _ in 0..<50 { #expect(PrivacyShield.detectSecrets(in: clean128KB).isEmpty) } }
        let privateTerms = (1...20).map { "PrivateProject\($0)" }
        var seededMap = RedactionMap()
        let seedLine = (1...25).map { "Contact user\($0)@northstar\($0).example at /Users/dev\($0)/Repo\($0) with 0x" + String(format: "%040x", $0) }.joined(separator: " ")
        _ = seededMap.mask(seedLine, privateTerms: privateTerms)
        let dirty128KB = clean128KB + "\nSend report for PrivateProject7 and user3@northstar3.example from /Users/dev3/Repo3 to 0x" + String(format: "%040x", 3) + " on 10.42.8.19.\n"
        var maskedSample = ""
        let t2 = clock.measure { for _ in 0..<10 { var m = seededMap; let (out, count) = m.mask(dirty128KB, privateTerms: privateTerms); #expect(count >= 4); maskedSample = out } }
        let reply64KB = String(repeating: "Updated [PATH_1] for [EMAIL_1] referencing [ETH_1] and [EMAIL_5] in [PATH_10] with clean markdown prose.\n", count: 650)
        let t3 = clock.measure { for _ in 0..<100 { #expect(seededMap.restore(reply64KB).contains("user1@northstar1.example")) } }
        let streamFull = String(repeating: "Verified [EMAIL_1] at [PATH_1] and [ETH_1] cleanly. ", count: 190)
        var chunks: [String] = [], idx = streamFull.startIndex
        while idx < streamFull.endIndex {
            let next = streamFull.index(idx, offsetBy: 7, limitedBy: streamFull.endIndex) ?? streamFull.endIndex
            chunks.append(String(streamFull[idx..<next])); idx = next
        }
        let t4Cumulative = clock.measure {
            var acc = "", last = ""; for c in chunks { acc += c; last = ChatPrivacyProtector.restoreStreamingCumulative(acc, map: seededMap) }
            #expect(last.contains("user1@northstar1.example"))
        }
        let t4Incremental = clock.measure {
            var unscrubber = StreamingUnscrubber(map: seededMap), out = ""; out.reserveCapacity(streamFull.count)
            for c in chunks { out += unscrubber.push(c) }; out += unscrubber.finish(); #expect(out == seededMap.restore(streamFull))
        }
        let ms: (Duration) -> Double = { Double($0.components.seconds) * 1000.0 + Double($0.components.attoseconds) / 1e15 }
        print(String(format: "[CLOAK_BENCH] detectSecrets(128KBx50)=%.2fms | mask(128KBx10,20terms+75aliases)=%.2fms | restore(64KBx100,75aliases)=%.2fms | streamCumulative(10KB,%dchunks)=%.2fms | streamIncremental(10KB,%dchunks)=%.2fms | sampleLen=%d", ms(t1), ms(t2), ms(t3), chunks.count, ms(t4Cumulative), chunks.count, ms(t4Incremental), maskedSample.count))
    }

    @Test func propertySecretTripwireZeroEscapeAcross200RandomizedPayloads() throws {
        var rng = SeededRNG(seed: 0x5EC4_E700_2026_0001)
        let generators: [(String, (inout SeededRNG) -> String)] = [
            ("Private Key (PEM)", { _ in "-----BEGIN " + "EC PRIVATE KEY-----\nMIGHAgEAMBMGByqGSM49\n-----END EC PRIVATE KEY-----" }),
            ("AWS Access Key", { r in "AKIA" + r.randomHex(bytes: 8).uppercased() }),
            ("Anthropic API Key", { r in "sk-ant-" + "api03-" + r.randomHex(bytes: 16) }),
            ("OpenAI API Key", { r in "sk-proj-" + r.randomHex(bytes: 16) }),
            ("GitHub Token", { r in "ghp_" + r.randomHex(bytes: 18) }),
            ("Stripe Live Key", { r in "sk_live_" + r.randomHex(bytes: 12) }),
            ("Slack Token", { r in "xoxb-" + r.randomHex(bytes: 8) + "-" + r.randomHex(bytes: 6) }),
            ("JWT", { r in "eyJ" + r.randomHex(bytes: 6) + ".eyJ" + r.randomHex(bytes: 6) + "." + r.randomHex(bytes: 6) }),
            ("Wallet Private Key", { r in "private_key=0x" + r.randomHex(bytes: 32) }),
            ("Env Secret", { r in "DATABASE_URL=postgres://user:" + r.randomHex(bytes: 12) + "@db.internal/prod" }),
        ]
        for trial in 0..<200 {
            let (expectedKind, makeSecret) = generators[trial % generators.count]; let secret = makeSecret(&rng)
            let payloadText = (rng.nextBool() ? "Please debug:\n" : "Context \(trial): ") + secret + (rng.nextBool() ? "\nThanks!" : " end.")
            #expect(PrivacyShield.detectSecrets(in: payloadText).map(\.kind).contains(expectedKind), "Trial \(trial) missed \(expectedKind)")
            var map = RedactionMap(); let t1 = Turn(original: "Hello", reworded: nil, answer: "Hi"), t2 = Turn(original: payloadText, reworded: nil)
            let outcome = ChatPrivacyProtector.prepareOutbound(Conversation(turns: [t1, t2]), targetTurn: t2.id, map: &map, policy: PrivacyShieldPolicy(blockSecrets: true, maskEntities: true))
            if case .blockedSecrets(let kinds) = outcome { #expect(kinds.contains(expectedKind), "ChatPrivacyProtector trial \(trial) missed \(expectedKind)") }
            else { Issue.record("ChatPrivacyProtector failed to block \(expectedKind) on trial \(trial)") }
            let smuggledJSON = try JSONSerialization.data(withJSONObject: ["model": "qwen/qwen3-coder", "messages": [["role": "user", "content": "data:text/plain,\(secret)"]]])
            #expect(PrivacyShield.scanRequestJSONForSecrets(smuggledJSON).map(\.kind).contains(expectedKind), "data:text/plain smuggle bypassed \(expectedKind)")
        }
    }

    @Test func propertyRedactionMapRoundTripAliasCollisionSafetyAndArbitraryStreamSplits() {
        var rng = SeededRNG(seed: 0xA11A_5000_2026_0002)
        for trial in 0..<250 {
            let email = "user\(trial)@corp\(rng.nextInt(99)).example", eth = "0x" + rng.randomHex(bytes: 19) + String(format: "%02x", (trial % 254) + 1)
            let path = "/Users/dev\(trial)/Workspace/SecretRepo\(rng.nextInt(500))", ip = "10.\(1 + rng.nextInt(250)).\(rng.nextInt(255)).\(1 + rng.nextInt(254))", term = "AuroraVault\(trial)"
            let prompt = "Literal [EMAIL_1] and [ETH_1] plus real \(email), \(eth), \(path), \(ip), and \(term)."
            var map = RedactionMap(); let (masked, count) = map.mask(prompt, privateTerms: [term])
            #expect(count == 5, "Trial \(trial) expected 5 replacements, got \(count)")
            #expect(!masked.contains(email)); #expect(!masked.contains(eth)); #expect(!masked.contains(path)); #expect(!masked.contains(ip)); #expect(!masked.contains(term))
            #expect(map.restore(masked) == prompt, "Alias collision corrupted literal bracket on trial \(trial): \(masked)")
            var unscrubber = StreamingUnscrubber(map: map), streamed = "", pos = masked.startIndex
            while pos < masked.endIndex {
                let next = masked.index(pos, offsetBy: 1 + rng.nextInt(9), limitedBy: masked.endIndex) ?? masked.endIndex
                streamed += unscrubber.push(String(masked[pos..<next])); pos = next
            }
            streamed += unscrubber.finish(); #expect(streamed == prompt, "StreamingUnscrubber mismatch on trial \(trial)")
        }
    }

    @Test func propertyWalletRecoveryVaultTamperAndValidationInvariants() throws {
        var rng = SeededRNG(seed: 0xBA11_7000_2026_0003)
        let validKey = "0x" + String(repeating: "ab", count: 32), validAddr = try #require(WalletRecoveryVault.deriveEVMAddress(privateKey: Data(repeating: 0xab, count: 32))), pass = "strong-recovery-passphrase-2026"
        #expect(throws: WalletRecoveryVault.VaultError.self) { _ = try WalletRecoveryVault.seal(entries: [.init(kind: .arc, address: validAddr, privateKeyHex: validKey), .init(kind: .arc, address: validAddr, privateKeyHex: validKey)], passphrase: pass, rounds: 100_000) }
        #expect(throws: WalletRecoveryVault.VaultError.self) { _ = try WalletRecoveryVault.seal(entries: [.init(kind: .arc, address: validAddr, privateKeyHex: "0x" + String(repeating: "00", count: 32))], passphrase: pass, rounds: 100_000) }
        #expect(throws: WalletRecoveryVault.VaultError.self) { _ = try WalletRecoveryVault.seal(entries: [.init(kind: .arc, address: "0x" + String(repeating: "00", count: 40), privateKeyHex: validKey)], passphrase: pass, rounds: 100_000) }
        #expect(throws: WalletRecoveryVault.VaultError.passphraseTooShort(minimum: 12)) { _ = try WalletRecoveryVault.seal(entries: [.init(kind: .arc, address: validAddr, privateKeyHex: validKey)], passphrase: "            ", rounds: 100_000) }
        for _ in 0..<20 {
            let keyHex = "0x" + rng.randomHex(bytes: 31) + "01"
            let rawEntry = WalletRecoveryVault.Entry(kind: .venice, address: validAddr, privateKeyHex: keyHex)
            let derivedAddr = try #require(rawEntry.keyData.flatMap { WalletRecoveryVault.deriveEVMAddress(privateKey: $0) })
            let entry = WalletRecoveryVault.Entry(kind: .venice, address: derivedAddr, privateKeyHex: keyHex)
            let sealed = try WalletRecoveryVault.seal(entries: [entry], passphrase: pass, rounds: 100_000)
            #expect(try WalletRecoveryVault.open(data: sealed, passphrase: pass).entries == [entry])
            var obj = try #require(try JSONSerialization.jsonObject(with: sealed) as? [String: Any])
            let ctB64 = try #require(obj["ciphertextBase64"] as? String); var ct = try #require(Data(base64Encoded: ctB64))
            ct[rng.nextInt(ct.count)] ^= 0x01; obj["ciphertextBase64"] = ct.base64EncodedString()
            let tampered = try JSONSerialization.data(withJSONObject: obj)
            #expect(throws: WalletRecoveryVault.VaultError.authenticationFailed) { _ = try WalletRecoveryVault.open(data: tampered, passphrase: pass) }
        }
    }

    @Test func propertySpendLedgerRandomizedTransitionsAndFailClosedCrashRecovery() async throws {
        var rng = SeededRNG(seed: 0x59E0_D000_2026_0004)
        let dir = URL(filePath: "/tmp").appending(path: "cloak-prop-spend-\(UUID().uuidString.prefix(8))"); defer { try? FileManager.default.removeItem(at: dir) }
        let dailyCap: UInt64 = 1_000_000, perCallCap: UInt64 = 250_000
        let policy = SpendPolicy(enabled: true, dailyLimitMicroUSD: dailyCap, perCallLimitMicroUSD: perCallCap, allowedNetworks: [.ethereum, .base, .tempo, .arc])
        let ledger = SpendLedger(file: dir.appending(path: "ledger.json"), maxStoredReceipts: 50); var openReservations: [UUID] = []
        for step in 0..<200 {
            let op = rng.nextInt(4)
            if op == 0 || openReservations.isEmpty {
                let quote = SpendQuote(idempotencyKey: "k-\(step)", service: "PropTest", provider: "venice", network: .base, expectedChainID: PaymentNetwork.base.chainID, asset: "USDC", maxMicroUSD: UInt64(10_000 + rng.nextInt(300_000)), leavesThisMac: "Masked prompt")
                if case .approved(let id) = await ledger.authorize(quote, policy: policy) { openReservations.append(id) }
            } else {
                let id = openReservations.remove(at: rng.nextInt(openReservations.count))
                switch op {
                case 1: await ledger.settle(reservationID: id, actualMicroUSD: UInt64(5_000 + rng.nextInt(50_000)))
                case 2: await ledger.release(reservationID: id, failed: rng.nextBool())
                default: await ledger.markAmbiguous(reservationID: id)
                }
            }
            let snap = await ledger.snapshot(); #expect(snap.spentTodayMicroUSD + snap.reservedMicroUSD <= dailyCap)
        }
        let crashFile = dir.appending(path: "crash-ledger.json"); var beforeCrash: SpendLedger? = SpendLedger(file: crashFile)
        let resDecision = await beforeCrash!.authorize(SpendQuote(idempotencyKey: "in-flight-crash", service: "CrashTest", provider: "venice", network: .base, expectedChainID: PaymentNetwork.base.chainID, asset: "USDC", maxMicroUSD: 200_000, leavesThisMac: "Masked"), policy: policy)
        guard case .approved = resDecision else { Issue.record("Expected crash test reservation to approve"); return }
        beforeCrash = nil
        let afterSnap = await SpendLedger(file: crashFile).snapshot()
        #expect(afterSnap.reservedMicroUSD == 0); #expect(afterSnap.spentTodayMicroUSD == 200_000); #expect(afterSnap.recentReceipts.first?.status == .ambiguous)
    }

    @Test func propertyDiagnosticReportRedactsAllSecretClassesAndSurvivesTruncation() {
        var rng = SeededRNG(seed: 0xD1A6_0000_2026_0005)
        for i in 0..<100 {
            let pass = "cloak-" + rng.randomHex(bytes: 32), sig = "0x" + rng.randomHex(bytes: 65)
            let jwt = "eyJ" + rng.randomHex(bytes: 8) + ".eyJ" + rng.randomHex(bytes: 8) + "." + rng.randomHex(bytes: 8)
            let veniceKey = "VENICE-INFERENCE-KEY-" + rng.randomHex(bytes: 12), ipv6 = "2001:db8:85a3:0:0:8a2e:370:\(1000 + i)"
            let line = String(repeating: "x", count: 220) + " Authorization: Basic dXNlcjpwYXNz \(pass) \(sig) \(jwt) \(veniceKey) \(ipv6)"
            let joined = DiagnosticReport.redactAndTruncateLogLines([line], maxLines: 10, maxLineLength: 240).joined(separator: "\n")
            #expect(!joined.contains(pass)); #expect(!joined.contains(sig)); #expect(!joined.contains(jwt))
            #expect(!joined.contains(veniceKey)); #expect(!joined.contains(ipv6)); #expect(!joined.contains("dXNlcjpwYXNz"))
        }
    }

    @Test func regressionPrivacyShieldAdversarialEvasionAndParserDifferentialFailClosed() throws {
        let validKey = "sk-ant-api03-" + String(repeating: "a", count: 32)
        let overflowWithSecret = Data(#"{"model":"x","temperature":1e9999,"messages":[{"role":"user","content":"\#(validKey)"}]}"#.utf8)
        #expect(PrivacyShield.scanRequestJSONForSecrets(overflowWithSecret).map(\.kind).contains("Anthropic API Key"))
        var map = RedactionMap(); let activePolicy = PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, privateTerms: ["AuroraSecret"])
        do { _ = try PrivacyShield.protectRequestJSON(overflowWithSecret, map: &map, policy: activePolicy); Issue.record("Expected overflow JSON with secret to fail closed with secret_blocked") } catch { #expect(error.code == "secret_blocked") }
        let surrogateWithPII = Data(#"{"model":"x","messages":[{"role":"user","content":"\uD800 email alice@example.com"}]}"#.utf8)
        do { _ = try PrivacyShield.protectRequestJSON(surrogateWithPII, map: &map, policy: activePolicy); Issue.record("Expected lone-surrogate JSON with PII to fail closed with invalid_json") } catch { #expect(error.code == "invalid_json") }
        let hex64 = String(repeating: "de", count: 32)
        let evasions: [(String, String)] = [
            ("Wallet Private Key", #"{"private_key": "0x\#(hex64)"}"#), ("Env Secret", #"{"DATABASE_URL": "postgres://admin:supersecretpass99@db.prod/app"}"#),
            ("Env Secret", "AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"), ("Env Secret", "STRIPE_WEBHOOK_SECRET=whsec_1234567890abcdef12345678"),
            ("Env Secret", "MONGODB_URI: |\n  mongodb+srv://root:supersecret123@cluster.internal/db"), ("Seed Phrase", #"MNEMONIC="abandon ability able about above absent absorb abstract absurd abuse access accident""#),
            ("Bearer Token", #"{"Authorization": "Bearer s3cr3t_live_bearer_token_9876543210"}"#), ("Private Key (PEM)", "-----BEGIN PGP " + "PRIVATE KEY BLOCK-----\nVersion: GnuPG\n-----END PGP PRIVATE KEY BLOCK-----"),
            ("JWT", "eyJhbGciOiJIUzI1NiJ9.ewogICJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"),
            ("Anthropic API Key", "s\u{200B}k-ant-api03-" + String(repeating: "z", count: 28)), ("AWS Access Key", "A\u{FEFF}KIAIOSFODNN7EXAMPLE"),
        ]
        for (expectedKind, payload) in evasions { #expect(PrivacyShield.detectSecrets(in: payload).map(\.kind).contains(expectedKind), "Failed to catch \(expectedKind) in: \(payload)") }
        let schemaSecretJSON = try JSONSerialization.data(withJSONObject: ["model": "qwen/qwen3-coder", "tools": [["type": "function", "function": ["name": "query", "parameters": ["type": "object", "properties": ["type": ["type": "string", "description": "Use \(validKey) here"]]]]]], "messages": [["role": "user", "content": "hi"]]])
        #expect(PrivacyShield.scanRequestJSONForSecrets(schemaSecretJSON).map(\.kind).contains("Anthropic API Key"))
        let multiTurnJSON = try JSONSerialization.data(withJSONObject: [
            "model": "deepseek/r1",
            "tools": [["type": "function", "function": ["name": "lookup", "parameters": ["type": "object", "definitions": ["Owner": ["description": "Owner email bob@corp.example for AuroraSecret"]]]]]],
            "messages": [["role": "user", "content": "Check AuroraSecret", "name": "alice@corp.example"], ["role": "assistant", "content": "Checking.", "reasoning_content": "User alice@corp.example asked about AuroraSecret", "reasoning": "Cross-check bob@corp.example", "refusal": "Cannot expose /Users/alice/Vault"]],
        ])
        var turnMap = RedactionMap(); let (protectedBytes, maskedCount) = try PrivacyShield.protectRequestJSON(multiTurnJSON, map: &turnMap, policy: activePolicy)
        let protectedText = String(decoding: protectedBytes, as: UTF8.self)
        #expect(maskedCount >= 5); #expect(!protectedText.contains("alice@corp.example")); #expect(!protectedText.contains("bob@corp.example")); #expect(!protectedText.contains("AuroraSecret")); #expect(!protectedText.contains("/Users/alice/Vault"))
        let spyNeural: NeuralSpanDetector = { $0.range(of: "Jordan Rivera").map { [NeuralSpan(range: $0, kind: "PERSON")] } ?? [] }
        let turn = Turn(original: "Ask Jordan Rivera to review", reworded: nil); var offMap = RedactionMap()
        let offOutcome = ChatPrivacyProtector.prepareOutbound(Conversation(turns: [turn]), targetTurn: turn.id, map: &offMap, policy: PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, neuralPII: false), neuralDetector: spyNeural)
        if case .ready(let wire, let count, let degraded) = offOutcome { #expect(count == 0); #expect(degraded == nil); #expect(wire.turns[0].sent.contains("Jordan Rivera")) } else { Issue.record("Expected ready outcome") }
        var bracketMap = RedactionMap(); let (maskedBracket, bracketCount) = bracketMap.mask("Deliver Project [E to alice@example.com now.", privateTerms: ["Project [E"])
        #expect(bracketCount == 2); #expect(!maskedBracket.contains("Project [E"))
        var unscrubber = StreamingUnscrubber(map: bracketMap), streamedOut = "", acc = ""
        for ch in maskedBracket { let s = String(ch); streamedOut += unscrubber.push(s); acc += s; #expect(!ChatPrivacyProtector.restoreStreamingCumulative(acc, map: bracketMap).contains("[ENTITY_1]")) }
        streamedOut += unscrubber.finish()
        #expect(streamedOut == "Deliver Project [E to alice@example.com now."); #expect(ChatPrivacyProtector.restoreStreamingCumulative(acc, map: bracketMap) == "Deliver Project [E to alice@example.com now.")
        let overlapDetector: NeuralSpanDetector = { text in
            var spans: [NeuralSpan] = []; if let s = text.range(of: "Acme") { spans.append(NeuralSpan(range: s, kind: "ORG")) }; if let l = text.range(of: "Acme Holdings LLC") { spans.append(NeuralSpan(range: l, kind: "ORG")) }; return spans
        }
        var overlapMap = RedactionMap(); let (overlapMasked, overlapCount) = overlapMap.mask("Contract with Acme Holdings LLC signed.", neuralDetector: overlapDetector)
        #expect(overlapCount == 1); #expect(!overlapMasked.contains("Holdings")); #expect(overlapMap.restore(overlapMasked) == "Contract with Acme Holdings LLC signed.")
    }
}
