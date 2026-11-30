import CloakChat
import CryptoKit
import Foundation
import Synchronization
import Testing

struct BoundlessAttributionTests {
    @Test func securityProfileBlocksBoundlessAttributionInStrictProfiles() {
        #expect(SecurityProfile.localOnly.allowsBoundlessAttribution == false)
        #expect(SecurityProfile.anonCloud.allowsBoundlessAttribution == false)
        #expect(SecurityProfile.privateCloud.allowsBoundlessAttribution == true)

        #expect(SecurityProfile.localOnly.blockedItems.contains { $0.lowercased().contains("attribution") })
        #expect(SecurityProfile.anonCloud.blockedItems.contains { $0.lowercased().contains("attribution") })
    }

    @Test func remoteCompleteOmitsAttributeCloakByDefaultAndSendsWhenOptedIn() async throws {
        let folder = URL(filePath: "/tmp").appending(path: "cloak-boundless-attr-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: folder) }

        let deposits = DepositStore(
            folder: folder,
            key: SymmetricKey(size: .bits256)
        )
        let captured = Mutex<[Data]>([])
        let exchange: Exchange = { request, _ in
            let data = try request()
            captured.withLock { $0.append(data) }
            let ok = #"{"ok":{"completion":"{\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\"pong\"},\"finish_reason\":\"stop\"}]}"}}"#
            return Data(ok.utf8)
        }
        let body = Data(#"{"model":"test-model","messages":[{"role":"user","content":"ping"}],"stream":false}"#.utf8)
        let key: Remote.Key = { Data(repeating: 0x11, count: 32) }
        let identity = String(repeating: "a", count: 64)

        // Default (off): attribute_cloak must be absent from the sender request frame.
        _ = try await Remote.complete(body, identity: identity, key: key, deposits: deposits, exchange: exchange)
        // Explicit false: attribute_cloak must remain absent.
        _ = try await Remote.complete(
            body, identity: identity, key: key, deposits: deposits, exchange: exchange, attributeCloak: false)
        // Explicit opt-in true: attribute_cloak must be true.
        _ = try await Remote.complete(
            body, identity: identity, key: key, deposits: deposits, exchange: exchange, attributeCloak: true)

        let rawFrames = captured.withLock { $0 }
        let frames = try rawFrames.map { try #require(JSONSerialization.jsonObject(with: $0) as? [String: Any]) }
        #expect(frames.count == 3)
        #expect(frames[0]["op"] as? String == "send")
        #expect(frames[0]["attribute_cloak"] == nil)
        #expect(frames[1]["attribute_cloak"] == nil)
        #expect(frames[2]["attribute_cloak"] as? Bool == true)
    }

    @Test func remoteSendThreadsAttributeCloakFlag() async throws {
        let folder = URL(filePath: "/tmp").appending(path: "cloak-boundless-send-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: folder) }

        let deposits = DepositStore(
            folder: folder,
            key: SymmetricKey(size: .bits256)
        )
        let lastFrame = Mutex<Data?>(nil)
        let exchange: Exchange = { request, _ in
            let data = try request()
            lastFrame.withLock { $0 = data }
            let ok = #"{"ok":{"completion":"{\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}"}}"#
            return Data(ok.utf8)
        }

        let turn = Turn(original: "hello", reworded: nil)
        let conversation = Conversation(turns: [turn])
        let reply = try await Remote.send(
            turn.id,
            in: conversation,
            model: "test-model",
            identity: String(repeating: "b", count: 64),
            key: { Data(repeating: 0x22, count: 32) },
            deposits: deposits,
            exchange: exchange,
            attributeCloak: true
        )
        #expect(reply == "hi")
        let data = try #require(lastFrame.withLock { $0 })
        let frame = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(frame["attribute_cloak"] as? Bool == true)
    }
}
