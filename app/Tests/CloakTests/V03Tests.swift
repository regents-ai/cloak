import CloakChat
import CloakControl
@testable import CloakDoor
import CloakSupervisor
import CryptoKit
import Darwin
import Foundation
import Testing

@Suite
@MainActor
struct V03Tests {
    private static let modelsPayload = #"{"object":"list","data":[{"id":"deepseek/deepseek-v4-flash-0731"},{"id":"qwen/qwen3-coder"}]}"#

    @Test func anthropicRequestTranslatesSystemToolsToolUseAndToolResult() throws {
        let body = ##"{"model":"claude-sonnet-4-6","max_tokens":1024,"stream":true,"system":[{"type":"text","text":"You are Claude Code.","cache_control":{"type":"ephemeral"}},{"type":"text","text":"Be concise."}],"tools":[{"name":"read_file","description":"Read a file","input_schema":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}}],"tool_choice":{"type":"any"},"stop_sequences":["DONE"],"messages":[{"role":"user","content":[{"type":"text","text":"Inspect README.md"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgo="}}]},{"role":"assistant","content":[{"type":"thinking","thinking":"internal thought"},{"type":"text","text":"Reading README.md"},{"type":"tool_use","id":"toolu_123","name":"read_file","input":{"path":"README.md"}}]},{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_123","content":[{"type":"text","text":"# Cloak"}]},{"type":"text","text":"Now summarize it."}]}]}"##
        let translated = try Anthropic.translateRequest([UInt8](body.utf8))
        #expect(translated.requestedModel == "claude-sonnet-4-6")
        #expect(translated.streaming == true)
        let json = try #require(try JSONSerialization.jsonObject(with: Data(translated.openAIBytes)) as? [String: Any])
        #expect(json["model"] as? String == "claude-sonnet-4-6")
        #expect(json["max_tokens"] as? Int == 1024)
        #expect(json["tool_choice"] as? String == "required")
        #expect(json["stop"] as? [String] == ["DONE"])
        let tools = try #require(json["tools"] as? [[String: Any]])
        #expect(tools.count == 1)
        #expect(tools[0]["type"] as? String == "function")
        #expect((tools[0]["function"] as? [String: Any])?["name"] as? String == "read_file")
        let messages = try #require(json["messages"] as? [[String: Any]])
        #expect(messages.count == 5)
        #expect(messages[0]["role"] as? String == "system")
        #expect(messages[0]["content"] as? String == "You are Claude Code.\n\nBe concise.")
        #expect(messages[1]["role"] as? String == "user")
        let userParts = try #require(messages[1]["content"] as? [[String: Any]])
        #expect(userParts.count == 2)
        #expect((userParts[1]["image_url"] as? [String: Any])?["url"] as? String == "data:image/png;base64,iVBORw0KGgo=")
        #expect(messages[2]["role"] as? String == "assistant")
        let toolCalls = try #require(messages[2]["tool_calls"] as? [[String: Any]])
        #expect(toolCalls.count == 1)
        #expect(toolCalls[0]["id"] as? String == "toolu_123")
        #expect(messages[3]["role"] as? String == "tool")
        #expect(messages[3]["tool_call_id"] as? String == "toolu_123")
        #expect(messages[3]["content"] as? String == "# Cloak")
        #expect(messages[4]["role"] as? String == "user")
        #expect(messages[4]["content"] as? String == "Now summarize it.")
    }

    @Test func anthropicRejectsRemoteImageURL() {
        let body = #"{"model":"claude-sonnet-4-6","messages":[{"role":"user","content":[{"type":"image","source":{"type":"url","url":"https://example.com/a.png"}}]}]}"#
        #expect(throws: CloakDoor.Failure.self) { _ = try Anthropic.translateRequest([UInt8](body.utf8)) }
    }

