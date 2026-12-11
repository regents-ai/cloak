import CloakChat
import CryptoKit
import Foundation
import Testing

/// Phala through the pinned helper: a stand-in script, pinned as the real one
/// is, keeps the line Cloak writes and answers as the real helper does. A
/// test-only key and folder; never the keychain, never the network.
struct PhalaTests {
    static let proof = #"{"passed_at":1795125440,"keyset_digest":"aa","not_after":1795211840,"tls_key_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","app_id":"app","compose_sha256":"cc","repo_url":"https://github.com/x/y","repo_commit":"0123456789abcdef"}"#
    static let reply = #"{"choices":[{"index":0,"message":{"role":"assistant","content":"pong"},"finish_reason":"stop"}]}"#
    static let receipt = #"{"id":"r-1","served_at":1795125441,"key_id":"k","request_sha256":"11","response_sha256":"22","upstream":[{"session_id":"s","model_id":"qwen/qwen3.8-27b","host":"gpu.example","tee_source":"intel-tdx"}]}"#

    /// Runs `body` against a fake helper that prints `answer`, then hands back the line Cloak wrote.
    func withHelper(answering answer: String, _ body: (Near) async throws -> Void) async throws -> [String: Any] {
        let folder = URL(filePath: "/tmp").appending(path: "cloak-phala-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: folder) }
        let kept = folder.appending(path: "line"), helper = folder.appending(path: "cloak-near")
        let script = "#!/bin/sh\nIFS= read -r line\nprintf '%s\\n' \"$line\" > '\(kept.path)'\nprintf '%s\\n' '\(answer)'\n"
        try Data(script.utf8).write(to: helper)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: helper.path)
        let near = Near(helper: helper, sha256: SHA256.hash(data: try Data(contentsOf: helper)).map { String(format: "%02x", $0) }.joined())
        defer { near.stop() }
        try await body(near)
        return try #require(JSONSerialization.jsonObject(with: Data(contentsOf: kept)) as? [String: Any])
    }

    @Test func checkDecodesProof() async throws {
        let line = try await withHelper(answering: #"{"answer":"passed","sent":false,"proof":\#(Self.proof)}"#) { near in
            let proof = try await near.phalaCheck(route: .direct, proofAge: .tenMinutes)
            #expect(proof.commit == "0123456")
            #expect(proof.tlsKeyPrint == "0123456789abcdef")
            #expect(proof.passedAt == Date(timeIntervalSince1970: 1_795_125_440))
            #expect(proof.tlsProtocol == nil)
        }
        #expect(line["request"] as? String == "phala_check")
        #expect(line["proof_age"] as? Int == ProofFreshness.tenMinutes.rawValue)
        #expect(line["route"] as? [String: String] == ["via": "direct"])
    }

    @Test func askReturnsReplyAndReceipt() async throws {
        let body = Data(#"{"model":"qwen/qwen3.8-27b","messages":[{"role":"user","content":"ping"}]}"#.utf8)
        let line = try await withHelper(answering: #"{"answer":"replied","sent":true,"proof":\#(Self.proof),"reply":\#(Self.reply),"receipt":\#(Self.receipt)}"#) { near in
            let answered = try await near.phalaAsk(route: .direct, proofAge: .everyMessage, key: { "sk-test" }, body: body)
            let choices = try #require((JSONSerialization.jsonObject(with: answered.reply) as? [String: Any])?["choices"] as? [[String: Any]])
            #expect((choices.first?["message"] as? [String: Any])?["content"] as? String == "pong")
            #expect(answered.receipt.id == "r-1")
            #expect(answered.receipt.upstream.map(\.host) == ["gpu.example"])
            #expect(answered.receipt.upstream.first?.teeSource == "intel-tdx")
            #expect(answered.proof.commit == "0123456")
        }
        #expect(line["request"] as? String == "phala_ask")
        #expect(line["key"] as? String == "sk-test")
        #expect((line["body"] as? [String: Any])?["model"] as? String == "qwen/qwen3.8-27b")
    }

    @Test func replyWithoutReadableReceiptStopsAsSent() async throws {
        let body = Data(#"{"model":"qwen/qwen3.8-27b","messages":[{"role":"user","content":"ping"}]}"#.utf8)
        _ = try await withHelper(answering: #"{"answer":"replied","sent":true,"proof":\#(Self.proof),"reply":\#(Self.reply),"receipt":{"id":"r"}}"#) { near in
            let stop = await #expect(throws: NearStop.self) {
                _ = try await near.phalaAsk(route: .direct, proofAge: .everyMessage, key: { "sk-test" }, body: body)
            }
            #expect(stop?.kind == .receipt)
            #expect(stop?.sent == true)
        }
    }

    @Test func torRouteCarriesServiceIdentity() async throws {
        let route = NearRoute.tor(socket: "/tmp/cloak-tor.test/socks", service: "phala-id", intel: "intel-id")
        let line = try await withHelper(answering: #"{"answer":"passed","sent":false,"proof":\#(Self.proof)}"#) { near in
            _ = try await near.phalaCheck(route: route, proofAge: .oneHour)
        }
        #expect(line["route"] as? [String: String] == ["via": "tor", "socket": "/tmp/cloak-tor.test/socks", "service_identity": "phala-id", "intel_identity": "intel-id"])
    }
}
