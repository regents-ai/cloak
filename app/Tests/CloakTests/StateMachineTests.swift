@testable import CloakChat
import CloakControl
@testable import CloakDoor
import CloakHost
@testable import CloakSupervisor
import CryptoKit
import Foundation
import Synchronization
import Testing

@MainActor
@Suite
struct StateMachineTests {
    @Test func phaseTransitionsAndRefusals() {
        #expect(Phase.paused.after(.start) == .preparing(.run))
        #expect(Phase.paused.after(.verify) == .preparing(.verify))
        #expect(Phase.paused.after(.resume) == .preparing(.run))
        #expect(Phase.running.after(.restart) == .stopping(.restart))
        #expect(Phase.stopping(.restart).after(.stopped) == .preparing(.run))
        #expect(Phase.stopping(.restart).after(.pause) == .stopping(.paused))
        #expect(Phase.stopping(.restart).after(.sleep) == .stopping(.paused))
        #expect(Phase.stopping(.restart).after(.stop) == .stopping(.ready))
        #expect(Phase.stopping(.paused).after(.start) == nil)
        #expect(Phase.stopping(.paused).after(.quit) == .stopping(.quit))
        #expect(Phase.running.after(.verify) == nil)
        #expect(Phase.ready.after(.resume) == nil)
    }