    @Test func anthropicResponseTranslatesTextAndToolUseBothJSONAndSSE() throws {
        let openAICompletion = Data(#"{"id":"chatcmpl-abc123","object":"chat.completion","model":"deepseek/deepseek-v4-flash-0731","choices":[{"index":0,"finish_reason":"tool_calls","message":{"role":"assistant","content":"Let me check that file.","tool_calls":[{"id":"call_99","type":"function","function":{"name":"read_file","arguments":"{\"path\":\"Package.swift\"}"}}]}}],"usage":{"prompt_tokens":42,"completion_tokens":17}}"#.utf8)
        let jsonResp = try Anthropic.answer(openAICompletion, requestedModel: "claude-sonnet-4-6", streaming: false)
        #expect(jsonResp.status == 200)
        #expect(jsonResp.type == "application/json")
        let decoded = try #require(try JSONSerialization.jsonObject(with: jsonResp.body) as? [String: Any])
        #expect(decoded["id"] as? String == "msg_abc123")
        #expect(decoded["type"] as? String == "message")
        #expect(decoded["model"] as? String == "claude-sonnet-4-6")
        #expect(decoded["stop_reason"] as? String == "tool_use")
        let usage = try #require(decoded["usage"] as? [String: Any])
        #expect(usage["input_tokens"] as? Int == 42)
        #expect(usage["output_tokens"] as? Int == 17)
        let content = try #require(decoded["content"] as? [[String: Any]])
        #expect(content.count == 2)
        #expect(content[0]["type"] as? String == "text")
        #expect(content[0]["text"] as? String == "Let me check that file.")
        #expect(content[1]["type"] as? String == "tool_use")
        #expect(content[1]["id"] as? String == "call_99")
        #expect(content[1]["name"] as? String == "read_file")
        #expect((content[1]["input"] as? [String: Any])?["path"] as? String == "Package.swift")

        let sseResp = try Anthropic.answer(openAICompletion, requestedModel: "claude-sonnet-4-6", streaming: true)
        #expect(sseResp.status == 200)
        #expect(sseResp.type == "text/event-stream")
        let sseText = String(decoding: sseResp.body, as: UTF8.self)
        #expect(sseText.contains("event: message_start\n"))
        #expect(sseText.contains("event: content_block_start\n"))
        #expect(sseText.contains("text_delta"))
        #expect(sseText.contains("Let me check that file."))
        #expect(sseText.contains("input_json_delta"))
        #expect(sseText.contains("Package.swift"))
        #expect(sseText.contains("event: content_block_stop\n"))
        #expect(sseText.contains("event: message_delta\n"))
        #expect(sseText.contains(#""stop_reason":"tool_use""#))
        #expect(sseText.contains("event: message_stop\n"))
    }

    @Test(.timeLimit(.minutes(1)))
    func claudeCodeMessagesEndpointWithXApiKeyAliasMappingChunkedAndCountTokens() async throws {
        let folder = Self.tempDir("cloak-v03")
        defer { try? FileManager.default.removeItem(at: folder) }
        let completionJSON = #"{"id":"chatcmpl-claude1","object":"chat.completion","model":"qwen/qwen3-coder","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Done."}}],"usage":{"prompt_tokens":12,"completion_tokens":3}}"#
        let standIn = PayTests.StandIn(answers: ["GET /v1/models": Self.modelsPayload, "R": completionJSON])
        let door = Self.makeDoor(
            in: folder, queue: PayQueue(line: standIn.line),
            reword: { texts throws(RewriteStop) in texts.map { "REWRITTEN: \($0)" } },
            preferredModel: { _ in "qwen/qwen3-coder" })
        await door.open()
        await Self.until { door.state != .closed }
        try #require(door.state == .open)
        let pass = try #require(await door.add("Claude Code"))

        let badResp = String(decoding: try await Self.tcp(port: door.port, send: Self.httpPost("/v1/messages?beta=true", header: "x-api-key: wrong", body: "{}")), as: UTF8.self)
        #expect(badResp.hasPrefix("HTTP/1.1 401"))
        #expect(badResp.contains(#""type":"error""#))
        #expect(badResp.contains(#""type":"authentication_error""#))

        let countBody = #"{"model":"claude-sonnet-4-6","messages":[{"role":"user","content":"Hello world from Claude Code"}]}"#
        let countResp = String(decoding: try await Self.tcp(port: door.port, send: Self.httpPost("/v1/messages/count_tokens?beta=true", header: "x-api-key: \(pass)", body: countBody)), as: UTF8.self)
        #expect(countResp.hasPrefix("HTTP/1.1 200"))
        #expect(countResp.contains(#""input_tokens":"#))
        #expect(standIn.frames.isEmpty)

        let msgBody = #"{"model":"claude-sonnet-4-6","max_tokens":256,"stream":true,"messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"RAW_TOOL_OUTPUT"},{"type":"text","text":"Explain this"}]}]}"#
        let chunkedLines = [
            "POST /v1/messages?beta=true HTTP/1.1", "Host: 127.0.0.1", "x-api-key: \(pass)",
            "anthropic-version: 2023-06-01", "anthropic-beta: claude-code-20250219",
            "anthropic-beta: interleaved-thinking-2025-05-14", "Content-Type: application/json",
            "Transfer-Encoding: chunked", "", String(msgBody.utf8.count, radix: 16), msgBody, "0", "", "",
        ]
        let sseResp = String(decoding: try await Self.tcp(port: door.port, send: Data(chunkedLines.joined(separator: "\r\n").utf8)), as: UTF8.self)
        #expect(sseResp.hasPrefix("HTTP/1.1 200"))
        #expect(sseResp.contains("Content-Type: text/event-stream"))
        #expect(sseResp.contains("event: message_start"))
        #expect(sseResp.contains(#""model":"claude-sonnet-4-6""#))
        #expect(sseResp.contains("Done."))
        #expect(sseResp.contains("event: message_stop"))

        let requestFrames = standIn.frames.compactMap(\.request)
        try #require(requestFrames.count == 1)
        let sentText = requestFrames[0].body
        #expect(sentText.contains(#""model":"qwen/qwen3-coder""#))
        #expect(sentText.contains("RAW_TOOL_OUTPUT"))
        #expect(sentText.contains("REWRITTEN: Explain this"))
        #expect(!sentText.contains(#""content":"Explain this""#))
        #expect(door.requests.first?.model == "claude-sonnet-4-6 → qwen/qwen3-coder")
        await door.close()
    }

    @Test(.timeLimit(.minutes(1)))
    func connectedAppCanBillViaTokenInferenceTempo() async throws {
        let folder = Self.tempDir("cloak-v03-tempo")
        defer { try? FileManager.default.removeItem(at: folder) }
        let modelsResp = try JSONSerialization.data(withJSONObject: ["ok": ["models": Self.modelsPayload]])
        let sender = SendTests.StandIn { $0["op"] as? String == "models" ? modelsResp : SendTests.completed(SendTests.said("Paid on Tempo")) }
        let unusedPayer = PayTests.StandIn()
        let door = Self.makeDoor(
            in: folder, queue: PayQueue(line: unusedPayer.line), exchange: sender.exchange,
            wallet: { "0x1111111111111111111111111111111111111111" }, key: { SendTests.walletKey },
            macPayment: { .tempo }, preferredModel: { _ in "deepseek/deepseek-v4-flash-0731" })
        await door.open()
        await Self.until { door.state != .closed }
        try #require(door.state == .open)
        let pass = try #require(await door.add("Claude Code"))

        let body = #"{"model":"claude-opus-4-6","max_tokens":64,"messages":[{"role":"user","content":"Hi"}]}"#
        let resp = String(decoding: try await Self.tcp(port: door.port, send: Self.httpPost("/v1/messages", header: "x-api-key: \(pass)", body: body)), as: UTF8.self)
        #expect(resp.hasPrefix("HTTP/1.1 200"))
        #expect(resp.contains("Paid on Tempo"))
        #expect(sender.read.map { $0["op"] as? String } == ["models", "send"])
        #expect(unusedPayer.frames.isEmpty)
        await door.close()
    }

    @Test(.timeLimit(.minutes(1)))
    func realClaudeCodeCLIEndToEnd() async throws {
        guard ProcessInfo.processInfo.environment["CLOAK_TEST_CLAUDE_CLI"] == "1" else { return }
        let claudePath = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".local/bin/claude").path
        guard FileManager.default.isExecutableFile(atPath: claudePath) else { return }
        let folder = Self.tempDir("cloak-v03-claude-cli")
        defer { try? FileManager.default.removeItem(at: folder) }
        let completionJSON = #"{"id":"chatcmpl-real-claude-cli","object":"chat.completion","model":"qwen/qwen3-coder","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"CLOAK_CLAUDE_CODE_OK"}}],"usage":{"prompt_tokens":25,"completion_tokens":5}}"#
        let standIn = PayTests.StandIn(answers: ["GET /v1/models": Self.modelsPayload, "R": completionJSON])
        let door = Self.makeDoor(
            in: folder, queue: PayQueue(line: standIn.line),
            reword: { texts throws(RewriteStop) in texts.map { "[REWRITTEN] \($0)" } },
            preferredModel: { _ in "qwen/qwen3-coder" })
        await door.open()
        await Self.until { door.state != .closed }
        try #require(door.state == .open)
        let pass = try #require(await door.add("Claude Code"))
        let result = try await Self.runProcess(
            executable: claudePath,
            arguments: ["-p", "Say hello from Cloak", "--output-format", "text", "--no-session-persistence", "--tools", ""],
            environment: ["PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": folder.path, "ANTHROPIC_BASE_URL": door.baseURL, "ANTHROPIC_API_KEY": pass, "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1"])
        await door.close()
        #expect(result.status == 0, "claude exited \(result.status): stdout=\(result.stdout) stderr=\(result.stderr)")
        #expect(result.stdout.contains("CLOAK_CLAUDE_CODE_OK"), "stdout=\(result.stdout) stderr=\(result.stderr)")
        #expect(!standIn.frames.compactMap(\.request).isEmpty)
    }

