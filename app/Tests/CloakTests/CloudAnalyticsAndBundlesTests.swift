@testable import CloakChat
@testable import CloakDoor
import CloakSupervisor
import CryptoKit
import Foundation
import Testing

@Suite("Cloud Cost Estimates, Multi-Rail Analytics & Tamper-Evident Usage Bundles")
struct CloudAnalyticsAndBundlesTests {
    // MARK: - 1. Pre-send CloudCostEstimate & Fingerprint Stability

    @Test("CloudCostEstimate computes deterministic prompt tokens, reply range, and keeps PreparedCloudRequest fingerprint stable")
    func preSendCostEstimateAndFingerprintStability() {
        let messages = [
            CloudWireMessage(index: 0, role: "user", content: String(repeating: "a", count: 400)), // ~100 + 4 = 104
            CloudWireMessage(index: 1, role: "assistant", content: String(repeating: "b", count: 800)), // ~200 + 4 = 204
            CloudWireMessage(index: 2, role: "user", content: String(repeating: "c", count: 400)), // ~100 + 4 = 104
        ]
        // Total approx input tokens = 412
        let estimate = CloudCostEstimate.estimate(
            wireMessages: messages,
            inputPerMillionUSD: Decimal(1), // $1.00 / 1M in
            outputPerMillionUSD: Decimal(4), // $4.00 / 1M out
            protocolMaxHoldMicroUSD: 2_000_000, // $2.00 zkAPI cap
            fundingKind: .accountCredit,
            availableCapacityNote: "3.72 DIEM available · refreshes in 5 hours",
            isCapacityWarning: false)

        #expect(estimate.estimatedInputTokens == 412)
        // Input: 412 * $1 / 1M = 412 micro-USD
        // Low (+250 out @ $4/1M = 1,000 micro-USD) = 1,412 micro-USD
        // High (+1,000 out @ $4/1M = 4,000 micro-USD) = 4,412 micro-USD
        #expect(estimate.estimatedInputMicroUSD == 412)
        #expect(estimate.estimatedReplyLowMicroUSD == 1_412)
        #expect(estimate.estimatedReplyHighMicroUSD == 4_412)
        #expect(estimate.formattedRate?.contains("per 1M") == true)
        #expect(estimate.formattedEstimatedRange?.contains("250–1,000 reply tokens") == true)
        #expect(estimate.formattedProtocolMaxHold == "Up to $2.00 temporary hold")

        // Fingerprint MUST remain identical if only live capacity/estimate changes,
        // so background balance refreshes never invalidate an open review sheet.
        let convID = UUID()
        let turnID = UUID()
        let reqA = PreparedCloudRequest(
            conversationID: convID,
            turnID: turnID,
            providerName: "Venice",
            modelName: "Qwen 3 235B",
            destination: "Venice · Qwen 3 235B",
            transport: "Tor · Venice AI",
            outgoingText: messages.last!.content,
            wireMessages: messages,
            replacements: [],
            replacementCount: 0,
            includedContext: CloudIncludedContext(priorTurnCount: 1),
            spending: CloudSpendingSummary(method: "Venice account — DIEM / credits", detail: "Uses DIEM."),
            costEstimate: estimate,
            rewrittenLocally: false,
            restoresInReply: false)

        let updatedEstimate = CloudCostEstimate.estimate(
            wireMessages: messages,
            inputPerMillionUSD: Decimal(1),
            outputPerMillionUSD: Decimal(4),
            fundingKind: .accountCredit,
            availableCapacityNote: "2.50 DIEM available",
            isCapacityWarning: false)

        let reqB = PreparedCloudRequest(
            conversationID: convID,
            turnID: turnID,
            providerName: "Venice",
            modelName: "Qwen 3 235B",
            destination: "Venice · Qwen 3 235B",
            transport: "Tor · Venice AI",
            outgoingText: messages.last!.content,
            wireMessages: messages,
            replacements: [],
            replacementCount: 0,
            includedContext: CloudIncludedContext(priorTurnCount: 1),
            spending: CloudSpendingSummary(method: "Venice account — DIEM / credits", detail: "Uses DIEM."),
            costEstimate: updatedEstimate,
            rewrittenLocally: false,
            restoresInReply: false)

        #expect(reqA.fingerprint == reqB.fingerprint)
    }

