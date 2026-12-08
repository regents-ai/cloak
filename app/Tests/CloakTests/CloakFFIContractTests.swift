import CloakChat
import CloakDoor
import CloakFFI
import CloakSupervisor
import CryptoKit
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

    @Test("10x FFI round-trips: gguf.inspect, models.recommended, models.user_overrides, decisions.evaluate, kv_cache & Metal env")
    func tenXLocalAIFFIRoundTrips() throws {
        let tmp = FileManager.default.temporaryDirectory.appending(path: "cloak-10x-ffi-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tmp) }

        // 1. Synthetic GGUF v3 header (MoE + MTP + Vision + Audio + skipped array)
        var raw = Data("GGUF".utf8)
        func u32(_ v: UInt32) { var x = v.littleEndian; withUnsafeBytes(of: &x) { raw.append(contentsOf: $0) } }
        func u64(_ v: UInt64) { var x = v.littleEndian; withUnsafeBytes(of: &x) { raw.append(contentsOf: $0) } }
        func str(_ s: String) { u64(UInt64(s.utf8.count)); raw.append(contentsOf: s.utf8) }
        func kvs(_ k: String, _ v: String) { str(k); u32(8); str(v) }
        func kvu(_ k: String, _ v: UInt32) { str(k); u32(4); u32(v) }
        func kvb(_ k: String, _ v: Bool) { str(k); u32(7); raw.append(v ? 1 : 0) }
        u32(3); u64(64); u64(6)
        kvs("general.architecture", "qwen3moe"); kvu("qwen3moe.context_length", 32_768)
        kvu("qwen3moe.expert_count", 64); kvu("qwen3moe.nextn_predict_layers", 2)
        kvb("clip.has_vision_encoder", true); kvb("clip.has_audio_encoder", true)
        let ggufURL = tmp.appending(path: "synth.gguf"); try raw.write(to: ggufURL)
        let meta = try CloakFFI.inspectGGUF(at: ggufURL.path)
        #expect(meta.version == 3 && meta.contextLength == 32_768 && meta.expertCount == 64 && meta.hasMtpHead)
        #expect(Set(meta.displayBadges) == Set(["Vision", "Audio", "Speculative", "MoE"]))

        // 2. models.recommended (hardware RAM fit <= 5 picks)
        let picks = try CloakFFI.recommendedModels(ramBytes: 32 * 1_073_741_824, engineBuild: 99_999)
        #expect(!picks.isEmpty && picks.count <= 5)

        // 3. models.user_overrides (valid entry + parse diagnostic)
        let tomlURL = tmp.appending(path: "models.user.toml")
        try Data("[models.redcat-custom]\ndisplay_name = \"RedCat\"\nctx_size = 16384\npinned = true\nbad_key = 1\n".utf8).write(to: tomlURL)
        let overrides = try CloakFFI.loadUserModelOverrides(path: tomlURL.path)
        #expect(overrides.overrides.first?.id == "redcat-custom" && overrides.overrides.first?.pinned == true)
        #expect(overrides.diagnostics.contains { $0.key == "bad_key" })

        // 4. decisions.evaluate (predicate, choice, score) & failover.select_route
        let decBody = try Door.evaluateDecisionJSON(body: Data(#"{"input":"Contains NDA trade secret board deck","predicate":"contains_proprietary_secrets"}"#.utf8), systemOne: false)
        #expect(String(decoding: decBody, as: UTF8.self).contains("true"))
        let autoLocal = SmartPrivateRouter.selectAutoRoute(preset: .coding, availability: .init(nearReady: true), profile: .localOnly, prompt: "refactor rust", localReady: true)
        #expect(autoLocal.routes == ["local"])

        // 5. kv_cache.status / kv_cache.shred_all & Metal env version guard
        let kvDir = tmp.appending(path: "kv")
        let st = try CloakFFI.kvCacheStatus(dir: kvDir.path)
        #expect(st.mode == "ephemeral" && st.entryCount == 0)
        #expect(try CloakFFI.shredKVCache(dir: kvDir.path) == 0)
        #expect(Supervisor.llamaMetalEnvironment(osMajorVersion: 15)["GGML_METAL_BF16_DISABLE"] == "1")
        #expect(Supervisor.llamaMetalEnvironment(osMajorVersion: 26)["GGML_METAL_BF16_DISABLE"] == nil)
        #expect(Supervisor.llamaMetalEnvironment(osMajorVersion: 26)["GGML_METAL_NO_RESIDENCY"] == "1")
    }

    @Test("Door serves /v1/decisions, /v1/systemone, and /v1/embeddings with auth and SecurityProfile enforcement")
    @MainActor
    func doorDecisionsSystemOneAndEmbeddings() async throws {
        let tmp = FileManager.default.temporaryDirectory.appending(path: "cloak-door-10x-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tmp) }
        let key = SymmetricKey(size: .bits256)
        let door = Door(
            file: tmp.appending(path: "apps"), wallet: tmp.appending(path: "wallet"),
            parts: Door.Parts(
                reword: { $0 }, queue: PayQueue { _, _ in throw POSIXError(.EIO) },
                exchange: { _, _ in throw POSIXError(.EIO) }, wallet: { nil }, key: { Data() }, sealing: { key },
                macRoute: { .local },
                localEmbeddings: { _ in Data(#"{"object":"list","data":[{"object":"embedding","index":0,"embedding":[0.25,0.75]}],"model":"nomic-embed"}"#.utf8) }),
            port: { 0 })
        await door.open()
        try #require(door.state == .open)
        defer { Task { await door.close() } }
        let pass = try #require(await door.add("Mesh Agent"))

        func post(_ path: String, auth: String?, body: String) async throws -> (Int, String) {
            var req = URLRequest(url: URL(string: "http://127.0.0.1:\(door.port)\(path)")!)
            req.httpMethod = "POST"; req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            if let auth { req.setValue("Bearer \(auth)", forHTTPHeaderField: "Authorization") }
            req.httpBody = Data(body.utf8)
            let cfg = URLSessionConfiguration.ephemeral; cfg.connectionProxyDictionary = [:]
            let s = URLSession(configuration: cfg); defer { s.invalidateAndCancel() }
            let (d, r) = try await s.data(for: req)
            return ((r as? HTTPURLResponse)?.statusCode ?? 0, String(decoding: d, as: UTF8.self))
        }

        // Unauthenticated rejected
        #expect(try await post("/v1/decisions", auth: nil, body: #"{"input":"hi","predicate":"proprietary"}"#).0 == 401)
        // /v1/decisions (choice)
        let dec = try await post("/v1/decisions", auth: pass, body: #"{"input":"prove formal TLA+ theorem","choice":["local_fast","cloud_reasoning"]}"#)
        #expect(dec.0 == 200 && dec.1.contains(#""kind":"choice""#))
        // /v1/systemone (noul)
        let s1 = try await post("/v1/systemone", auth: pass, body: #"{"input":"patient diagnosis blood test","noul":"contains_sensitive_personal_records"}"#)
        #expect(s1.0 == 200 && s1.1.contains(#""object":"systemone.decision""#) && s1.1.contains(#""noul":true"#))
        // /v1/embeddings
        let emb = try await post("/v1/embeddings", auth: pass, body: #"{"model":"nomic-embed","input":"hello cloak"}"#)
        #expect(emb.0 == 200 && emb.1.contains(#""embedding":[0.25,0.75]"#))
    }
}