    @Test func voiceTextSanitizesMarkdownAndMergesDraftsCleanly() {
        let markdown = "<think>hidden chain of thought</think>\n## Summary\nHere is **bold** and `inline_code` with a [Cloak link](https://regents.sh/cloak).\n\n```swift\nlet secret = 42\n```\n\n- First point\n- Second point"
        let spoken = VoiceText.spoken(from: markdown)
        #expect(!spoken.contains("hidden chain of thought"))
        #expect(!spoken.contains("let secret = 42"))
        #expect(spoken.contains("Code block omitted."))
        #expect(spoken.contains("Summary"))
        #expect(spoken.contains("bold"))
        #expect(spoken.contains("inline_code"))
        #expect(spoken.contains("Cloak link"))
        #expect(!spoken.contains("https://regents.sh/cloak"))
        #expect(!spoken.contains("##"))
        #expect(!spoken.contains("**"))
        #expect(VoiceText.merge(prefix: "", transcript: "hello world") == "hello world")
        #expect(VoiceText.merge(prefix: "Draft", transcript: "more text") == "Draft more text")
        #expect(VoiceText.merge(prefix: "Draft ", transcript: "more text") == "Draft more text")
        #expect(VoiceText.merge(prefix: "Line 1\n", transcript: "Line 2") == "Line 1\nLine 2")
        #expect(VoiceText.merge(prefix: "Keep me", transcript: "   ") == "Keep me")
    }

    @Test func fourNetworkManifestAndArcDualPrecisionAccounting() {
        #expect(PaymentNetwork.all.map(\.id) == [.ethereum, .base, .tempo, .arc])
        #expect(PaymentNetwork.ethereum.chainID == 1 && PaymentNetwork.ethereum.circleDomain == 0)
        #expect(PaymentNetwork.base.chainID == 8453 && PaymentNetwork.base.circleDomain == 6)
        #expect(PaymentNetwork.tempo.chainID == 4217 && PaymentNetwork.tempo.circleDomain == nil)
        #expect(PaymentNetwork.arc.chainID == 5042 && PaymentNetwork.arc.circleDomain == 26)
        #expect(PaymentNetwork.arc.nativeDecimals == 18)
        #expect(PaymentNetwork.arc.erc20StableDecimals == 6)
        #expect(PaymentNetwork.arc.supportsOnChainPrivacy == false)
        #expect(PaymentNetwork.network(chainID: 5042) == .arc)
        #expect(PaymentNetwork.network(circleDomain: 26) == .arc)
        let one = ArcUSDC.parseUSD("$1.00")
        #expect(one?.erc20Units == 1_000_000)
        #expect(one?.nativeWeiDecimalString == "1000000000000000000")
        #expect(ArcUSDC.fromNativeWei("1000000000000000000") == one)
        #expect(ArcUSDC.fromNativeWei("500000000000000000")?.formattedUSD == "$0.50")
        #expect(ArcUSDC.parseUSD("0.0025")?.formattedUSD == "$0.0025")
        #expect(ArcUSDC.parseUSD("-1.00") == nil)
        #expect(ArcUSDC.parseUSD("1.1234567") == nil)
        var dedup = ArcTransferDeduplicator()
        let key = ArcTransferDeduplicator.TransferKey(txHash: "0xABC", from: "0x111", to: "0x222", microUnits: 500_000)
        let mirror = ArcTransferDeduplicator.TransferKey(txHash: "0xabc", from: "0x111", to: "0x222", microUnits: 500_000)
        #expect(dedup.recordIfNew(key) == true)
        #expect(dedup.recordIfNew(mirror) == false)
    }

    @Test func spendLedgerEnforcesWrongChainConcurrencyIdempotencyAndRelease() async {
        let folder = Self.tempDir("cloak-spend")
        defer { try? FileManager.default.removeItem(at: folder) }
        let ledgerFile = folder.appending(path: "spend-receipts.json")
        let ledger = SpendLedger(file: ledgerFile)

        let wrongChain = await ledger.authorize(
            Self.spendQuote(service: "Patchbay Verification", provider: "patchbay", chainID: PaymentNetwork.arcTestnetChainID, max: 100_000, leaves: "Tool manifest only"),
            policy: .disabled)
        #expect(wrongChain == .rejected(.wrongChain(expected: 5042, actual: 5_042_002, network: .arc)))

        let policy = SpendPolicy(enabled: true, dailyLimitMicroUSD: 3_000_000, perCallLimitMicroUSD: 1_000_000, allowedNetworks: [.arc, .base])
        let decisions = await withTaskGroup(of: SpendDecision.self) { group in
            for i in 0..<10 {
                group.addTask { await ledger.authorize(Self.spendQuote(key: "job-\(i)", service: "Patchbay Check", provider: "patchbay", max: 1_000_000, leaves: "Scoped test case"), policy: policy) }
            }
            var all: [SpendDecision] = []
            for await d in group { all.append(d) }
            return all
        }
        let approvedIDs = decisions.compactMap { if case .approved(let id) = $0 { id } else { nil } }
        #expect(approvedIDs.count == 3)
        let snapReserved = await ledger.snapshot()
        #expect(snapReserved.reservedMicroUSD == 3_000_000)
        #expect(snapReserved.remainingTodayMicroUSD(limit: 3_000_000) == 0)

        await ledger.settle(reservationID: approvedIDs[0], actualMicroUSD: 250_000, networkFeeMicroUSD: 1_000, txHash: "0xtx1")
        let snapAfterSettle = await ledger.snapshot()
        #expect(snapAfterSettle.spentTodayMicroUSD == 251_000)
        #expect(snapAfterSettle.reservedMicroUSD == 2_000_000)
        #expect(snapAfterSettle.remainingTodayMicroUSD(limit: 3_000_000) == 749_000)

        let settledReceipt = snapAfterSettle.recentReceipts.first { $0.id == approvedIDs[0] }!
        let replay = await ledger.authorize(
            Self.spendQuote(key: settledReceipt.idempotencyKey, service: "Patchbay Check", provider: "patchbay", max: 1_000_000, leaves: "Scoped test case"),
            policy: policy)
        #expect(replay == .idempotentReplay(receipt: settledReceipt))

        let reloaded = SpendLedger(file: ledgerFile)
        let reloadedSnap = await reloaded.snapshot()
        #expect(reloadedSnap.reservedMicroUSD == 0)
        #expect(reloadedSnap.spentTodayMicroUSD == 2_251_000)
        #expect(reloadedSnap.recentReceipts.contains { $0.status == .ambiguous })
    }