    // MARK: - 2. Multi-Rail CloudSpendAnalytics Separation & Filtering

    @Test("CloudSpendAnalytics strictly separates DIEM, account credits, wallet stablecoins, zkAPI ETH, and unresolved turns")
    func multiRailAnalyticsSeparationAndFilters() {
        let now = Date(timeIntervalSince1970: 1_780_000_000)
        let twoHoursAgo = now.addingTimeInterval(-7_200)
        let tenDaysAgo = now.addingTimeInterval(-10 * 86_400)

        // 1. Native Chat — Venice DIEM + USD credits (today)
        var veniceChat = Conversation(created: twoHoursAgo)
        veniceChat.token = true
        veniceChat.tokenProvider = "venice"
        veniceChat.venice = VeniceChat(model: "qwen3-235b", tier: .private, pays: .key)
        veniceChat.turns = [
            Turn(
                original: "CANARY_PROMPT_SECRET_ALPHA",
                reworded: "CANARY_REWORDED_ALPHA",
                answer: "CANARY_ANSWER_ALPHA",
                cloudUsage: CloudUsageReceipt(
                    fundingKind: .accountCredit,
                    costSource: .reported,
                    status: .settled,
                    computeValueMicroUSD: 350_000, // 0.25 DIEM + $0.10 USD credit
                    diemCreditsMicroUSD: 250_000,
                    usdCreditsMicroUSD: 100_000,
                    railLabel: "Venice account — DIEM / credits",
                    note: "0.25 DIEM + $0.10 credit"),
                answeredAt: twoHoursAgo),
            Turn(
                original: "Interrupted prompt",
                reworded: nil,
                answer: "Partial",
                cloudUsage: CloudUsageReceipt.unresolvedVenice(pays: .key, reason: "stream cut"),
                answeredAt: twoHoursAgo.addingTimeInterval(60)),
        ]
        veniceChat.turns[0].tokens = Tokens(input: 500, output: 200)

        // 2. Native Chat — NEAR AI estimated account credit (today)
        var nearChat = Conversation(created: twoHoursAgo)
        nearChat.near = true
        nearChat.turns = [
            Turn(
                original: "NEAR question",
                reworded: nil,
                answer: "NEAR answer",
                cloudUsage: CloudUsageReceipt(
                    fundingKind: .accountCredit,
                    costSource: .estimated,
                    status: .estimated,
                    computeValueMicroUSD: 30_000, // $0.03 estimated
                    railLabel: "NEAR AI account (API key)",
                    note: "Estimated $0.03"),
                answeredAt: twoHoursAgo),
        ]
        nearChat.turns[0].tokens = Tokens(input: 1_000, output: 500)

        // 3. Native Chat — zkAPI ETH deposit deduction (10 days ago — outside 7d, inside 30d)
        var zkChat = Conversation(created: tenDaysAgo)
        zkChat.turns = [
            Turn(
                original: "Anon question",
                reworded: "Rewritten",
                answer: "Anon answer",
                cloudUsage: CloudUsageReceipt.forZkAPICompletion(
                    ethDeltaGwei: 500_000, // 0.0005 ETH
                    promptTokens: 2_000,
                    answerTokens: 1_000,
                    inputPerMillionUSD: Decimal(3),
                    outputPerMillionUSD: Decimal(14)), // $0.006 + $0.014 = $0.020 (20_000 micro-USD)
                answeredAt: tenDaysAgo),
        ]

        // 4. Native Chat — Local Llama (MUST be completely excluded)
        var localChat = Conversation(created: twoHoursAgo)
        localChat.llama = true
        localChat.turns = [
            Turn(original: "LOCAL_SECRET_NEVER_EXPORT", reworded: nil, answer: "Local reply", answeredAt: twoHoursAgo)
        ]

        // 5. Connected Apps — Boundless Tempo USDC.e ($0.012) + Venice Base x402 ($0.05) + released pre-auth
        let receipts: [SpendReceipt] = [
            SpendReceipt(
                id: UUID(),
                idempotencyKey: "k-boundless",
                appID: nil,
                timestamp: twoHoursAgo,
                service: "Claude Code",
                provider: "boundless",
                recipient: nil,
                network: .tempo,
                chainID: 4217,
                asset: "USDC.e",
                authorizedMaxMicroUSD: 500_000,
                actualChargeMicroUSD: 12_000,
                networkFeeMicroUSD: nil,
                txHash: nil,
                status: .settled,
                leavesThisMac: "Boundless request",
                fundingKind: .walletPayment,
                costSource: .reported),
            SpendReceipt(
                id: UUID(),
                idempotencyKey: "k-venice-x402",
                appID: nil,
                timestamp: twoHoursAgo,
                service: "Cursor",
                provider: "venice",
                recipient: nil,
                network: .base,
                chainID: 8453,
                asset: "USDC",
                authorizedMaxMicroUSD: 500_000,
                actualChargeMicroUSD: 50_000,
                networkFeeMicroUSD: nil,
                txHash: nil,
                status: .settled,
                leavesThisMac: "Venice x402 request",
                fundingKind: .walletPayment,
                costSource: .reported),
            SpendReceipt(
                id: UUID(),
                idempotencyKey: "k-released",
                appID: nil,
                timestamp: twoHoursAgo,
                service: "Cancelled App",
                provider: "boundless",
                recipient: nil,
                network: .tempo,
                chainID: 4217,
                asset: "USDC.e",
                authorizedMaxMicroUSD: 500_000,
                actualChargeMicroUSD: nil,
                networkFeeMicroUSD: nil,
                txHash: nil,
                status: .released,
                leavesThisMac: "Cancelled before send",
                fundingKind: .walletPayment,
                costSource: .unknown),
        ]

        let summary30d = CloudSpendAnalytics.summarize(
            conversations: [veniceChat, nearChat, zkChat, localChat],
            spendReceipts: receipts,
            timeframe: .thirtyDays,
            provider: .all,
            now: now)

        // 4 chat cloud turns + 2 settled connected-app receipts (released excluded from totalRequests)
        #expect(summary30d.totalRequests == 6)
        #expect(summary30d.chatRequestCount == 4)
        #expect(summary30d.connectedAppRequestCount == 2)
        // Released receipt stays visible in `events` audit trail for transparency
        #expect(summary30d.events.count == 7)

        // Strict non-overlapping funding buckets:
        #expect(summary30d.diemCreditsMicroUSD == 250_000)
        // Account credits = $0.10 Venice USD credit + $0.03 NEAR AI (DIEM is NOT double-counted)
        #expect(summary30d.accountCreditsUSDMicroUSD == 130_000)
        // Wallet stablecoins = $0.012 Boundless Tempo + $0.050 Venice Base x402 (zkAPI ETH NOT conflated)
        #expect(summary30d.walletStablecoinMicroUSD == 62_000)
        // zkAPI ETH strictly in gwei
        #expect(summary30d.ethSpentGwei == 500_000)
        // Unresolved count = 1 (interrupted Venice turn)
        #expect(summary30d.unresolvedCount == 1)
        // Normalized total compute = 350k + 30k + 20k + 12k + 50k = 462_000 micro-USD
        #expect(summary30d.totalComputeMicroUSD == 462_000)
        #expect(summary30d.totalInputTokens == 1_500)
        #expect(summary30d.totalOutputTokens == 700)

        // 7-day filter drops the 10-day-old zkAPI turn
        let summary7d = CloudSpendAnalytics.summarize(
            conversations: [veniceChat, nearChat, zkChat, localChat],
            spendReceipts: receipts,
            timeframe: .sevenDays,
            provider: .all,
            now: now)
        #expect(summary7d.ethSpentGwei == 0)
        #expect(summary7d.totalRequests == 5)

        // Provider filter isolates Venice cleanly
        let veniceOnly = CloudSpendAnalytics.summarize(
            conversations: [veniceChat, nearChat, zkChat, localChat],
            spendReceipts: receipts,
            timeframe: .thirtyDays,
            provider: .venice,
            now: now)
        #expect(veniceOnly.diemCreditsMicroUSD == 250_000)
        #expect(veniceOnly.accountCreditsUSDMicroUSD == 100_000)
        #expect(veniceOnly.walletStablecoinMicroUSD == 50_000)
        #expect(veniceOnly.providerBreakdowns.count == 1)
        #expect(veniceOnly.providerBreakdowns.first?.id == "venice")
    }

