@testable import CloakChat
@testable import CloakDoor
import CloakSupervisor
import CryptoKit
import Foundation
import Synchronization
import Testing

@Suite("Venice DIEM Credits & Accounting")
struct VeniceDiemAccountingTests {
    // MARK: - Helpers

    private static let modelList = #"""
        {"data":[
        {"id":"llama-3.3-70b","type":"text","model_spec":{"name":"Llama 3.3 70B","privacy":"private","offline":false,"availableContextTokens":131072,"capabilities":{"supportsTeeAttestation":false,"supportsE2EE":false},"pricing":{"input":{"usd":0.7,"diem":0.7},"output":{"usd":2.8,"diem":2.8}}}}
        ],"object":"list","type":"text"}
        """#

    private static func makeTransport(
        responder: @escaping @Sendable (VeniceRequest) -> (Int, [String: String], String)
    ) -> VeniceTransport {
        { request throws(VeniceUnreachable) in
            let (status, headers, body) = responder(request)
            return VeniceResponse(
                status: status,
                headers: headers,
                body: AsyncThrowingStream { continuation in
                    continuation.yield(Data(body.utf8))
                    continuation.finish()
                })
        }
    }

    private static func askStream(_ streamBody: String) async throws -> VeniceAnswer {
        let transport = makeTransport { request in
            if request.url.path == "/api/v1/models" {
                return (200, [:], Self.modelList)
            }
            return (200, [:], streamBody)
        }
        let turn = Turn(original: "hello", reworded: "hello")
        let chat = VeniceChat(model: "llama-3.3-70b", tier: .private, pays: .key)
        return try await Venice(auth: .key("sk-test-diem"), transport: transport)
            .ask(chat, turn: turn.id, in: Conversation(turns: [turn]), partial: { _ in })
    }

    private static func httpPost(port: UInt16, path: String, auth: String, body: String) async throws -> (status: Int, body: String) {
        var req = URLRequest(url: URL(string: "http://127.0.0.1:\(port)\(path)")!)
        req.httpMethod = "POST"
        req.setValue(auth, forHTTPHeaderField: "Authorization")
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        req.httpBody = Data(body.utf8)
        let (data, response) = try await URLSession.shared.data(for: req)
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        return (status, String(decoding: data, as: UTF8.self))
    }

    // MARK: - 1. Streamed Chat Cost Parsing

    @Test("Streamed chat preserves DIEM-only cost when usd is 0")
    func streamedChatPreservesDiemOnlyCost() async throws {
        let sse = [
            #"{"id":"c1","model":"llama-3.3-70b","choices":[{"index":0,"delta":{"role":"assistant","content":"hi"},"finish_reason":"stop"}]}"#,
            #"{"id":"c1","model":"llama-3.3-70b","choices":[],"usage":{"prompt_tokens":100,"completion_tokens":50},"cost":{"usd":0,"diem":0.25}}"#,
            "[DONE]",
        ].map { "data: \($0)\n\n" }.joined()

        let answer = try await Self.askStream(sse)
        #expect(answer.text == "hi")
        #expect(answer.promptTokens == 100)
        #expect(answer.answerTokens == 50)

        let cost = try #require(answer.usageCost)
        #expect(cost.diem == Decimal(string: "0.25"))
        #expect(cost.usd == 0)
        #expect(cost.computeValueUSD == Decimal(string: "0.25"))
        #expect(cost.diemMicroUnits == 250_000)
        #expect(cost.usdMicroUnits == nil)
        #expect(cost.totalComputeMicroUSD == 250_000)
        #expect(answer.cost == Decimal(string: "0.25"))
    }

    @Test("Streamed chat preserves split DIEM and USD cost components")
    func streamedChatPreservesSplitDiemAndUSDCost() async throws {
        let sse = [
            #"{"id":"c2","model":"llama-3.3-70b","choices":[{"index":0,"delta":{"content":"ok"},"finish_reason":"stop"}]}"#,
            #"{"id":"c2","model":"llama-3.3-70b","choices":[],"usage":{"prompt_tokens":200,"completion_tokens":80},"cost":{"usd":0.10,"diem":0.15}}"#,
            "[DONE]",
        ].map { "data: \($0)\n\n" }.joined()

        let answer = try await Self.askStream(sse)
        let cost = try #require(answer.usageCost)
        #expect(cost.diem == Decimal(string: "0.15"))
        #expect(cost.usd == Decimal(string: "0.10"))
        #expect(cost.diemMicroUnits == 150_000)
        #expect(cost.usdMicroUnits == 100_000)
        #expect(cost.totalComputeMicroUSD == 250_000)
        #expect(cost.formattedSummary.contains("DIEM"))
        #expect(cost.formattedSummary.contains("$0.10"))
    }

    @Test("Streamed chat with omitted cost keeps usageCost nil instead of fabricating zero")
    func streamedChatOmittedCostRemainsNil() async throws {
        let sse = [
            #"{"id":"c3","model":"llama-3.3-70b","choices":[{"index":0,"delta":{"content":"earned"},"finish_reason":"stop"}]}"#,
            #"{"id":"c3","model":"llama-3.3-70b","choices":[],"usage":{"prompt_tokens":42,"completion_tokens":18}}"#,
            "[DONE]",
        ].map { "data: \($0)\n\n" }.joined()

        let answer = try await Self.askStream(sse)
        #expect(answer.text == "earned")
        #expect(answer.promptTokens == 42)
        #expect(answer.answerTokens == 18)
        #expect(answer.usageCost == nil)
        #expect(answer.cost == nil)
    }

    // MARK: - 2. Native Chat Usage Normalization & Persistence

    @Test("Native Chat usage receipt separates DIEM credits, estimates, and unresolved states")
    func nativeChatUsageReceiptNormalization() throws {
        // Reported DIEM-only cost
        let diemCost = VeniceCost(usd: 0, diem: Decimal(string: "0.25")!)
        let diemReceipt = CloudUsageReceipt.forVeniceCompletion(
            pays: .key,
            usageCost: diemCost,
            promptTokens: 100,
            answerTokens: 50,
            inputPerMillionUSD: Decimal(string: "0.7"),
            outputPerMillionUSD: Decimal(string: "2.8"))
        #expect(diemReceipt.fundingKind == .accountCredit)
        #expect(diemReceipt.costSource == .reported)
        #expect(diemReceipt.status == .settled)
        #expect(diemReceipt.diemCreditsMicroUSD == 250_000)
        #expect(diemReceipt.usdCreditsMicroUSD == nil)
        #expect(diemReceipt.computeValueMicroUSD == 250_000)
        #expect(diemReceipt.shortBadgeText == "0.25 DIEM")
        #expect(diemReceipt.spendingSummaryMethod == "Venice account — DIEM / credits")
        #expect(!diemReceipt.note.contains("USDC"))

        // Omitted cost with token counts + rates -> explicit estimate
        let estimatedReceipt = CloudUsageReceipt.forVeniceCompletion(
            pays: .key,
            usageCost: nil,
            promptTokens: 1_000,
            answerTokens: 500,
            inputPerMillionUSD: Decimal(string: "1.0"),
            outputPerMillionUSD: Decimal(string: "2.0"))
        #expect(estimatedReceipt.fundingKind == .accountCredit)
        #expect(estimatedReceipt.costSource == .estimated)
        #expect(estimatedReceipt.status == .estimated)
        #expect(estimatedReceipt.diemCreditsMicroUSD == nil)
        #expect(estimatedReceipt.usdCreditsMicroUSD == nil)
        #expect(estimatedReceipt.computeValueMicroUSD == 2_000)
        #expect(estimatedReceipt.shortBadgeText.contains("est."))

        // Omitted cost and missing pricing -> unresolved unknown (never $0.00)
        let unknownReceipt = CloudUsageReceipt.forVeniceCompletion(
            pays: .key,
            usageCost: nil,
            promptTokens: nil,
            answerTokens: nil)
        #expect(unknownReceipt.costSource == .unknown)
        #expect(unknownReceipt.status == .unresolved)
        #expect(unknownReceipt.computeValueMicroUSD == nil)
        #expect(unknownReceipt.shortBadgeText == "Cost unknown")

        // Interrupted request after dispatch -> unresolved
        let interrupted = CloudUsageReceipt.unresolvedVenice(pays: .key, reason: "Unreachable")
        #expect(interrupted.fundingKind == .accountCredit)
        #expect(interrupted.costSource == .unknown)
        #expect(interrupted.status == .unresolved)
        #expect(interrupted.computeValueMicroUSD == nil)

        // Turn persistence round-trip & backwards compatibility with legacy Turn JSON
        let turn = Turn(original: "hello", reworded: nil, answer: "world", cloudUsage: diemReceipt)
        let encoded = try JSONEncoder().encode(turn)
        let decoded = try JSONDecoder().decode(Turn.self, from: encoded)
        #expect(decoded.cloudUsage == diemReceipt)

        let legacyTurnJSON = #"{"id":"11111111-1111-1111-1111-111111111111","original":"legacy","answer":"ok"}"#
        let legacyTurn = try JSONDecoder().decode(Turn.self, from: Data(legacyTurnJSON.utf8))
        #expect(legacyTurn.cloudUsage == nil)
    }

    // MARK: - 3. Rich GET /api_keys/rate_limits Parsing

    @Test("Venice.account() decodes DIEM, USD, bundled credits, next epoch, key expiry, and rate limits")
    func rateLimitsRichAccountDecoding() async throws {
        let fixedNow = Date(timeIntervalSince1970: 1_800_000_000) // 2027-01-15T08:00:00Z
        let body = #"""
            {
              "data": {
                "accessPermitted": true,
                "balances": {
                  "DIEM": 3.72,
                  "USD": 0,
                  "BUNDLED_CREDITS": 1.25
                },
                "nextEpochBegins": "2027-01-15T13:15:00.000Z",
                "keyExpiration": "2027-02-15T00:00:00Z",
                "rateLimits": [
                  {
                    "apiModelId": "llama-3.3-70b",
                    "rateLimits": [
                      {"amount": 60, "type": "RPM"},
                      {"amount": 100000, "type": "TPM"}
                    ]
                  }
                ]
              }
            }
            """#

        let venice = Venice(
            auth: .key("sk-test-rate-limits"),
            transport: Self.makeTransport { _ in (200, [:], body) },
            now: { fixedNow },
            random: { Array(repeating: 0, count: $0) })
        let account = try await venice.account()

        #expect(account.diem == Decimal(string: "3.72"))
        #expect(account.usd == 0)
        #expect(account.bundledCredits == Decimal(string: "1.25"))
        #expect(account.canSpend == true)
        #expect(account.checkedAt == fixedNow)
        #expect(!account.isExpired(at: fixedNow))
        #expect(account.isUsable(at: fixedNow))
        #expect(account.hasPositiveCredit)
        #expect(!account.allReportedBalancesZero)
        #expect(account.nextRefreshText(now: fixedNow) == "In 5 hours 15 min")
        #expect(account.rateLimits.count == 1)
        #expect(account.rateLimits.first?.model == "llama-3.3-70b")
        #expect(account.rateLimits.first?.requestsPerMinute == 60)
        #expect(account.rateLimits.first?.tokensPerMinute == 100_000)
    }

    @Test("VeniceAccount handles expired keys, access denied, zero balances, and missing fields honestly")
    func veniceAccountEdgeStates() async throws {
        let fixedNow = Date(timeIntervalSince1970: 1_800_000_000)

        // Expired key even with positive DIEM and accessPermitted=true -> NOT usable
        let expiredBody = #"""
            {"data":{"accessPermitted":true,"balances":{"DIEM":5.0,"USD":10.0},"keyExpiration":"2026-12-01T00:00:00Z"}}
            """#
        let expiredAcct = try await Venice(
            auth: .key("sk-expired"),
            transport: Self.makeTransport { _ in (200, [:], expiredBody) },
            now: { fixedNow },
            random: { Array(repeating: 0, count: $0) }
        ).account()
        #expect(expiredAcct.isExpired(at: fixedNow))
        #expect(!expiredAcct.isUsable(at: fixedNow))

        // Access denied even with positive DIEM -> NOT usable
        let deniedBody = #"{"data":{"accessPermitted":false,"balances":{"DIEM":2.5,"USD":0}}}"#
        let deniedAcct = try await Venice(
            auth: .key("sk-denied"),
            transport: Self.makeTransport { _ in (200, [:], deniedBody) },
            now: { fixedNow },
            random: { Array(repeating: 0, count: $0) }
        ).account()
        #expect(!deniedAcct.canSpend)
        #expect(!deniedAcct.isUsable(at: fixedNow))

        // Explicit zero balances vs missing fields
        let zeroBody = #"{"data":{"accessPermitted":true,"balances":{"DIEM":0,"USD":0}}}"#
        let zeroAcct = try await Venice(
            auth: .key("sk-zero"),
            transport: Self.makeTransport { _ in (200, [:], zeroBody) },
            now: { fixedNow },
            random: { Array(repeating: 0, count: $0) }
        ).account()
        #expect(zeroAcct.diem == 0)
        #expect(zeroAcct.usd == 0)
        #expect(zeroAcct.allReportedBalancesZero)
        #expect(!zeroAcct.hasPositiveCredit)

        let sparseBody = #"{"data":{"accessPermitted":true}}"#
        let sparseAcct = try await Venice(
            auth: .key("sk-sparse"),
            transport: Self.makeTransport { _ in (200, [:], sparseBody) },
            now: { fixedNow },
            random: { Array(repeating: 0, count: $0) }
        ).account()
        #expect(sparseAcct.diem == nil)
        #expect(sparseAcct.usd == nil)
        #expect(!sparseAcct.allReportedBalancesZero)
    }

    // MARK: - 4. Connected Apps (Door + SpendLedger) Funding Distinction & Budget Enforcement

    @Test("Connected Apps Venice API key settles DIEM account credits without Base USDC and honors spend caps")
    @MainActor
    func connectedAppsVeniceKeyUsesAccountCreditsAndEnforcesCaps() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "cloak-venice-diem-door-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }

        let key = SymmetricKey(size: .bits256)
        let ledger = SpendLedger(file: folder.appending(path: "spend-receipts.json"))
        let responseIndex = Mutex(0)
        let responses: [String] = [
            // 1. Reported DIEM-only cost (0.25 DIEM, $0 USD)
            #"""
            {
              "id": "chatcmpl-diem-1",
              "object": "chat.completion",
              "created": 1800000000,
              "model": "llama-3.3-70b",
              "choices": [{"index": 0, "message": {"role": "assistant", "content": "DIEM answer"}, "finish_reason": "stop"}],
              "usage": {"prompt_tokens": 500, "completion_tokens": 200, "total_tokens": 700},
              "cost": {"usd": 0, "diem": 0.25}
            }
            """#,
            // 2. Omitted cost with usage tokens -> estimated from tokens
            #"""
            {
              "id": "chatcmpl-est-2",
              "object": "chat.completion",
              "created": 1800000010,
              "model": "llama-3.3-70b",
              "choices": [{"index": 0, "message": {"role": "assistant", "content": "Estimated answer"}, "finish_reason": "stop"}],
              "usage": {"prompt_tokens": 1000, "completion_tokens": 500, "total_tokens": 1500}
            }
            """#,
            // 3. Omitted cost AND omitted usage -> ambiguous/unknown
            #"""
            {
              "id": "chatcmpl-unk-3",
              "object": "chat.completion",
              "created": 1800000020,
              "model": "llama-3.3-70b",
              "choices": [{"index": 0, "message": {"role": "assistant", "content": "Unknown cost answer"}, "finish_reason": "stop"}]
            }
            """#,
        ]

        // Note: allowedNetworks intentionally EXCLUDES .base to prove Venice account-credit
        // requests are NOT treated as Base USDC wallet transfers, while daily cap still applies.
        let policyBox = Mutex(SpendPolicy(
            enabled: true,
            dailyLimitMicroUSD: 1_000_000,
            monthlyLimitMicroUSD: 5_000_000,
            perCallLimitMicroUSD: 1_000_000,
            allowedNetworks: [.tempo],
            allowedProviders: ["venice"]
        ))

        let queue = PayQueue { _, _ in throw POSIXError(.EIO) }
        let door = Door(
            file: folder.appending(path: "apps"),
            wallet: folder.appending(path: "wallet"),
            parts: Door.Parts(
                reword: { texts throws(RewriteStop) in texts },
                queue: queue,
                exchange: { _, _ in throw POSIXError(.EIO) },
                wallet: { nil },
                key: { Data() },
                sealing: { key },
                macRoute: { .venice },
                veniceModels: { Data(Self.modelList.utf8) },
                veniceComplete: { _, _ in
                    let idx = responseIndex.withLock { i -> Int in
                        let current = i
                        i += 1
                        return current
                    }
                    return Data(responses[min(idx, responses.count - 1)].utf8)
                },
                venicePays: { .key },
                spendLedger: ledger,
                spendPolicy: { policyBox.withLock { $0 } },
                privacyPolicy: { PrivacyShieldPolicy(blockSecrets: true, maskEntities: false) }),
            port: { 0 })

        await door.open()
        try #require(door.state == .open)
        defer { Task { await door.close() } }

        let pass = try #require(await door.add("Test App"))

        // Request 1: Reported DIEM-only cost
        let r1 = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            auth: "Bearer \(pass)",
            body: #"{"model":"llama-3.3-70b","messages":[{"role":"user","content":"Hello"}]}"#)
        #expect(r1.status == 200)
        #expect(r1.body.contains("DIEM answer"))

        let snap1 = await ledger.snapshot()
        let receipt1 = try #require(snap1.recentReceipts.first)
        #expect(receipt1.effectiveFundingKind == .accountCredit)
        #expect(receipt1.network == nil)
        #expect(receipt1.chainID == nil)
        #expect(receipt1.asset == "Venice credits")
        #expect(receipt1.railLabel == "Venice account · Venice credits")
        #expect(!receipt1.railLabel.contains("Base"))
        #expect(!receipt1.railLabel.contains("USDC"))
        #expect(receipt1.status == .settled)
        #expect(receipt1.costSource == .reported)
        #expect(receipt1.diemCreditsMicroUSD == 250_000)
        #expect(receipt1.usdCreditsMicroUSD == nil)
        #expect(receipt1.actualChargeMicroUSD == 250_000)
        #expect(receipt1.usageDetailSummary?.contains("0.25 DIEM") == true)
        #expect(door.requests.first?.sentReceipt?.usage?.diemCreditsMicroUSD == 250_000)
        #expect(door.requests.first?.sentReceipt?.usage?.fundingKind == .accountCredit)

        // Request 2: Omitted cost with usage tokens -> estimated
        let r2 = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            auth: "Bearer \(pass)",
            body: #"{"model":"llama-3.3-70b","messages":[{"role":"user","content":"Second"}]}"#)
        #expect(r2.status == 200)
        let snap2 = await ledger.snapshot()
        let receipt2 = try #require(snap2.recentReceipts.first)
        #expect(receipt2.effectiveFundingKind == .accountCredit)
        #expect(receipt2.network == nil)
        #expect(receipt2.status == .settled)
        #expect(receipt2.costSource == .estimated)
        #expect(receipt2.diemCreditsMicroUSD == nil)
        #expect(door.requests.first?.sentReceipt?.usage?.status == .estimated)

        // Request 3: Omitted cost AND usage -> ambiguous / unknown (never fabricated $0.00)
        let r3 = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            auth: "Bearer \(pass)",
            body: #"{"model":"llama-3.3-70b","messages":[{"role":"user","content":"Third"}]}"#)
        #expect(r3.status == 200)
        let snap3 = await ledger.snapshot()
        let receipt3 = try #require(snap3.recentReceipts.first)
        #expect(receipt3.effectiveFundingKind == .accountCredit)
        #expect(receipt3.network == nil)
        #expect(receipt3.status == .ambiguous)
        #expect(receipt3.costSource == .unknown)
        #expect(door.requests.first?.sentReceipt?.usage?.status == .unresolved)

        // Request 4: Lower daily cap below already-committed compute spend -> MUST block conservatively
        policyBox.withLock { $0.dailyLimitMicroUSD = 200_000 }
        let r4 = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            auth: "Bearer \(pass)",
            body: #"{"model":"llama-3.3-70b","messages":[{"role":"user","content":"Over cap"}]}"#)
        #expect(r4.status == 402)
        #expect(r4.body.contains("budget_limit_exceeded"))
    }

    @Test("Connected Apps Venice API key interruption marks ambiguous without Base USDC; wallet route still enforces Base")
    @MainActor
    func connectedAppsVeniceInterruptionAndWalletRouteDistinction() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "cloak-venice-edge-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }

        let key = SymmetricKey(size: .bits256)
        let ledger = SpendLedger(file: folder.appending(path: "spend-receipts.json"))
        let paysBox = Mutex(VeniceChat.Pays.key)
        let policyBox = Mutex(SpendPolicy(
            enabled: true,
            dailyLimitMicroUSD: 5_000_000,
            monthlyLimitMicroUSD: 50_000_000,
            perCallLimitMicroUSD: 1_000_000,
            allowedNetworks: [.tempo], // excludes .base initially
            allowedProviders: ["venice"]
        ))
        let shouldFail = Mutex(true)

        let queue = PayQueue { _, _ in throw POSIXError(.EIO) }
        let door = Door(
            file: folder.appending(path: "apps"),
            wallet: folder.appending(path: "wallet"),
            parts: Door.Parts(
                reword: { texts throws(RewriteStop) in texts },
                queue: queue,
                exchange: { _, _ in throw POSIXError(.EIO) },
                wallet: { nil },
                key: { Data() },
                sealing: { key },
                macRoute: { .venice },
                veniceModels: { Data(Self.modelList.utf8) },
                veniceComplete: { _, _ in
                    if shouldFail.withLock({ $0 }) {
                        throw VeniceStop(.unreachable, sent: true, "stream dropped mid-flight")
                    }
                    return Data(#"""
                        {
                          "id": "chatcmpl-wallet-1",
                          "object": "chat.completion",
                          "created": 1800000030,
                          "model": "llama-3.3-70b",
                          "choices": [{"index": 0, "message": {"role": "assistant", "content": "Wallet answer"}, "finish_reason": "stop"}],
                          "usage": {"prompt_tokens": 100, "completion_tokens": 50},
                          "cost": {"usd": 0.02, "diem": 0}
                        }
                        """#.utf8)
                },
                venicePays: { paysBox.withLock { $0 } },
                spendLedger: ledger,
                spendPolicy: { policyBox.withLock { $0 } },
                privacyPolicy: { PrivacyShieldPolicy(blockSecrets: true, maskEntities: false) }),
            port: { 0 })

        await door.open()
        try #require(door.state == .open)
        defer { Task { await door.close() } }
        let pass = try #require(await door.add("Edge App"))

        // 1. Interrupted API-key request post-dispatch -> ambiguous, unknown cost, NO Base USDC
        let dropped = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            auth: "Bearer \(pass)",
            body: #"{"model":"llama-3.3-70b","messages":[{"role":"user","content":"Drop me"}]}"#)
        #expect(dropped.status >= 500)
        let snap1 = await ledger.snapshot()
        let ambiguousReceipt = try #require(snap1.recentReceipts.first)
        #expect(ambiguousReceipt.effectiveFundingKind == .accountCredit)
        #expect(ambiguousReceipt.network == nil)
        #expect(ambiguousReceipt.status == .ambiguous)
        #expect(ambiguousReceipt.costSource == .unknown)
        #expect(door.requests.first?.sentReceipt?.usage?.status == .unresolved)

        // 2. Switching to Venice x402 wallet while .base is disallowed MUST block before sending
        paysBox.withLock { $0 = .wallet }
        shouldFail.withLock { $0 = false }
        let blockedBase = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            auth: "Bearer \(pass)",
            body: #"{"model":"llama-3.3-70b","messages":[{"role":"user","content":"Wallet blocked"}]}"#)
        #expect(blockedBase.status == 402)

        // 3. Enabling .base allows Venice x402 wallet and records Base / USDC wallet payment receipt
        policyBox.withLock { $0.allowedNetworks = [.base] }
        let walletOK = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            auth: "Bearer \(pass)",
            body: #"{"model":"llama-3.3-70b","messages":[{"role":"user","content":"Wallet ok"}]}"#)
        #expect(walletOK.status == 200)
        let snap2 = await ledger.snapshot()
        let walletReceipt = try #require(snap2.recentReceipts.first)
        #expect(walletReceipt.effectiveFundingKind == .walletPayment)
        #expect(walletReceipt.network == .base)
        #expect(walletReceipt.chainID == 8453)
        #expect(walletReceipt.asset == "USDC")
        #expect(walletReceipt.railLabel == "Base · USDC")
        #expect(walletReceipt.status == .settled)
        #expect(walletReceipt.costSource == .reported)
        #expect(walletReceipt.usdCreditsMicroUSD == 20_000)
        #expect(walletReceipt.diemCreditsMicroUSD == nil)
    }

    @Test("Legacy spend-receipts.json migrates losslessly without breaking wallet receipts or caps")
    func legacySpendLedgerMigration() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "cloak-legacy-spend-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }

        let file = folder.appending(path: "spend-receipts.json")
        let now = Date()
        let dayFormatter = DateFormatter()
        dayFormatter.dateFormat = "yyyy-MM-dd"
        let todayKey = dayFormatter.string(from: now)
        let monthKey = String(todayKey.prefix(7))
        let ts = now.timeIntervalSinceReferenceDate

        // Pre-DIEM legacy format: required `network: "base"`, NO fundingKind/costSource/diemCreditsMicroUSD fields.
        let legacyJSON = #"""
            {
              "receipts": [
                {
                  "id": "22222222-2222-2222-2222-222222222222",
                  "idempotencyKey": "legacy-base-1",
                  "timestamp": \#(ts),
                  "service": "Venice · llama-3.3-70b",
                  "provider": "venice",
                  "network": "base",
                  "chainID": 8453,
                  "asset": "USDC",
                  "authorizedMaxMicroUSD": 50000,
                  "actualChargeMicroUSD": 12000,
                  "status": "settled",
                  "leavesThisMac": "1 message"
                }
              ],
              "dailyCommittedMicroUSD": { "\#(todayKey)": 12000 },
              "dailyCommittedByAppMicroUSD": {},
              "monthlyCommittedMicroUSD": { "\#(monthKey)": 12000 },
              "monthlyCommittedByAppMicroUSD": {}
            }
            """#
        try Data(legacyJSON.utf8).write(to: file)

        let ledger = SpendLedger(file: file)
        let snap = await ledger.snapshot(now: now)
        #expect(snap.corruption == nil)
        #expect(snap.spentTodayMicroUSD == 12_000)
        #expect(snap.spentThisMonthMicroUSD == 12_000)
        let legacy = try #require(snap.recentReceipts.first)
        #expect(legacy.network == .base)
        #expect(legacy.chainID == 8453)
        #expect(legacy.effectiveFundingKind == .walletPayment)
        #expect(legacy.railLabel == "Base · USDC")
        #expect(legacy.diemCreditsMicroUSD == nil)
    }

    // MARK: - 5. UnifiedBalanceSummary Separation & Honest Readiness

    @Test("UnifiedBalanceSummary separates DIEM daily credits from Base on-chain wallet and handles edge states")
    func unifiedBalanceSeparatesDiemAndReportsHonestReadiness() {
        // Zero-USD + positive-DIEM account key:
        // Base wallet total MUST remain $0.00, while Venice provider row shows usable DIEM capacity.
        let diemOnly = UnifiedBalanceSummary(inputs: .init(
            profile: .privateCloud,
            veniceCreditMicroUSD: 0,
            veniceWalletMicroUSD: 0,
            veniceKeySaved: true,
            veniceUsesKey: true,
            veniceAccountDIEMMicroUSD: 3_720_000,
            veniceAccountUSDMicroUSD: 0,
            veniceAccountAccessPermitted: true
        ))
        #expect(diemOnly.totalSpendableMicroUSD == 0)
        let baseChain = diemOnly.chains.first { $0.id == .base }
        #expect(baseChain?.amountText == "$0.00")
        let veniceRow = diemOnly.providers.first { $0.id == .venice }
        #expect(veniceRow?.statusText == "DIEM · $3.72")
        #expect(veniceRow?.isReady == true)

        // Saved key not checked yet -> NEVER claims Ready
        let unchecked = UnifiedBalanceSummary(inputs: .init(
            profile: .privateCloud,
            veniceKeySaved: true,
            veniceUsesKey: true
        ))
        let uncheckedRow = unchecked.providers.first { $0.id == .venice }
        #expect(uncheckedRow?.statusText == "Key saved")
        #expect(uncheckedRow?.isReady == false)

        // Expired key -> blocked even with positive DIEM
        let expired = UnifiedBalanceSummary(inputs: .init(
            profile: .privateCloud,
            veniceKeySaved: true,
            veniceUsesKey: true,
            veniceAccountDIEMMicroUSD: 5_000_000,
            veniceAccountAccessPermitted: true,
            veniceAccountExpired: true
        ))
        let expiredRow = expired.providers.first { $0.id == .venice }
        #expect(expiredRow?.statusText == "Key expired")
        #expect(expiredRow?.isReady == false)

        // Access denied -> blocked even with positive DIEM
        let denied = UnifiedBalanceSummary(inputs: .init(
            profile: .privateCloud,
            veniceKeySaved: true,
            veniceUsesKey: true,
            veniceAccountDIEMMicroUSD: 5_000_000,
            veniceAccountAccessPermitted: false
        ))
        let deniedRow = denied.providers.first { $0.id == .venice }
        #expect(deniedRow?.statusText == "Access denied")
        #expect(deniedRow?.isReady == false)

        // Account check failed -> honest failure, never invents $0.00
        let failed = UnifiedBalanceSummary(inputs: .init(
            profile: .privateCloud,
            veniceKeySaved: true,
            veniceUsesKey: true,
            veniceAccountCheckFailed: true
        ))
        let failedRow = failed.providers.first { $0.id == .venice }
        #expect(failedRow?.statusText == "Check failed")
        #expect(failedRow?.isReady == false)
    }
}