    @Test func spendLedgerStateMachineEnforcesCapAcrossEvictionAmbiguousAndInvalidTransitions() async throws {
        let folder = Self.tempDir("cloak-spend-sm")
        defer { try? FileManager.default.removeItem(at: folder) }
        let ledgerFile = folder.appending(path: "spend-receipts.json")
        let capped = SpendLedger(file: ledgerFile, maxStoredReceipts: 5)
        let policy = SpendPolicy(enabled: true, dailyLimitMicroUSD: 1_000_000, perCallLimitMicroUSD: 200_000, allowedNetworks: [.arc])
        for i in 0..<10 {
            let decision = await capped.authorize(Self.spendQuote(key: "call-\(i)"), policy: policy)
            guard case .approved(let id) = decision else { Issue.record("Expected call-\(i) to be approved, got \(decision)"); return }
            await capped.settle(reservationID: id, actualMicroUSD: 100_000)
        }
        let snapFull = await capped.snapshot()
        #expect(snapFull.spentTodayMicroUSD == 1_000_000)
        #expect(snapFull.recentReceipts.count == 5)
        let overCap = await capped.authorize(Self.spendQuote(key: "call-10"), policy: policy)
        #expect(overCap == .rejected(.exceedsDailyLimit(requested: 100_000, remaining: 0, limit: 1_000_000)))

        await capped.clearHistory()
        #expect((await capped.snapshot()).spentTodayMicroUSD == 1_000_000)
        let reloaded = SpendLedger(file: ledgerFile, maxStoredReceipts: 5)
        #expect((await reloaded.snapshot()).spentTodayMicroUSD == 1_000_000)

        let strict = SpendLedger(maxStoredReceipts: 3)
        let slowDecision = await strict.authorize(Self.spendQuote(key: "slow-1", service: "Slow Call", max: 200_000), policy: policy)
        guard case .approved(let slowID) = slowDecision else { Issue.record("Expected slow-1 to be approved"); return }
        var lastSettledID: UUID?
        for i in 0..<4 {
            let d = await strict.authorize(Self.spendQuote(key: "fast-\(i)", service: "Fast Call"), policy: policy)
            guard case .approved(let id) = d else { Issue.record("Expected fast-\(i) to be approved"); return }
            await strict.settle(reservationID: id, actualMicroUSD: 100_000)
            lastSettledID = id
        }
        let beforeAmbiguous = await strict.snapshot()
        #expect(beforeAmbiguous.reservedMicroUSD == 200_000)
        #expect(beforeAmbiguous.spentTodayMicroUSD == 400_000)

        let settledID = try #require(lastSettledID)
        await strict.release(reservationID: settledID, failed: true)
        await strict.markAmbiguous(reservationID: settledID)
        let afterInvalid = await strict.snapshot()
        #expect(afterInvalid.spentTodayMicroUSD == 400_000)
        #expect(afterInvalid.recentReceipts.first(where: { $0.id == settledID })?.status == .settled)

        await strict.markAmbiguous(reservationID: slowID)
        let afterAmbiguous = await strict.snapshot()
        #expect(afterAmbiguous.reservedMicroUSD == 0)
        #expect(afterAmbiguous.spentTodayMicroUSD == 600_000)
        let ambiguousRetry = await strict.authorize(Self.spendQuote(key: "slow-1", service: "Slow Call", max: 200_000), policy: policy)
        #expect(ambiguousRetry == .rejected(.duplicateInFlight(idempotencyKey: "slow-1")))
    }

    @Test(.timeLimit(.minutes(1)))
    func doorOpenAwaitsReadyAndCoalescesConcurrentLoad() async throws {
        let folder = Self.tempDir("cloak-v03-door-sm")
        defer { try? FileManager.default.removeItem(at: folder) }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let key = SymmetricKey(size: .bits256)
        try AgentStore(file: folder.appending(path: "apps"), key: key).save([])
        actor Counter { var count = 0; func bump() -> Int { count += 1; return count } }
        let sealingCalls = Counter()
        let standIn = PayTests.StandIn()
        let door = Self.makeDoor(in: folder, queue: PayQueue(line: standIn.line), sealing: {
            _ = await sealingCalls.bump()
            try? await Task.sleep(for: .milliseconds(30))
            return key
        })
        async let firstLoad: Void = door.load()
        async let secondLoad: Void = door.load()
        _ = await (firstLoad, secondLoad)
        #expect(await sealingCalls.count == 1)
        await door.open()
        #expect(door.state == .open)
        #expect(door.port > 0)
        await door.close()
        #expect(door.state == .closed)
    }

    @Test(.timeLimit(.minutes(1)))
    func doorBlocksRequestBeforePayingWhenSpendGuardCapIsExceeded() async throws {
        let folder = Self.tempDir("cloak-v03-budget")
        defer { try? FileManager.default.removeItem(at: folder) }
        let standIn = PayTests.StandIn(answers: ["GET /v1/models": Self.modelsPayload, "R": SendTests.said("Should never be paid")])
        let strictPolicy = SpendPolicy(enabled: true, dailyLimitMicroUSD: 500_000, perCallLimitMicroUSD: 10_000, allowedNetworks: [.ethereum, .tempo, .arc])
        let door = Self.makeDoor(in: folder, queue: PayQueue(line: standIn.line), spendLedger: SpendLedger(), spendPolicy: { strictPolicy }, requestMaxMicroUSD: { _ in 50_000 })
        await door.open()
        await Self.until { door.state != .closed }
        try #require(door.state == .open)
        let pass = try #require(await door.add("Claude Code"))
        let body = #"{"model":"claude-sonnet-4-6","max_tokens":64,"messages":[{"role":"user","content":"Spend money"}]}"#
        let resp = String(decoding: try await Self.tcp(port: door.port, send: Self.httpPost("/v1/messages", header: "x-api-key: \(pass)", body: body)), as: UTF8.self)
        #expect(resp.hasPrefix("HTTP/1.1 402"))
        #expect(resp.contains(#""type":"error""#))
        #expect(resp.contains("Spend Guardrails"))
        #expect(standIn.frames.compactMap(\.request).isEmpty)
        await door.close()
    }

