import CloakChat
import CloakDoor
import Foundation
import Synchronization
import Testing

@Suite("Surplus Intelligence")
struct SurplusTests {
    private static let samplePayTo = "0x0F99fc0CBD7A114b2DA171FDa5A0167858f7afC2"
    private static let sampleFrom = "0x1111111111111111111111111111111111111111"

    private static func stream(_ text: String) -> AsyncThrowingStream<Data, any Error> {
        AsyncThrowingStream { continuation in
            if !text.isEmpty {
                continuation.yield(Data(text.utf8))
            }
            continuation.finish()
        }
    }

    private static func sample402Header(
        amount: String = "3301",
        network: String = "eip155:8453",
        asset: String = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
        payTo: String = samplePayTo,
        timeout: Int = 120,
        scheme: String = "exact"
    ) -> String {
        let obj: [String: Any] = [
            "x402Version": 2,
            "resource": [
                "url": "https://api.surplusintelligence.ai/v1/chat/completions",
                "mimeType": "application/json",
            ],
            "accepts": [[
                "scheme": scheme,
                "network": network,
                "asset": asset,
                "amount": amount,
                "payTo": payTo,
                "maxTimeoutSeconds": timeout,
                "extra": ["name": "USD Coin", "version": "2"],
            ]],
        ]
        let data = try! JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys])
        return data.base64EncodedString()
    }

    @Test("Model and provider catalog decode live schema and fail-closed ZDR flags")
    func decodesCatalogAndFailsClosedOnZDR() async throws {
        let modelsJSON = """
        {
          "data": [
            {
              "id": "claude-opus-4.6",
              "name": "Claude Opus 4.6",
              "provider": "Anthropic",
              "context_length": 1000000,
              "architecture": {"output_modalities": ["text"]},
              "pricing": {"prompt": "0.0000050000", "completion": "0.0000250000"},
              "supported_features": ["streaming", "tools", "reasoning"]
            },
            {
              "id": "image-only-model",
              "name": "Image Model",
              "provider": "Media",
              "architecture": {"output_modalities": ["image"]}
            }
          ]
        }
        """
        let marketsJSON = """
        {
          "markets": [
            {"model": "claude-opus-4.6", "best_trusted_offer_discount_pct": 86.53}
          ]
        }
        """
        let providersJSON = """
        {
          "zdr_routing_available": false,
          "providers": [
            {"id": "venice", "name": "Venice", "trusted": true, "zdr": false},
            {"id": "inferhub", "name": "InferHub", "trusted": false, "zdr": false}
          ]
        }
        """

        let transport: SurplusTransport = { request in
            switch request.url.path {
            case "/v1/models":
                return SurplusResponse(status: 200, headers: [:], body: Self.stream(modelsJSON))
            case "/api/markets":
                return SurplusResponse(status: 200, headers: [:], body: Self.stream(marketsJSON))
            case "/api/providers":
                return SurplusResponse(status: 200, headers: [:], body: Self.stream(providersJSON))
            default:
                return SurplusResponse(status: 404, headers: [:], body: Self.stream("{}"))
            }
        }

        let models = try await Surplus.models(transport: transport)
        #expect(models.count == 1)
        #expect(models[0].id == "claude-opus-4.6")
        #expect(models[0].inputPerMillion == Decimal(5))
        #expect(models[0].outputPerMillion == Decimal(25))
        #expect(models[0].bestDiscountPct == 86.53)
        #expect(models[0].supportsReasoning == true)

        let catalog = try await Surplus.providers(transport: transport)
        #expect(catalog.zdrRoutingAvailable == false)
        #expect(catalog.minPrivacyAvailable == false)
        #expect(catalog.trustedCount == 1)

        let zdrChat = SurplusChat(model: "claude-opus-4.6", pays: .wallet, requireZDR: true)
        #expect(throws: SurplusStop.self) {
            try zdrChat.check(in: models, providers: catalog)
        }
        let protectedChat = SurplusChat(model: "claude-opus-4.6", pays: .wallet, privacyLevel: .protected)
        #expect(throws: SurplusStop.self) {
            try protectedChat.check(in: models, providers: catalog)
        }
        let defaultChat = SurplusChat(model: "claude-opus-4.6", pays: .wallet, privacyLevel: .default)
        try defaultChat.check(in: models, providers: catalog)
    }

    @Test("x402 402 challenge parser rejects non-Base, non-USDC, invalid payTo, and bad timeouts")
    func rejectsInvalid402Challenges() {
        #expect(throws: SurplusStop.self) {
            _ = try SurplusWallet.parseChallenge(
                headers: ["payment-required": Self.sample402Header(network: "eip155:1")],
                body: Data()
            )
        }
        #expect(throws: SurplusStop.self) {
            _ = try SurplusWallet.parseChallenge(
                headers: ["payment-required": Self.sample402Header(asset: "0x0000000000000000000000000000000000000001")],
                body: Data()
            )
        }
        #expect(throws: SurplusStop.self) {
            _ = try SurplusWallet.parseChallenge(
                headers: ["payment-required": Self.sample402Header(payTo: "not-an-address")],
                body: Data()
            )
        }
        #expect(throws: SurplusStop.self) {
            _ = try SurplusWallet.parseChallenge(
                headers: ["payment-required": Self.sample402Header(timeout: 5)],
                body: Data()
            )
        }
        #expect(throws: SurplusStop.self) {
            _ = try SurplusWallet.parseChallenge(
                headers: ["payment-required": Self.sample402Header(amount: "0")],
                body: Data()
            )
        }
    }

    @Test("x402 spend cap blocks before signing when 402 quote exceeds per-turn limit")
    func spendCapBlocksBeforeSigning() async {
        let signCount = Mutex(0)
        let signer = VeniceSigner(
            address: Self.sampleFrom,
            personal: { _ in "0xdead" },
            typed: { _ in
                signCount.withLock { $0 += 1 }
                return "0xsigned"
            }
        )
        let transport: SurplusTransport = { _ in
            SurplusResponse(
                status: 402,
                headers: ["payment-required": Self.sample402Header(amount: "500000")], // $0.50
                body: Self.stream("{}")
            )
        }
        var conv = Conversation()
        let turn = Turn(original: "Hello", reworded: nil)
        conv.turns.append(turn)
        let chat = SurplusChat(model: "claude-opus-4.6", pays: .wallet)
        let client = Surplus(auth: .wallet(signer), transport: transport)

        do {
            _ = try await client.ask(chat, turn: turn.id, in: conv, maxTurnCapMicroUSD: 250_000) { _ in }
            Issue.record("Expected spend cap rejection")
        } catch let stop {
            #expect(stop.kind == .exceedsTurnSpendCap)
            #expect(stop.sent == false)
        }
        #expect(signCount.withLock { $0 } == 0)
    }

    @Test("Keyless x402 exact flow signs EIP-3009, streams SSE, and extracts route/savings receipt")
    func x402HappyPathAndReceiptExtraction() async throws {
        let seenPaymentHeader = Mutex<String?>(nil)
        let seenSupportHint = Mutex<String?>(nil)
        let signedCallbackCount = Mutex(0)
        let callCount = Mutex(0)

        let signer = VeniceSigner(
            address: Self.sampleFrom,
            personal: { _ in "0xpersonal" },
            typed: { typedData in
                let parsed = try JSONSerialization.jsonObject(with: typedData) as? [String: Any]
                #expect(parsed?["primaryType"] as? String == "TransferWithAuthorization")
                return "0x" + String(repeating: "ab", count: 65)
            }
        )

        let paymentRespB64 = try! JSONSerialization.data(withJSONObject: [
            "success": true,
            "transaction": "0xbase_tx_hash_1234",
            "network": "eip155:8453",
        ]).base64EncodedString()

        let sse = """
        data: {"choices":[{"delta":{"content":"Hello "}}]}

        data: {"choices":[{"delta":{"content":"Surplus!"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":4},"buyer_cost_micro":1200,"list_cost_micro":10000}

        data: [DONE]

        """

        let transport: SurplusTransport = { request in
            seenSupportHint.withLock { $0 = request.headers["x-si-support-hint"] }
            let n = callCount.withLock { count -> Int in
                count += 1
                return count
            }
            if n == 1 {
                #expect(request.headers["payment-signature"] == nil)
                return SurplusResponse(
                    status: 402,
                    headers: ["payment-required": Self.sample402Header(amount: "3301")],
                    body: Self.stream("{}")
                )
            }
            seenPaymentHeader.withLock { $0 = request.headers["payment-signature"] }
            return SurplusResponse(
                status: 200,
                headers: [
                    "x-request-id": "01M94SURPLUSREQ",
                    "x-si-served-by": "marketplace",
                    "x-si-provider-family": "anthropic",
                    "x-si-privacy-level": "none",
                    "x-si-marketplace-attempts": "1",
                    "x-si-routing-decision-ms": "42",
                    "payment-response": paymentRespB64,
                ],
                body: Self.stream(sse)
            )
        }

        var conv = Conversation()
        let turn = Turn(original: "Say hi", reworded: nil)
        conv.turns.append(turn)
        let chat = SurplusChat(model: "claude-opus-4.6", pays: .wallet)
        let client = Surplus(auth: .wallet(signer), transport: transport, random: { Array(repeating: 0x42, count: $0) })

        let answer = try await client.ask(
            chat,
            turn: turn.id,
            in: conv,
            maxTurnCapMicroUSD: 250_000,
            onSigning: { _ in signedCallbackCount.withLock { $0 += 1 } },
            partial: { _ in }
        )

        #expect(answer.text == "Hello Surplus!")
        #expect(answer.promptTokens == 10)
        #expect(answer.answerTokens == 4)
        #expect(signedCallbackCount.withLock { $0 } == 1)
        #expect(seenSupportHint.withLock { $0 } == "off")
        #expect(answer.receipt.requestID == "01M94SURPLUSREQ")
        #expect(answer.receipt.providerFamily == "anthropic")
        #expect(answer.receipt.buyerCostMicro == 1200)
        #expect(answer.receipt.listCostMicro == 10000)
        #expect(answer.receipt.savingsPercent == 88)
        #expect(answer.receipt.paymentTxHash == "0xbase_tx_hash_1234")

        // Verify PAYMENT-SIGNATURE carries canonical x402 v2 structure with echoed accepted entry.
        let header = try #require(seenPaymentHeader.withLock { $0 })
        let decoded = try #require(Data(base64Encoded: header))
        let payload = try #require(try JSONSerialization.jsonObject(with: decoded) as? [String: Any])
        #expect(payload["x402Version"] as? Int == 2)
        let accepted = try #require(payload["accepted"] as? [String: Any])
        #expect(accepted["scheme"] as? String == "exact")
        #expect(accepted["network"] as? String == "eip155:8453")
        #expect(accepted["amount"] as? String == "3301")

        // Verify mismatch report contains diagnostics and NEVER leaks prompt or secret values.
        let report = answer.receipt.mismatchReportText()
        #expect(report.contains("01M94SURPLUSREQ"))
        #expect(report.contains("anthropic"))
        #expect(report.contains("claude-opus-4.6"))
        #expect(!report.contains("Say hi"))
        #expect(!report.contains("0x" + String(repeating: "ab", count: 65)))
    }

    @Test("SurplusPaymentGuard blocks duplicate nonce until settled or expired")
    func paymentGuardLifecycle() throws {
        let start = Date(timeIntervalSince1970: 1_700_000_000)
        let guardState = SurplusPaymentGuard(
            address: Self.sampleFrom,
            amount: Amount(units: 5_000),
            beforeUsdc: Amount(units: 100_000),
            submittedAt: start,
            timeoutSeconds: 120
        )
        // Persists cleanly across app restarts.
        let encoded = try JSONEncoder().encode(guardState)
        let restored = try JSONDecoder().decode(SurplusPaymentGuard.self, from: encoded)
        #expect(restored == guardState)

        // Small unrelated balance wiggle before expiry remains locked.
        #expect(restored.evaluate(usdc: Amount(units: 99_000), now: start.addingTimeInterval(30)) == .stillPending)
        // Balance drop >= signed amount unlocks as settled.
        #expect(restored.evaluate(usdc: Amount(units: 95_000), now: start.addingTimeInterval(30)) == .settled)
        // After validBefore + 30s margin, unchanged balance unlocks as expired.
        #expect(restored.evaluate(usdc: Amount(units: 100_000), now: start.addingTimeInterval(155)) == .expiredUnchanged)
    }

    @Test("SurplusRequest and SurplusAuth redact secrets and bodies in logs")
    func redactsSecretsInDescriptions() {
        let req = SurplusRequest(
            method: "POST",
            url: URL(string: "https://api.surplusintelligence.ai/v1/chat/completions")!,
            headers: ["authorization": "Bearer inf_super_secret_key_999"],
            body: Data("{\"messages\":[{\"content\":\"PRIVATE_SSN_123\"}]}".utf8)
        )
        #expect(String(describing: req) == "POST /v1/chat/completions")
        #expect(!String(reflecting: req).contains("inf_super_secret_key_999"))
        #expect(!String(reflecting: req).contains("PRIVATE_SSN_123"))

        let auth = SurplusAuth.key("inf_super_secret_key_999")
        #expect(String(describing: auth) == "key")
        #expect(!String(reflecting: auth).contains("inf_super_secret_key_999"))
    }

    @Test("SecurityProfile blocks Surplus under localOnly and anonCloud across router and balances")
    func securityProfileEnforcesSurplusIsolation() {
        let avail = PrivateCloudAvailability(surplusReady: true)
        let localPlan = SmartPrivateRouter.plan(preset: .fast, availability: avail, profile: .localOnly)
        #expect(localPlan.orderedRails.isEmpty)

        let anonPlan = SmartPrivateRouter.plan(preset: .fast, availability: avail, profile: .anonCloud)
        #expect(!anonPlan.orderedRails.contains(.surplus))

        let privatePlan = SmartPrivateRouter.plan(preset: .fast, availability: avail, profile: .privateCloud)
        #expect(privatePlan.orderedRails == [.surplus])

        let summaryPrivate = UnifiedBalanceSummary(inputs: .init(
            profile: .privateCloud,
            surplusWalletMicroUSD: 4_250_000
        ))
        #expect(summaryPrivate.totalSpendableMicroUSD == 4_250_000)
        #expect(summaryPrivate.providers.contains(where: { $0.id == .surplus && $0.isReady }))

        let summaryAnon = UnifiedBalanceSummary(inputs: .init(
            profile: .anonCloud,
            surplusWalletMicroUSD: 4_250_000
        ))
        #expect(summaryAnon.totalSpendableMicroUSD == 0)
        #expect(!summaryAnon.providers.contains(where: { $0.id == .surplus }))
    }

    @Test("Route integrity probe detects matching and mismatched echoed models")
    func probeDetectsModelMatchAndMismatch() async throws {
        let okTransport: SurplusTransport = { _ in
            SurplusResponse(
                status: 200,
                headers: ["x-request-id": "req_probe_1", "x-si-provider-family": "anthropic"],
                body: Self.stream(#"{"model":"claude-sonnet-4.5","choices":[{"message":{"content":"PONG"}}]}"#)
            )
        }
        let chat = SurplusChat(model: "claude-sonnet-4.5", pays: .key)
        let okClient = Surplus(auth: .key("inf_test"), transport: okTransport)
        let okProbe = try await okClient.probeRoute(chat: chat)
        #expect(okProbe.modelMatched == true)
        #expect(okProbe.answerSnippet == "PONG")
        #expect(okProbe.receipt.providerFamily == "anthropic")

        let badTransport: SurplusTransport = { _ in
            SurplusResponse(
                status: 200,
                headers: ["x-request-id": "req_probe_2"],
                body: Self.stream(#"{"model":"gpt-4o-mini","choices":[{"message":{"content":"PONG"}}]}"#)
            )
        }
        let badClient = Surplus(auth: .key("inf_test"), transport: badTransport)
        let badProbe = try await badClient.probeRoute(chat: chat)
        #expect(badProbe.modelMatched == false)
        #expect(badProbe.echoedModel == "gpt-4o-mini")
    }

    @Test("Permit2 upto challenge parsing, decimal uint256 nonce, EIP-712 payload, and fallback")
    func permit2UptoSigningAndFallback() async throws {
        // Verify big-endian bytes -> base-10 uint256 decimal string parity.
        #expect(SurplusWallet.decimalUint256(from: [0]) == "0")
        #expect(SurplusWallet.decimalUint256(from: [0x01, 0x00]) == "256")
        #expect(SurplusWallet.decimalUint256(from: [0xff, 0xff]) == "65535")
        #expect(
            SurplusWallet.decimalUint256(from: Array(repeating: 0xff, count: 32))
                == "115792089237316195423570985008687907853269984665640564039457584007913129639935"
        )

        // Build dual-arm 402 challenge advertising both `upto` (with facilitatorAddress) and `exact`.
        let dualChallenge: [String: Any] = [
            "x402Version": 2,
            "resource": [
                "url": "https://api.surplusintelligence.ai/v1/chat/completions",
                "mimeType": "application/json",
            ],
            "accepts": [
                [
                    "scheme": "exact",
                    "network": "eip155:8453",
                    "asset": SurplusWallet.usdcAsset,
                    "amount": "3301",
                    "payTo": Self.samplePayTo,
                    "maxTimeoutSeconds": 120,
                    "extra": ["name": "USD Coin", "version": "2"],
                ],
                [
                    "scheme": "upto",
                    "network": "eip155:8453",
                    "asset": SurplusWallet.usdcAsset,
                    "amount": "3301",
                    "payTo": Self.samplePayTo,
                    "maxTimeoutSeconds": 120,
                    "extra": [
                        "name": "USD Coin",
                        "version": "2",
                        "facilitatorAddress": Self.samplePayTo,
                    ],
                ],
            ],
        ]
        let dualData = try JSONSerialization.data(withJSONObject: dualChallenge)
        let dualHeader = dualData.base64EncodedString()

        // preferUpto: false selects exact; preferUpto: true selects upto.
        let exactTerms = try SurplusWallet.parseChallenge(headers: ["payment-required": dualHeader], body: Data(), preferUpto: false)
        #expect(exactTerms.scheme == "exact")
        let uptoTerms = try SurplusWallet.parseChallenge(headers: ["payment-required": dualHeader], body: Data(), preferUpto: true)
        #expect(uptoTerms.scheme == "upto")
        #expect(uptoTerms.facilitatorAddress == Self.samplePayTo)

        // Verify Permit2 EIP-712 JSON domain intentionally omits `version` and pins x402UptoPermit2Proxy.
        let p2Transfer = SurplusPermit2Transfer(
            from: Self.sampleFrom,
            amount: Amount(units: 3301),
            nonce: "42",
            deadline: 1_800_000_120,
            to: Self.samplePayTo,
            facilitator: Self.samplePayTo,
            validAfter: 0
        )
        let typedData = SurplusWallet.permit2Authorization(p2Transfer)
        let typedObj = try #require(try JSONSerialization.jsonObject(with: typedData) as? [String: Any])
        #expect(typedObj["primaryType"] as? String == "PermitWitnessTransferFrom")
        let domain = try #require(typedObj["domain"] as? [String: Any])
        #expect(domain["name"] as? String == "Permit2")
        #expect(domain["chainId"] as? Int == 8453)
        #expect(domain["verifyingContract"] as? String == SurplusWallet.permit2Contract)
        #expect(domain["version"] == nil)

        // End-to-end ask() with preferPermit2Upto: true and sufficient allowance uses Permit2 upto!
        let seenPermit2Sign = Mutex(0)
        let seenExactSign = Mutex(0)
        let seenHeader = Mutex<String?>(nil)
        let signer = VeniceSigner(
            address: Self.sampleFrom,
            personal: { _ in "0x00" },
            typed: { _ in
                seenExactSign.withLock { $0 += 1 }
                return "0x" + String(repeating: "aa", count: 65)
            }
        )
        let paymentResponseB64 = try JSONSerialization.data(withJSONObject: [
            "success": true,
            "transaction": "0xupto_settled_tx",
            "network": "eip155:8453",
            "payer": Self.sampleFrom,
            "amount": "940",
        ]).base64EncodedString()

        let callCount = Mutex(0)
        let transport: SurplusTransport = { request in
            let n = callCount.withLock { $0 += 1; return $0 }
            if n == 1 {
                return SurplusResponse(
                    status: 402,
                    headers: ["payment-required": dualHeader],
                    body: Self.stream("{}")
                )
            }
            seenHeader.withLock { $0 = request.headers["payment-signature"] }
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Exact usage!\"}}]}\n\ndata: [DONE]\n\n"
            return SurplusResponse(
                status: 200,
                headers: [
                    "payment-response": paymentResponseB64,
                    "x-request-id": "req_upto_1",
                    "x-si-buyer-cost-micro": "940",
                    "x-si-list-cost-micro": "4700",
                ],
                body: Self.stream(sse)
            )
        }

        var conv = Conversation()
        let turn = Turn(original: "Test upto", reworded: nil)
        conv.turns.append(turn)
        let chat = SurplusChat(model: "deepseek/deepseek-chat", pays: .wallet)
        let client = Surplus(
            auth: .wallet(signer, permit2Typed: { _ in
                seenPermit2Sign.withLock { $0 += 1 }
                return "0x" + String(repeating: "cc", count: 65)
            }),
            transport: transport,
            random: { Array(repeating: 0x01, count: $0) }
        )

        let answer = try await client.ask(
            chat,
            turn: turn.id,
            in: conv,
            maxTurnCapMicroUSD: 250_000,
            preferPermit2Upto: true,
            permit2AllowanceMicroUSD: 25_000_000,
            partial: { _ in }
        )

        #expect(answer.text == "Exact usage!")
        #expect(seenPermit2Sign.withLock { $0 } == 1)
        #expect(seenExactSign.withLock { $0 } == 0)
        #expect(answer.receipt.paymentTxHash == "0xupto_settled_tx")
        #expect(answer.receipt.buyerCostMicro == 940)

        let hdr = try #require(seenHeader.withLock { $0 })
        let decoded = try #require(Data(base64Encoded: hdr))
        let wire = try #require(try JSONSerialization.jsonObject(with: decoded) as? [String: Any])
        #expect(wire["x402Version"] as? Int == 2)
        let accepted = try #require(wire["accepted"] as? [String: Any])
        #expect(accepted["scheme"] as? String == "upto")
        let innerPayload = try #require(wire["payload"] as? [String: Any])
        let p2Auth = try #require(innerPayload["permit2Authorization"] as? [String: Any])
        #expect(p2Auth["spender"] as? String == SurplusWallet.uptoPermit2Proxy)
        let witness = try #require(p2Auth["witness"] as? [String: Any])
        #expect(witness["facilitator"] as? String == Self.samplePayTo)
        #expect(witness["validAfter"] as? String == "0")

        // When Permit2 allowance is below the 402 ceiling (3301), cleanly fall back to gasless `exact`.
        callCount.withLock { $0 = 0 }
        _ = try await client.ask(
            chat,
            turn: turn.id,
            in: conv,
            maxTurnCapMicroUSD: 250_000,
            preferPermit2Upto: true,
            permit2AllowanceMicroUSD: 1_000,
            partial: { _ in }
        )
        #expect(seenExactSign.withLock { $0 } == 1)
    }
}
