import CloakChat
import CloakDoor
import CloakFFI
import Foundation
import Testing

@Suite("Provider Expansion & Prime Inference FFI")
struct ProviderExpansionTests {
    @Test func newRoutesAndProviderRegistryFFIParity() throws {
        let newRoutes: [Door.MacRoute] = [.primeInference, .openRouter, .engy, .deepInfra, .akashMl, .malibu, .chutes, .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified]
        for r in newRoutes {
            #expect(r.isCloud && r.isCompatCloud && r.usesSpendLedger)
            #expect(!r.providerName.isEmpty && !r.title.isEmpty)
        }
        struct Def: Decodable { let id: String }
        let defs: [Def] = try CloakFFI.invoke("providers.list_definitions")
        #expect(defs.count == 23)
        #expect(defs.contains(where: { $0.id == "blackthorn" }))
        #expect(defs.contains(where: { $0.id == "gray" }))
        #expect(defs.contains(where: { $0.id == "malibu" }))
        #expect(defs.contains(where: { $0.id == "pearl" }))
        #expect(defs.contains(where: { $0.id == "phala" }))
        #expect(defs.contains(where: { $0.id == "orbio_incognito" }))
        #expect(defs.contains(where: { $0.id == "orbio_gateway" }))
        #expect(defs.contains(where: { $0.id == "opengradient_private" }))
        #expect(defs.contains(where: { $0.id == "opengradient_verified" }))
        struct OrbioStatusReq: Encodable { let dataDir, profile: String }
        struct OrbioConn: Decodable { let state: String; let allowedInCurrentProfile: Bool; let clientId: String }
        struct OrbioStatus: Decodable { let connection: OrbioConn }
        let tmpDir = FileManager.default.temporaryDirectory.appendingPathComponent("orbio-swift-test-\(UUID().uuidString)").path
        let localSt: OrbioStatus = try CloakFFI.invoke("orbio.status", params: OrbioStatusReq(dataDir: tmpDir, profile: "localOnly"))
        #expect(!localSt.connection.allowedInCurrentProfile)
        #expect(localSt.connection.clientId == "orbio_app_5lT7ZcfV-CrUUIpb8hw2-w")
        let cloudSt: OrbioStatus = try CloakFFI.invoke("orbio.status", params: OrbioStatusReq(dataDir: tmpDir, profile: "privateCloud"))
        #expect(cloudSt.connection.allowedInCurrentProfile && cloudSt.connection.state == "disconnected")
        struct OgStatus: Decodable { let authKind: String; let settlementMode: String }
        let ogStatus: OgStatus = try CloakFFI.invoke("opengradient.status")
        #expect(ogStatus.settlementMode == "private" || ogStatus.settlementMode == "batchHashed")
        struct PrimeReq: Encodable { let body: String }
        struct PrimeModel: Decodable { let id: String; let hostClass: String; let metadataComplete: Bool; let contextWindow: Int }
        let models: [PrimeModel] = try CloakFFI.invoke("prime.parse_models", params: PrimeReq(
            body: #"{"data":[{"id":"qwen/qwen3-235b-a22b","owned_by":"prime-intellect"},{"id":"openai/gpt-5","owned_by":"openai"},{"id":"unknown-1"}]}"#))
        #expect(models.map(\.hostClass) == ["primeHosted", "primeGateway", "unknown"])
        #expect(models[0].metadataComplete && !models[2].metadataComplete && models[2].contextWindow == 8192)
        struct ZdrReq: Encodable { let zdrRequested: Bool; let safetyRetentionDisabled: Bool? }
        struct ZdrRes: Decodable { let status: String }
        let zdr: ZdrRes = try CloakFFI.invoke("openrouter.zdr_status", params: ZdrReq(zdrRequested: true, safetyRetentionDisabled: nil))
        #expect(zdr.status == "safetyRetentionPossible")

        // Mode-first privacy taxonomy & compat hooks FFI roundtrip
        struct TaxCtx: Encodable { let torRunning, openrouterRequireZdr, engyRequireZdr: Bool }
        struct TaxMode: Decodable { let id: String; let runnable: Bool; let enforcedTags, upstreamTags: [String] }
        struct TaxProv: Decodable { let providerId: String; let modes: [TaxMode] }
        struct TaxRes: Decodable { let tags: [TagMeta]; let providers: [TaxProv] }
        struct TagMeta: Decodable { let id, label, lightHex, darkHex: String }
        let tax: TaxRes = try CloakFFI.invoke("providers.privacy_taxonomy", params: TaxCtx(torRunning: false, openrouterRequireZdr: true, engyRequireZdr: true))
        #expect(tax.tags.map(\.id) == ["unlinkable", "anonNet", "e2ee", "attested", "zdr", "standard"])
        let orbio = tax.providers.first(where: { $0.providerId == "orbio" })!.modes
        #expect(orbio.contains(where: { $0.id == "incognito" && $0.enforcedTags.contains("e2ee") && $0.enforcedTags.contains("zdr") }))
        #expect(!orbio.contains(where: { $0.enforcedTags.contains("e2ee") && $0.enforcedTags.contains("standard") }))
        let venice = tax.providers.first(where: { $0.providerId == "venice" })!.modes
        #expect(!venice.contains(where: { $0.runnable && ($0.enforcedTags.contains("e2ee") || $0.enforcedTags.contains("attested")) }))
        let og = tax.providers.first(where: { $0.providerId == "opengradient" })!.modes
        #expect(og.first(where: { $0.id == "private-ohttp" })?.enforcedTags == ["anonNet"])
        struct PrepReq: Encodable { let route, suffix, method: String; let body: [String: String]; let openrouterRequireZdr: Bool }
        struct PrepProv: Decodable { let zdr, allow_fallbacks, require_parameters: Bool }
        struct PrepBody: Decodable { let provider: PrepProv }
        struct PrepRes: Decodable { let url: String; let body: PrepBody }
        let prep: PrepRes = try CloakFFI.invoke("providers.compat_prepare_request", params: PrepReq(route: "openRouter", suffix: "/chat/completions", method: "POST", body: ["model": "m"], openrouterRequireZdr: true))
        #expect(prep.url.hasPrefix("https://openrouter.ai/api/v1") && prep.body.provider.zdr && !prep.body.provider.allow_fallbacks && prep.body.provider.require_parameters)
    }
}