    @Test func arcClientValidatesAddressesFramesLiveOpsAndDeduplicatesReceipts() async throws {
        #expect(ArcClient.isValidEVMAddress("0x3600000000000000000000000000000000000000"))
        #expect(!ArcClient.isValidEVMAddress("not-an-address"))
        #expect(!ArcClient.isValidEVMAddress("0x1234"))
        #expect(CircleContracts.arcUSDC == "0x3600000000000000000000000000000000000000")
        #expect(CircleContracts.tokenMessengerV2 == "0x28b5a0e9C621a5BadaA536219b3a228C8168cf5d")
        #expect(CircleContracts.gatewayWallet == "0x77777777Dcc4d5A8B6E418Fd04D8997ef11000eE")
        #expect(CircleContracts.gatewayMinter == "0x2222222d7164433c4C09B0b0D809a9b52C04C205")

        let statusExchange: Exchange = { build, _ in
            let req = try JSONSerialization.jsonObject(with: try build()) as? [String: Any]
            #expect(req?["op"] as? String == "arc_status")
            return Data(#"{"ok":{"chainId":5042,"blockNumber":33600123,"nativeWei":"12500000000000000000","erc20Units":"12500000","baseUsdcUnits":"3000000","gatewayArcUnits":"5000000","gatewayBaseUnits":"2000000","gatewayEthUnits":"0","cctpArcToBaseFastFeeBps":0}}"#.utf8)
        }
        let status = try await ArcClient.status(address: "0x0000000000000000000000000000000000000001", exchange: statusExchange)
        #expect(status.chainId == 5042)
        #expect(status.nativeUSDC == ArcUSDC(microUnits: 12_500_000))
        #expect(status.erc20USDC == ArcUSDC(microUnits: 12_500_000))
        #expect(status.gatewayTotalUSDC == ArcUSDC(microUnits: 7_000_000))
        #expect(status.cctpArcToBaseFastFeeBps == 0)

        let dummyKey: Remote.Key = { Data(repeating: 0x22, count: 32) }
        let gwExchange: Exchange = { build, _ in
            let req = try JSONSerialization.jsonObject(with: try build()) as? [String: Any]
            #expect(req?["op"] as? String == "circle_gateway_transfer")
            #expect(req?["sourceDomain"] as? Int == 26)
            #expect(req?["destinationDomain"] as? Int == 6)
            #expect(req?["amount"] as? String == "5000000")
            #expect(req?["enableForwarder"] as? Bool == true)
            return Data(#"{"ok":{"transferId":"gw-tx-001","attestation":null,"operatorSignature":null,"totalFeeUSDC":"0.056028","mintTxHash":null,"sourceDomain":26,"destinationDomain":6,"amount":"5000000"}}"#.utf8)
        }
        let gwReceipt = try await ArcClient.gatewayTransfer(
            source: .arc, destination: .base, recipient: "0x000000000000000000000000000000000000bEEF",
            amount: ArcUSDC(microUnits: 5_000_000), key: dummyKey, exchange: gwExchange)
        #expect(gwReceipt.transferId == "gw-tx-001")
        #expect(gwReceipt.attestation == nil)
        #expect(gwReceipt.totalFeeUSDC == "0.056028")
        #expect(gwReceipt.destinationDomain == 6)

        let pendingAtt = CircleCCTPAttestation(status: "complete", message: "0x1234", attestation: "PENDING")
        #expect(!pendingAtt.isReady)
        let readyAtt = CircleCCTPAttestation(status: "complete", message: "0x1234", attestation: "0x5678")
        #expect(readyAtt.isReady)
        #expect(ArcClient.isValidTxHash("0x" + String(repeating: "a", count: 64)))
        #expect(!ArcClient.isValidTxHash("0x1234"))
        #expect(!ArcClient.isValidTxHash("0x" + String(repeating: "a", count: 63) + "&evil=1"))

        let cctpBurnExchange: Exchange = { build, _ in
            let req = try JSONSerialization.jsonObject(with: try build()) as? [String: Any]
            #expect(req?["op"] as? String == "circle_cctp_burn")
            #expect(req?["sourceDomain"] as? Int == 26)
            #expect(req?["destinationDomain"] as? Int == 6)
            #expect(req?["minFinalityThreshold"] as? Int == 1000)
            return Data(#"{"ok":{"burnTxHash":"0xdeadbeef","sourceDomain":26,"destinationDomain":6,"recipient":"0x000000000000000000000000000000000000beef","amount":"2000000"}}"#.utf8)
        }
        let burn = try await ArcClient.cctpBurn(
            source: .arc, destination: .base, recipient: "0x000000000000000000000000000000000000bEEF",
            amount: ArcUSDC(microUnits: 2_000_000), fastTransfer: true, key: dummyKey, exchange: cctpBurnExchange)
        #expect(burn.burnTxHash == "0xdeadbeef")

        let receipt = ArcTransferReceipt(txHash: "0xAAA", blockNumber: 42, from: "0x0000000000000000000000000000000000000001", to: "0x0000000000000000000000000000000000000002", amount: Amount(units: 1_000_000))
        var dedup = ArcTransferDeduplicator()
        let firstRecord = dedup.recordIfNew(receipt.deduplicationKey)
        let duplicateRecord = dedup.recordIfNew(.init(txHash: "0xaaa", from: "0x0000000000000000000000000000000000000001", to: "0x0000000000000000000000000000000000000002", microUnits: 1_000_000))
        #expect(firstRecord)
        #expect(!duplicateRecord)
    }

    @Test func macHardwareProfileRightSizesM5M5MaxM5UltraAndRanksInkling2Small() {
        let m5Base = MacHardwareProfile(brandString: "Apple M5", memoryBytes: 32 * (1 << 30))
        #expect(m5Base.generation == 5)
        #expect(m5Base.tier == .base)
        #expect(m5Base.isM5OrNewer)
        #expect(!m5Base.canRunInkling2Small)
        #expect(m5Base.bestFittingInkling2SmallQuant == nil)
        #expect(m5Base.localModelGuidance.recommendedBuiltInID == "inkling-mini-jangh2")
        #expect(!m5Base.localModelGuidance.prefersInkling2Small)
        let m5Max128 = MacHardwareProfile(brandString: "Apple M5 Max", memoryBytes: 128 * (1 << 30))
        #expect(m5Max128.generation == 5)
        #expect(m5Max128.tier == .max)
        #expect(m5Max128.isM5OrM5Max)
        #expect(!m5Max128.canRunInkling2Small)
        #expect(m5Max128.localModelGuidance.detail.contains("594B"))
        let m5Ultra256 = MacHardwareProfile(brandString: "Apple M5 Ultra", memoryBytes: 256 * (1 << 30))
        #expect(m5Ultra256.generation == 5)
        #expect(m5Ultra256.tier == .ultra)
        #expect(!m5Ultra256.isM5OrM5Max)
        #expect(m5Ultra256.canRunInkling2Small)
        #expect(m5Ultra256.bestFittingInkling2SmallQuant?.id == "hygaard-oq2e")
        #expect(m5Ultra256.localModelGuidance.prefersInkling2Small)
        #expect(m5Ultra256.localModelGuidance.recommendedBuiltInID == "inkling-mini-jangh2")
        let m5Ultra384 = MacHardwareProfile(brandString: "Apple M5 Ultra", memoryBytes: 384 * (1 << 30))
        #expect(m5Ultra384.bestFittingInkling2SmallQuant?.id == "hygaard-oqe-307")
        let m5Ultra512 = MacHardwareProfile(brandString: "Apple M5 Ultra", memoryBytes: 512 * (1 << 30))
        #expect(m5Ultra512.bestFittingInkling2SmallQuant?.id == "mlx-oq4e")
        #expect(!m5Max128.localModelGuidance.detail.contains("`"))
        for quant in MacHardwareProfile.verifiedInkling2SmallQuants {
            #expect(!quant.engine.contains("`"))
            #expect(!quant.highlight.contains("`"))
        }
        let m3Ultra192 = MacHardwareProfile(brandString: "Apple M3 Ultra", memoryBytes: 192 * (1 << 30))
        #expect(m3Ultra192.canRunInkling2Small)
        #expect(m3Ultra192.bestFittingInkling2SmallQuant?.id == "peasantsmith-iq2-xxs-mix")
        let smallScore = LocalModelRanking.score(identifier: "Hygaard/Inkling-2-Small-oQ2e", isMLX: true)
        let miniScore = LocalModelRanking.score(identifier: "OsaurusAI/Inkling-2-Mini-JANGH2", isMLX: true)
        #expect(smallScore.combined > miniScore.combined)
    }

    @Test func arcGatewayEstimateStatusAndBridgeJournalPersistence() async throws {
        let estimateExchange: Exchange = { build, _ in
            let req = try JSONSerialization.jsonObject(with: try build()) as? [String: Any]
            #expect(req?["op"] as? String == "circle_gateway_estimate")
            #expect(req?["sourceDomain"] as? Int == 26)
            #expect(req?["destinationDomain"] as? Int == 6)
            #expect(req?["enableForwarder"] as? Bool == true)
            return Data(#"{"ok":{"baseFeeUSDC":"0.0035","forwardingFeeUSDC":"0.052723","totalFeeUSDC":"0.056223","totalFeeMicros":"56223","maxBlockHeight":"34985400"}}"#.utf8)
        }
        let quote = try await ArcClient.gatewayEstimate(
            source: .arc, destination: .base,
            depositor: "0x0000000000000000000000000000000000000001", recipient: "0x0000000000000000000000000000000000000002",
            amount: ArcUSDC(microUnits: 1_000_000), enableForwarder: true, exchange: estimateExchange)
        #expect(quote.totalFeeMicros.units == 56_223)
        #expect(quote.forwardingFeeUSDC == "0.052723")
        #expect(quote.maxBlockHeight == "34985400")
        #expect(quote.recommendedMaxFee.microUnits == 250_000)

        do {
            _ = try await ArcClient.gatewayStatus(transferId: "../info", exchange: estimateExchange)
            Issue.record("Expected invalid transferId to throw")
        } catch { #expect(error.code == .failed) }

        let statusExchange: Exchange = { build, _ in
            let req = try JSONSerialization.jsonObject(with: try build()) as? [String: Any]
            #expect(req?["op"] as? String == "circle_gateway_status")
            #expect(req?["transferId"] as? String == "123e4567-e89b-12d3-a456-426614174000")
            return Data(#"{"ok":{"transferId":"123e4567-e89b-12d3-a456-426614174000","status":"COMPLETE","mintTxHash":"0xabcdef1234567890","hasAttestation":true}}"#.utf8)
        }
        let gwStatus = try await ArcClient.gatewayStatus(transferId: "123e4567-e89b-12d3-a456-426614174000", exchange: statusExchange)
        #expect(gwStatus.status == "COMPLETE")
        #expect(gwStatus.hasAttestation)
        #expect(gwStatus.mintTxHash == "0xabcdef1234567890")

        let dir = Self.tempDir("cloak-v04-journal")
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appending(path: "arc-bridge-journal.json")
        let journal = ArcBridgeJournal(file: file)
        let manyTransfers = (0..<30).map { ArcBridgeJournal.GatewayTransferRecord(transferId: "tx-\($0)", recipient: "0x0000000000000000000000000000000000000002", amountMicroUnits: 1_000_000, status: "PENDING") }
        let burn = ArcBridgeJournal.PendingCCTPBurn(burnTxHash: "0x" + String(repeating: "ab", count: 32), recipient: "0x0000000000000000000000000000000000000002", amountMicroUnits: 2_500_000)
        journal.save(.init(pendingCCTPBurns: [burn], recentGatewayTransfers: manyTransfers))
        let reloaded = journal.load()
        #expect(reloaded.pendingCCTPBurns.count == 1)
        #expect(reloaded.pendingCCTPBurns.first?.burnTxHash == burn.burnTxHash)
        #expect(reloaded.pendingCCTPBurns.first?.amount == ArcUSDC(microUnits: 2_500_000))
        #expect(reloaded.recentGatewayTransfers.count == 10)
        let attrs = try FileManager.default.attributesOfItem(atPath: file.path)
        #expect((attrs[.posixPermissions] as? NSNumber)?.intValue == 0o600)
    }

    @Test func walletRecoveryVaultRoundTripTamperRejectionAndPermissions() throws {
        let addr1 = try #require(WalletRecoveryVault.deriveEVMAddress(privateKey: Data(repeating: 0x11, count: 32)))
        let addr2 = try #require(WalletRecoveryVault.deriveEVMAddress(privateKey: Data(repeating: 0x22, count: 32)))
        let addr3 = try #require(WalletRecoveryVault.deriveEVMAddress(privateKey: Data(repeating: 0x33, count: 32)))
        let entries: [WalletRecoveryVault.Entry] = [
            .init(kind: .venice, address: addr1, privateKeyHex: "0x" + String(repeating: "11", count: 32)),
            .init(kind: .tempo, address: addr2, privateKeyHex: "0x" + String(repeating: "22", count: 32)),
            .init(kind: .arc, address: addr3, privateKeyHex: "0x" + String(repeating: "33", count: 32)),
        ]
        let pass = "correct-horse-battery-staple-2026"
        #expect(throws: WalletRecoveryVault.VaultError.emptyEntries) { _ = try WalletRecoveryVault.seal(entries: [], passphrase: pass, rounds: 100_000) }
        #expect(throws: WalletRecoveryVault.VaultError.passphraseTooShort(minimum: 12)) { _ = try WalletRecoveryVault.seal(entries: entries, passphrase: "short", rounds: 100_000) }
        #expect(throws: WalletRecoveryVault.VaultError.self) { _ = try WalletRecoveryVault.seal(entries: [.init(kind: .arc, address: "bad", privateKeyHex: "0x" + String(repeating: "aa", count: 32))], passphrase: pass, rounds: 100_000) }
        #expect(throws: WalletRecoveryVault.VaultError.self) { _ = try WalletRecoveryVault.seal(entries: [.init(kind: .arc, address: addr1, privateKeyHex: "0x1234")], passphrase: pass, rounds: 100_000) }

        #expect(WalletRecoveryVault.defaultRounds == 600_000)
        let sealed = try WalletRecoveryVault.seal(entries: entries, passphrase: pass, rounds: 100_000)
        let rawString = String(decoding: sealed, as: UTF8.self)
        #expect(!rawString.contains(String(repeating: "11", count: 32)))
        #expect(!rawString.contains(addr1))
        let opened = try WalletRecoveryVault.open(data: sealed, passphrase: pass)
        #expect(opened.entries == entries)
        #expect(opened.entries[0].keyData == Data(repeating: 0x11, count: 32))
        #expect(throws: WalletRecoveryVault.VaultError.authenticationFailed) { _ = try WalletRecoveryVault.open(data: sealed, passphrase: "wrong-passphrase-that-is-long-enough") }
        let tamperedRounds = Data(rawString.replacingOccurrences(of: "100000", with: "100001").utf8)
        #expect(throws: WalletRecoveryVault.VaultError.authenticationFailed) { _ = try WalletRecoveryVault.open(data: tamperedRounds, passphrase: pass) }

        let dir = Self.tempDir("cloak-v04-vault")
        defer { try? FileManager.default.removeItem(at: dir) }
        let outURL = dir.appending(path: "backup.cloakvault")
        try WalletRecoveryVault.write(sealed, to: outURL)
        let attrs = try FileManager.default.attributesOfItem(atPath: outURL.path)
        #expect((attrs[.posixPermissions] as? NSNumber)?.intValue == 0o600)
        let fromDisk = try WalletRecoveryVault.open(data: Data(contentsOf: outURL), passphrase: pass)
        #expect(fromDisk.entries == entries)
    }

    @Test func diagnosticReportRedactsCloakPassesAndIncludesCapabilitiesSummary() async {
        let pass = "cloak-" + String(repeating: "a1", count: 32)
        let sample = "2026-12-07 17:15:12.827 Connected App auth=\(pass) user=/Users/alice/.gemini/brain/d6c111e9-fab1-4bd2-8094-703f23f0508b/scratch/Cloak Dev.app/Contents/MacOS/Sparkle addr=0x1111111111111111111111111111111111111111 email=alice@example.com v6=2001:db8::42"
        let scrubbed = DiagnosticReport.redact(sample)
        #expect(scrubbed.contains("2026-12-07 17:15:12.827"))
        #expect(!scrubbed.contains(pass))
        #expect(scrubbed.contains("<redacted-cloak-pass>"))
        #expect(!scrubbed.contains("/Users/alice") && !scrubbed.contains(".gemini") && !scrubbed.contains("d6c111e9"))
        #expect(scrubbed.contains("/Users/<redacted>/*/Cloak Dev.app/Contents/MacOS/Sparkle"))
        #expect(!scrubbed.contains("0x1111111111111111111111111111111111111111"))
        #expect(!scrubbed.contains("alice@example.com"))
        #expect(!scrubbed.contains("2001:db8::42") && scrubbed.contains("<redacted-ipv6>"))
        let generated = await DiagnosticReport.generate(
            release: "0.9.0", build: "dev", phaseTitle: "Running", reason: nil, rewriterModel: "Inkling-2-Mini",
            rewriterResting: false, lastCheckSummary: "Passed", statusDetail: "Ready with token \(pass)",
            capabilitiesSummary: "Chip: Apple M5 Max · 128 GB\nPrivacy Shield: neuralPII=true", minutes: 1)
        #expect(generated.text.contains("[Hardware & Posture (redacted)]"))
        #expect(generated.text.contains("Chip: Apple M5 Max · 128 GB"))
        #expect(!generated.text.contains(pass))
    }

    @Test func corruptSpendLedgerQuarantinesFileBlocksSpendAndRecoversExplicitly() async throws {
        let dir = Self.tempDir("cloak-corrupt-ledger")
        defer { try? FileManager.default.removeItem(at: dir) }
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let ledgerFile = dir.appending(path: "spend-receipts.json")
        let corruptPayload = Data("{ truncated corrupt spend history !!!".utf8)
        try corruptPayload.write(to: ledgerFile)

        let ledger = SpendLedger(file: ledgerFile)
        let snap = await ledger.snapshot()
        let corruption = try #require(snap.corruption)
        let backupURL = try #require(corruption.quarantinedFile)
        #expect(FileManager.default.fileExists(atPath: backupURL.path))
        #expect(try Data(contentsOf: backupURL) == corruptPayload)
        let backupAttrs = try FileManager.default.attributesOfItem(atPath: backupURL.path)
        #expect((backupAttrs[.posixPermissions] as? NSNumber)?.intValue == 0o600)
        #expect(try Data(contentsOf: ledgerFile) == corruptPayload)
        #expect(snap.remainingTodayMicroUSD(limit: 5_000_000) == 0)

        let policy = SpendPolicy(enabled: true, dailyLimitMicroUSD: 5_000_000, perCallLimitMicroUSD: 500_000, allowedNetworks: [.ethereum, .tempo, .base, .arc])
        let quote = Self.spendQuote(key: "req-corrupt-1", service: "Connected App · Test", provider: "zkapi", network: .ethereum, chainID: 1, asset: "ETH", max: 10_000, leaves: "Rewritten prompt")
        let decision = await ledger.authorize(quote, policy: policy)
        guard case .rejected(.ledgerCorrupted(let quarantinedPath, _)) = decision else { Issue.record("Expected .rejected(.ledgerCorrupted), got \(decision)"); return }
        #expect(quarantinedPath == backupURL.lastPathComponent)

        await ledger.clearHistory()
        #expect(try Data(contentsOf: ledgerFile) == corruptPayload)
        #expect((await ledger.snapshot()).corruption != nil)

        let standIn = PayTests.StandIn(answers: ["GET /v1/models": Self.modelsPayload, "R": #"{"id":"chatcmpl-never","choices":[{"index":0,"message":{"role":"assistant","content":"should not run"}}]}"#])
        let door = Self.makeDoor(in: dir, queue: PayQueue(line: standIn.line), spendLedger: ledger, spendPolicy: { policy })
        await door.open()
        await Self.until { door.state != .closed }
        try #require(door.state == .open)
        let pass = try #require(await door.add("BudgetTest"))
        let body = #"{"model":"qwen/qwen3-coder","messages":[{"role":"user","content":"Hello"}]}"#
        let resp = String(decoding: try await Self.tcp(port: door.port, send: Self.httpPost("/v1/chat/completions", header: "Authorization: Bearer \(pass)", body: body)), as: UTF8.self)
        #expect(resp.hasPrefix("HTTP/1.1 503"))
        #expect(resp.contains("spend_ledger_corrupted"))
        #expect(standIn.frames.compactMap(\.request).isEmpty)
        #expect(door.spendSnapshot.corruption != nil)

        let recoveredBackup = await door.recoverCorruptSpendLedger(carryForwardMicroUSD: 4_995_000)
        #expect(recoveredBackup == backupURL)
        #expect(FileManager.default.fileExists(atPath: backupURL.path))
        #expect(door.spendSnapshot.corruption == nil)
        #expect(door.spendSnapshot.spentTodayMicroUSD == 4_995_000)

        let overCap = await ledger.authorize(quote, policy: policy)
        guard case .rejected(.exceedsDailyLimit) = overCap else { Issue.record("Expected exceedsDailyLimit against carry-forward spend floor, got \(overCap)"); return }
        let smallQuote = Self.spendQuote(key: "req-after-recover", service: "Connected App · Test", provider: "zkapi", network: .ethereum, chainID: 1, asset: "ETH", max: 4_000, leaves: "Rewritten prompt")
        let approved = await ledger.authorize(smallQuote, policy: policy)
        guard case .approved = approved else { Issue.record("Expected .approved after explicit recovery, got \(approved)"); return }
        await door.close()
    }

    @Test func supervisorAllowStartFalseEnforcesLocalOnlyAcrossCommandsAndControlChannel() async throws {
        let dir = Self.tempDir("cloak-local-only-sup")
        defer { try? FileManager.default.removeItem(at: dir) }
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let qwen = Manifest.Model(name: "qwen", label: "Qwen", memory: 6 << 30, files: [])
        let manifest = Manifest(release: "0.4.0", build: "test", cloakMemory: 10 << 30, model: qwen.name, answerModels: [qwen], pins: [])
        let supervisor = try Supervisor(manifest: manifest, layout: Layout(bundle: dir.appending(path: "bundle"), support: dir.appending(path: "support")), cover: { true }, restAfter: { nil })
        supervisor.allowStart = { false }
        let initialPhase = supervisor.phase
        #expect(initialPhase == .paused)
        #expect(supervisor.send(.start) == .localOnly)
        #expect(supervisor.send(.resume) == .localOnly)
        #expect(supervisor.send(.restart) == .localOnly)
        #expect(supervisor.phase == initialPhase)
        let cliReply = await supervisor.handle(CloakControl.Request(.start))
        #expect(cliReply.refusal == .localOnly)
        #expect(cliReply.refusal?.title.contains("Local only") == true)
        #expect(supervisor.phase == initialPhase)
    }

    // MARK: - Helpers

    private static func tempDir(_ prefix: String) -> URL {
        URL(filePath: "/tmp").appending(path: "\(prefix)-\(UUID().uuidString.prefix(8))")
    }

    private static func spendQuote(
        key: String = UUID().uuidString, service: String = "Agent Call", provider: String = "boundless",
        network: PaymentNetwork.ID = .arc, chainID: UInt64 = 5042, asset: String = "USDC",
        max: UInt64 = 100_000, leaves: String = "Rewritten prompt only"
    ) -> SpendQuote {
        SpendQuote(idempotencyKey: key, service: service, provider: provider, network: network, expectedChainID: chainID, asset: asset, maxMicroUSD: max, leavesThisMac: leaves)
    }

    private static func httpPost(_ path: String, header: String, body: String) -> Data {
        Data(["POST \(path) HTTP/1.1", "Host: 127.0.0.1", header, "Content-Type: application/json", "Content-Length: \(body.utf8.count)", "", body].joined(separator: "\r\n").utf8)
    }

    private static func makeDoor(
        in folder: URL, queue: PayQueue,
        reword: @escaping @Sendable ([String]) async throws(RewriteStop) -> [String] = { texts throws(RewriteStop) in texts },
        exchange: @escaping Exchange = { _, _ in throw POSIXError(.EIO) },
        wallet: @escaping @Sendable () async throws -> String? = { nil },
        key: @escaping Remote.Key = { Data() },
        sealing: (@Sendable () async throws -> SymmetricKey?)? = nil,
        macPayment: @escaping @Sendable () -> Payment = { .zkapi },
        preferredModel: @escaping @Sendable (Payment) -> String? = { _ in nil },
        spendLedger: SpendLedger = SpendLedger(),
        spendPolicy: @escaping @Sendable () -> SpendPolicy = { .disabled },
        requestMaxMicroUSD: @escaping @Sendable (Payment) -> UInt64 = { _ in 50_000 }
    ) -> Door {
        let defaultKey = SymmetricKey(size: .bits256)
        return Door(
            file: folder.appending(path: "apps"), wallet: folder.appending(path: "wallet"),
            parts: Door.Parts(
                reword: reword, queue: queue, exchange: exchange, wallet: wallet, key: key,
                sealing: sealing ?? { defaultKey }, macPayment: macPayment, preferredModel: preferredModel,
                forcedModel: { nil }, spendLedger: spendLedger, spendPolicy: spendPolicy, requestMaxMicroUSD: requestMaxMicroUSD),
            port: { 0 })
    }

    private static func until(_ condition: @MainActor () -> Bool) async {
        for _ in 0..<200 where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
    }

    @concurrent
    private static func tcp(port: UInt16, send payload: Data) async throws -> Data {
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        guard fd >= 0 else { throw POSIXError(.EIO) }
        defer { close(fd) }
        var addr = sockaddr_in(sin_len: UInt8(MemoryLayout<sockaddr_in>.size), sin_family: sa_family_t(AF_INET), sin_port: port.bigEndian, sin_addr: in_addr(s_addr: INADDR_LOOPBACK.bigEndian), sin_zero: (0, 0, 0, 0, 0, 0, 0, 0))
        let connected = withUnsafePointer(to: &addr) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) == 0 } }
        guard connected else { throw POSIXError(.ECONNREFUSED) }
        payload.withUnsafeBytes { raw in
            var offset = 0
            while offset < raw.count {
                let written = Darwin.write(fd, raw.baseAddress! + offset, raw.count - offset)
                if written <= 0 { break }
                offset += written
            }
        }
        var response = Data(), buffer = [UInt8](repeating: 0, count: 4096)
        while true {
            let n = Darwin.read(fd, &buffer, buffer.count)
            if n > 0 { response.append(buffer, count: n) } else { break }
        }
        return response
    }

    @concurrent
    private static func runProcess(executable: String, arguments: [String], environment: [String: String]) async throws -> (status: Int32, stdout: String, stderr: String) {
        let process = Process(), outPipe = Pipe(), errPipe = Pipe()
        process.executableURL = URL(filePath: executable)
        process.arguments = arguments
        process.environment = environment
        process.standardOutput = outPipe
        process.standardError = errPipe
        try process.run()
        process.waitUntilExit()
        return (process.terminationStatus, String(decoding: outPipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self), String(decoding: errPipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self))
    }
}
