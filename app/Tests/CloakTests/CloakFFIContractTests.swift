import CloakFFI
import Foundation
import Testing

@Suite("CloakFFI C-ABI Contract")
struct CloakFFIContractTests {
    @Test("ABI version, PrivacyShield demo, and RedactionMap handle round-trip through Rust")
    func privacyShieldAndRedactionRoundTrip() throws {
        #expect(CloakFFI.abiVersion == "cloak-ffi/1")

        struct DemoResult: Decodable {
            let secretBlocked: Bool
            let piiRoundtripExact: Bool
            let bytesSent: Int
        }
        let demo: DemoResult = try CloakFFI.invoke("privacy_shield.run_demo")
        #expect(demo.secretBlocked)
        #expect(demo.piiRoundtripExact)
        #expect(demo.bytesSent == 0)

        let map = try CloakFFIHandle(kind: "redaction_map")
        struct MaskParams: Encodable { let text: String; let privateTerms: [String] }
        struct TextCount: Decodable { let text: String; let count: Int }
        let masked: TextCount = try map.call(
            "mask",
            params: MaskParams(text: "Contact bob@example.com on ProjectVega", privateTerms: ["ProjectVega"])
        )
        #expect(masked.count >= 2)
        #expect(!masked.text.contains("bob@example.com"))
        #expect(!masked.text.contains("ProjectVega"))

        struct TextOnly: Codable { let text: String }
        let restored: TextOnly = try map.call("restore", params: TextOnly(text: masked.text))
        #expect(restored.text == "Contact bob@example.com on ProjectVega")
        map.close()
    }

    @Test("Compact grammar rewriter tier and MemoryGovernor handle round-trip through Rust")
    func compactRewriterAndMemoryGovernor() throws {
        struct TierReq: Encodable { let tier: String }
        struct RewriterSpec: Decodable { let name: String; let totalBytes: UInt64 }
        let compact: RewriterSpec = try CloakFFI.invoke("models.rewording_model", params: TierReq(tier: "compact"))
        let standard: RewriterSpec = try CloakFFI.invoke("models.rewording_model", params: TierReq(tier: "standard"))
        #expect(compact.totalBytes < standard.totalBytes)

        struct GovCfg: Encodable { let heavyIdleTimeoutSecs: UInt64 }
        let gov = try CloakFFIHandle(kind: "memory_governor", config: GovCfg(heavyIdleTimeoutSecs: 120))
        struct AcquireReq: Encodable { let kind: String; let modelId: String; let estimatedBytes: UInt64 }
        struct ReleaseReq: Encodable { let kind: String }
        struct AcquirePlan: Decodable { let evictPrevious: String?; let blockedByInFlight: String? }
        struct ReleaseAck: Decodable { let released: Bool }
        let first: AcquirePlan = try gov.call("acquire_heavy", params: AcquireReq(kind: "rewriter", modelId: "small-lead", estimatedBytes: 5_690_000_000))
        #expect(first.evictPrevious == nil)
        #expect(first.blockedByInFlight == nil)
        // Must NOT evict an in-flight heavy model.
        let blocked: AcquirePlan = try gov.call("acquire_heavy", params: AcquireReq(kind: "localChat", modelId: "qwen3-8b", estimatedBytes: 5_000_000_000))
        #expect(blocked.evictPrevious == nil)
        #expect(blocked.blockedByInFlight == "rewriter")
        // Once released, acquiring localChat evicts the idle rewriter.
        let _: ReleaseAck = try gov.call("release_heavy", params: ReleaseReq(kind: "rewriter"))
        let second: AcquirePlan = try gov.call("acquire_heavy", params: AcquireReq(kind: "localChat", modelId: "qwen3-8b", estimatedBytes: 5_000_000_000))
        #expect(second.evictPrevious == "rewriter")
        #expect(second.blockedByInFlight == nil)
    }
}
