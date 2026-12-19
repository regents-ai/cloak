@testable import CloakChat
import Foundation
import Synchronization
import Testing
/// Proof before sending and money, for Venice: stand-in transport, test-only keys/signers, never the network.
struct VeniceTests {
    final class StandIn: Sendable {
        let requests = Mutex<[VeniceRequest]>([])
        let answer: @Sendable (VeniceRequest) -> (status: Int, headers: [String: String], body: String)
        init(answer: @escaping @Sendable (VeniceRequest) -> (status: Int, headers: [String: String], body: String)) { self.answer = answer }
        var transport: VeniceTransport {
            { request throws(VeniceUnreachable) in
                self.requests.withLock { $0.append(request) }
                let (status, headers, body) = self.answer(request)
                return VeniceResponse(status: status, headers: headers, body: AsyncThrowingStream { c in c.yield(Data(body.utf8)); c.finish() })
            }
        }
        var sent: [VeniceRequest] { requests.withLock { $0 } }
    }
    static let list = #"""
        {"data":[
        {"id":"llama-3.3-70b","type":"text","model_spec":{"name":"Llama 3.3 70B","privacy":"private","offline":false,"availableContextTokens":131072,"capabilities":{"supportsTeeAttestation":false,"supportsE2EE":false},"pricing":{"input":{"usd":0.7,"diem":0.7},"output":{"usd":2.8,"diem":2.8}}}},
        {"id":"e2ee-glm-5-3-flash","type":"text","model_spec":{"name":"GLM 5.3 Flash","privacy":"private","offline":false,"availableContextTokens":131072,"capabilities":{"supportsTeeAttestation":true,"supportsE2EE":true},"pricing":{"input":{"usd":0.16,"diem":0.16},"output":{"usd":0.54,"diem":0.54}}}},
        {"id":"gemini-4-carbon","type":"text","model_spec":{"name":"Gemini 4 Carbon","privacy":"anonymized","offline":false,"availableContextTokens":1000000,"capabilities":{"supportsTeeAttestation":false,"supportsE2EE":false},"pricing":{"input":{"usd":2.5,"diem":2.5},"output":{"usd":12.5,"diem":12.5}}}},
        {"id":"gemma-4-uncensored","type":"text","model_spec":{"name":"Gemma 4 Uncensored","privacy":"private","offline":false,"availableContextTokens":131072,"capabilities":{"supportsTeeAttestation":false,"supportsE2EE":false},"pricing":{"input":{"usd":0.1625,"diem":0.1625},"output":{"usd":0.5,"diem":0.5}},"deprecation":{"autoRemap":true,"date":"2026-12-01T00:00:00.000Z","removesAt":"2026-12-01T00:00:00.000Z","replacementModelId":"glm-5-3-flash-uncensored"}}},
        {"id":"resting","type":"text","model_spec":{"name":"Resting","privacy":"private","offline":true,"availableContextTokens":32768,"capabilities":{"supportsTeeAttestation":false,"supportsE2EE":false},"pricing":{"input":{"usd":0.1,"diem":0.1},"output":{"usd":0.2,"diem":0.2}}}}
        ],"object":"list","type":"text"}
        """#
    static func stream(model: String) -> String {
        [
            #"{"id":"c","model":"\#(model)","choices":[{"index":0,"delta":{"role":"assistant","content":"pong"},"finish_reason":"stop"}]}"#,
            #"{"id":"c","model":"\#(model)","choices":[],"usage":{"prompt_tokens":9,"completion_tokens":1,"total_tokens":10},"cost":{"usd":0.00001,"diem":0}}"#,
            "[DONE]",
        ].map { "data: \($0)\n\n" }.joined()
    }
    static func venice(_ request: VeniceRequest) -> (status: Int, headers: [String: String], body: String) {
        if request.url.path == "/api/v1/models" { return (200, [:], list) }
        let model = (try? JSONSerialization.jsonObject(with: request.body ?? Data()) as? [String: Any])?["model"] as? String ?? ""
        return (200, [:], stream(model: model))
    }
    static func ask(_ venice: Venice, _ chat: VeniceChat, earlier: Bool = false) async throws(VeniceStop) -> VeniceAnswer {
        let turn = Turn(original: "now, as written", reworded: "now, reworded")
        let turns = earlier ? [Turn(original: "first, as written", reworded: "first, reworded", answer: "first answer"), turn] : [turn]
        return try await venice.ask(chat, turn: turn.id, in: Conversation(turns: turns), partial: { _ in })
    }
    static let refusals: [(VeniceChat, VeniceStop.Kind)] = [
        (VeniceChat(model: "retired-long-ago", tier: .private), .gone), (VeniceChat(model: "gemma-4-uncensored", tier: .private), .gone),
        (VeniceChat(model: "llama-3.3-70b", tier: .tee), .tierChanged), (VeniceChat(model: "e2ee-glm-5-3-flash", tier: .private), .tierChanged),
        (VeniceChat(model: "gemini-4-carbon", tier: .private), .tierChanged), (VeniceChat(model: "resting", tier: .private), .busy),
    ]
    @Test(arguments: refusals)
    func chatWhoseModelMovedSendsNothing(chat: VeniceChat, kind: VeniceStop.Kind) async throws {
        let standIn = StandIn(answer: Self.venice)
        let stop = await #expect(throws: VeniceStop.self) { try await Self.ask(Venice(auth: .key("sk-test"), transport: standIn.transport), chat) }
        #expect(stop?.kind == kind); #expect(stop?.sent == false); #expect(standIn.sent.map(\.description) == ["GET /api/v1/models"]); #expect(standIn.sent.first?.headers == [:])
    }
    @Test func chatCarriesExactlyItsFields() async throws {
        let standIn = StandIn(answer: Self.venice)
        let answer = try await Self.ask(Venice(auth: .key("sk-test"), transport: standIn.transport), VeniceChat(model: "llama-3.3-70b", tier: .private), earlier: true)
        #expect(answer.text == "pong")
        let chat = try #require(standIn.sent.last)
        #expect(chat.method == "POST"); #expect(chat.url.absoluteString == "https://api.venice.ai/api/v1/chat/completions")
        #expect(chat.headers == ["authorization": "Bearer sk-test", "content-type": "application/json"])
        #expect(String(decoding: try #require(chat.body), as: UTF8.self) == #"{"messages":[{"content":"first, reworded","role":"user"},{"content":"first answer","role":"assistant"},{"content":"now, reworded","role":"user"}],"model":"llama-3.3-70b","stream":true,"stream_options":{"include_usage":true},"venice_parameters":{"enable_web_search":"off","include_venice_system_prompt":false,"strip_thinking_response":true}}"#)
    }
    @Test(arguments: [400, 401, 402, 403, 404, 413, 429, 500, 503])
    func keyNeverInAStop(status: Int) async throws {
        let key = "VENICE-INFERENCE-KEY-test-only"
        let quoting = #"{"error":{"message":"bad key \#(key)","code":"\#(key)"},"code":"\#(key)","details":"\#(key)"}"#
        let standIn = StandIn { $0.url.path == "/api/v1/models" ? (200, [:], Self.list) : (status, ["x-echo": key], quoting) }
        let venice = Venice(auth: .key(key), transport: standIn.transport)
        let asked = await #expect(throws: VeniceStop.self) { try await Self.ask(venice, VeniceChat(model: "llama-3.3-70b", tier: .private)) }
        let checked = await #expect(throws: VeniceStop.self) { try await venice.account() }
        for stop in [asked, checked] {
            let s = try #require(stop)
            for words in [s.text, s.kind.words, String(describing: s), String(reflecting: s)] { #expect(!words.contains(key)) }
        }
        for req in standIn.sent { #expect(!String(describing: req).contains(key)); #expect(!String(reflecting: req).contains(key)) }
        #expect(!String(describing: venice.auth).contains(key)); #expect(!String(reflecting: venice.auth).contains(key))
    }
    @Test func keyNeverInAStopMidway() async throws {
        let key = "VENICE-INFERENCE-KEY-test-only"
        let standIn = StandIn { $0.url.path == "/api/v1/models" ? (200, [:], Self.list) : (200, [:], #"data: {"error":{"message":"\#(key)","type":"\#(key)","code":"\#(key)","param":null}}"# + "\n\ndata: [DONE]\n\n") }
        let stop = await #expect(throws: VeniceStop.self) { try await Self.ask(Venice(auth: .key(key), transport: standIn.transport), VeniceChat(model: "llama-3.3-70b", tier: .private)) }
        #expect(stop?.kind == .failed); #expect(stop.map { !String(reflecting: $0).contains(key) } == true)
    }
    static let address = "0x1234567890AbcdEF1234567890aBcdef12345678"
    static let signature = "0x" + String(repeating: "5a", count: 65)
    @Test func signInIsVenicesExample() async throws {
        let signed = Mutex<[String]>([])
        let signer = VeniceSigner(address: Self.address, personal: { m in signed.withLock { $0.append(m) }; return Self.signature }, typed: { _ in Issue.record("a sign-in signs no typed data"); return "" })
        let header = try await VeniceWallet.signIn(for: URL(string: "https://api.venice.ai/api/v1/chat/completions")!, signer: signer, now: Date(timeIntervalSince1970: 1_795_176_000), nonce: "8f3b2c1d0e9a8b7c6d5e4f3a2b1c0d9e")
        #expect(signed.withLock { $0 } == ["api.venice.ai wants you to sign in with your Ethereum account:\n0x1234567890AbcdEF1234567890aBcdef12345678\n\nSign in to Venice AI\n\nURI: https://api.venice.ai/api/v1/chat/completions\nVersion: 1\nChain ID: 8453\nNonce: 8f3b2c1d0e9a8b7c6d5e4f3a2b1c0d9e\nIssued At: 2026-11-20T12:00:00.000Z\nExpiration Time: 2026-11-20T12:05:00.000Z"])
        let json = #"{"domain":"api.venice.ai","address":"0x1234567890AbcdEF1234567890aBcdef12345678","statement":"Sign in to Venice AI","uri":"https://api.venice.ai/api/v1/chat/completions","version":"1","nonce":"8f3b2c1d0e9a8b7c6d5e4f3a2b1c0d9e","issuedAt":"2026-11-20T12:00:00.000Z","expirationTime":"2026-11-20T12:05:00.000Z","chainId":"eip155:8453","type":"eip191","signature":"\#(Self.signature)"}"#
        #expect(header == Data(json.utf8).base64EncodedString())
    }
    static func terms(base: String) -> String {
        #"{"x402Version":2,"accepts":[{"scheme":"exact","network":"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp","amount":"5000000","asset":"EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v","payTo":"8qUL23aSj7mDWdoLMXGHFvnVCT9wd7jXcysiekroADEL","maxTimeoutSeconds":300,"extra":{"feePayer":"BFK9TLC3edb13K6v4YyH3DwPb5DSUpkWvb7XnqCL9b4F"}},\#(base)]}"#
    }
    static let base = #"{"scheme":"exact","network":"eip155:8453","amount":"5000000","asset":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913","payTo":"0x2670B922ef37C7Df47158725C0CC407b5382293F","maxTimeoutSeconds":300,"extra":{"name":"USD Coin","version":"2"}}"#
    @Test func topUpPaysExactlyAsVenicesExample() async throws {
        let standIn = StandIn { $0.headers["payment-signature"] == nil ? (402, [:], Self.terms(base: Self.base)) : (200, [:], #"{"success":true,"data":{"walletAddress":"\#(Self.address)","amountCredited":5,"newBalance":17.5,"paymentId":"payment_1"}}"#) }
        let typed = Mutex<[Data]>([])
        let signer = VeniceSigner(address: Self.address, personal: { _ in Issue.record("a top-up signs no sign-in"); return "" }, typed: { d in typed.withLock { $0.append(d) }; return Self.signature })
        let venice = Venice(auth: .wallet(signer), transport: standIn.transport, now: { Date(timeIntervalSince1970: 1_795_219_200) }, random: { Array(repeating: 0xab, count: $0) })
        let terms = try await venice.topUpTerms()
        let taken = try await venice.topUp(Amount(units: 5_000_000), on: terms, by: signer)
        #expect(taken == VeniceTopUp(credited: 5, balance: Decimal(string: "17.5")!))
        let nonce = "0x" + String(repeating: "ab", count: 32)
        let authorization = #"{"from":"0x1234567890AbcdEF1234567890aBcdef12345678","to":"0x2670B922ef37C7Df47158725C0CC407b5382293F","value":"5000000","validAfter":"1795218600","validBefore":"1795219500","nonce":"\#(nonce)"}"#
        #expect(typed.withLock { $0.map { String(decoding: $0, as: UTF8.self) } } == [#"{"types":{"EIP712Domain":[{"name":"name","type":"string"},{"name":"version","type":"string"},{"name":"chainId","type":"uint256"},{"name":"verifyingContract","type":"address"}],"TransferWithAuthorization":[{"name":"from","type":"address"},{"name":"to","type":"address"},{"name":"value","type":"uint256"},{"name":"validAfter","type":"uint256"},{"name":"validBefore","type":"uint256"},{"name":"nonce","type":"bytes32"}]},"primaryType":"TransferWithAuthorization","domain":{"name":"USD Coin","version":"2","chainId":8453,"verifyingContract":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"},"message":\#(authorization)}"#])
        let payment = #"{"x402Version":2,"scheme":"exact","network":"base","payload":{"signature":"\#(Self.signature)","authorization":\#(authorization)}}"#
        #expect(standIn.sent.map(\.headers) == [[:], ["payment-signature": Data(payment.utf8).base64EncodedString()]])
        #expect(standIn.sent.allSatisfy { $0.body == nil && $0.url.absoluteString == "https://api.venice.ai/api/v1/x402/top-up" })
    }
    @Test(arguments: [
        #"{"scheme":"exact","network":"eip155:1","amount":"5000000","asset":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913","payTo":"0x2670B922ef37C7Df47158725C0CC407b5382293F","maxTimeoutSeconds":300,"extra":{"name":"USD Coin","version":"2"}}"#,
        #"{"scheme":"exact","network":"eip155:8453","amount":"5000000","asset":"0x0000000000000000000000000000000000000001","payTo":"0x2670B922ef37C7Df47158725C0CC407b5382293F","maxTimeoutSeconds":300,"extra":{"name":"USD Coin","version":"2"}}"#,
        #"{"scheme":"upto","network":"eip155:8453","amount":"5000000","asset":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913","payTo":"0x2670B922ef37C7Df47158725C0CC407b5382293F","maxTimeoutSeconds":300,"extra":{"name":"USD Coin","version":"2"}}"#,
        #"{"scheme":"exact","network":"eip155:8453","amount":"5000000","asset":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913","payTo":"0x0000000000000000000000000000000000000000","maxTimeoutSeconds":300,"extra":{"name":"USD Coin","version":"2"}}"#,
    ])
    func topUpTakesOnlyBaseUSDC(entry: String) async throws {
        let standIn = StandIn { _ in (402, [:], Self.terms(base: entry)) }
        let stop = await #expect(throws: VeniceStop.self) { try await Venice(auth: .key("sk-test"), transport: standIn.transport).topUpTerms() }
        #expect(stop?.kind == .notUSDC); #expect(standIn.sent.count == 1)
    }
    static let challenge = #"{"x402Version":2,"error":"Authentication required","resource":{"url":"https://api.venice.ai/api/v1/chat/completions","description":"Venice API","mimeType":"application/json"},"accepts":[{"scheme":"exact","network":"eip155:8453","amount":"10000000","asset":"0x833589fcd6edb6e08f4c7c32d4f71b54bda02913","payTo":"0x2670b922ef37c7df47158725c0cc407b5382293f","maxTimeoutSeconds":300,"extra":{"name":"USD Coin","version":"2"}},{"scheme":"exact","network":"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp","amount":"10000000","asset":"EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v","payTo":"8qUL23aSj7mDWdoLMXGHFvnVCT9wd7jXcysiekroADEL","maxTimeoutSeconds":300,"extra":{"name":"USD Coin","version":"2","feePayer":"BFK9TLC3edb13K6v4YyH3DwPb5DSUpkWvb7XnqCL9b4F"}}],"extensions":{"sign-in-with-x":{"info":{"domain":"api.venice.ai","uri":"https://api.venice.ai/api/v1/chat/completions","version":"1","nonce":"02a34e25e4c4c78eba36bdd0be6642bb","issuedAt":"2026-11-20T22:57:45.626Z","expirationTime":"2026-11-20T23:02:45.626Z","statement":"Sign in to Venice AI"},"supportedChains":[{"chainId":"eip155:8453","type":"eip191"},{"chainId":"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp","type":"ed25519"}],"schema":{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"domain":{"type":"string"},"address":{"type":"string"},"statement":{"type":"string"},"uri":{"type":"string","format":"uri"},"version":{"type":"string"},"chainId":{"type":"string"},"type":{"type":"string"},"nonce":{"type":"string"},"issuedAt":{"type":"string","format":"date-time"},"expirationTime":{"type":"string","format":"date-time"},"notBefore":{"type":"string","format":"date-time"},"requestId":{"type":"string"},"resources":{"type":"array","items":{"type":"string","format":"uri"}},"signature":{"type":"string"}},"required":["domain","address","uri","version","chainId","type","nonce","issuedAt","signature"]}}},"authOptions":{"apiKey":{"header":"Authorization: Bearer YOUR_API_KEY","getKey":"https://venice.ai/settings/api","docs":"https://docs.venice.ai/api-reference"},"x402Wallet":{"header":"SIGN-IN-WITH-X","legacyHeader":"X-Sign-In-With-X","topUp":"POST /api/v1/x402/top-up","docs":"https://docs.venice.ai/api-reference/endpoint/x402/top-up"}}}"#
    @Test func challengeIsNeverNoBalance() async throws {
        let signer = VeniceSigner(address: Self.address, personal: { _ in Self.signature }, typed: { _ in Issue.record("nothing here pays"); return "" })
        for (auth, kind) in [(VeniceAuth.key("sk-test"), VeniceStop.Kind.key), (.wallet(signer), .signIn)] {
            for (body, expected) in [(Self.challenge, kind), (#"{"error":"Insufficient balance","code":"INSUFFICIENT_BALANCE"}"#, .noBalance)] {
                let standIn = StandIn { $0.url.path == "/api/v1/models" ? (200, [:], Self.list) : (402, [:], body) }
                let venice = Venice(auth: auth, transport: standIn.transport)
                let asked = await #expect(throws: VeniceStop.self) { try await Self.ask(venice, VeniceChat(model: "llama-3.3-70b", tier: .private)) }
                let checked = await #expect(throws: VeniceStop.self) { try await venice.account() }
                #expect(asked?.kind == expected); #expect(checked?.kind == expected)
            }
        }
    }
    @Test func realTopUpTermsRead() async throws {
        let terms = #"{"x402Version":2,"accepts":[{"scheme":"exact","network":"eip155:8453","amount":"5000000","asset":"0x833589fcd6edb6e08f4c7c32d4f71b54bda02913","payTo":"0x2670b922ef37c7df47158725c0cc407b5382293f","maxTimeoutSeconds":300,"extra":{"name":"USD Coin","version":"2"}},{"scheme":"exact","network":"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp","amount":"5000000","asset":"EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v","payTo":"8qUL23aSj7mDWdoLMXGHFvnVCT9wd7jXcysiekroADEL","maxTimeoutSeconds":300,"extra":{"name":"USD Coin","version":"2","feePayer":"BFK9TLC3edb13K6v4YyH3DwPb5DSUpkWvb7XnqCL9b4F"}}]}"#
        let standIn = StandIn { _ in (402, ["payment-required": Data(terms.utf8).base64EncodedString()], terms) }
        let read = try await Venice(auth: .key("sk-test"), transport: standIn.transport).topUpTerms()
        #expect(read == VeniceTopUpTerms(payTo: "0x2670b922ef37c7df47158725c0cc407b5382293f", least: Amount(units: 5_000_000), timeout: 300, name: "USD Coin", version: "2"))
    }
    @Test func topUpRefusesBelowMinimumWithoutSigning() async {
        let signed = Mutex(false), standIn = StandIn { _ in (200, [:], "{}") }
        let signer = VeniceSigner(address: Self.address, personal: { _ in "" }, typed: { _ in signed.withLock { $0 = true }; return Self.signature })
        let terms = VeniceTopUpTerms(payTo: "0x2670B922ef37C7Df47158725C0CC407b5382293F", least: Amount(units: 5_000_000), timeout: 300, name: "USD Coin", version: "2")
        let stop = await #expect(throws: VeniceStop.self) { try await Venice(auth: .wallet(signer), transport: standIn.transport).topUp(Amount(units: 1_000_000), on: terms, by: signer) }
        #expect(stop?.kind == .belowLeast); #expect(stop?.sent == false); #expect(!signed.withLock { $0 }); #expect(standIn.sent.isEmpty)
    }
    @Test func topUpSigningFailureMarksNothingSent() async {
        struct SignBoom: Error {}
        let standIn = StandIn { _ in (200, [:], "{}") }, signer = VeniceSigner(address: Self.address, personal: { _ in "" }, typed: { _ in throw SignBoom() })
        let terms = VeniceTopUpTerms(payTo: "0x2670B922ef37C7Df47158725C0CC407b5382293F", least: Amount(units: 5_000_000), timeout: 300, name: "USD Coin", version: "2")
        let stop = await #expect(throws: VeniceStop.self) { try await Venice(auth: .wallet(signer), transport: standIn.transport).topUp(Amount(units: 5_000_000), on: terms, by: signer) }
        #expect(stop?.kind == .signing); #expect(stop?.sent == false); #expect(standIn.sent.isEmpty)
    }
    @Test(arguments: [(400, VeniceStop.Kind.paymentRefused), (402, VeniceStop.Kind.paymentRefused), (500, VeniceStop.Kind.failed), (503, VeniceStop.Kind.failed)])
    func topUpHttpFailuresMarkSentTrue(status: Int, expected: VeniceStop.Kind) async {
        let standIn = StandIn { _ in (status, [:], #"{"error":"nope"}"#) }, signer = VeniceSigner(address: Self.address, personal: { _ in "" }, typed: { _ in Self.signature })
        let terms = VeniceTopUpTerms(payTo: "0x2670B922ef37C7Df47158725C0CC407b5382293F", least: Amount(units: 5_000_000), timeout: 300, name: "USD Coin", version: "2")
        let stop = await #expect(throws: VeniceStop.self) { try await Venice(auth: .wallet(signer), transport: standIn.transport).topUp(Amount(units: 5_000_000), on: terms, by: signer) }
        #expect(stop?.kind == expected); #expect(stop?.sent == true)
    }
    @Test func midStreamDropMarksSentTrue() async {
        struct Drop: Error {}
        let venice = Venice(auth: .key("sk-test")) { req in
            if req.url.path == "/api/v1/models" { return VeniceResponse(status: 200, headers: [:], body: AsyncThrowingStream { c in c.yield(Data(Self.list.utf8)); c.finish() }) }
            return VeniceResponse(status: 200, headers: [:], body: AsyncThrowingStream { c in c.yield(Data("data: {\"choices\":[{\"delta\":{\"content\":\"half\"}}]}\n\n".utf8)); c.finish(throwing: Drop()) })
        }
        let stop = await #expect(throws: VeniceStop.self) { try await Self.ask(venice, VeniceChat(model: "llama-3.3-70b", tier: .private)) }
        #expect(stop?.kind == .unreachable); #expect(stop?.sent == true)
    }
    @Test func topUpGuardStaysPendingWhenBalancesUnchangedBeforeExpiry() throws {
        let start = Date(timeIntervalSince1970: 1_800_000_000)
        let guardState = VeniceTopUpGuard(address: "0x1111111111111111111111111111111111111111", amount: Amount(units: 5_000_000), beforeUsdc: Amount(units: 20_000_000), beforeCredit: 1.50, submittedAt: start, timeoutSeconds: 300)
        #expect(guardState.evaluate(usdc: Amount(units: 20_000_000), credit: 1.50, now: start.addingTimeInterval(15)) == .stillPending)
        #expect(guardState.evaluate(usdc: Amount(units: 20_000_000), credit: 1.50, now: start.addingTimeInterval(320)) == .stillPending)
        #expect(guardState.evaluate(usdc: Amount(units: 19_990_000), credit: 1.50, now: start.addingTimeInterval(20)) == .stillPending)
        #expect(guardState.evaluate(usdc: Amount(units: 20_000_000), credit: 1.51, now: start.addingTimeInterval(20)) == .stillPending)
        #expect(guardState.evaluate(usdc: Amount(units: 15_000_000), credit: 1.50, now: start.addingTimeInterval(20)) == .stillPending)
        #expect(guardState.evaluate(usdc: Amount(units: 20_000_000), credit: 6.50, now: start.addingTimeInterval(20)) == .stillPending)
        #expect(guardState.evaluate(usdc: Amount(units: 20_000_000), credit: 1.50, now: start.addingTimeInterval(330)) == .stillPending)
        #expect(try JSONDecoder().decode(VeniceTopUpGuard.self, from: JSONEncoder().encode(guardState)) == guardState)
        let blind = VeniceTopUpGuard(address: "0x1111111111111111111111111111111111111111", amount: Amount(units: 5_000_000), beforeUsdc: nil, beforeCredit: nil, submittedAt: start, timeoutSeconds: 300)
        #expect(blind.evaluate(usdc: Amount(units: 20_000_000), credit: nil, now: start.addingTimeInterval(9_999)) == .stillPending)
        #expect(UnifiedBalanceSummary.microUSD(fromDecimal: Decimal(string: "10000000000000")!) == 10_000_000_000_000_000_000)
        #expect(UnifiedBalanceSummary.microUSD(fromDecimal: Decimal.greatestFiniteMagnitude) == UInt64.max)
        #expect(UnifiedBalanceSummary.microUSD(fromDollars: 1e30) == UInt64.max)
    }

    @Test func modelsDecodeRichCapabilitiesAndDefaultCleanly() async throws {
        let rich = #"""
            {"data":[
            {"id":"qwen-coder-tee","type":"text","model_spec":{"name":"Qwen Coder TEE","privacy":"private","offline":false,"availableContextTokens":131072,"capabilities":{"supportsTeeAttestation":true,"supportsFunctionCalling":true,"supportsReasoning":true,"supportsVision":false,"optimizedForCode":true},"pricing":{"input":{"usd":0.2},"output":{"usd":0.8}}}},
            {"id":"minimal-priv","type":"text","model_spec":{"name":"Minimal Private","privacy":"private","offline":false,"availableContextTokens":32768,"capabilities":{"supportsTeeAttestation":false},"pricing":{"input":{"usd":0.1},"output":{"usd":0.4}}}}
            ]}
            """#
        let standIn = StandIn { _ in (200, [:], rich) }
        let models = try await Venice.models(transport: standIn.transport)
        #expect(models.count == 2)
        let coder = try #require(models.first { $0.id == "qwen-coder-tee" })
        #expect(coder.tier == .tee && coder.capabilities == VeniceModel.Capabilities(functionCalling: true, reasoning: true, vision: false, code: true))
        let minimal = try #require(models.first { $0.id == "minimal-priv" })
        #expect(minimal.tier == .private && minimal.capabilities == VeniceModel.Capabilities())
    }

    @Test func prepareDoorBodyPreservesToolsAndReasoningAndForcesWebSearchOff() throws {
        let raw = Data(#"{"model":"qwen-coder-tee","messages":[{"role":"user","content":"hi"}],"tools":[{"type":"function","function":{"name":"read_file"}}],"tool_choice":"auto","reasoning_effort":"high","venice_parameters":{"enable_web_search":"on","custom_flag":true}}"#.utf8)
        let streamed = try Venice.prepareDoorBody(raw, stream: true)
        let obj = try #require(try JSONSerialization.jsonObject(with: streamed) as? [String: Any])
        #expect(obj["stream"] as? Bool == true)
        #expect((obj["stream_options"] as? [String: Any])?["include_usage"] as? Bool == true)
        #expect(obj["reasoning_effort"] as? String == "high")
        #expect(obj["tool_choice"] as? String == "auto")
        #expect((obj["tools"] as? [[String: Any]])?.count == 1)
        let vp = try #require(obj["venice_parameters"] as? [String: Any])
        #expect(vp["enable_web_search"] as? String == "off")
        #expect(vp["include_venice_system_prompt"] as? Bool == false)
        #expect(vp["custom_flag"] as? Bool == true)
        let nonStream = try Venice.prepareDoorBody(raw, stream: false)
        let nsObj = try #require(try JSONSerialization.jsonObject(with: nonStream) as? [String: Any])
        #expect(nsObj["stream"] as? Bool == false && nsObj["stream_options"] == nil)
    }

    @Test func veniceStreamStreamsChunksAndCapturesBalanceHeader() async throws {
        let sse = Self.stream(model: "llama-3.3-70b")
        let standIn = StandIn { _ in (200, ["content-type": "text/event-stream", "x-balance-remaining": "4.25"], sse) }
        let seenHeaders = Mutex<([String: String], Bool)?>(nil)
        let seenBytes = Mutex(Data())
        let hdrs = try await Venice(auth: .key("sk-test"), transport: standIn.transport).stream(
            body: Data(#"{"model":"llama-3.3-70b","messages":[{"role":"user","content":"hi"}]}"#.utf8),
            onHeaders: { h, isJSON in seenHeaders.withLock { $0 = (h, isJSON) } },
            onChunk: { chunk in seenBytes.withLock { $0.append(chunk) } }
        )
        #expect(hdrs["x-balance-remaining"] == "4.25")
        let captured = try #require(seenHeaders.withLock { $0 })
        #expect(captured.1 == false && captured.0["x-balance-remaining"] == "4.25")
        #expect(String(decoding: seenBytes.withLock { $0 }, as: UTF8.self).contains("[DONE]"))
        let sentReq = try #require(standIn.sent.first)
        #expect(sentReq.headers["accept"] == "text/event-stream, application/json")
    }
}