    @Test nonisolated func conversationKeyRefusesToMintWhenSiblingSealedFileExists() async throws {
        let root = Self.tempDir("cloak-sm")
        defer { try? FileManager.default.removeItem(at: root) }
        let conversations = root.appending(path: "conversations"), deposit = root.appending(path: "wallet/deposit")
        try FileManager.default.createDirectory(at: conversations, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: deposit.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("sealed-bytes".utf8).write(to: deposit)
        let minted = Mutex(false)
        let key = try await ConversationStore.key(
            for: conversations, alsoSealed: [deposit], find: { nil },
            make: { minted.withLock { $0 = true }; return SymmetricKey(size: .bits256) })
        #expect(key == nil)
        #expect(!minted.withLock { $0 })
    }

    @Test func lookDoesNotDeleteADepositReplacedConcurrently() async throws {
        let folder = Self.tempDir("cloak-sm")
        defer { try? FileManager.default.removeItem(at: folder) }
        let deposits = DepositStore(folder: folder, key: SymmetricKey(size: .bits256))
        let oldDeposit = Data(#"{"id":"old"}"#.utf8), newDeposit = Data(#"{"id":"new"}"#.utf8)
        try deposits.keep(oldDeposit)
        let goneReply = Data(#"{"ok":{"balance":"0","least":"1000000","setup":true,"models":[],"deposit":{"deposit":"1000000","spent":"0","gone":true}}}"#.utf8)
        let look = try await Remote.look(address: "0x01", deposits: deposits) { build, _ in
            _ = try build()
            try deposits.keep(newDeposit)
            return goneReply
        }
        #expect(look.deposit?.gone == true)
        #expect(try deposits.load() == newDeposit)
    }

    @Test func payQueueDoesNotDispatchWhenCancelledBeforeExchange() async throws {
        let dispatched = Mutex(0)
        let queue = PayQueue(line: { _, _ in dispatched.withLock { $0 += 1 }; return AsyncThrowingStream { $0.finish() } })
        let task = Task { try await queue.complete(Data(#"{"model":"m","messages":[]}"#.utf8), identity: String(repeating: "a", count: 64), rank: .owner) }
        task.cancel()
        do {
            _ = try await task.value
            Issue.record("expected cancellation")
        } catch let stop as PayStop { #expect(stop.code == .cancelled) }
        #expect(dispatched.withLock { $0 } == 0)
    }

    @Test func payQueueMalformedHeldFrameThrowsFailedNotUnreachable() async {
        let queue = PayQueue(line: { _, _ in Self.payStream(.held(Data(#"{"held":true}"#.utf8)), .held(Data("not-json".utf8))) })
        do {
            _ = try await queue.complete(Data(#"{"model":"m","messages":[]}"#.utf8), identity: String(repeating: "b", count: 64), rank: .owner)
            Issue.record("expected PayStop(.failed)")
        } catch { #expect(error.code == .failed) }
    }

    @Test func payQueueExtractsDaemonErrorReasonIntoStopDetail() async {
        let queue = PayQueue(line: { _, _ in Self.payStream(Self.answerFrame(502, #"{"error":"payment RPC unavailable; retry the saved funding attempt"}"#)) })
        do {
            _ = try await queue.view(chain: true)
            Issue.record("expected PayStop(.failed)")
        } catch {
            #expect(error.code == .failed)
            #expect(error.detail.contains("502"))
            #expect(error.detail.contains("payment RPC unavailable"))
        }
    }

    @Test func payerPauseClearsModelsAndFailedIsNotMoving() async throws {
        final class Switch: @unchecked Sendable { var on = true }
        let running = Switch()
        let payer = Payer(
            queue: PayQueue(line: { ask, _ in
                switch ask {
                case .view: Self.payStream(.answer(Data(#"{"status":200,"body":"{\"wallet\":{\"has_note\":false,\"pending_request\":false}}"}"#.utf8)))
                case .call: Self.payStream(.answer(Data(#"{"status":200,"body":"{\"data\":[{\"id\":\"m1\",\"oa_request_limit_micro_usd\":100}]}"}"#.utf8)))
                case .request: Self.payStream()
                }
            }),
            running: { running.on }, expiry: nil, keep: { _ in }, chosen: { nil })
        try await payer.loadModels()
        #expect(payer.models?.count == 1)
        running.on = false
        await payer.refresh()
        #expect(payer.state == .unread)
        #expect(payer.models == nil)
        #expect(payer.prices == nil)
        let view: DepositView = try Self.decodeSnake(#"{"wallet":{"has_note":false,"pending_request":false}}"#)
        let funding: FundingStatus = try Self.decodeSnake(#"{"address":"0x0000000000000000000000000000000000000001","chain_id":1,"eth_balance":"0","phase":"mystery_phase"}"#)
        let withdrawal: WithdrawalStatus = try Self.decodeSnake(#"{"eth_balance":"0","private_balance":0,"phase":"no_note"}"#)
        #expect(Payer.state(view: view, funding: funding, withdrawal: withdrawal, sending: false) == .failed("mystery_phase"))
    }

    @Test func veniceModelsToleratesMalformedEntries() async throws {
        let json = #"{"data":[{"id":"good-model","type":"text","model_spec":{"name":"Good Model","privacy":"private","offline":false,"availableContextTokens":32768,"capabilities":{"supportsTeeAttestation":true},"pricing":{"input":{"usd":0.5},"output":{"usd":1.5}}}},{"id":"weird-future-model","type":"text","model_spec":{"name":"Broken","privacy":"experimental_new_tier"}}]}"#
        let models = try await Venice.models { _ in
            VeniceResponse(status: 200, headers: [:], body: AsyncThrowingStream { $0.yield(Data(json.utf8)); $0.finish() })
        }
        #expect(models.count == 1)
        #expect(models[0].id == "good-model")
        #expect(models[0].tier == .tee)
        #expect(Amount(dollars: "$10.50")?.units == 10_500_000)
        #expect(Amount(dollars: "0") == nil)
        #expect(Amount(dollars: "-5") == nil)
    }

    @Test func localModelTiersSelectByMacMemoryAndDecodeAdapter() throws {
        let loraFile = Manifest.Model.File(
            path: "Inkling-2-Mini-Uncensored-LoRA.gguf", size: 43_805_184,
            sha256: "42914b85c874e7fe249e93f0ac6e8abf08dc0bdf32aa1ec46c72714e64808f12",
            url: URL(string: "https://huggingface.co/AtomicChat/Inkling-2-Mini-Uncensored-GGUF/resolve/40886ab636cabb4decf4998224f790b462ab048e/Inkling-2-Mini-Uncensored-LoRA.gguf")!)
        let adapter = Manifest.Model.Adapter(name: "inkling-mini-uncensored-lora", label: "Unfiltered (AtomicChat LoRA)", file: loraFile)
        let qwen = Manifest.Model(name: "small-lead-gguf-grammar", label: "Qwen 3.5 9B", engine: .llama, memory: 7 << 30, files: [])
        let jangh2 = Manifest.Model(name: "inkling-mini-jangh2", label: "Inkling 2 Mini (Fast)", engine: .vmlx, memory: UInt64(9.5 * Double(1 << 30)), files: [])
        let unsloth24 = Manifest.Model(name: "inkling-mini-ud-q3-gguf", label: "Inkling 2 Mini (24 GB GGUF)", engine: .llama, memory: 14 << 30, files: [], unfilteredLora: adapter)
        let xylolabs32 = Manifest.Model(name: "inkling-mini-nvfp4-gguf", label: "Inkling 2 Mini (Full Quality)", engine: .llama, memory: 18 << 30, files: [], unfilteredLora: adapter)
        let manifest = Manifest(release: "0.2.0", build: "test", cloakMemory: 10 << 30, model: qwen.name, answerModels: [qwen, jangh2, unsloth24, xylolabs32], pins: [])
        func bestModel(ramGiB: UInt64, graphicsGiB: UInt64) -> String? {
            let hw = Checks.Hardware(appleSilicon: true, memory: ramGiB << 30, graphicsLimit: graphicsGiB << 30)
            let fitting = manifest.answerModels.filter { manifest.answerCheck($0, hardware: hw).1 == nil }
            return (fitting.last { $0.engine == .vmlx } ?? fitting.last)?.name
        }
        func bestLlamaModel(ramGiB: UInt64, graphicsGiB: UInt64) -> String? {
            let hw = Checks.Hardware(appleSilicon: true, memory: ramGiB << 30, graphicsLimit: graphicsGiB << 30)
            return manifest.answerModels.filter { $0.engine == .llama && manifest.answerCheck($0, hardware: hw).1 == nil }.last?.name
        }
        #expect(bestModel(ramGiB: 16, graphicsGiB: 11) == jangh2.name)
        #expect(bestModel(ramGiB: 24, graphicsGiB: 16) == jangh2.name)
        #expect(bestModel(ramGiB: 32, graphicsGiB: 22) == jangh2.name)
        #expect(bestLlamaModel(ramGiB: 16, graphicsGiB: 11) == qwen.name)
        #expect(bestLlamaModel(ramGiB: 24, graphicsGiB: 16) == unsloth24.name)
        #expect(bestLlamaModel(ramGiB: 24, graphicsGiB: 18) == unsloth24.name)
        #expect(bestLlamaModel(ramGiB: 32, graphicsGiB: 22) == xylolabs32.name)
        let hw16 = Checks.Hardware(appleSilicon: true, memory: 16 << 30, graphicsLimit: 11 << 30)
        let hw24 = Checks.Hardware(appleSilicon: true, memory: 24 << 30, graphicsLimit: 18 << 30)
        let hw48 = Checks.Hardware(appleSilicon: true, memory: 48 << 30, graphicsLimit: 36 << 30)
        #expect(!manifest.canRunConcurrently(jangh2, hardware: hw16))
        #expect(!manifest.canRunConcurrently(unsloth24, hardware: hw24))
        #expect(manifest.canRunConcurrently(xylolabs32, hardware: hw48))
        #expect(adapter.repositoryURL?.absoluteString == "https://huggingface.co/AtomicChat/Inkling-2-Mini-Uncensored-GGUF")
        #expect(adapter.asDownloadModel().memory == 0)
        #expect(adapter.asDownloadModel().size == 43_805_184)
        #expect(bestModel(ramGiB: 8, graphicsGiB: 5) == nil)
        #expect(bestLlamaModel(ramGiB: 8, graphicsGiB: 5) == nil)
        let hwIntel = Checks.Hardware(appleSilicon: false, memory: 32 << 30, graphicsLimit: 24 << 30)
        #expect(manifest.answerCheck(qwen, hardware: hwIntel).1?.reason == .unsupportedHardware)
    }

    @Test func keychainServiceIdentifiersAreStrictlyIsolated() {
        let services = [Keychain.service, WalletKeychain.service, VeniceWalletKeychain.service, ProviderKeychain.near.service, ProviderKeychain.venice.service]
        #expect(Set(services).count == services.count)
        #expect(WalletKeychain.service != VeniceWalletKeychain.service)
        #expect(KeychainStore.accessGroup == "367G3Z7G3J.sh.regents.cloak")
        let dp = KeychainStore.dataProtectionQuery([kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: WalletKeychain.service])
        #expect((dp[kSecUseDataProtectionKeychain as String] as? Bool) == true)
        #expect((dp[kSecAttrAccessGroup as String] as? String) == "367G3Z7G3J.sh.regents.cloak")
        #expect(KeychainStore.usesDataProtection == false)

        let tempHome = Self.tempDir("cloak-kc-guard")
        defer { try? FileManager.default.removeItem(at: tempHome) }
        try? FileManager.default.createDirectory(at: tempHome, withIntermediateDirectories: true)
        #expect(KeychainStore.shouldSkipLegacyKeychain(isDev: false, environment: ["CLOAK_DEV_NO_KEYCHAIN": "1", "CFFIXED_USER_HOME": tempHome.path]) == false)
        #expect(KeychainStore.shouldSkipLegacyKeychain(isDev: true, environment: ["CLOAK_DEV_NO_KEYCHAIN": "1"]) == true)
        #expect(KeychainStore.shouldSkipLegacyKeychain(isDev: true, environment: ["CFFIXED_USER_HOME": tempHome.path]) == true)
        #expect(KeychainStore.shouldSkipLegacyKeychain(isDev: true, environment: ["HOME": "/tmp/cloak-throwaway-\(UUID().uuidString)"]) == true)
        #expect(KeychainStore.shouldSkipLegacyKeychain(isDev: true, environment: ["HOME": "/Users/developer-without-keychain-\(UUID().uuidString)"]) == true)
        #expect(KeychainStore.shouldSkipLegacyKeychain(isDev: true, environment: [:]) == false)

        let keychainsDir = tempHome.appending(path: "Library/Keychains")
        try? FileManager.default.createDirectory(at: keychainsDir, withIntermediateDirectories: true)
        FileManager.default.createFile(atPath: keychainsDir.appending(path: "login.keychain-db").path, contents: Data())
        #expect(KeychainStore.shouldSkipLegacyKeychain(isDev: true, environment: ["CFFIXED_USER_HOME": tempHome.path]) == false)
        #expect(KeychainStore.shouldSkipLegacyKeychain(isDev: true, environment: ["HOME": tempHome.path]) == false)
    }

    @Test func amountParsingRejectsInvalidAndZeroInputs() {
        #expect(Amount(dollars: "") == nil)
        #expect(Amount(dollars: "   ") == nil)
        #expect(Amount(dollars: "abc") == nil)
        #expect(Amount(dollars: "0") == nil)
        #expect(Amount(dollars: "0.00") == nil)
        #expect(Amount(dollars: "-10") == nil)
        #expect(Amount(dollars: "1.2345678") == nil)
        #expect(Amount(dollars: "$5")?.units == 5_000_000)
        #expect(Amount(dollars: "5.25")?.units == 5_250_000)
    }

    @Test func startStepsAndWidgetBridgeActionURLs() {
        #expect(Supervisor.StartStep.allCases == [.checking, .tor, .rewriter, .guest, .verifying])
        for step in Supervisor.StartStep.allCases {
            let wordCount = step.menuTitle.split(separator: " ").count
            #expect(wordCount >= 1 && wordCount <= 3)
            #expect(!step.detail(cover: true).isEmpty)
            #expect(!step.detail(cover: false).isEmpty)
        }
        #expect(Supervisor.StartStep.guest.detail(cover: true).contains("cover"))
        #expect(!Supervisor.StartStep.guest.detail(cover: false).contains("cover"))
        for command in WidgetCommand.allCases {
            #expect(WidgetBridge.command(from: WidgetBridge.actionURL(for: command)) == command)
        }
        #expect(WidgetBridge.command(from: URL(string: "https://regents.sh/cloak")!) == nil)
        #expect(WidgetBridge.command(from: URL(string: "cloak://action/unknown")!) == nil)
    }

    @Test func localLlamaPreservesThinkingAcrossTurns() throws {
        let data = try #require(LocalLlama.request([.user("Pick a secret number."), .assistant("42.", thinking: "I will pick 42 as the answer."), .user("Why did you pick it?")]))
        let obj = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let msgs = try #require(obj["messages"] as? [[String: Any]])
        #expect(msgs.count == 3)
        #expect(msgs[0]["reasoning_content"] == nil)
        #expect(msgs[1]["role"] as? String == "assistant")
        #expect(msgs[1]["content"] as? String == "42.")
        #expect(msgs[1]["reasoning_content"] as? String == "I will pick 42 as the answer.")
        #expect(msgs[2]["reasoning_content"] == nil)

        let noThink = try #require(LocalLlama.request([.user("Hi"), .assistant("Hello", thinking: ""), .user("Again")]))
        let noThinkMsgs = try #require((JSONSerialization.jsonObject(with: noThink) as? [String: Any])?["messages"] as? [[String: Any]])
        #expect(noThinkMsgs[1]["reasoning_content"] == nil)

        let parsed = try #require(LocalLlama.answer(Data(#"{"choices":[{"message":{"role":"assistant","content":"Done.","reasoning_content":"Step 1 -> Step 2"}}]}"#.utf8)))
        #expect(parsed.text == "Done.")
        #expect(parsed.thinking == "Step 1 -> Step 2")

        let decoded = try JSONDecoder().decode(Turn.self, from: JSONEncoder().encode(Turn(original: "Q", reworded: nil, answer: "A", thinking: "Chain of thought")))
        #expect(decoded.thinking == "Chain of thought")
        let legacy = try JSONDecoder().decode(Turn.self, from: Data(#"{"id":"00000000-0000-0000-0000-000000000001","original":"Old Q","answer":"Old A"}"#.utf8))
        #expect(legacy.answer == "Old A")
        #expect(legacy.thinking == nil)
    }

    @Test func nearTraceExporterOnlyExportsAnsweredNearChatsInTrajectoryFormat() throws {
        var local = Conversation(turns: [Turn(original: "Hello", reworded: nil, answer: "Hi")])
        local.llama = true
        #expect(throws: NearTraceExporter.Failure.notNearChat) { _ = try NearTraceExporter.encode(local) }
        var token = Conversation(turns: [Turn(original: "Hello", reworded: "Reworded", answer: "Hi")])
        token.token = true
        #expect(throws: NearTraceExporter.Failure.notNearChat) { _ = try NearTraceExporter.encode(token) }
        let anonV = Conversation(turns: [Turn(original: "Hello", reworded: "Reworded", answer: "Hi")])
        #expect(throws: NearTraceExporter.Failure.notNearChat) { _ = try NearTraceExporter.encode(anonV) }
        var emptyNear = Conversation(turns: [Turn(original: "Draft", reworded: nil, answer: nil), Turn(original: "Blank reply", reworded: nil, answer: "   \n ")])
        emptyNear.near = true
        #expect(throws: NearTraceExporter.Failure.noAnsweredTurns) { _ = try NearTraceExporter.encode(emptyNear) }

        var nearChat = Conversation(created: Date(timeIntervalSince1970: 1_795_400_000), turns: [
            Turn(original: "Private original", reworded: "Sent prompt", answer: "Enclave reply"),
            Turn(original: "Blank answer turn", reworded: "Blank answer turn", answer: "  "),
            Turn(original: "Second prompt", reworded: "Second prompt", answer: "Second reply"),
            Turn(original: "Unanswered draft", reworded: nil, answer: nil),
        ])
        nearChat.near = true
        let tempDir = Self.tempDir("cloak-trace-test")
        defer { try? FileManager.default.removeItem(at: tempDir) }
        let exported = try NearTraceExporter.export(nearChat, to: tempDir)
        #expect(exported.conversationID == nearChat.id)
        #expect(exported.turnCount == 2)
        #expect(FileManager.default.fileExists(atPath: tempDir.appending(path: ".metadata_never_index").path))
        #expect((try tempDir.resourceValues(forKeys: [.isExcludedFromBackupKey])).isExcludedFromBackup == true)
        #expect(try FileManager.default.attributesOfItem(atPath: tempDir.path)[.posixPermissions] as? Int == 0o700)
        #expect(try FileManager.default.attributesOfItem(atPath: exported.url.path)[.posixPermissions] as? Int == 0o600)

        let records = try #require(JSONSerialization.jsonObject(with: Data(contentsOf: exported.url)) as? [[String: String]])
        #expect(records.count == 5)
        #expect(records[0]["role"] == "meta")
        #expect(records[0]["source"] == "cloak")
        #expect(records[0]["model"] == Near.model)
        #expect(records[1]["role"] == "user")
        #expect(records[1]["content"] == "Sent prompt")
        #expect(records[2]["role"] == "assistant")
        #expect(records[2]["content"] == "Enclave reply")
        #expect(records[3]["role"] == "user")
        #expect(records[3]["content"] == "Second prompt")
        #expect(records[4]["role"] == "assistant")
        #expect(records[4]["content"] == "Second reply")
        let timestamps = records.dropFirst().compactMap { $0["timestamp"] }
        #expect(timestamps.count == 4)
        let rfc3339Regex = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/
        #expect(timestamps.allSatisfy { $0.wholeMatch(of: rfc3339Regex) != nil })
        #expect(timestamps[0] < timestamps[1] && timestamps[1] < timestamps[2] && timestamps[2] < timestamps[3])
        #expect(NearTraceExporter.scan(in: tempDir)[nearChat.id]?.turnCount == 2)
        try NearTraceExporter.remove(conversationID: nearChat.id, from: tempDir)
        #expect(NearTraceExporter.scan(in: tempDir).isEmpty)
    }

    @Test @MainActor func coverLogAppendsPersistsAndClearsLastHourOrAll() throws {
        let tempDir = Self.tempDir("cloak-cover-test")
        defer { try? FileManager.default.removeItem(at: tempDir) }
        let file = tempDir.appending(path: "cover-log.jsonl")
        let now = Date(timeIntervalSince1970: 1_795_500_000)
        let old = CoverEntry(timestamp: now.addingTimeInterval(-7200), url: "https://en.wikipedia.org/wiki/Main_Page", status: 200, bytes: 12_345, durationMs: 420)
        let recent = CoverEntry(timestamp: now.addingTimeInterval(-600), url: "https://news.ycombinator.com/", status: 200, bytes: 8_192, durationMs: 310)
        let log = CoverLog(file: file)
        log.append(old)
        log.append(recent)
        #expect(log.entries.count == 2)
        #expect(log.countInLastHour(now: now) == 1)
        let reloaded = CoverLog(file: file)
        #expect(reloaded.entries == [old, recent])
        reloaded.clearLastHour(now: now)
        #expect(reloaded.entries == [old])
        #expect(reloaded.countInLastHour(now: now) == 0)
        reloaded.clearAll()
        #expect(reloaded.entries.isEmpty)
        #expect(!FileManager.default.fileExists(atPath: file.path))
        #expect(CoverTraffic.defaultPool.count == 58)
        #expect(CoverTraffic.defaultPool.allSatisfy { $0.hasPrefix("https://") })
    }

    @Test("Payer prefers recent quality-for-cost default model over alphabetical lowest-cap fallback")
    @MainActor func payerPrefersKnownDefaultModel() async throws {
        func queueReturning(_ bodyJSON: String) -> PayQueue {
            let envelope = try! JSONSerialization.data(withJSONObject: ["status": 200, "body": bodyJSON])
            return PayQueue(line: { _, _ in Self.payStream(.answer(envelope)) })
        }
        let catalog = #"{"data":[{"id":"aion-labs/aion-2.0","oa_request_limit_micro_usd":1000000},{"id":"anthropic/claude-haiku-5.5","oa_request_limit_micro_usd":1000000},{"id":"anthropic/claude-sonnet-5.5","oa_request_limit_micro_usd":2000000},{"id":"anthropic/claude-opus-5.5","oa_request_limit_micro_usd":3000000}]}"#
        let payer = Payer(queue: queueReturning(catalog), running: { true }, expiry: nil, keep: { _ in }, chosen: { nil })
        try await payer.loadModels()
        #expect(payer.model == "anthropic/claude-sonnet-5.5")
        let explicitPayer = Payer(queue: queueReturning(catalog), running: { true }, expiry: nil, keep: { _ in }, chosen: { "anthropic/claude-opus-5.5" })
        try await explicitPayer.loadModels()
        #expect(explicitPayer.model == "anthropic/claude-opus-5.5")
        let fallback = #"{"data":[{"id":"custom/high-cap","oa_request_limit_micro_usd":3000000},{"id":"custom/low-cap","oa_request_limit_micro_usd":1000000}]}"#
        let fallbackPayer = Payer(queue: queueReturning(fallback), running: { true }, expiry: nil, keep: { _ in }, chosen: { nil })
        try await fallbackPayer.loadModels()
        #expect(fallbackPayer.model == "custom/low-cap")
    }

    @Test("Markdown and LatexMath parse display/inline LaTeX without breaking currency or code")
    func markdownAndLatexParsing() {
        let einstein = #"""
        Sure — here's Einstein's field equations:

        \[
        G_{\mu\nu}
        = R_{\mu\nu} - \frac{1}{2} R g_{\mu\nu}
        = \frac{8\pi G}{c^4} T_{\mu\nu}
        \]

        where \(G_{\mu\nu}\) is the Einstein tensor and \(T_{\mu\nu}\) is stress-energy.
        """#
        let blocks = Markdown.blocks(einstein)
        #expect(blocks.count == 3)
        guard case .paragraph(let intro) = blocks[0], case .math(let displayLatex) = blocks[1], case .paragraph(let explanation) = blocks[2] else {
            Issue.record("Unexpected block layout: \(blocks)"); return
        }
        #expect(intro.contains("Einstein"))
        #expect(displayLatex.contains(#"\frac{8\pi G}{c^4}"#))
        let ast = LatexMath.parse(displayLatex)
        #expect(ast.contains { if case .fraction = $0 { return true }; return false })
        #expect(ast.contains { if case .script = $0 { return true }; return false })
        #expect(LatexMath.splitInline(explanation) == [.markdown("where "), .math(#"G_{\mu\nu}"#, display: false), .markdown(" is the Einstein tensor and "), .math(#"T_{\mu\nu}"#, display: false), .markdown(" is stress-energy.")])
        let runs = LatexMath.inlineRuns(#"G_{\mu\nu}"#)
        #expect(runs.map(\.text).joined() == "Gμν")
        #expect(runs.first?.italic == true)
        #expect(runs.last?.role == .sub)
        let currency = "Deposit $5 or $10 ($5–$10, $0.10 | $0.50) and keep `\\(x^2\\)` and `$E=mc^2$` as code."
        #expect(LatexMath.splitInline(currency) == [.markdown(currency)])
        let singleDollar = "Energy is $E = mc^2$ and $\\hbar\\omega$."
        #expect(LatexMath.splitInline(singleDollar) == [.markdown("Energy is "), .math("E = mc^2", display: false), .markdown(" and "), .math(#"\hbar\omega"#, display: false), .markdown(".")])

        let aligned = #"""
        $$
        \sum_{n=1}^{\infty} \frac{1}{n^2} = \frac{\pi^2}{6}
        $$

        \begin{aligned}
        \nabla \cdot \vec{E} &= \frac{\rho}{\varepsilon_0} \\
        \nabla \times \vec{B} &= \mu_0 \vec{J}
        \end{aligned}
        """#
        let alignedBlocks = Markdown.blocks(aligned)
        #expect(alignedBlocks.count == 2)
        if case .math(let sumLatex) = alignedBlocks[0] {
            #expect(LatexMath.parse(sumLatex).contains { if case .script(.bigOp("∑", _), _, _, true) = $0 { return true }; return false })
        } else { Issue.record("Expected $$ block") }
        if case .math(let maxwellLatex) = alignedBlocks[1] {
            #expect(LatexMath.parse(maxwellLatex).contains { if case .matrix(kind: .aligned, let rows) = $0 { return rows.count == 2 }; return false })
        } else { Issue.record("Expected aligned block") }
    }

    @Test func localContextMemoryFolderSearchAndBuilder() async throws {
        let fm = FileManager.default, root = Self.tempDir("cloak-local-context-test")
        defer { try? fm.removeItem(at: root) }
        let memDir = root.appending(path: "mem", directoryHint: .isDirectory), hermesDir = root.appending(path: "hermes", directoryHint: .isDirectory), docsDir = root.appending(path: "docs", directoryHint: .isDirectory)
        try fm.createDirectory(at: docsDir, withIntermediateDirectories: true)

        let store = LocalMemoryStore(folder: memDir, hermesFolder: hermesDir)
        try store.save(.init(user: String(repeating: "u", count: 2_000), memory: String(repeating: "m", count: 3_000)), syncHermes: true)
        let loaded = store.load(syncHermes: false)
        #expect(loaded.user.count == LocalMemoryStore.userLimit)
        #expect(loaded.memory.count == LocalMemoryStore.memoryLimit)
        #expect(fm.fileExists(atPath: memDir.appending(path: ".metadata_never_index").path))
        #expect(fm.fileExists(atPath: hermesDir.appending(path: "USER.md").path))

        try "Cloak v0.2 roadmap: ship offline memory and local folder search.".write(to: docsDir.appending(path: "roadmap.md"), atomically: true, encoding: .utf8)
        try "API_SECRET=roadmap_super_secret".write(to: docsDir.appending(path: ".env"), atomically: true, encoding: .utf8)
        try "PRIVATE KEY roadmap".write(to: docsDir.appending(path: "id.pem"), atomically: true, encoding: .utf8)
        let matches = ApprovedFolderSearch.search(query: "What is on the roadmap?", folders: [docsDir.path])
        #expect(matches.count == 1)
        #expect(matches[0].relativePath == "docs/roadmap.md")
        #expect(matches[0].snippet.contains("offline memory"))

        let txtFile = docsDir.appending(path: "notes.txt")
        try "Meeting notes for Tuesday launch.".write(to: txtFile, atomically: true, encoding: .utf8)
        let attachment = try LocalAttachment.from(url: txtFile)
        #expect(attachment.kind == .file)
        #expect(attachment.text.contains("Tuesday launch"))

        let utf16File = docsDir.appending(path: "utf16.txt")
        var utf16Data = Data([0xFF, 0xFE])
        utf16Data.append("UTF16 Local Note".data(using: .utf16LittleEndian)!)
        try utf16Data.write(to: utf16File)
        let utf16Attachment = try LocalAttachment.from(url: utf16File)
        #expect(utf16Attachment.kind == .file)
        #expect(utf16Attachment.text.contains("UTF16 Local Note"))

        let rtfFile = docsDir.appending(path: "memo.rtf")
        try #"{\rtf1\ansi Cloak Local RTF Memo}"#.write(to: rtfFile, atomically: true, encoding: .utf8)
        let rtfAttachment = try LocalAttachment.from(url: rtfFile)
        #expect(rtfAttachment.kind == .document)
        #expect(rtfAttachment.text.contains("Cloak Local RTF Memo"))

        let binFile = docsDir.appending(path: "blob.dat")
        try Data([0x00, 0x01, 0x02, 0x00]).write(to: binFile)
        #expect(throws: LocalAttachment.ReadError.self) { _ = try LocalAttachment.from(url: binFile) }

        let turnWithAttachment = Turn(original: "Check this", reworded: nil, attachments: [AttachedFile(name: "notes.txt", kind: LocalAttachment.Kind.file.rawValue)])
        let decodedTurn = try JSONDecoder().decode(Turn.self, from: JSONEncoder().encode(turnWithAttachment))
        #expect(decodedTurn.attachments?.first?.name == "notes.txt")
        #expect(LocalContextBuilder.attachmentsBlock(for: [attachment])?.contains("notes.txt") == true)

        let snapshot = MacSnapshot.current()
        #expect(snapshot.contains("Current local time:"))
        #expect(snapshot.contains("OS: macOS"))
        #expect(await LocalContextBuilder.build(query: "hi", options: LocalContextOptions(), memoryStore: store) == nil)

        try store.save(.init(user: "Prefers concise Swift answers.", memory: "Shipping Cloak v0.2."), syncHermes: false)
        let built = try #require(await LocalContextBuilder.build(
            query: "Summarize the roadmap",
            options: LocalContextOptions(shareMacInfo: true, useMemory: true, approvedFolders: [docsDir.path]),
            attachments: [attachment], memoryStore: store))
        #expect(built.contains("[Local Context — stays strictly on this Mac"))
        #expect(built.contains("## This Mac"))
        #expect(built.contains("Prefers concise Swift answers."))
        #expect(built.contains("docs/roadmap.md"))
        #expect(built.contains("notes.txt"))
        #expect(LocalContextBuilder.inject(built, into: "Summarize the roadmap").hasSuffix("User message:\nSummarize the roadmap"))
    }

    @Test func offlineDatasetsScaleProgressivelyAndComputeMissingDeltas() {
        for dataset in OfflineDataset.all {
            #expect(dataset.minLevel == 1)
            #expect(dataset.maxLevel >= 1)
            var prev: Int64 = 0
            for level in dataset.minLevel...dataset.maxLevel {
                let total = dataset.totalBytes(upTo: level)
                #expect(total > prev)
                prev = total
            }
        }
        let tinfoil = OfflineDataset.tinfoilkit
        #expect(!tinfoil.hasScaleSlider)
        #expect(tinfoil.highestCompleteLevel(installed: []) == 0)
        #expect(tinfoil.highestCompleteLevel(installed: ["TinfoilKit"]) == 1)
        let devdocs = OfflineDataset.devdocs
        let level1Files = Set(devdocs.files(upTo: 1).map(\.installedName))
        #expect(devdocs.highestCompleteLevel(installed: []) == 0)
        #expect(devdocs.highestCompleteLevel(installed: level1Files) == 1)
        #expect(devdocs.missingFiles(upTo: 1, installed: level1Files).isEmpty)
        #expect(!devdocs.missingFiles(upTo: 2, installed: level1Files).isEmpty)
        #expect(devdocs.missingBytes(upTo: 2, installed: level1Files) == devdocs.totalBytes(upTo: 2) - devdocs.totalBytes(upTo: 1))
        #expect(devdocs.highestCompleteLevel(installed: Set(devdocs.files(upTo: 4).map(\.installedName))) == 4)
    }

    @Test func localAttachmentEnforcesSymlinkAndDirectoryGuards() throws {
        let dir = Self.tempDir("cloak-attach-guard")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let sub = dir.appending(path: "subdir")
        try FileManager.default.createDirectory(at: sub, withIntermediateDirectories: true)
        let dirLink = dir.appending(path: "link-to-dir.txt")
        try FileManager.default.createSymbolicLink(at: dirLink, withDestinationURL: sub)
        #expect(throws: LocalAttachment.ReadError.self) { _ = try LocalAttachment.from(url: dirLink) }

        let big = dir.appending(path: "huge.txt")
        FileManager.default.createFile(atPath: big.path, contents: nil)
        let handle = try FileHandle(forWritingTo: big)
        try handle.truncate(atOffset: UInt64(LocalAttachment.maxFileBytes + 1024))
        try handle.close()
        let bigLink = dir.appending(path: "tiny-symlink.txt")
        try FileManager.default.createSymbolicLink(at: bigLink, withDestinationURL: big)
        #expect(throws: LocalAttachment.ReadError.self) { _ = try LocalAttachment.from(url: bigLink) }

        let valid = dir.appending(path: "note.txt"), validLink = dir.appending(path: "alias.txt")
        try "hello private world".write(to: valid, atomically: true, encoding: .utf8)
        try FileManager.default.createSymbolicLink(at: validLink, withDestinationURL: valid)
        #expect(try LocalAttachment.from(url: validLink).text == "hello private world")
    }

    @Test func remoteSerializesConcurrentTempoOperations() async throws {
        let dir = Self.tempDir("cloak-tempo-serial")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let store = DepositStore(folder: dir, key: SymmetricKey(size: .bits256))
        let inFlight = Mutex<Int>(0), maxConcurrent = Mutex<Int>(0)
        let exchange: Exchange = { request, keep in
            _ = try request()
            let current = inFlight.withLock { $0 += 1; return $0 }
            maxConcurrent.withLock { $0 = max($0, current) }
            try await Task.sleep(for: .milliseconds(40))
            try keep(Data(#"{"channel":"0xabc"}"#.utf8))
            inFlight.withLock { $0 -= 1 }
            return Data(#"{"ok":{"completion":"{\"choices\":[{\"message\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}"}}"#.utf8)
        }
        let body = Data(#"{"model":"m","messages":[]}"#.utf8), key: Remote.Key = { Data(repeating: 1, count: 32) }
        async let r1 = Remote.complete(body, identity: "a", key: key, deposits: store, exchange: exchange)
        async let r2 = Remote.complete(body, identity: "b", key: key, deposits: store, exchange: exchange)
        _ = try await (r1, r2)
        #expect(maxConcurrent.withLock { $0 } == 1)
    }

    @Test func approvedFolderSearchStreamsLargeDevDocsJSON() throws {
        let root = Self.tempDir("cloak-devdocs")
        let devdocs = root.appending(path: "devdocs")
        try FileManager.default.createDirectory(at: devdocs, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let payload = String(repeating: "{\"doc\":\"padding text for streaming search\"}\n", count: 14_000)
            + "{\"entry\":\"rust_ownership_borrow_checker\",\"body\":\"Every value in Rust has a single owner.\"}\n"
        try payload.write(to: devdocs.appending(path: "rust.json"), atomically: true, encoding: .utf8)
        let matches = ApprovedFolderSearch.search(query: "rust_ownership_borrow_checker", folders: [devdocs.path])
        #expect(matches.count == 1)
        #expect(matches[0].relativePath == "devdocs/rust.json")
        #expect(matches[0].snippet.contains("single owner"))
    }

    @Test func payerHandlesRevertedWithdrawalAndFailedFinalizing() throws {
        let viewWithNote = try JSONDecoder.pay.decode(DepositView.self, from: Data(#"{"wallet":{"has_note":true,"pending_request":false,"note":{"note_id":7,"expiry_ts":1800000000}},"chain":{"block":1,"time":1700000000,"paused":false,"balance_wei":"1000000000000000","note":{"status":"active","expiry_ts":1800000000}}}"#.utf8))
        let fundingReady = try JSONDecoder.pay.decode(FundingStatus.self, from: Data(#"{"address":"0x1111111111111111111111111111111111111111","chain_id":1,"eth_balance":"1000000000000000","phase":"ready"}"#.utf8))
        let fundingFailedFinalizing = try JSONDecoder.pay.decode(FundingStatus.self, from: Data(#"{"address":"0x1111111111111111111111111111111111111111","chain_id":1,"eth_balance":"1000000000000000","phase":"confirming","deposit_stage":"failed_finalizing"}"#.utf8))
        let withdrawalReverted = try JSONDecoder.pay.decode(WithdrawalStatus.self, from: Data(#"{"eth_balance":"1000000000000000","private_balance":500000,"destination":"0x1111111111111111111111111111111111111111","note_id":7,"phase":"reverted","transaction_hash":"0xabc"}"#.utf8))
        let withdrawalReady = try JSONDecoder.pay.decode(WithdrawalStatus.self, from: Data(#"{"eth_balance":"1000000000000000","private_balance":500000,"phase":"ready"}"#.utf8))
        #expect(Payer.state(view: viewWithNote, funding: fundingFailedFinalizing, withdrawal: withdrawalReady, sending: false) == .depositing("failed_finalizing"))
        #expect(Payer.state(view: viewWithNote, funding: fundingReady, withdrawal: withdrawalReverted, sending: false) == .withdrawing("reverted"))
    }

    @Test func conversationLastTokenProviderDetectsHistoryAndLegacyChats() throws {
        var empty = Conversation()
        empty.token = true
        #expect(empty.lastTokenProvider == nil)
        var draftOnly = Conversation(turns: [Turn(original: "Hello", reworded: "Hi")])
        draftOnly.token = true
        #expect(draftOnly.lastTokenProvider == nil)
        var legacyBoundless = Conversation(turns: [Turn(original: "Hello", reworded: "Hi", answer: "World")])
        legacyBoundless.token = true
        #expect(legacyBoundless.lastTokenProvider == "boundless")
        var legacyVenice = Conversation(turns: [Turn(original: "Hello", reworded: "Hi", answer: "World")])
        legacyVenice.token = true
        legacyVenice.venice = VeniceChat(model: "zai-org-glm-5", tier: .private, pays: .wallet)
        #expect(legacyVenice.lastTokenProvider == "venice")
        legacyVenice.tokenProvider = "boundless"
        #expect(legacyVenice.lastTokenProvider == "boundless")
        let decoded = try JSONDecoder().decode(Conversation.self, from: JSONEncoder().encode(legacyVenice))
        #expect(decoded.tokenProvider == "boundless")
        #expect(decoded.lastTokenProvider == "boundless")
        var agentThread = Conversation(turns: [Turn(original: "List files", reworded: nil, answer: "Done", steps: [])])
        agentThread.token = true
        #expect(agentThread.lastTokenProvider == nil)
    }

    @Test @MainActor func payerWithdrawalFeePreviewCancelsWithoutLockingDeposit() async throws {
        let calledPaths = Mutex<[String]>([])
        let routes: [String: String] = [
            "GET /admin/funding/address": #"{"address":"0x1111111111111111111111111111111111111111","chain_id":1,"eth_balance":"150000000000000","phase":"active"}"#,
            "GET /admin/withdrawal": #"{"eth_balance":"150000000000000","private_balance":5000000,"phase":"ready"}"#,
            "GET /admin/return": #"{"eth_balance":"150000000000000","phase":"ready"}"#,
            "GET /cloak/withdrawal/fee": #"{"balance_wei":"150000000000000","gas_limit":600000,"expected_fee_wei":"500000000000000","required_fee_wei":"550000000000000","fee_reserve_wei":"600000000000000","shortfall_wei":"450000000000000"}"#,
        ]
        let viewBody = #"{"wallet":{"has_note":true,"pending_request":false,"note":{"note_id":7,"expiry_ts":1800000000}},"chain":{"block":1,"time":1700000000,"paused":false,"balance_wei":"150000000000000","note":{"status":"active","expiry_ts":1800000000}}}"#
        let line: PayLine = { ask, data in
            switch ask {
            case .view: return Self.payStream(Self.answerFrame(200, viewBody))
            case .call:
                let call = try! JSONDecoder().decode(PayFrame.Call.self, from: data)
                let key = "\(call.method) \(call.path)"
                calledPaths.withLock { $0.append(key) }
                return Self.payStream(Self.answerFrame(200, routes[key] ?? #"{"error":"unexpected route"}"#))
            case .request: return Self.payStream()
            }
        }
        let payer = Payer(queue: PayQueue(line: line), running: { true }, expiry: nil, keep: { _ in }, chosen: { nil })
        await payer.refresh()
        #expect(payer.state == .ready)
        await payer.previewWithdrawal()
        let preview = try #require(payer.withdrawalPreview)
        #expect(payer.previewBlock(preview) == .needs(Decimal(string: "450000000000000")!))
        #expect(payer.review == nil)
        #expect(payer.state == .ready)
        payer.cancelReview()
        #expect(payer.withdrawalPreview == nil)
        #expect(payer.state == .ready)
        let estimate = try #require(await payer.estimateWithdrawalFee())
        #expect(estimate.shortfallWei == "450000000000000")
        #expect(!calledPaths.withLock { $0 }.contains("POST /admin/withdrawal/quote"))
    }

    @Test func devFlavorIsolatesAllKeychainServicesFromProduction() {
        let baseServices = [
            "sh.regents.cloak.conversations", "sh.regents.cloak.paydisk", "sh.regents.cloak.wallet",
            "sh.regents.cloak.venice-wallet", "sh.regents.cloak.near", "sh.regents.cloak.venice",
        ]
        for base in baseServices {
            #expect(KeychainStore.service(base, isDev: false) == base)
            #expect(KeychainStore.service(base, isDev: true) == "\(base).dev")
        }
        #expect(Set(baseServices.map { KeychainStore.service($0, isDev: true) }).isDisjoint(with: Set(baseServices)))
    }

    @Test func diagnosticReportRedactsSecretsAndParsesIpsCrash() throws {
        let sample = "path=/Users/alice/Library/Application Support/Regents Cloak/wallet\nwallet=0x1234567890abcdef1234567890abcdef12345678\nkey=0xabcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789\nauth=Bearer sk-secret-token-1234567890\nemail=alice@example.com\nremote=203.0.113.42 local=127.0.0.1"
        let redacted = DiagnosticReport.redact(sample)
        #expect(!redacted.contains("alice"))
        #expect(redacted.contains("/Users/<redacted>/Library"))
        #expect(!redacted.contains("1234567890abcdef1234567890abcdef12345678"))
        #expect(redacted.contains("0x<redacted-address>"))
        #expect(!redacted.contains("abcdef0123456789"))
        #expect(redacted.contains("<redacted-hex>"))
        #expect(!redacted.contains("sk-secret-token"))
        #expect(!redacted.contains("alice@example.com"))
        #expect(!redacted.contains("203.0.113.42"))
        #expect(redacted.contains("<redacted-ip>"))
        #expect(redacted.contains("127.0.0.1"))

        let ips = #"{"app_name":"RegentsCloak","timestamp":"2026-11-25 18:00:00.00 -0500"}"# + "\n"
            + #"{"procName":"RegentsCloak","exception":{"type":"EXC_BAD_ACCESS","signal":"SIGSEGV","subtype":"KERN_INVALID_ADDRESS"},"termination":{"indicator":"Segmentation fault: 11","reasons":["Namespace SIGNAL, Code 11"]},"faultingThread":0,"usedImages":[{"name":"RegentsCloak"}],"threads":[{"name":"main","frames":[{"imageIndex":0,"symbol":"Chat.send","symbolLocation":42}]}]}"#
        let parsed = DiagnosticReport.extractCrashSummary(from: ips, filename: "RegentsCloak-2026-11-25.ips")
        #expect(parsed.processName == "RegentsCloak")
        #expect(parsed.summary.contains("EXC_BAD_ACCESS (SIGSEGV)"))
        #expect(parsed.summary.contains("Segmentation fault: 11"))
        #expect(parsed.summary.contains("Chat.send + 42"))

        let crashDir = FileManager.default.temporaryDirectory.appending(path: "cloak-crash-filter-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: crashDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: crashDir) }
        let devIps = #"{"app_name":"RegentsCloak"}"# + "\n" + #"{"procName":"RegentsCloak","procPath":"/Users/a/scratch/Cloak Dev.app/Contents/MacOS/RegentsCloak","bundleInfo":{"CFBundleIdentifier":"sh.regents.cloak.dev"}}"#
        try devIps.write(to: crashDir.appending(path: "RegentsCloak-2026-12-07.ips"), atomically: true, encoding: .utf8)
        #expect(DiagnosticReport.latestCrash(in: crashDir, bundleIdentifier: "sh.regents.cloak") == nil)
        #expect(DiagnosticReport.latestCrash(in: crashDir, bundleIdentifier: "sh.regents.cloak.dev") != nil)
    }

    @Test func supervisorRefusesVerifyAndDirectCloudOutsideAllowedSecurityProfile() async throws {
        let dir = Self.tempDir("cloak-sm-profile")
        defer { try? FileManager.default.removeItem(at: dir) }
        let qwen = Manifest.Model(name: "qwen", label: "Qwen", memory: 6 << 30, files: [])
        let manifest = Manifest(release: "0.6.12", build: "test", cloakMemory: 10 << 30, model: qwen.name, answerModels: [qwen], pins: [])
        let supervisor = try Supervisor(manifest: manifest, layout: Layout(bundle: dir.appending(path: "bundle"), support: dir.appending(path: "support")), cover: { true }, restAfter: { nil })
        supervisor.allowStart = { false }
        supervisor.allowDirectCloud = { false }
        #expect(supervisor.send(.verify) == .localOnly)
        #expect(supervisor.send(.start) == .localOnly)
        #expect(supervisor.phase == .paused)
        for (startAllowed, directAllowed) in [(false, false), (true, false)] {
            supervisor.allowStart = { startAllowed }
            supervisor.allowDirectCloud = { directAllowed }
            do {
                _ = try await supervisor.exchangeDirect(request: { Data() }, keep: { _ in })
                Issue.record("exchangeDirect must fail closed when allowStart=\(startAllowed), allowDirectCloud=\(directAllowed)")
            } catch { #expect(String(describing: error).contains("blocked by the current security profile")) }
            do {
                _ = try await supervisor.veniceDirect(Data())
                Issue.record("veniceDirect must fail closed when allowStart=\(startAllowed), allowDirectCloud=\(directAllowed)")
            } catch { #expect(String(describing: error).contains("blocked by the current security profile")) }
        }
    }

    @Test func doorPostDispatchStoppedIsNotDefinitePreChargeFailure() {
        #expect(!Door.isDefinitePreChargeFailure(Failure(503, "stopped", "Cloak stopped mid-request")))
        #expect(!Door.isDefinitePreChargeFailure(Failure(502, "upstream_error", "Upstream dropped")))
        #expect(Door.isDefinitePreChargeFailure(Failure(402, "payment_required", "Insufficient balance")))
        #expect(Door.isDefinitePreChargeFailure(Failure(500, "no_funds", "No funds")))
        #expect(Door.isDefinitePreChargeFailure(Failure(500, "model_not_found", "Unknown model")))
    }

    // MARK: - Helpers

    private nonisolated static func tempDir(_ prefix: String) -> URL {
        FileManager.default.temporaryDirectory.appending(path: "\(prefix)-\(UUID().uuidString.prefix(8))")
    }

    private nonisolated static func payStream(_ frames: Pay.Event...) -> AsyncThrowingStream<Pay.Event, Error> {
        AsyncThrowingStream { c in for f in frames { c.yield(f) }; c.finish() }
    }

    private nonisolated static func answerFrame(_ status: Int, _ body: String) -> Pay.Event {
        .answer((try? JSONEncoder().encode(PayFrame.Answer(status: status, body: body))) ?? Data())
    }

    private static func decodeSnake<T: Decodable>(_ json: String) throws -> T {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return try d.decode(T.self, from: Data(json.utf8))
    }
}
