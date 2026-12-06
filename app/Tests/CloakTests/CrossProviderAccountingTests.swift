@testable import CloakChat
@testable import CloakDoor
import CloakSupervisor
import CryptoKit
import Foundation
import Synchronization
import Testing

@Suite("Cross-Provider Accounting (Boundless, NEAR AI, zkAPI ETH)")
struct CrossProviderAccountingTests {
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

    // MARK: - 1. Boundless (Tempo USDC.e MPP)

    @Test("Boundless Remote.sendWithReceipt measures exact Tempo channel voucher delta and parses tokens")
    func boundlessVoucherDeltaAndTokenParsing() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "cloak-boundless-receipt-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }

        let deposits = DepositStore(folder: folder, key: SymmetricKey(size: .bits256))
        // Seed an open Tempo channel at 10_000 micro-USDC.e spent.
        try deposits.keep(Data(#"{"channelId":"0xabc","cumulativeAmount":"10000","deposit":"1000000"}"#.utf8))

        let exchange: Exchange = { _, keep in
            // Simulate sender updating Tempo channel voucher to 14_500 micro-USDC.e (+4_500 delta = $0.0045).
            try keep(Data(#"{"channelId":"0xabc","cumulativeAmount":"14500","deposit":"1000000"}"#.utf8))
            let completion = #"""
                {"id":"cmpl-1","choices":[{"index":0,"message":{"role":"assistant","content":"Tempo ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":120,"completion_tokens":45}}
                """#
            return try JSONSerialization.data(withJSONObject: ["ok": ["completion": completion]])
        }

        let turn = Turn(original: "hi", reworded: "hi")
        let answer = try await Remote.sendWithReceipt(
            turn.id,
            in: Conversation(turns: [turn]),
            model: "deepseek/deepseek-v4-flash-0731",
            identity: "id-1",
            key: { Data(repeating: 0x11, count: 32) },
            deposits: deposits,
            exchange: exchange)

        #expect(answer.text == "Tempo ok")
        #expect(answer.tokens == Tokens(input: 120, output: 45))
        #expect(answer.voucherDeltaMicroUSD == 4_500)

        let usage = CloudUsageReceipt.forBoundlessCompletion(
            voucherDeltaMicroUSD: answer.voucherDeltaMicroUSD,
            promptTokens: answer.tokens?.input,
            answerTokens: answer.tokens?.output)
        #expect(usage.fundingKind == .walletPayment)
        #expect(usage.costSource == .reported)
        #expect(usage.status == .settled)
        #expect(usage.computeValueMicroUSD == 4_500)
        #expect(usage.shortBadgeText == "$0.0045")
    }

    @Test("Connected Apps Boundless settles exact voucher delta, marks missing usage ambiguous, and releases pre-charge stops")
    @MainActor
    func connectedAppsBoundlessVoucherAndAmbiguity() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "cloak-door-boundless-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }

        let key = SymmetricKey(size: .bits256)
        let walletDir = folder.appending(path: "wallet")
        let deposits = DepositStore(folder: walletDir, key: key)
        try deposits.keep(Data(#"{"channelId":"0xchan1","cumulativeAmount":"20000","deposit":"1000000"}"#.utf8))

        let ledger = SpendLedger(file: folder.appending(path: "spend.json"))
        let step = Mutex(0)
        let modelsPayload = #"{"object":"list","data":[{"id":"deepseek/deepseek-v4-flash-0731","pricing":{"input":0.5,"output":1.5}}]}"#
        let exchange: Exchange = { build, keep in
            let reqData = try build()
            let req = (try? JSONSerialization.jsonObject(with: reqData) as? [String: Any]) ?? [:]
            if (req["op"] as? String) == "models" {
                return try JSONSerialization.data(withJSONObject: ["ok": ["models": modelsPayload]])
            }
            let current = step.withLock { v -> Int in
                let cur = v
                v += 1
                return cur
            }
            if current == 0 {
                // Step 0: Exact Tempo voucher increment (+3_200 micro-USD)
                try keep(Data(#"{"channelId":"0xchan1","cumulativeAmount":"23200","deposit":"1000000"}"#.utf8))
                let completion = #"{"id":"b1","choices":[{"index":0,"message":{"role":"assistant","content":"Voucher reply"},"finish_reason":"stop"}]}"#
                return try JSONSerialization.data(withJSONObject: ["ok": ["completion": completion]])
            } else if current == 1 {
                // Step 1: Neither voucher delta nor usage tokens -> MUST mark ambiguous/unknown (never false settled)
                let completion = #"{"id":"b2","choices":[{"index":0,"message":{"role":"assistant","content":"Unpriced reply"},"finish_reason":"stop"}]}"#
                return try JSONSerialization.data(withJSONObject: ["ok": ["completion": completion]])
            } else {
                // Step 2: Definite pre-charge noFunds stop -> MUST release reservation cleanly
                return try JSONSerialization.data(withJSONObject: ["stop": ["code": "no_funds", "detail": "empty tempo wallet"]])
            }
        }

        let door = Door(
            file: folder.appending(path: "apps"),
            wallet: walletDir,
            parts: Door.Parts(
                reword: { texts throws(RewriteStop) in texts },
                queue: PayQueue { _, _ in throw POSIXError(.EIO) },
                exchange: exchange,
                wallet: { "0x1111111111111111111111111111111111111111" },
                key: { Data(repeating: 0x22, count: 32) },
                sealing: { key },
                macRoute: { .tempo },
                spendLedger: ledger,
                spendPolicy: {
                    SpendPolicy(
                        enabled: true,
                        dailyLimitMicroUSD: 5_000_000,
                        perCallLimitMicroUSD: 500_000,
                        allowedNetworks: [.tempo])
                }),
            port: { 0 })

        await door.open()
        try #require(door.state == .open)
        defer { Task { await door.close() } }
        let pass = try #require(await door.add("Boundless App"))

        // 1. Reported voucher delta ($0.0032)
        let r1 = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            auth: "Bearer \(pass)",
            body: #"{"model":"deepseek/deepseek-v4-flash-0731","messages":[{"role":"user","content":"Hello"}]}"#)
        #expect(r1.status == 200)
        let receipt1 = try #require((await ledger.snapshot()).recentReceipts.first)
        #expect(receipt1.network == .tempo)
        #expect(receipt1.asset == "USDC.e")
        #expect(receipt1.status == .settled)
        #expect(receipt1.costSource == .reported)
        #expect(receipt1.actualChargeMicroUSD == 3_200)
        #expect(door.requests.first?.sentReceipt?.usage?.costSource == .reported)
        #expect(door.requests.first?.sentReceipt?.usage?.computeValueMicroUSD == 3_200)

        // 2. Omitted voucher delta + omitted usage -> ambiguous / unknown
        let r2 = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            auth: "Bearer \(pass)",
            body: #"{"model":"deepseek/deepseek-v4-flash-0731","messages":[{"role":"user","content":"Unpriced"}]}"#)
        #expect(r2.status == 200)
        let receipt2 = try #require((await ledger.snapshot()).recentReceipts.first)
        #expect(receipt2.status == .ambiguous)
        #expect(receipt2.costSource == .unknown)
        #expect(door.requests.first?.sentReceipt?.usage?.status == .unresolved)

        // 3. Definite pre-charge stop (`no_funds`) -> reservation released as `.failed` (not `.ambiguous`)
        let r3 = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            auth: "Bearer \(pass)",
            body: #"{"model":"deepseek/deepseek-v4-flash-0731","messages":[{"role":"user","content":"No funds"}]}"#)
        #expect(r3.status == 402)
        let receipt3 = try #require((await ledger.snapshot()).recentReceipts.first)
        #expect(receipt3.status == .failed)
    }

    // MARK: - 2. NEAR AI (API Key + Confidential TEE)

    @Test("Connected Apps NEAR AI enforces account-credit Spend Guardrails, estimates tokens, and releases rejected keys")
    @MainActor
    func connectedAppsNearSpendGuardrailsAndAccountCredits() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "cloak-door-near-guard-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }

        let key = SymmetricKey(size: .bits256)
        let ledger = SpendLedger(file: folder.appending(path: "spend.json"))
        let mode = Mutex(0)
        // Intentionally empty allowedNetworks: NEAR is `.accountCredit` (NOT an EVM transfer),
        // while daily cap still protects the user's NEAR API key account.
        let policyBox = Mutex(SpendPolicy(
            enabled: true,
            dailyLimitMicroUSD: 1_000_000,
            monthlyLimitMicroUSD: 5_000_000,
            perCallLimitMicroUSD: 500_000,
            allowedNetworks: [],
            allowedProviders: ["near"]
        ))

        let door = Door(
            file: folder.appending(path: "apps"),
            wallet: folder.appending(path: "wallet"),
            parts: Door.Parts(
                reword: { texts throws(RewriteStop) in texts },
                queue: PayQueue { _, _ in throw POSIXError(.EIO) },
                exchange: { _, _ in throw POSIXError(.EIO) },
                wallet: { nil },
                key: { Data() },
                sealing: { key },
                macRoute: { .near },
                nearModels: {
                    Data(#"""
                        {"object":"list","data":[{"id":"Qwen/Qwen3.8-27B","object":"model","owned_by":"near-ai","pricing":{"input":1.0,"output":2.0}}]}
                        """#.utf8)
                },
                nearComplete: { _ in
                    let cur = mode.withLock { m -> Int in
                        let v = m
                        m += 1
                        return v
                    }
                    if cur == 0 {
                        // 10_000 input ($0.01) + 20_000 output ($0.04) = $0.05 (50_000 micro-USD)
                        return Data(#"""
                            {"id":"near-1","choices":[{"index":0,"message":{"role":"assistant","content":"Enclave answer"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10000,"completion_tokens":20000}}
                            """#.utf8)
                    } else {
                        throw NearStop(kind: .key, code: 401, sent: false, text: "unauthorized")
                    }
                },
                spendLedger: ledger,
                spendPolicy: { policyBox.withLock { $0 } }),
            port: { 0 })

        await door.open()
        try #require(door.state == .open)
        defer { Task { await door.close() } }
        let pass = try #require(await door.add("NEAR Client"))

        // 1. Succeeds despite empty allowedNetworks and records `.accountCredit` estimate ($0.05)
        let r1 = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            auth: "Bearer \(pass)",
            body: #"{"model":"Qwen/Qwen3.8-27B","messages":[{"role":"user","content":"Audit"}]}"#)
        #expect(r1.status == 200)
        let snap1 = await ledger.snapshot()
        let receipt1 = try #require(snap1.recentReceipts.first)
        #expect(receipt1.effectiveFundingKind == .accountCredit)
        #expect(receipt1.network == nil)
        #expect(receipt1.provider == "near")
        #expect(receipt1.asset == "NEAR credits")
        #expect(receipt1.status == .settled)
        #expect(receipt1.costSource == .estimated)
        #expect(receipt1.actualChargeMicroUSD == 50_000)
        #expect(door.requests.first?.sentReceipt?.usage?.fundingKind == .accountCredit)
        #expect(door.requests.first?.sentReceipt?.usage?.computeValueMicroUSD == 50_000)

        // 2. Rejected API key (`NearStop(.key, sent: false)`) -> HTTP 401 and reservation released (not ambiguous!)
        let r2 = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            auth: "Bearer \(pass)",
            body: #"{"model":"Qwen/Qwen3.8-27B","messages":[{"role":"user","content":"Bad key"}]}"#)
        #expect(r2.status == 401)
        let receipt2 = try #require((await ledger.snapshot()).recentReceipts.first)
        #expect(receipt2.status == .failed)

        // 3. Lower daily cap below already-committed NEAR usage -> blocks with HTTP 402 before calling NEAR
        policyBox.withLock { $0.dailyLimitMicroUSD = 40_000 }
        let r3 = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            auth: "Bearer \(pass)",
            body: #"{"model":"Qwen/Qwen3.8-27B","messages":[{"role":"user","content":"Over cap"}]}"#)
        #expect(r3.status == 402)
        #expect(r3.body.contains("budget_limit_exceeded"))
    }

    // MARK: - 3. zkAPI (Anon Inference ETH)

    @Test("zkAPI Payer.sendWithReceipt parses tokens, formats expiry countdown, and Door marks missing usage ambiguous")
    @MainActor
    func zkAPIUsageReceiptsAndExpiryCountdown() async throws {
        // 1. Payer.sendWithReceipt returns parsed tokens & resolved model ID
        let standIn = PayTests.StandIn(answers: [
            "GET /v1/models": #"{"data":[{"id":"anthropic/claude-sonnet-5.5","oaRequestLimitMicroUsd":2000000}]}"#,
            "R": #"{"id":"zk-1","choices":[{"index":0,"message":{"role":"assistant","content":"Private reply"},"finish_reason":"stop"}],"usage":{"prompt_tokens":300,"completion_tokens":150}}"#,
        ])
        let fixedExpiry = Date(timeIntervalSince1970: 1_800_000_000 + 24 * 86_400 + 7200)
        let payer = Payer(
            queue: PayQueue(line: standIn.line),
            running: { true },
            expiry: fixedExpiry,
            keep: { _ in },
            chosen: { "anthropic/claude-sonnet-5.5" })

        let turn = Turn(original: "secret", reworded: "reworded")
        let answer = try await payer.sendWithReceipt(turn.id, in: Conversation(turns: [turn]), identity: "zk-id-1")
        #expect(answer.text == "Private reply")
        #expect(answer.tokens == Tokens(input: 300, output: 150))
        #expect(answer.model == "anthropic/claude-sonnet-5.5")
        #expect(payer.expiryCountdownText(now: Date(timeIntervalSince1970: 1_800_000_000)) == "24 days left")
        #expect(payer.expiryCountdownText(now: fixedExpiry.addingTimeInterval(60)) == "Expired")

        // 2. CloudUsageReceipt.forZkAPICompletion keeps ETH distinct from USD
        let ethReceipt = CloudUsageReceipt.forZkAPICompletion(
            ethDeltaGwei: 500_000, // 0.0005 ETH
            promptTokens: 300,
            answerTokens: 150,
            inputPerMillionUSD: Decimal(3),
            outputPerMillionUSD: Decimal(15))
        #expect(ethReceipt.ethSpentGwei == 500_000)
        #expect(ethReceipt.shortBadgeText == "0.0005 ETH")
        #expect(ethReceipt.status == .settled)

        // 3. Connected Apps zkAPI omitting `usage` MUST mark ambiguous/unknown instead of falsely claiming "$2.00 settled"
        let folder = FileManager.default.temporaryDirectory.appending(path: "cloak-door-zk-unk-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }

        let ledger = SpendLedger(file: folder.appending(path: "spend.json"))
        let zkStandIn = PayTests.StandIn(answers: [
            "GET /v1/models": #"{"data":[{"id":"anthropic/claude-sonnet-5.5","oaRequestLimitMicroUsd":2000000}]}"#,
            "R": #"{"id":"zk-no-usage","choices":[{"index":0,"message":{"role":"assistant","content":"No usage field"},"finish_reason":"stop"}]}"#,
        ])
        let door = Door(
            file: folder.appending(path: "apps"),
            wallet: folder.appending(path: "wallet"),
            parts: Door.Parts(
                reword: { texts throws(RewriteStop) in texts },
                queue: PayQueue(line: zkStandIn.line),
                exchange: { _, _ in throw POSIXError(.EIO) },
                wallet: { nil },
                key: { Data() },
                sealing: { SymmetricKey(size: .bits256) },
                macRoute: { .zkapi },
                spendLedger: ledger,
                spendPolicy: {
                    SpendPolicy(
                        enabled: true,
                        dailyLimitMicroUSD: 10_000_000,
                        perCallLimitMicroUSD: 5_000_000,
                        allowedNetworks: [.ethereum])
                }),
            port: { 0 })

        await door.open()
        try #require(door.state == .open)
        defer { Task { await door.close() } }
        let pass = try #require(await door.add("zkAPI App"))

        let resp = try await Self.httpPost(
            port: door.port,
            path: "/v1/chat/completions",
            auth: "Bearer \(pass)",
            body: #"{"model":"anthropic/claude-sonnet-5.5","messages":[{"role":"user","content":"Hello"}]}"#)
        #expect(resp.status == 200)
        let zkReceipt = try #require((await ledger.snapshot()).recentReceipts.first)
        #expect(zkReceipt.network == .ethereum)
        #expect(zkReceipt.asset == "ETH")
        #expect(zkReceipt.status == .ambiguous)
        #expect(zkReceipt.costSource == .unknown)
        #expect(door.requests.first?.sentReceipt?.usage?.status == .unresolved)
    }

    // MARK: - 4. UnifiedBalanceSummary Cross-Provider Honest Readiness

    @Test("UnifiedBalanceSummary reports honest check-failed, key-rejected, expired, closed, and deposit-needed states")
    func unifiedBalanceCrossProviderHonestReadiness() {
        // Boundless read failed -> Check failed (never Not funded), NEAR rejected -> Key rejected,
        // zkAPI funding ETH only (no active deposit) -> deposit needed (not ready!)
        let s1 = UnifiedBalanceSummary(inputs: .init(
            profile: .privateCloud,
            boundlessReadFailed: true,
            nearKeySaved: true,
            nearKeyRejected: true,
            zkAPIPrivateGwei: 0,
            zkAPIFundingWei: 5_000_000_000_000_000 // 0.005 ETH in wallet, not deposited
        ))
        let boundless1 = s1.providers.first { $0.id == .boundless }
        #expect(boundless1?.statusText == "Check failed")
        #expect(boundless1?.isReady == false)

        let near1 = s1.providers.first { $0.id == .near }
        #expect(near1?.statusText == "Key rejected")
        #expect(near1?.isReady == false)
        #expect(!s1.nearReady)

        let zk1 = s1.providers.first { $0.id == .zkapi }
        #expect(zk1?.statusText == "0.0050 ETH · deposit needed")
        #expect(zk1?.isReady == false)

        // Expired zkAPI deposit -> NOT ready even with private balance
        let expiredZk = UnifiedBalanceSummary(inputs: .init(
            profile: .anonCloud,
            zkAPIPrivateGwei: 8_000_000,
            zkAPIDepositExpired: true
        ))
        #expect(expiredZk.providers.first?.statusText == "Deposit expired")
        #expect(expiredZk.providers.first?.isReady == false)

        // Closed zkAPI deposit -> NOT ready
        let closedZk = UnifiedBalanceSummary(inputs: .init(
            profile: .anonCloud,
            zkAPIPrivateGwei: 0,
            zkAPIDepositClosed: true
        ))
        #expect(closedZk.providers.first?.statusText == "Deposit closed")
        #expect(closedZk.providers.first?.isReady == false)
    }
}
