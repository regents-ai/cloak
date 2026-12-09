import CloakChat
import Foundation
import Testing
@Suite("Expanded Agent Wirers & Obsidian LocalFolderRAG")
struct ObsidianRAGAndWirersTests {
    @Test("LocalToolDetector discovers fx, Hermes, Aider, Cline, Continue, and Zed without breaking existing order")
    func detectsExpandedCodingAgents() throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "cloak-tools-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        for bin in ["claude", "fx", "hermes", "aider", "cline", "cn", "zed"] {
            let file = dir.appending(path: bin)
            try "#!/bin/sh\nexit 0\n".write(to: file, atomically: true, encoding: .utf8)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: file.path)
        }
        let detected = LocalToolDetector.detectInstalled(searchDirectories: [dir], checkAppBundles: false)
        #expect(detected.map(\.id) == ["claude-code", "fx", "hermes", "aider", "cline", "continue", "zed"])
    }
    @Test("AgentAutoWirer reversibly wires and unwires fx, Hermes, Aider, Cline, Continue, and Zed")
    func wiresAndUnwiresExpandedAgents() throws {
        let home = FileManager.default.temporaryDirectory.appending(path: "cloak-wirer-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: home) }
        try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
        // Pre-populate an existing ~/.fx/settings.json provider to verify non-destructive JSON merge & restore.
        let fxDir = home.appending(path: ".fx")
        try FileManager.default.createDirectory(at: fxDir, withIntermediateDirectories: true)
        let fxSettings = fxDir.appending(path: "settings.json")
        try """
        {
          "providers": {
            "existing": { "protocol": "openai-chat-completions", "base_url": "https://example.test/v1" }
          }
        }
        """.write(to: fxSettings, atomically: true, encoding: .utf8)
        let baseURL = "http://127.0.0.1:8742"
        let openAIBaseURL = "http://127.0.0.1:8742/v1"
        let tools = [
            DetectedCodingTool(id: "fx", name: "fx (Vercel Labs)", path: "/usr/local/bin/fx"),
            DetectedCodingTool(id: "hermes", name: "Hermes", path: "/usr/local/bin/hermes"),
            DetectedCodingTool(id: "aider", name: "Aider", path: "/usr/local/bin/aider"),
            DetectedCodingTool(id: "cline", name: "Cline", path: "/usr/local/bin/cline"),
            DetectedCodingTool(id: "continue", name: "Continue", path: "/usr/local/bin/cn"),
            DetectedCodingTool(id: "zed", name: "Zed", path: "/Applications/Zed.app"),
        ]
        for tool in tools {
            let key = "cloak-test-\(tool.id)"
            _ = try AgentAutoWirer.wire(
                tool: tool,
                baseURL: baseURL,
                openAIBaseURL: openAIBaseURL,
                apiKey: key,
                home: home
            )
            #expect(AgentAutoWirer.isWired(toolID: tool.id, baseURL: baseURL, openAIBaseURL: openAIBaseURL, home: home))
            #expect(AgentAutoWirer.wiredAPIKey(toolID: tool.id, home: home) == key)
            if tool.id == "fx" {
                let data = try Data(contentsOf: fxSettings)
                let root = try JSONSerialization.jsonObject(with: data) as? [String: Any]
                let providers = root?["providers"] as? [String: Any]
                #expect(providers?["existing"] != nil)
                #expect(providers?["cloak"] != nil)
            }
            #expect(try AgentAutoWirer.unwire(toolID: tool.id, home: home))
            #expect(!AgentAutoWirer.isWired(toolID: tool.id, baseURL: baseURL, openAIBaseURL: openAIBaseURL, home: home))
            #expect(AgentAutoWirer.wiredAPIKey(toolID: tool.id, home: home) == nil)
        }
        // Existing fx provider must survive unwire intact.
        let finalFxData = try Data(contentsOf: fxSettings)
        let finalFxRoot = try JSONSerialization.jsonObject(with: finalFxData) as? [String: Any]
        let finalProviders = finalFxRoot?["providers"] as? [String: Any]
        #expect(finalProviders?["existing"] != nil)
        #expect(finalProviders?["cloak"] == nil)
    }
    @Test("MarkdownNoteMetadata parses YAML frontmatter, aliases, inline tags, and Obsidian wikilinks")
    func parsesObsidianMetadata() {
        let md = """
        ---
        title: "Project Atlas Architecture"
        tags: [privacy, security/tee]
        aliases:
          - Atlas Spec
          - Core Vault
        ---
        # Overview

        See [[Threat Model#Enclaves|enclave threat model]] and [[Key Rotation]].
        Tagged #local-first and #macos.

        ```md
        Do not parse [[Fake Code Link]] or #faketag inside fenced code.
        ```
        """
        let meta = MarkdownNoteMetadata.parse(from: md)
        #expect(meta.title == "Project Atlas Architecture")
        #expect(meta.tags == ["privacy", "security/tee", "local-first", "macos"])
        #expect(meta.aliases == ["Atlas Spec", "Core Vault"])
        #expect(meta.wikilinks == ["Threat Model", "Key Rotation"])
    }
    @Test("LocalFolderRAGIndex expands 1-hop Obsidian wikilinks while excluding .obsidian and secrets")
    func expandsObsidianWikilinksAndExcludesSecrets() throws {
        let vault = FileManager.default.temporaryDirectory.appending(path: "cloak-obsidian-\(UUID().uuidString)")
        let dbURL = vault.appending(path: "test-rag.sqlite")
        defer { try? FileManager.default.removeItem(at: vault) }
        try FileManager.default.createDirectory(at: vault.appending(path: ".obsidian"), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: vault.appending(path: "notes"), withIntermediateDirectories: true)
        // Should be excluded
        try "{\"workspace\":\"ignored\"}".write(to: vault.appending(path: ".obsidian/workspace.json"), atomically: true, encoding: .utf8)
        try "SECRET_KEY=topsecret\n".write(to: vault.appending(path: ".env"), atomically: true, encoding: .utf8)
        // Primary note linking to a sibling note via `[[...]]`
        try """
        ---
        title: Hyperion Roadmap
        tags: [roadmap]
        aliases: [HyperionPlan]
        ---
        Hyperion uses a deterministic zero-knowledge accumulator.
        For operational safeguards, read [[Backup Protocol#Recovery|backup instructions]].
        """.write(to: vault.appending(path: "notes/Hyperion Roadmap.md"), atomically: true, encoding: .utf8)
        // Linked sibling note that does NOT mention "Hyperion" directly
        try """
        # Backup Protocol
        Rotate hardware recovery keys every ninety days and verify checksums offline.
        """.write(to: vault.appending(path: "notes/Backup Protocol.md"), atomically: true, encoding: .utf8)
        let rag = LocalFolderRAGIndex(databaseURL: dbURL)
        let stats = rag.index(folders: [vault.path])
        #expect(stats.fileCount == 2) // Only the two Markdown notes; .obsidian and .env excluded
        let hits = rag.search(query: "HyperionPlan accumulator", folders: [vault.path], limit: 4, refreshIndex: false)
        #expect(hits.contains { $0.relativePath.hasSuffix("Hyperion Roadmap.md") })
        #expect(hits.contains { $0.relativePath.hasSuffix("Backup Protocol.md") })
    }
    @Test("LocalFolderRAGWatcher detects live file writes via FSEvents and reindexes incrementally")
    func liveFSEventsWatcherReindexes() async throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "cloak-rag-watch-\(UUID().uuidString)")
        let dbDir = FileManager.default.temporaryDirectory.appending(path: "cloak-rag-db-\(UUID().uuidString)")
        defer {
            try? FileManager.default.removeItem(at: dir)
            try? FileManager.default.removeItem(at: dbDir)
        }
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: dbDir, withIntermediateDirectories: true)
        let rag = LocalFolderRAGIndex(databaseURL: dbDir.appending(path: "index.sqlite"))
        let watcher = LocalFolderRAGWatcher(index: rag, debounceSeconds: 0.15)
        defer { watcher.stop() }
        let reindexed = AsyncStream<LocalFolderRAGStats> { continuation in
            watcher.watch(folders: [dir.path]) { stats in
                continuation.yield(stats)
            }
        }
        // Give FSEvents a brief moment to register before writing the file.
        try await Task.sleep(for: .milliseconds(150))
        try "LiveWatcherSentinelToken verification content\n".write(
            to: dir.appending(path: "live-note.md"),
            atomically: true,
            encoding: .utf8
        )
        let updatedStats: LocalFolderRAGStats? = await withTaskGroup(of: LocalFolderRAGStats?.self) { group in
            group.addTask {
                for await stats in reindexed {
                    if stats.fileCount >= 1 { return stats }
                }
                return nil
            }
            group.addTask {
                try? await Task.sleep(for: .seconds(4))
                return nil
            }
            let first = await group.next() ?? nil
            group.cancelAll()
            return first
        }
        #expect((updatedStats?.fileCount ?? 0) >= 1)
        let hits = rag.search(query: "LiveWatcherSentinelToken", folders: [dir.path], refreshIndex: false)
        #expect(hits.count == 1)
        #expect(hits.first?.relativePath.hasSuffix("live-note.md") == true)
    }
    @Test("Hermes native YAML wirer, profile sync, § memory clamp, and profile memory discovery")
    func hermesNativeWiringMemoryClampAndProfiles() throws {
        let home = FileManager.default.temporaryDirectory.appending(path: "cloak-hermes-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: home) }
        let hermesDir = home.appending(path: ".hermes"), profDir = hermesDir.appending(path: "profiles/work"), profMem = profDir.appending(path: "memories")
        try FileManager.default.createDirectory(at: profMem, withIntermediateDirectories: true)
        let cfg = hermesDir.appending(path: "config.yaml")
        try "# User comment\nproviders:\n  openrouter:\n    base_url: \"https://openrouter.ai/api/v1\"\nmodel:\n  provider: openrouter\n  default: existing-model\n".write(to: cfg, atomically: true, encoding: .utf8)
        let detected = LocalToolDetector.detectInstalled(searchDirectories: [], checkAppBundles: true, home: home)
        #expect(detected.contains { $0.id == "hermes" })
        let baseURL = "http://127.0.0.1:8742", openAI = "http://127.0.0.1:8742/v1", tool = DetectedCodingTool(id: "hermes", name: "Hermes", path: cfg.path)
        let outcome = try AgentAutoWirer.wire(tool: tool, baseURL: baseURL, openAIBaseURL: openAI, apiKey: "cloak-hermes-key", home: home, hermesModel: .init(defaultModel: "qwen3.5-vl", contextLength: 128_000, supportsVision: true, supportsReasoning: true, includeCloakMcp: true))
        #expect(outcome.mode == .nativeConfig)
        #expect(AgentAutoWirer.isWired(toolID: "hermes", baseURL: baseURL, openAIBaseURL: openAI, home: home))
        #expect(AgentAutoWirer.isContextMCPWired(toolID: "hermes", contextMCPURL: "\(baseURL)/v1/context/mcp", home: home))
        #expect(AgentAutoWirer.wiredAPIKey(toolID: "hermes", home: home) == "cloak-hermes-key")
        let wiredText = try String(contentsOf: cfg, encoding: .utf8)
        #expect(wiredText.contains("providers:") && wiredText.contains("openrouter:") && wiredText.contains("cache_ttl: \"off\"") && wiredText.contains("auxiliary:") && wiredText.contains("mcp_servers:"))
        let updated = try AgentAutoWirer.syncHermesProfile(baseURL: baseURL, openAIBaseURL: openAI, profile: .init(defaultModel: "claude-sonnet-4-6", contextLength: 200_000, supportsVision: true, supportsReasoning: true), home: home)
        #expect(updated == 1)
        #expect((try String(contentsOf: cfg, encoding: .utf8)).contains("claude-sonnet-4-6"))
        #expect(AgentAutoWirer.wiredAPIKey(toolID: "hermes", home: home) == "cloak-hermes-key")
        #expect(try AgentAutoWirer.unwire(toolID: "hermes", home: home))
        #expect(!AgentAutoWirer.isWired(toolID: "hermes", baseURL: baseURL, openAIBaseURL: openAI, home: home))
        #expect((try String(contentsOf: cfg, encoding: .utf8)).contains("openrouter:"))
        let entries = ["Entry one", "Entry two", "Entry three that pushes over limit"].joined(separator: LocalMemoryStore.hermesEntrySeparator)
        #expect(LocalMemoryStore.clamped(entries, limit: 28) == "Entry one\n§\nEntry two")
        #expect(LocalMemoryStore.discoverHermesProfileMemoryDirs(home: home).map(\.standardizedFileURL.path) == [profMem.standardizedFileURL.path])
    }
}