    // MARK: - 3. Privacy-Safe 0600 CSV & JSON Exports + Formula Hardening

    @Test("CloudSpendAnalytics CSV & JSON exports preserve 0600 permissions, harden CSV formulas, and never leak prompts or titles")
    func privacySafeOwnerOnlyExports() throws {
        let now = Date(timeIntervalSince1970: 1_780_000_000)
        var chat = Conversation(created: now)
        chat.token = true
        chat.venice = VeniceChat(model: "qwen3-235b", tier: .private, pays: .key)
        chat.turns = [
            Turn(
                original: "TOP_SECRET_CANARY_TITLE_AND_PROMPT_999",
                reworded: "REDACTED_CANARY_888",
                answer: "SENSITIVE_REPLY_CANARY_777",
                cloudUsage: CloudUsageReceipt(
                    fundingKind: .accountCredit,
                    costSource: .reported,
                    status: .settled,
                    computeValueMicroUSD: 250_000,
                    diemCreditsMicroUSD: 250_000,
                    railLabel: "Venice account — DIEM / credits",
                    note: "0.25 DIEM from your Venice account."),
                answeredAt: now)
        ]

        let maliciousReceipt = SpendReceipt(
            id: UUID(),
            idempotencyKey: "formula-test",
            appID: nil,
            timestamp: now,
            service: "=HYPERLINK(\"https://evil.example\",\"click\")",
            provider: "boundless",
            recipient: nil,
            network: .tempo,
            chainID: 4217,
            asset: "USDC.e",
            authorizedMaxMicroUSD: 100_000,
            actualChargeMicroUSD: 5_000,
            networkFeeMicroUSD: nil,
            txHash: nil,
            status: .settled,
            leavesThisMac: "Tempo spend",
            fundingKind: .walletPayment,
            costSource: .reported)

        let summary = CloudSpendAnalytics.summarize(
            conversations: [chat],
            spendReceipts: [maliciousReceipt],
            timeframe: .allTime,
            now: now)

        let dir = FileManager.default.temporaryDirectory.appending(path: "cloak-export-test-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let csvURL = dir.appending(path: "activity.csv")
        let jsonURL = dir.appending(path: "activity.json")
        try CloudSpendAnalytics.saveCSVOwnerOnly(summary: summary, to: csvURL)
        try CloudSpendAnalytics.saveJSONOwnerOnly(summary: summary, to: jsonURL)

        // Verify strict 0o600 permissions on both exported files
        let csvPerms = (try FileManager.default.attributesOfItem(atPath: csvURL.path)[.posixPermissions] as? NSNumber)?.intValue
        let jsonPerms = (try FileManager.default.attributesOfItem(atPath: jsonURL.path)[.posixPermissions] as? NSNumber)?.intValue
        #expect(csvPerms == 0o600)
        #expect(jsonPerms == 0o600)

        let csvText = try String(contentsOf: csvURL, encoding: .utf8)
        let jsonText = try String(contentsOf: jsonURL, encoding: .utf8)

        // ZERO prompt, title, reworded, or answer canary leakage
        for canary in ["TOP_SECRET_CANARY_TITLE_AND_PROMPT_999", "REDACTED_CANARY_888", "SENSITIVE_REPLY_CANARY_777"] {
            #expect(!csvText.contains(canary))
            #expect(!jsonText.contains(canary))
        }

        // Formula injection cell neutralized with leading apostrophe inside CSV quotes
        #expect(csvText.contains("\"'=HYPERLINK("))
        #expect(csvText.contains("0.250000"))

        // JSON report decodes cleanly with accurate totals
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        let decoded = try decoder.decode(CloudSpendAnalytics.ExportReport.self, from: Data(jsonText.utf8))
        #expect(decoded.schemaVersion == 1)
        #expect(decoded.totals.diemCreditsMicroUSD == 250_000)
        #expect(decoded.totals.walletStablecoinMicroUSD == 5_000)
        #expect(decoded.events.count == 2)
    }

    // MARK: - 4. Tamper-Evident CloudReceiptBundle Usage & Legacy Compatibility

    @Test("CloudReceiptBundle preserves structured usage in SHA-256 digest, detects usage tampering, and decodes legacy v1 bundles")
    func receiptBundleStructuredUsageAndLegacyCompat() throws {
        let now = Date(timeIntervalSince1970: 1_780_000_000)
        let preparedVenice = PreparedCloudRequest(
            conversationID: UUID(),
            turnID: UUID(),
            providerName: "Venice",
            modelName: "Qwen 3 235B",
            destination: "Venice · Qwen 3 235B",
            transport: "Tor · Venice AI",
            outgoingText: "Redacted [PERSON_1]",
            wireMessages: [CloudWireMessage(index: 0, role: "user", content: "Redacted [PERSON_1]")],
            replacements: [CloudRequestReplacement(alias: "[PERSON_1]", original: "Alice Secret", kind: "PERSON")],
            replacementCount: 1,
            includedContext: CloudIncludedContext(priorTurnCount: 0),
            spending: CloudSpendingSummary(method: "Venice account — DIEM / credits", detail: "0.40 DIEM"),
            rewrittenLocally: false,
            restoresInReply: true)
        let receiptVenice = SentCloudReceipt(
            from: preparedVenice,
            sentAt: now,
            usage: CloudUsageReceipt(
                fundingKind: .accountCredit,
                costSource: .reported,
                status: .settled,
                computeValueMicroUSD: 400_000,
                diemCreditsMicroUSD: 400_000,
                railLabel: "Venice account — DIEM / credits",
                note: "0.40 DIEM"))

        let preparedZk = PreparedCloudRequest(
            conversationID: UUID(),
            turnID: UUID(),
            providerName: "Anon Inference",
            modelName: "claude-sonnet-5.5",
            destination: "Anon Inference · claude-sonnet-5.5",
            transport: "Tor · fresh circuit · unlinkable zkAPI",
            outgoingText: "Redacted prompt",
            wireMessages: [CloudWireMessage(index: 0, role: "user", content: "Redacted prompt")],
            replacements: [],
            replacementCount: 0,
            includedContext: CloudIncludedContext(priorTurnCount: 0),
            spending: CloudSpendingSummary(method: "Ethereum ETH deposit (zkAPI)", detail: "Unresolved"),
            rewrittenLocally: true,
            restoresInReply: false)
        let receiptZk = SentCloudReceipt(
            from: preparedZk,
            sentAt: now.addingTimeInterval(-60),
            usage: CloudUsageReceipt.unresolvedZkAPI(reason: "timeout"))

        let bundle = CloudReceiptBundleExporter.makeBundle(
            receipts: [receiptVenice, receiptZk],
            build: CloudReceiptBundle.BuildPosture(release: "0.6.13", securityProfile: "Private Cloud"),
            exportedAt: now)

        #expect(bundle.hasValidIntegrityDigest)
        #expect(bundle.totalReportedDiemMicroUSD == 400_000)
        #expect(bundle.totalComputeValueMicroUSD == 400_000)
        #expect(bundle.unresolvedUsageCount == 1)
        #expect(bundle.accountCreditEntryCount == 1)
        #expect(bundle.walletPaymentEntryCount == 1)
        #expect(bundle.usageSummaryLine?.contains("0.40 DIEM") == true)
        #expect(bundle.usageSummaryLine?.contains("1 unresolved") == true)

        // Encode, verify intact, and confirm raw original PII is NEVER exported
        let encoded = try CloudReceiptBundleExporter.encodeJSON(bundle)
        let jsonString = String(decoding: encoded, as: UTF8.self)
        #expect(!jsonString.contains("Alice Secret"))
        let verified = try CloudReceiptBundleExporter.decodeAndVerify(data: encoded)
        #expect(verified.isValid)
        #expect(verified.bundle.entries.first?.usage?.diemCreditsMicroUSD == 400_000)

        // Tampering with structured usage MUST break bundleSHA256
        let tampered = jsonString.replacingOccurrences(of: "400000", with: "100000")
        let tamperedCheck = try CloudReceiptBundleExporter.decodeAndVerify(data: Data(tampered.utf8))
        #expect(!tamperedCheck.digestMatches)
        #expect(!tamperedCheck.isValid)

        // Legacy v1 bundle (without `usage` key on entries) decodes cleanly and preserves digest
        let legacyReceipt = SentCloudReceipt(from: preparedVenice, sentAt: now, usage: nil)
        let legacyBundle = CloudReceiptBundleExporter.makeBundle(
            receipts: [legacyReceipt],
            build: CloudReceiptBundle.BuildPosture(release: "0.6.11", securityProfile: "Private Cloud"),
            exportedAt: now)
        let legacyBytes = try CloudReceiptBundleExporter.encodeJSON(legacyBundle)
        let legacyText = String(decoding: legacyBytes, as: UTF8.self)
        #expect(!legacyText.contains("\"usage\""))
        let legacyVerified = try CloudReceiptBundleExporter.decodeAndVerify(data: legacyBytes)
        #expect(legacyVerified.isValid)
        #expect(legacyVerified.bundle.entries.first?.usage == nil)
        #expect(legacyVerified.bundle.usageSummaryLine == nil)
    }

    // MARK: - 5. ConversationUsageSummary & Turn.answeredAt Compatibility

    @Test("Conversation.cloudUsageSummary aggregates mixed DIEM/estimated/unresolved turns and decodes legacy turns")
    func conversationUsageSummaryAndLegacyTurnDecode() throws {
        var conv = Conversation()
        #expect(conv.cloudUsageSummary == nil)

        var t1 = Turn(
            original: "q1",
            reworded: nil,
            answer: "a1",
            cloudUsage: CloudUsageReceipt(
                fundingKind: .accountCredit,
                costSource: .reported,
                status: .settled,
                computeValueMicroUSD: 250_000,
                diemCreditsMicroUSD: 250_000,
                note: "0.25 DIEM"),
            answeredAt: Date(timeIntervalSince1970: 1_780_000_000))
        t1.tokens = Tokens(input: 400, output: 100)

        var t2 = Turn(
            original: "q2",
            reworded: nil,
            answer: "a2",
            cloudUsage: CloudUsageReceipt.unresolvedVenice(pays: .key),
            answeredAt: Date(timeIntervalSince1970: 1_780_000_120))
        t2.tokens = Tokens(input: 600, output: 50)

        conv.turns = [t1, t2]
        let summary = try #require(conv.cloudUsageSummary)
        #expect(summary.turnCount == 2)
        #expect(summary.reportedCount == 1)
        #expect(summary.unresolvedCount == 1)
        #expect(summary.totalDiemMicroUSD == 250_000)
        #expect(summary.tokens == Tokens(input: 1_000, output: 150))
        #expect(summary.compactLabel == "0.25 DIEM · +1 unknown")
        #expect(summary.detailTooltip.contains("0.25 DIEM"))
        #expect(summary.detailTooltip.contains("1,000 in / 150 out"))

        // Legacy Turn JSON without `answeredAt` or `cloudUsage` decodes losslessly
        let legacyTurnJSON = #"{"id":"11111111-2222-3333-4444-555555555555","original":"hi","reworded":null,"answer":"hello"}"#
        let decodedTurn = try JSONDecoder().decode(Turn.self, from: Data(legacyTurnJSON.utf8))
        #expect(decodedTurn.original == "hi")
        #expect(decodedTurn.answeredAt == nil)
        #expect(decodedTurn.cloudUsage == nil)
    }

    // MARK: - 6. Built-in Agent Routing on Venice DIEM via Door (`Payment.venice`)

    @Test("Built-in Agent box pass with Payment.venice routes through Door on Venice DIEM account credits")
    @MainActor
    func builtInAgentPaymentVeniceRoutesThroughDoor() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "cloak-agent-venice-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }

        let ledger = SpendLedger(file: folder.appending(path: "spend.json"))
        let door = Door(
            file: folder.appending(path: "apps"),
            wallet: folder.appending(path: "wallet"),
            parts: Door.Parts(
                reword: { texts throws(RewriteStop) in texts },
                queue: PayQueue { _, _ in throw POSIXError(.EIO) },
                exchange: { _, _ in throw POSIXError(.EIO) },
                wallet: { nil },
                key: { Data() },
                sealing: { SymmetricKey(size: .bits256) },
                macRoute: { .tempo },
                veniceModels: {
                    Data(#"""
                        {"object":"list","data":[{"id":"qwen3-235b","object":"model","owned_by":"venice","pricing":{"input":0.5,"output":1.5}}]}
                        """#.utf8)
                },
                veniceComplete: { _, _ in
                    Data(#"""
                        {"id":"agent-v1","model":"qwen3-235b","choices":[{"index":0,"message":{"role":"assistant","content":"Agent Venice ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":100,"completion_tokens":50},"cost":{"usd":0,"diem":0.15}}
                        """#.utf8)
                },
                venicePays: { .key },
                spendLedger: ledger,
                spendPolicy: {
                    SpendPolicy(
                        enabled: true,
                        dailyLimitMicroUSD: 5_000_000,
                        perCallLimitMicroUSD: 500_000,
                        allowedNetworks: []) // Empty EVM networks proves .accountCredit works with no wallet transfer!
                }),
            port: { 0 })

        await door.open()
        try #require(door.state == .open)
        defer { Task { await door.close() } }

        let convID = UUID()
        let boxPass = try #require(door.pass(for: convID, paying: .venice))

        // Authenticate against Door on the `.box` path via `serve`? `serve` takes a socket;
        // verify through the loopback HTTP server? Notice `box` passes are accepted only on `side == .box`
        // (guest-side socket). Use a Unix socketpair to simulate the guest runner connecting to Door!
        var fds: [Int32] = [-1, -1]
        #expect(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds) == 0)
        let guestFD = fds[0]
        let doorFD = fds[1]
        defer { close(guestFD) }

        door.accept(guest: doorFD)

        let body = #"{"model":"qwen3-235b","messages":[{"role":"user","content":"Run unit tests"}]}"#
        let httpReq = "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer \(boxPass)\r\nContent-Type: application/json\r\nContent-Length: \(body.utf8.count)\r\nConnection: close\r\n\r\n\(body)"
        let responseText: String = await Task.detached {
            _ = httpReq.withCString { ptr in
                write(guestFD, ptr, strlen(ptr))
            }
            var data = Data()
            var buf = [UInt8](repeating: 0, count: 4096)
            while true {
                let n = read(guestFD, &buf, buf.count)
                if n <= 0 { break }
                data.append(contentsOf: buf[0..<n])
            }
            return String(decoding: data, as: UTF8.self)
        }.value

        #expect(responseText.contains("200 OK"))
        #expect(responseText.contains("Agent Venice ok"))
        let snap = await ledger.snapshot()
        let receipt = try #require(snap.recentReceipts.first)
        #expect(receipt.provider == "venice")
        #expect(receipt.effectiveFundingKind == .accountCredit)
        #expect(receipt.network == nil)
        #expect(receipt.diemCreditsMicroUSD == 150_000)
        #expect(receipt.status == .settled)
    }

    // MARK: - 7. Venice API Key 7-Day & 1-Day Expiry Reminders

    @Test("ExpiryGuard.veniceKeyReminders schedules 7-day and 1-day alerts and clears when expired or nil")
    @MainActor
    func veniceKeyExpiryRemindersSchedule() {
        let now = Date(timeIntervalSince1970: 1_780_000_000)
        #expect(ExpiryGuard.veniceKeyReminders(for: nil, now: now).isEmpty)
        #expect(ExpiryGuard.veniceKeyReminders(for: now.addingTimeInterval(-60), now: now).isEmpty)

        // 15 days left -> both 7-day and 1-day reminders scheduled
        let in15Days = now.addingTimeInterval(15 * 86_400)
        let both = ExpiryGuard.veniceKeyReminders(for: in15Days, now: now)
        #expect(both.count == 2)
        #expect(both.map(\.daysBefore) == [7, 1])
        #expect(both.map(\.id) == ExpiryGuard.veniceKeyExpiryIDs)

        // 3 days left -> only 1-day reminder remains in the future
        let in3Days = now.addingTimeInterval(3 * 86_400)
        let oneDayOnly = ExpiryGuard.veniceKeyReminders(for: in3Days, now: now)
        #expect(oneDayOnly.count == 1)
        #expect(oneDayOnly.first?.daysBefore == 1)
    }

    // MARK: - 8. Read-Only Base Mainnet VVV / sVVV / Liquid DIEM Holdings

    @Test("VeniceBaseTokens & VeniceTokenHoldingsClient validate addresses, decode uint256, enforce Tor, and parse batched eth_call")
    func baseOnChainVVVSVVVDiemHoldings() async throws {
        // Official verified Base mainnet contracts
        #expect(VeniceBaseTokens.vvvContract == "0xacfE6019Ed1A7Dc6f7B508C02d1b04ec88cC21bf")
        #expect(VeniceBaseTokens.svvvContract == "0x321b7ff75154472B18EDb199033fF4D116F340Ff")
        #expect(VeniceBaseTokens.diemContract == "0xF4d97F2da56e8c3098f3a8D538DB630A2606a024")

        // Address validation & calldata encoding
        #expect(VeniceBaseTokens.normalizedAddress("not-an-address") == nil)
        let addr = "0xAbCdEf0123456789aBcDeF0123456789AbCdEf01"
        let encoded = try #require(VeniceBaseTokens.encodeBalanceOfCall(address: addr))
        #expect(encoded == "0x70a08231000000000000000000000000abcdef0123456789abcdef0123456789abcdef01")

        // Exact uint256 hex decoding (values exceeding UInt64.max!)
        // 100 * 10^18 = 0x56bc75e2d63100000
        #expect(VeniceBaseTokens.decodeUint256DecimalString(fromHex: "0x0000000000000000000000000000000000000000000000056bc75e2d63100000") == "100000000000000000000")
        #expect(VeniceBaseTokens.format18Decimal("100000000000000000000") == "100")
        #expect(VeniceBaseTokens.format18Decimal("2500000000000000000") == "2.5")
        #expect(VeniceBaseTokens.format18Decimal("0") == "0")

        // Fail closed when Tor is required and no Tor socket is available
        do {
            _ = try await VeniceTokenHoldingsClient.fetch(address: addr, torSocket: nil, requireTor: true)
            Issue.record("Expected torUnavailable when requireTor == true and torSocket == nil")
        } catch let err {
            #expect(err == .torUnavailable)
        }

        // Batched eth_call transport verification
        // VVV = 100 VVV (0x56bc75e2d63100000), sVVV = 2.5 sVVV (0x22b1c8c1227a0000), DIEM = 0.5 DIEM (0x6f05b59d3b20000)
        let holdings = try await VeniceTokenHoldingsClient.fetch(
            address: addr,
            rpcURLs: [URL(string: "https://mainnet.base.org")!],
            torSocket: "/tmp/mock-tor.sock",
            requireTor: true,
            transport: { _, body in
                let raw = String(decoding: body, as: UTF8.self)
                #expect(raw.contains(VeniceBaseTokens.vvvContract))
                #expect(raw.contains(VeniceBaseTokens.svvvContract))
                #expect(raw.contains(VeniceBaseTokens.diemContract))
                let reply = #"""
                    [
                      {"jsonrpc":"2.0","id":1,"result":"0x0000000000000000000000000000000000000000000000056bc75e2d63100000"},
                      {"jsonrpc":"2.0","id":2,"result":"0x00000000000000000000000000000000000000000000000022b1c8c1227a0000"},
                      {"jsonrpc":"2.0","id":3,"result":"0x00000000000000000000000000000000000000000000000006f05b59d3b20000"}
                    ]
                    """#
                return (Data(reply.utf8), 200)
            })
        #expect(holdings.address == addr.lowercased())
        #expect(holdings.formattedVVV == "100")
        #expect(holdings.formattedSVVV == "2.5")
        #expect(holdings.formattedDIEM == "0.5")
        #expect(holdings.viaTor == true)
        #expect(holdings.hasAnyHolding == true)
    }
}
