import CloakChat
@testable import CloakDoor
import Foundation
import Testing

@Suite("Little Snitch for AI (#2)")
struct LittleSnitchAITests {
    private static func makeTempHome() throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appending(path: "cloak-agent-wirer-test-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    @Test("AgentAutoWirer safely wires and restores Claude Code settings without losing existing keys")
    func claudeCodeWireAndRestore() throws {
        let home = try Self.makeTempHome()
        defer { try? FileManager.default.removeItem(at: home) }

        let settingsURL = home.appending(path: ".claude/settings.json")
        try FileManager.default.createDirectory(at: settingsURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        let original = """
        {
          "theme": "dark",
          "env": {
            "ANTHROPIC_BASE_URL": "https://custom.example",
            "KEEP_ME": "yes"
          }
        }
        """
        try Data(original.utf8).write(to: settingsURL)

        let tool = DetectedCodingTool(id: "claude-code", name: "Claude Code", path: "/usr/local/bin/claude")
        let outcome = try AgentAutoWirer.wire(
            tool: tool,
            baseURL: "http://127.0.0.1:8742",
            openAIBaseURL: "http://127.0.0.1:8742/v1",
            apiKey: "cloak-testpass123",
            home: home
        )
        #expect(outcome.mode == .nativeConfig)
        #expect(AgentAutoWirer.isWired(toolID: "claude-code", baseURL: "http://127.0.0.1:8742", openAIBaseURL: "http://127.0.0.1:8742/v1", home: home))
        #expect(AgentAutoWirer.wiredAPIKey(toolID: "claude-code", home: home) == "cloak-testpass123")

        let wiredJSON = try JSONSerialization.jsonObject(with: Data(contentsOf: settingsURL)) as? [String: Any]
        #expect(wiredJSON?["theme"] as? String == "dark")
        let wiredEnv = wiredJSON?["env"] as? [String: Any]
        #expect(wiredEnv?["KEEP_ME"] as? String == "yes")
        #expect(wiredEnv?["ANTHROPIC_BASE_URL"] as? String == "http://127.0.0.1:8742")
        #expect(wiredEnv?["ANTHROPIC_API_KEY"] as? String == "cloak-testpass123")
        #expect(wiredEnv?["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"] as? String == "1")

        let restored = try AgentAutoWirer.unwire(toolID: "claude-code", home: home)
        #expect(restored)
        #expect(!AgentAutoWirer.isWired(toolID: "claude-code", baseURL: "http://127.0.0.1:8742", openAIBaseURL: "http://127.0.0.1:8742/v1", home: home))

        let restoredJSON = try JSONSerialization.jsonObject(with: Data(contentsOf: settingsURL)) as? [String: Any]
        #expect(restoredJSON?["theme"] as? String == "dark")
        let restoredEnv = restoredJSON?["env"] as? [String: Any]
        #expect(restoredEnv?["KEEP_ME"] as? String == "yes")
        #expect(restoredEnv?["ANTHROPIC_BASE_URL"] as? String == "https://custom.example")
        #expect(restoredEnv?["ANTHROPIC_API_KEY"] == nil)
    }

    @Test("AgentAutoWirer safely wires and unwires OpenCode, Goose, Codex, Grok Build, and Prime Agent")
    func multiAgentWireAndRestore() throws {
        let home = try Self.makeTempHome()
        defer { try? FileManager.default.removeItem(at: home) }

        // Pre-seed an existing Prime Agent provider to verify Cloak merges cleanly and preserves it on unwire.
        let primeDir = home.appending(path: ".prime/agent")
        try FileManager.default.createDirectory(at: primeDir, withIntermediateDirectories: true)
        let existingPrime = """
        {"providers":{"existing":{"baseUrl":"https://api.example.com/v1","api":"openai-completions","apiKey":"keep-me","models":[{"id":"m1"}]}}}
        """
        try Data(existingPrime.utf8).write(to: primeDir.appending(path: "models.json"))

        let tools = [
            DetectedCodingTool(id: "opencode", name: "OpenCode", path: "/opt/homebrew/bin/opencode"),
            DetectedCodingTool(id: "goose", name: "Goose", path: "/opt/homebrew/bin/goose"),
            DetectedCodingTool(id: "codex", name: "Codex", path: "/opt/homebrew/bin/codex"),
            DetectedCodingTool(id: "grok-build", name: "Grok Build", path: "/opt/homebrew/bin/grok"),
            DetectedCodingTool(id: "prime-agent", name: "Prime Agent", path: "/Users/test/.local/bin/prime-agent"),
        ]
        for tool in tools {
            _ = try AgentAutoWirer.wire(
                tool: tool,
                baseURL: "http://127.0.0.1:8742",
                openAIBaseURL: "http://127.0.0.1:8742/v1",
                apiKey: "cloak-pass-\(tool.id)",
                home: home
            )
            #expect(AgentAutoWirer.isWired(toolID: tool.id, baseURL: "http://127.0.0.1:8742", openAIBaseURL: "http://127.0.0.1:8742/v1", home: home))
            #expect(AgentAutoWirer.wiredAPIKey(toolID: tool.id, home: home) == "cloak-pass-\(tool.id)")
            #expect(try AgentAutoWirer.unwire(toolID: tool.id, home: home))
            #expect(!AgentAutoWirer.isWired(toolID: tool.id, baseURL: "http://127.0.0.1:8742", openAIBaseURL: "http://127.0.0.1:8742/v1", home: home))
            #expect(AgentAutoWirer.wiredAPIKey(toolID: tool.id, home: home) == nil)
        }

        // Verify pre-existing Prime Agent provider survived wire + unwire untouched.
        let restoredPrimeData = try Data(contentsOf: primeDir.appending(path: "models.json"))
        let restoredPrime = try JSONSerialization.jsonObject(with: restoredPrimeData) as? [String: Any]
        let providers = restoredPrime?["providers"] as? [String: Any]
        #expect(providers?["existing"] != nil)
        #expect(providers?["cloak"] == nil)
    }

    @Test("PrivacyShield.scrubSecretsInRequestJSON scrubs secrets and verifies zero remain")
    func scrubSecretsInRequestJSONRemovesCredentialsCleanly() throws {
        let secretKey = "sk-proj-abcdefghijklmnopqrstuvwxyz1234567890"
        let awsKey = "AKIAIOSFODNN7EXAMPLE"
        let payload: [String: Any] = [
            "model": "qwen3.8",
            "messages": [
                ["role": "user", "content": "Debug this config: \(secretKey) and AWS \(awsKey) please."],
            ],
        ]
        let data = try JSONSerialization.data(withJSONObject: payload)
        #expect(!PrivacyShield.scanRequestJSONForSecrets(data).isEmpty)

        let scrubbed = PrivacyShield.scrubSecretsInRequestJSON(data)
        #expect(scrubbed != nil)
        #expect((scrubbed?.scrubbedCount ?? 0) >= 2)
        if let cleanData = scrubbed?.data {
            #expect(PrivacyShield.scanRequestJSONForSecrets(cleanData).isEmpty)
            let text = String(decoding: cleanData, as: UTF8.self)
            #expect(!text.contains(secretKey))
            #expect(!text.contains(awsKey))
            #expect(text.contains("[REDACTED_SECRET]"))
        }
    }
}
