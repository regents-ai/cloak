@testable import CloakChat
@testable import CloakDoor
import Foundation
import Synchronization
import Testing
@Suite("Surplus Intelligence")
struct SurplusTests {
    private static let samplePayTo = "0x0F99fc0CBD7A114b2DA171FDa5A0167858f7afC2"
    private static let sampleFrom = "0x1111111111111111111111111111111111111111"
    private static func stream(_ text: String) -> AsyncThrowingStream<Data, any Error> {
        AsyncThrowingStream { if !text.isEmpty { $0.yield(Data(text.utf8)) }; $0.finish() }
    }
    private static func sample402Header(amount: String = "3301", network: String = "eip155:8453", asset: String = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913", payTo: String = samplePayTo, timeout: Int = 120, scheme: String = "exact") -> String {
        let obj: [String: Any] = [
            "x402Version": 2,
            "resource": ["url": "https://api.surplusintelligence.ai/v1/chat/completions", "mimeType": "application/json"],
            "accepts": [["scheme": scheme, "network": network, "asset": asset, "amount": amount, "payTo": payTo, "maxTimeoutSeconds": timeout, "extra": ["name": "USD Coin", "version": "2"]]],
        ]
        return try! JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys]).base64EncodedString()
    }
    @Test("Model and provider catalog decode live schema and fail-closed ZDR flags")
    func decodesCatalogAndFailsClosedOnZDR() async throws {
        let modelsJSON = #"{"data":[{"id":"claude-opus-4.6","name":"Claude Opus 4.6","provider":"Anthropic","context_length":1000000,"architecture":{"output_modalities":["text"]},"pricing":{"prompt":"0.0000050000","completion":"0.0000250000"},"supported_features":["streaming","tools","reasoning"]},{"id":"image-only-model","name":"Image Model","provider":"Media","architecture":{"output_modalities":["image"]}}]}"#
        let marketsJSON = #"{"markets":[{"model":"claude-opus-4.6","best_trusted_offer_discount_pct":86.53}]}"#
        let providersJSON = #"{"zdr_routing_available":false,"providers":[{"id":"venice","name":"Venice","trusted":true,"zdr":false},{"id":"inferhub","name":"InferHub","trusted":false,"zdr":false}]}"#
        let transport: SurplusTransport = { req in
            switch req.url.path {
            case "/v1/models": SurplusResponse(status: 200, headers: [:], body: Self.stream(modelsJSON))
            case "/api/markets": SurplusResponse(status: 200, headers: [:], body: Self.stream(marketsJSON))
            case "/api/providers": SurplusResponse(status: 200, headers: [:], body: Self.stream(providersJSON))
            default: SurplusResponse(status: 404, headers: [:], body: Self.stream("{}"))
            }
        }
        let models = try await Surplus.models(transport: transport)
        #expect(models.count == 1 && models[0].id == "claude-opus-4.6" && models[0].inputPerMillion == Decimal(5) && models[0].outputPerMillion == Decimal(25) && models[0].bestDiscountPct == 86.53 && models[0].supportsReasoning == true)
        let catalog = try await Surplus.providers(transport: transport)
        #expect(catalog.zdrRoutingAvailable == false && catalog.minPrivacyAvailable == false && catalog.trustedCount == 1)
        #expect(throws: SurplusStop.self) { try SurplusChat(model: "claude-opus-4.6", pays: .wallet, requireZDR: true).check(in: models, providers: catalog) }
        #expect(throws: SurplusStop.self) { try SurplusChat(model: "claude-opus-4.6", pays: .wallet, privacyLevel: .protected).check(in: models, providers: catalog) }
        try SurplusChat(model: "claude-opus-4.6", pays: .wallet, privacyLevel: .default).check(in: models, providers: catalog)
    }
    @Test("x402 402 challenge parser rejects non-Base, non-USDC, invalid payTo, and bad timeouts")
    func rejectsInvalid402Challenges() {
        for hdr in [Self.sample402Header(network: "eip155:1"), Self.sample402Header(asset: "0x0000000000000000000000000000000000000001"), Self.sample402Header(payTo: "not-an-address"), Self.sample402Header(timeout: 5), Self.sample402Header(amount: "0")] {
            #expect(throws: SurplusStop.self) { _ = try SurplusWallet.parseChallenge(headers: ["payment-required": hdr], body: Data()) }
        }
    }
    @Test("x402 spend cap blocks before signing when 402 quote exceeds per-turn limit")
    func spendCapBlocksBeforeSigning() async {
        let signCount = Mutex(0)
        let signer = VeniceSigner(address: Self.sampleFrom, personal: { _ in "0xdead" }, typed: { _ in signCount.withLock { $0 += 1 }; return "0xsigned" })
        let transport: SurplusTransport = { _ in SurplusResponse(status: 402, headers: ["payment-required": Self.sample402Header(amount: "500000")], body: Self.stream("{}")) }
        var conv = Conversation(); let turn = Turn(original: "Hello", reworded: nil); conv.turns.append(turn)
        let client = Surplus(auth: .wallet(signer), transport: transport)
        do {
            _ = try await client.ask(SurplusChat(model: "claude-opus-4.6", pays: .wallet), turn: turn.id, in: conv, maxTurnCapMicroUSD: 250_000) { _ in }
            Issue.record("Expected spend cap rejection")
        } catch let stop { #expect(stop.kind == .exceedsTurnSpendCap && stop.sent == false) }
        #expect(signCount.withLock { $0 } == 0)
    }
    @Test("Keyless x402 exact flow signs EIP-3009, streams SSE, and extracts route/savings receipt")
    func x402HappyPathAndReceiptExtraction() async throws {
        let seenPaymentHeader = Mutex<String?>(nil), seenSupportHint = Mutex<String?>(nil), signedCallbackCount = Mutex(0), callCount = Mutex(0)
        let signer = VeniceSigner(address: Self.sampleFrom, personal: { _ in "0xpersonal" }, typed: { typedData in
            let parsed = try JSONSerialization.jsonObject(with: typedData) as? [String: Any]
            #expect(parsed?["primaryType"] as? String == "TransferWithAuthorization")
            return "0x" + String(repeating: "ab", count: 65)
        })
        let paymentRespB64 = try! JSONSerialization.data(withJSONObject: ["success": true, "transaction": "0xbase_tx_hash_1234", "network": "eip155:8453"]).base64EncodedString()
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"Surplus!\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":4},\"buyer_cost_micro\":1200,\"list_cost_micro\":10000}\n\ndata: [DONE]\n\n"
        let transport: SurplusTransport = { req in
            seenSupportHint.withLock { $0 = req.headers["x-si-support-hint"] }
            let n = callCount.withLock { $0 += 1; return $0 }
            if n == 1 {
                #expect(req.headers["payment-signature"] == nil)
                return SurplusResponse(status: 402, headers: ["payment-required": Self.sample402Header(amount: "3301")], body: Self.stream("{}"))
            }
            seenPaymentHeader.withLock { $0 = req.headers["payment-signature"] }
            return SurplusResponse(status: 200, headers: ["x-request-id": "01M94SURPLUSREQ", "x-si-served-by": "marketplace", "x-si-provider-family": "anthropic", "x-si-privacy-level": "none", "x-si-marketplace-attempts": "1", "x-si-routing-decision-ms": "42", "payment-response": paymentRespB64], body: Self.stream(sse))
        }
        var conv = Conversation(); let turn = Turn(original: "Say hi", reworded: nil); conv.turns.append(turn)
        let client = Surplus(auth: .wallet(signer), transport: transport, random: { Array(repeating: 0x42, count: $0) })
        let answer = try await client.ask(SurplusChat(model: "claude-opus-4.6", pays: .wallet), turn: turn.id, in: conv, maxTurnCapMicroUSD: 250_000, onSigning: { _ in signedCallbackCount.withLock { $0 += 1 } }, partial: { _ in })
        #expect(answer.text == "Hello Surplus!" && answer.promptTokens == 10 && answer.answerTokens == 4)
        #expect(signedCallbackCount.withLock { $0 } == 1 && seenSupportHint.withLock { $0 } == "off")
        #expect(answer.receipt.requestID == "01M94SURPLUSREQ" && answer.receipt.providerFamily == "anthropic" && answer.receipt.buyerCostMicro == 1200 && answer.receipt.listCostMicro == 10000 && answer.receipt.savingsPercent == 88 && answer.receipt.paymentTxHash == "0xbase_tx_hash_1234")
        let hdr = try #require(seenPaymentHeader.withLock { $0 }); let dec = try #require(Data(base64Encoded: hdr))
        let payload = try #require(try JSONSerialization.jsonObject(with: dec) as? [String: Any])
        #expect(payload["x402Version"] as? Int == 2)
        let accepted = try #require(payload["accepted"] as? [String: Any])
        #expect(accepted["scheme"] as? String == "exact" && accepted["network"] as? String == "eip155:8453" && accepted["amount"] as? String == "3301")
        let report = answer.receipt.mismatchReportText()
        #expect(report.contains("01M94SURPLUSREQ") && report.contains("anthropic") && report.contains("claude-opus-4.6") && !report.contains("Say hi") && !report.contains("0x" + String(repeating: "ab", count: 65)))
    }
    @Test("SurplusPaymentGuard stays pending without payment-specific evidence")
    func paymentGuardLifecycle() throws {
        let start = Date(timeIntervalSince1970: 1_700_000_000)
        let guardState = SurplusPaymentGuard(address: Self.sampleFrom, amount: Amount(units: 5_000), beforeUsdc: Amount(units: 100_000), submittedAt: start, timeoutSeconds: 120)
        let restored = try JSONDecoder().decode(SurplusPaymentGuard.self, from: try JSONEncoder().encode(guardState))
        #expect(restored == guardState)
        #expect(restored.evaluate(usdc: Amount(units: 99_000), now: start.addingTimeInterval(30)) == .stillPending)
        #expect(restored.evaluate(usdc: Amount(units: 95_000), now: start.addingTimeInterval(30)) == .stillPending)
        #expect(restored.evaluate(usdc: Amount(units: 100_000), now: start.addingTimeInterval(155)) == .stillPending)
    }
    @Test("SurplusRequest and SurplusAuth redact secrets and bodies in logs")
    func redactsSecretsInDescriptions() {
        let req = SurplusRequest(method: "POST", url: URL(string: "https://api.surplusintelligence.ai/v1/chat/completions")!, headers: ["authorization": "Bearer inf_super_secret_key_999"], body: Data("{\"messages\":[{\"content\":\"PRIVATE_SSN_123\"}]}".utf8))
        #expect(String(describing: req) == "POST /v1/chat/completions" && !String(reflecting: req).contains("inf_super_secret_key_999") && !String(reflecting: req).contains("PRIVATE_SSN_123"))
        let auth = SurplusAuth.key("inf_super_secret_key_999")
        #expect(String(describing: auth) == "key" && !String(reflecting: auth).contains("inf_super_secret_key_999"))
    }
    @Test("SecurityProfile blocks Surplus under localOnly and anonCloud across router and balances")
    func securityProfileEnforcesSurplusIsolation() {
        let avail = PrivateCloudAvailability(surplusReady: true)
        #expect(SmartPrivateRouter.plan(preset: .fast, availability: avail, profile: .localOnly).orderedRails.isEmpty)
        #expect(!SmartPrivateRouter.plan(preset: .fast, availability: avail, profile: .anonCloud).orderedRails.contains(.surplus))
        #expect(SmartPrivateRouter.plan(preset: .fast, availability: avail, profile: .privateCloud).orderedRails == [.surplus])
        let summaryPrivate = UnifiedBalanceSummary(inputs: .init(profile: .privateCloud, surplusWalletMicroUSD: 4_250_000))
        #expect(summaryPrivate.totalSpendableMicroUSD == 4_250_000 && summaryPrivate.providers.contains(where: { $0.id == .surplus && $0.isReady }))
        let summaryAnon = UnifiedBalanceSummary(inputs: .init(profile: .anonCloud, surplusWalletMicroUSD: 4_250_000))
        #expect(summaryAnon.totalSpendableMicroUSD == 0 && !summaryAnon.providers.contains(where: { $0.id == .surplus }))
    }
    @Test("Route integrity probe detects matching and mismatched echoed models")
    func probeDetectsModelMatchAndMismatch() async throws {
        let chat = SurplusChat(model: "claude-sonnet-4.5", pays: .key)
        let okProbe = try await Surplus(auth: .key("inf_test"), transport: { _ in SurplusResponse(status: 200, headers: ["x-request-id": "req_probe_1", "x-si-provider-family": "anthropic"], body: Self.stream(#"{"model":"claude-sonnet-4.5","choices":[{"message":{"content":"PONG"}}]}"#)) }).probeRoute(chat: chat)
        #expect(okProbe.modelMatched == true && okProbe.answerSnippet == "PONG" && okProbe.receipt.providerFamily == "anthropic")
        let badProbe = try await Surplus(auth: .key("inf_test"), transport: { _ in SurplusResponse(status: 200, headers: ["x-request-id": "req_probe_2"], body: Self.stream(#"{"model":"gpt-4o-mini","choices":[{"message":{"content":"PONG"}}]}"#)) }).probeRoute(chat: chat)
        #expect(badProbe.modelMatched == false && badProbe.echoedModel == "gpt-4o-mini")
    }
    @Test("Permit2 upto challenge parsing, decimal uint256 nonce, EIP-712 payload, and fallback")
    func permit2UptoSigningAndFallback() async throws {
        #expect(SurplusWallet.decimalUint256(from: [0]) == "0" && SurplusWallet.decimalUint256(from: [0x01, 0x00]) == "256" && SurplusWallet.decimalUint256(from: [0xff, 0xff]) == "65535")
        #expect(SurplusWallet.decimalUint256(from: Array(repeating: 0xff, count: 32)) == "115792089237316195423570985008687907853269984665640564039457584007913129639935")
        let dualChallenge: [String: Any] = [
            "x402Version": 2, "resource": ["url": "https://api.surplusintelligence.ai/v1/chat/completions", "mimeType": "application/json"],
            "accepts": [
                ["scheme": "exact", "network": "eip155:8453", "asset": SurplusWallet.usdcAsset, "amount": "3301", "payTo": Self.samplePayTo, "maxTimeoutSeconds": 120, "extra": ["name": "USD Coin", "version": "2"]],
                ["scheme": "upto", "network": "eip155:8453", "asset": SurplusWallet.usdcAsset, "amount": "3301", "payTo": Self.samplePayTo, "maxTimeoutSeconds": 120, "extra": ["name": "USD Coin", "version": "2", "facilitatorAddress": Self.samplePayTo]],
            ],
        ]
        let dualHeader = try JSONSerialization.data(withJSONObject: dualChallenge).base64EncodedString()
        #expect(try SurplusWallet.parseChallenge(headers: ["payment-required": dualHeader], body: Data(), preferUpto: false).scheme == "exact")
        let uptoTerms = try SurplusWallet.parseChallenge(headers: ["payment-required": dualHeader], body: Data(), preferUpto: true)
        #expect(uptoTerms.scheme == "upto" && uptoTerms.facilitatorAddress == Self.samplePayTo)
        let p2Transfer = SurplusPermit2Transfer(from: Self.sampleFrom, amount: Amount(units: 3301), nonce: "42", deadline: 1_800_000_120, to: Self.samplePayTo, facilitator: Self.samplePayTo, validAfter: 0)
        let typedObj = try #require(try JSONSerialization.jsonObject(with: SurplusWallet.permit2Authorization(p2Transfer)) as? [String: Any])
        #expect(typedObj["primaryType"] as? String == "PermitWitnessTransferFrom")
        let domain = try #require(typedObj["domain"] as? [String: Any])
        #expect(domain["name"] as? String == "Permit2" && domain["chainId"] as? Int == 8453 && domain["verifyingContract"] as? String == SurplusWallet.permit2Contract && domain["version"] == nil)
        let seenPermit2Sign = Mutex(0), seenExactSign = Mutex(0), seenHeader = Mutex<String?>(nil), callCount = Mutex(0)
        let signer = VeniceSigner(address: Self.sampleFrom, personal: { _ in "0x00" }, typed: { _ in seenExactSign.withLock { $0 += 1 }; return "0x" + String(repeating: "aa", count: 65) })
        let paymentResponseB64 = try JSONSerialization.data(withJSONObject: ["success": true, "transaction": "0xupto_settled_tx", "network": "eip155:8453", "payer": Self.sampleFrom, "amount": "940"]).base64EncodedString()
        let transport: SurplusTransport = { req in
            let n = callCount.withLock { $0 += 1; return $0 }
            if n == 1 { return SurplusResponse(status: 402, headers: ["payment-required": dualHeader], body: Self.stream("{}")) }
            seenHeader.withLock { $0 = req.headers["payment-signature"] }
            return SurplusResponse(status: 200, headers: ["payment-response": paymentResponseB64, "x-request-id": "req_upto_1", "x-si-buyer-cost-micro": "940", "x-si-list-cost-micro": "4700"], body: Self.stream("data: {\"choices\":[{\"delta\":{\"content\":\"Exact usage!\"}}]}\n\ndata: [DONE]\n\n"))
        }
        var conv = Conversation(); let turn = Turn(original: "Test upto", reworded: nil); conv.turns.append(turn)
        let chat = SurplusChat(model: "deepseek/deepseek-chat", pays: .wallet)
        let client = Surplus(auth: .wallet(signer, permit2Typed: { _ in seenPermit2Sign.withLock { $0 += 1 }; return "0x" + String(repeating: "cc", count: 65) }), transport: transport, random: { Array(repeating: 0x01, count: $0) })
        let answer = try await client.ask(chat, turn: turn.id, in: conv, maxTurnCapMicroUSD: 250_000, preferPermit2Upto: true, permit2AllowanceMicroUSD: 25_000_000, partial: { _ in })
        #expect(answer.text == "Exact usage!" && seenPermit2Sign.withLock { $0 } == 1 && seenExactSign.withLock { $0 } == 0 && answer.receipt.paymentTxHash == "0xupto_settled_tx" && answer.receipt.buyerCostMicro == 940)
        let hdr = try #require(seenHeader.withLock { $0 }); let dec = try #require(Data(base64Encoded: hdr))
        let wire = try #require(try JSONSerialization.jsonObject(with: dec) as? [String: Any])
        #expect(wire["x402Version"] as? Int == 2 && (wire["accepted"] as? [String: Any])?["scheme"] as? String == "upto")
        let p2Auth = try #require((wire["payload"] as? [String: Any])?["permit2Authorization"] as? [String: Any])
        #expect(p2Auth["spender"] as? String == SurplusWallet.uptoPermit2Proxy)
        let witness = try #require(p2Auth["witness"] as? [String: Any])
        #expect(witness["facilitator"] as? String == Self.samplePayTo && witness["validAfter"] as? String == "0")
        callCount.withLock { $0 = 0 }
        _ = try await client.ask(chat, turn: turn.id, in: conv, maxTurnCapMicroUSD: 250_000, preferPermit2Upto: true, permit2AllowanceMicroUSD: 1_000, partial: { _ in })
        #expect(seenExactSign.withLock { $0 } == 1)
    }
    @Test("PaymentGuard honors explicit nonceSettled=false on exact and fails closed on nil baseline")
    func paymentGuardP0Invariants() {
        let start = Date(timeIntervalSince1970: 1_000)
        let exact = SurplusPaymentGuard(address: Self.sampleFrom, amount: Amount(units: 100_000), beforeUsdc: Amount(units: 500_000), submittedAt: start, timeoutSeconds: 120, scheme: "exact", nonce: "0xdead")
        #expect(exact.evaluate(usdc: Amount(units: 350_000), nonceSettled: false, now: start.addingTimeInterval(50)) == .stillPending)
        #expect(exact.evaluate(usdc: Amount(units: 350_000), nonceSettled: false, now: start.addingTimeInterval(150)) == .expiredUnchanged)
        let blind = SurplusPaymentGuard(address: Self.sampleFrom, amount: Amount(units: 100_000), beforeUsdc: nil, submittedAt: start, timeoutSeconds: 120)
        #expect(blind.evaluate(usdc: Amount(units: 500_000), nonceSettled: nil, now: start.addingTimeInterval(9_999)) == .stillPending)
        #expect(blind.evaluate(usdc: Amount(units: 500_000), nonceSettled: false, now: start.addingTimeInterval(150)) == .expiredUnchanged)
    }

    @Test("SurplusModel discount comparator is a strict weak ordering and transitive")
    func surplusDiscountSortIsStrictWeakOrderingAndTransitive() {
        func model(_ id: String, name: String, discount: Double?) -> SurplusModel {
            SurplusModel(id: id, name: name, provider: "Test", context: 128_000, inputPerMillion: 1, outputPerMillion: 2, bestDiscountPct: discount)
        }
        let a = model("a", name: "Z", discount: 10.0)
        let b = model("b", name: "M", discount: 9.6)
        let c = model("c", name: "A", discount: 9.2)
        let bLower = model("b-lower", name: "m", discount: 9.6)
        let bAltID = model("a-id", name: "M", discount: 9.6)
        let nilModel = model("nil-1", name: "Beta", discount: nil)
        let nanModel = model("nan-1", name: "Alpha", discount: .nan)

        let all = [a, b, c, bLower, bAltID, nilModel, nanModel]
        for x in all {
            #expect(!SurplusModel.isOrderedBefore(x, x))
            for y in all {
                let xy = SurplusModel.isOrderedBefore(x, y)
                let yx = SurplusModel.isOrderedBefore(y, x)
                #expect(!(xy && yx))
                for z in all {
                    let yz = SurplusModel.isOrderedBefore(y, z)
                    let xz = SurplusModel.isOrderedBefore(x, z)
                    if xy && yz { #expect(xz) }
                    let eqXY = !xy && !yx
                    let eqYZ = !yz && !SurplusModel.isOrderedBefore(z, y)
                    if eqXY && eqYZ {
                        #expect(!xz && !SurplusModel.isOrderedBefore(z, x))
                    }
                }
            }
        }

        // Exact failure triple from Finding #15 must sort identically across all 6 permutations.
        let permutations: [[SurplusModel]] = [
            [a, b, c], [a, c, b], [b, a, c], [b, c, a], [c, a, b], [c, b, a],
        ]
        for input in permutations {
            #expect(SurplusModel.sortByBestDiscount(input).map(\.id) == ["a", "b", "c"])
        }

        // Finite discounts rank ahead of nil/NaN; equal discounts break ties by case-insensitive name, exact name, then id.
        let sortedAll = SurplusModel.sortByBestDiscount([nanModel, nilModel, c, bLower, b, bAltID, a])
        #expect(sortedAll.map(\.id) == ["a", "a-id", "b", "b-lower", "c", "nan-1", "nil-1"])
    }

    @Test("Surplus.openStream enables true SSE streaming with stream_options and captures receipt headers before body reads")
    func openStreamSendsStreamTrueAndCapturesReceiptHeaders() async throws {
        let seenBody = Mutex<Data?>(nil)
        let sse = "data: {\"id\":\"cmpl-1\",\"model\":\"anthropic/claude-sonnet-4\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":6,\"completion_tokens\":2},\"buyer_cost_micro\":900}\n\ndata: [DONE]\n\n"
        let transport: SurplusTransport = { req in
            seenBody.withLock { $0 = req.body }
            return SurplusResponse(
                status: 200,
                headers: [
                    "content-type": "text/event-stream",
                    "x-request-id": "req_door_stream_1",
                    "x-si-served-by": "seller-beta",
                    "x-si-provider-family": "anthropic",
                    "x-si-privacy-level": "zero_retention",
                    "x-si-buyer-cost-micro": "900",
                ],
                body: Self.stream(sse)
            )
        }
        let client = Surplus(auth: .key("inf_test"), transport: transport)
        let body = Data(#"{"model":"anthropic/claude-sonnet-4","messages":[{"role":"user","content":"hi"}]}"#.utf8)
        let (res, receipt) = try await client.openStream(
            body: body,
            chat: SurplusChat(model: "anthropic/claude-sonnet-4", pays: .key, privacyLevel: .zeroRetention, requireZDR: true)
        )
        #expect(receipt.requestID == "req_door_stream_1" && receipt.servedBy == "seller-beta" && receipt.privacyLevel == "zero_retention" && receipt.buyerCostMicro == 900)
        let rawSentBody = try #require(seenBody.withLock { $0 })
        let sentObj = try #require(try JSONSerialization.jsonObject(with: rawSentBody) as? [String: Any])
        #expect(sentObj["stream"] as? Bool == true)
        #expect((sentObj["stream_options"] as? [String: Any])?["include_usage"] as? Bool == true)
        #expect(sentObj["min_privacy"] as? String == "zero_retention")
        var collected = Data()
        for try await chunk in res.body { collected.append(chunk) }
        #expect(String(decoding: collected, as: UTF8.self).contains("[DONE]"))
    }

    @Test("SurplusDoorSSEFilter restores split PII aliases in text and reasoning but never inside tool_calls")
    func surplusDoorSSEFilterRestoresTextOnlyAndPreservesToolCalls() throws {
        var map = RedactionMap()
        let (masked, _) = map.mask("Contact Alice at alice@example.com", privateTerms: ["Alice"])
        #expect(masked.contains("[ENTITY_1]") && masked.contains("[EMAIL_1]"))
        var filter = SurplusDoorSSEFilter(redactionMap: map)
        let part1 = Data("data: {\"id\":\"s1\",\"model\":\"anthropic/claude-sonnet-4\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hello [ENTI\",\"reasoning_content\":\"Check [EM\"}}]}\n\n".utf8)
        let part2 = Data("data: {\"id\":\"s1\",\"model\":\"anthropic/claude-sonnet-4\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"TY_1]!\",\"reasoning_content\":\"AIL_1]\",\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"lookup\",\"arguments\":\"{\\\"name\\\":\\\"[ENTITY_1]\\\",\\\"email\\\":\\\"[EMAIL_1]\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":5},\"buyer_cost_micro\":1400,\"list_cost_micro\":7000}\n\ndata: [DONE]\n\n".utf8)
        let out1 = String(decoding: try filter.push(part1), as: UTF8.self)
        let out2 = String(decoding: try filter.push(part2), as: UTF8.self)
        let combined = out1 + out2
        #expect(combined.contains("Hello ") && combined.contains("Alice!"))
        #expect(combined.contains("Check ") && combined.contains("alice@example.com"))
        #expect(combined.contains(#"\"name\":\"[ENTITY_1]\""#) && combined.contains(#"\"email\":\"[EMAIL_1]\""#))
        #expect(filter.sawDone && filter.sawOutput && filter.restoredCount == 2 && filter.finishReason == "tool_calls")
        #expect(filter.inlineBuyerCostMicro == 1400 && filter.inlineListCostMicro == 7000 && filter.usageJSON != nil)

        // Trailing non-alias prefix must flush before [DONE], and oversized lines must throw lineTooLong.
        var flushFilter = SurplusDoorSSEFilter(redactionMap: map)
        let pendingPrefix = Data("data: {\"id\":\"s2\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"wait [EN\"}}]}\n\ndata: [DONE]\n\n".utf8)
        let flushed = String(decoding: try flushFilter.push(pendingPrefix), as: UTF8.self)
        #expect(flushed.contains("wait ") && flushed.contains("[EN") && flushed.contains("[DONE]"))
        var oversized = SurplusDoorSSEFilter(redactionMap: nil)
        #expect(throws: SurplusDoorSSEFilter.LimitError.lineTooLong) {
            _ = try oversized.push(Data(repeating: 0x41, count: SurplusDoorSSEFilter.maxLineBytes + 1))
        }
    }
}
