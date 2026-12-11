import CloakChat
@testable import CloakDoor
import Foundation
import Testing

@Suite("PrimeAgentQualification")
struct PrimeAgentQualificationTests {
    @Test("AgentAutoWirer emits accurate Prime Agent limits, compat flags, and syncs on route change via CloakFFI")
    func primeAgentMetadataAndRouteSyncRoundtrip() throws {
        let home = FileManager.default.temporaryDirectory.appending(path: "prime-q-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true); defer { try? FileManager.default.removeItem(at: home) }
        let (base, openai, key) = ("http://127.0.0.1:8742", "http://127.0.0.1:8742/v1", "cloak-\(String(repeating: "q", count: 32))")
        let tool = DetectedCodingTool(id: "prime-agent", name: "Prime Agent", path: "/usr/local/bin/prime-agent")
        let localProf = AgentAutoWirer.PrimeModelProfile.resolve(routeTitle: "Local", isLocal: true, isNear: false, modelID: "qwen35-4b-vmlx", localRecord: LocalModelCatalog.builtInRecord(for: "qwen35-4b-vmlx"))
        #expect(localProf.contextWindow == 32_768 && localProf.maxTokens == 8_192 && localProf.input == ["text", "image"] && !localProf.compat.supportsStore && !localProf.compat.sendSessionAffinityHeaders)
        _ = try AgentAutoWirer.wire(tool: tool, baseURL: base, openAIBaseURL: openai, apiKey: key, home: home, primeModel: localProf)
        let readModel: () throws -> [String: Any] = {
            let root = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: home.appending(path: ".prime/agent/models.json"))) as? [String: Any])
            let cloak = try #require((root["providers"] as? [String: Any])?["cloak"] as? [String: Any])
            #expect(cloak["apiKey"] as? String == key); return try #require((cloak["models"] as? [[String: Any]])?.first)
        }
        let m1 = try readModel(), c1 = try #require(m1["compat"] as? [String: Any])
        #expect(m1["id"] as? String == "cloak" && (m1["contextWindow"] as? Int) == 32_768 && (m1["maxTokens"] as? Int) == 8_192 && c1["supportsStore"] as? Bool == false && c1["maxTokensField"] as? String == "max_tokens")
        let nearProf = AgentAutoWirer.PrimeModelProfile.resolve(routeTitle: "NEAR AI", isLocal: false, isNear: true, modelID: "z-ai/glm-5.3-flash")
        #expect(try AgentAutoWirer.syncPrimeAgentProfile(openAIBaseURL: openai, profile: nearProf, home: home))
        #expect(try !AgentAutoWirer.syncPrimeAgentProfile(openAIBaseURL: openai, profile: nearProf, home: home))
        let m2 = try readModel()
        #expect((m2["contextWindow"] as? Int) == 1_048_576 && ((m2["compat"] as? [String: Any])?["supportsReasoningEffort"] as? Bool) == false)
        let clamped = AgentAutoWirer.PrimeModelProfile(name: " ", contextWindow: 0, maxTokens: 999_999, reasoning: false, input: [], compat: .init(supportsStore: true, maxTokensField: "bad", sendSessionAffinityHeaders: true, supportsLongCacheRetention: true))
        #expect(clamped.contextWindow == 4_096 && clamped.maxTokens == 2_048 && !clamped.compat.supportsStore && !clamped.compat.sendSessionAffinityHeaders && clamped.compat.maxTokensField == "max_tokens")
        #expect(try AgentAutoWirer.unwire(toolID: "prime-agent", home: home))
    }

    @Test("Cloak Incognito PrivacyShield restores reasoning_content aliases but never mutates tool_calls arguments")
    func swiftDoorToolCallsAndReasoningInvariants() throws {
        var map = RedactionMap()
        let protected = try PrivacyShield.protectRequestJSON(Data(#"{"model":"cloak","messages":[{"role":"user","content":"Email alice@example.com"}]}"#.utf8), map: &map, policy: PrivacyShieldPolicy(blockSecrets: true, maskEntities: true, privateTerms: []))
        #expect(protected.maskedCount >= 1 && (String(data: protected.data, encoding: .utf8)?.contains("[EMAIL_1]") == true))
        let reply = Data(#"{"id":"c1","object":"chat.completion","model":"cloak","choices":[{"index":0,"finish_reason":"tool_calls","message":{"role":"assistant","reasoning_content":"Checking [EMAIL_1]","content":"Notifying [EMAIL_1]","tool_calls":[{"id":"call_1","type":"function","function":{"name":"send","arguments":"{\"to\":\"[EMAIL_1]\"}"}}]}}]}"#.utf8)
        let msg = try #require(((try JSONSerialization.jsonObject(with: PrivacyShield.restoreCompletionJSON(reply, map: map).data) as? [String: Any])?["choices"] as? [[String: Any]])?.first?["message"] as? [String: Any])
        #expect(msg["content"] as? String == "Notifying alice@example.com" && msg["reasoning_content"] as? String == "Checking alice@example.com")
        #expect((((msg["tool_calls"] as? [[String: Any]])?.first)?["function"] as? [String: Any])?["arguments"] as? String == #"{"to":"[EMAIL_1]"}"#)
    }
}
