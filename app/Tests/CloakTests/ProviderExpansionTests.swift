import CloakChat
import CloakDoor
import CloakFFI
import Foundation
import Testing

@Suite("Provider Expansion & Prime Inference FFI")
struct ProviderExpansionTests {
    @Test func newRoutesAndProviderRegistryFFIParity() throws {
        let newRoutes: [Door.MacRoute] = [.primeInference, .openRouter, .engy, .deepInfra, .akashMl, .chutes, .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified]
        for r in newRoutes {
            #expect(r.isCloud && r.isCompatCloud && r.usesSpendLedger)
            #expect(!r.providerName.isEmpty && !r.title.isEmpty)
        }
        struct Def: Decodable { let id: String }
        let defs: [Def] = try CloakFFI.invoke("providers.list_definitions")
        #expect(defs.count == 16)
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
    }
}
