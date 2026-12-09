import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import CryptoKit
import Foundation
import Testing

@Suite("Quick Bar FM, Context MCP Auto-Wiring, Scoped Draft Writes, and Temporary Inference Budgets")
struct QuickBarAutoWirerAndScopedWriteTests {
    @Test("AgentAutoWirer wires and cleanly unwinds Context MCP for Claude Code, OpenCode, Codex, and Hermes without clobbering existing configs")
    func reversibleContextMCPAutoWiring() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-mcp-wire-\(UUID().uuidString)")
        let home = root.appending(path: "home", directoryHint: .isDirectory), backups = root.appending(path: "backups", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true); defer { try? FileManager.default.removeItem(at: root) }
        let mcpURL = "http://127.0.0.1:41932/v1/context/mcp", apiKey = "cloak-test-key-1234567890"

        let claudeFile = home.appending(path: ".claude.json")
        let initialClaude: [String: Any] = ["theme": "dark", "mcpServers": ["existing-server": ["type": "stdio", "command": "npx"]]]
        try JSONSerialization.data(withJSONObject: initialClaude, options: [.prettyPrinted]).write(to: claudeFile, options: .atomic)
        let claudeOut = try AgentAutoWirer.wireContextMCP(toolID: "claude-code", toolName: "Claude Code", contextMCPURL: mcpURL, apiKey: apiKey, home: home, backupDir: backups)
        #expect(claudeOut.configPath == claudeFile.path); #expect(AgentAutoWirer.isContextMCPWired(toolID: "claude-code", contextMCPURL: mcpURL, home: home))
        let wiredClaude = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: claudeFile)) as? [String: Any]); #expect(wiredClaude["theme"] as? String == "dark")
        let claudeServers = try #require(wiredClaude["mcpServers"] as? [String: Any]); #expect(claudeServers["existing-server"] != nil)
        let cloakEntry = try #require(claudeServers[AgentAutoWirer.contextMCPServerName] as? [String: Any]); #expect(cloakEntry["url"] as? String == mcpURL)
        #expect(try AgentAutoWirer.unwireContextMCP(toolID: "claude-code", home: home, backupDir: backups)); #expect(!AgentAutoWirer.isContextMCPWired(toolID: "claude-code", contextMCPURL: mcpURL, home: home))
        let restoredClaude = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: claudeFile)) as? [String: Any]); #expect(restoredClaude["theme"] as? String == "dark")
        let restoredServers = try #require(restoredClaude["mcpServers"] as? [String: Any]); #expect(restoredServers["existing-server"] != nil); #expect(restoredServers[AgentAutoWirer.contextMCPServerName] == nil)

        let ocDir = home.appending(path: ".config/opencode", directoryHint: .isDirectory); try FileManager.default.createDirectory(at: ocDir, withIntermediateDirectories: true)
        let ocFile = ocDir.appending(path: "opencode.json"); try JSONSerialization.data(withJSONObject: ["provider": ["cloak": ["name": "Cloak"]]]).write(to: ocFile, options: .atomic)
        _ = try AgentAutoWirer.wireContextMCP(toolID: "opencode", toolName: "OpenCode", contextMCPURL: mcpURL, apiKey: apiKey, home: home, backupDir: backups)
        #expect(AgentAutoWirer.isContextMCPWired(toolID: "opencode", contextMCPURL: mcpURL, home: home)); #expect(try AgentAutoWirer.unwireContextMCP(toolID: "opencode", home: home, backupDir: backups))
        let restoredOC = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: ocFile)) as? [String: Any]); #expect(restoredOC["provider"] != nil); #expect(restoredOC["mcp"] == nil)

        let codexTool = DetectedCodingTool(id: "codex", name: "Codex", path: "/usr/local/bin/codex")
        _ = try AgentAutoWirer.wire(tool: codexTool, baseURL: "http://127.0.0.1:41932", openAIBaseURL: "http://127.0.0.1:41932/v1", apiKey: apiKey, home: home, backupDir: backups)
        _ = try AgentAutoWirer.wireContextMCP(toolID: "codex", toolName: "Codex", contextMCPURL: mcpURL, apiKey: apiKey, home: home, backupDir: backups)
        #expect(AgentAutoWirer.isContextMCPWired(toolID: "codex", contextMCPURL: mcpURL, home: home))
        #expect(try AgentAutoWirer.unwireContextMCP(toolID: "codex", home: home, backupDir: backups)); #expect(!AgentAutoWirer.isContextMCPWired(toolID: "codex", contextMCPURL: mcpURL, home: home))
        #expect(AgentAutoWirer.isWired(toolID: "codex", baseURL: "http://127.0.0.1:41932", openAIBaseURL: "http://127.0.0.1:41932/v1", home: home))

        let agyDir = home.appending(path: ".gemini/config", directoryHint: .isDirectory); try FileManager.default.createDirectory(at: agyDir, withIntermediateDirectories: true)
        let agyMCPFile = agyDir.appending(path: "mcp_config.json")
        try JSONSerialization.data(withJSONObject: ["mcpServers": ["existing-tool": ["command": "node", "args": ["server.js"]]]], options: [.prettyPrinted]).write(to: agyMCPFile, options: .atomic)
        #expect(AgentAutoWirer.supportsNativeContextMCP(toolID: "antigravity"))
        let agyOut = try AgentAutoWirer.wireContextMCP(toolID: "antigravity", toolName: "Antigravity", contextMCPURL: mcpURL, apiKey: apiKey, home: home, backupDir: backups)
        #expect(agyOut.configPath == agyMCPFile.path); #expect(AgentAutoWirer.isContextMCPWired(toolID: "antigravity", contextMCPURL: mcpURL, home: home))
        #expect(try AgentAutoWirer.unwireContextMCP(toolID: "antigravity", home: home, backupDir: backups)); #expect(!AgentAutoWirer.isContextMCPWired(toolID: "antigravity", contextMCPURL: mcpURL, home: home))
        let restoredAgy = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: agyMCPFile)) as? [String: Any])
        let restoredAgyServers = try #require(restoredAgy["mcpServers"] as? [String: Any]); #expect(restoredAgyServers["existing-tool"] != nil); #expect(restoredAgyServers[AgentAutoWirer.contextMCPServerName] == nil)

        try FileManager.default.createDirectory(at: home.appending(path: ".gemini/antigravity"), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: home.appending(path: ".pi/agent"), withIntermediateDirectories: true)
        let binDir = root.appending(path: "bin", directoryHint: .isDirectory); try FileManager.default.createDirectory(at: binDir, withIntermediateDirectories: true)
        let codexBin = binDir.appending(path: "codex"); try Data("#!/bin/sh\nexit 0\n".utf8).write(to: codexBin); try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: codexBin.path)
        let detected = LocalToolDetector.detectInstalled(specs: LocalToolDetector.knownSpecs.filter { ["antigravity", "codex", "pi"].contains($0.id) }, searchDirectories: [binDir], checkAppBundles: true, home: home)
        #expect(detected.map(\.id) == ["antigravity", "codex", "pi"]); #expect(detected.map(\.name) == ["Antigravity", "ChatGPT", "Pi"])

        let piTool = DetectedCodingTool(id: "pi", name: "Pi", path: home.appending(path: ".pi/agent").path)
        let piOut = try AgentAutoWirer.wire(tool: piTool, baseURL: "http://127.0.0.1:41932", openAIBaseURL: "http://127.0.0.1:41932/v1", apiKey: apiKey, home: home, backupDir: backups)
        #expect(piOut.mode == .nativeConfig); #expect(AgentAutoWirer.isWired(toolID: "pi", baseURL: "http://127.0.0.1:41932", openAIBaseURL: "http://127.0.0.1:41932/v1", home: home))
        #expect(AgentAutoWirer.wiredAPIKey(toolID: "pi", home: home) == apiKey); #expect(try AgentAutoWirer.unwire(toolID: "pi", home: home, backupDir: backups))
        #expect(!AgentAutoWirer.isWired(toolID: "pi", baseURL: "http://127.0.0.1:41932", openAIBaseURL: "http://127.0.0.1:41932/v1", home: home))

        _ = try AgentAutoWirer.wireContextMCP(toolID: "hermes", toolName: "Hermes", contextMCPURL: mcpURL, apiKey: apiKey, home: home, backupDir: backups)
        #expect(AgentAutoWirer.isContextMCPWired(toolID: "hermes", contextMCPURL: mcpURL, home: home))
        #expect(try AgentAutoWirer.unwireContextMCP(toolID: "hermes", home: home, backupDir: backups)); #expect(!AgentAutoWirer.isContextMCPWired(toolID: "hermes", contextMCPURL: mcpURL, home: home))
    }

    @Test("Context API enforces scoped write_drafts (Private Inbox vs approved output folder, zero overwrites, secret rejection) and Door enforces temporary inference budgets")
    @MainActor
    func scopedDraftWriteAndTemporaryInferenceBudgetEnforcement() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-write-budget-\(UUID().uuidString)")
        let reportsDir = root.appending(path: "Reports", directoryHint: .isDirectory), otherDir = root.appending(path: "Contracts", directoryHint: .isDirectory)
        let inboxDir = root.appending(path: "inbox", directoryHint: .isDirectory), permDir = root.appending(path: "permissions", directoryHint: .isDirectory)
        let walletDir = root.appending(path: "wallet", directoryHint: .isDirectory), agentsFile = root.appending(path: "agents"), ragDB = root.appending(path: "rag.sqlite")
        try FileManager.default.createDirectory(at: reportsDir, withIntermediateDirectories: true); try FileManager.default.createDirectory(at: otherDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: walletDir, withIntermediateDirectories: true); defer { try? FileManager.default.removeItem(at: root) }
        let inboxStore = PrivateInboxStore(folder: inboxDir), rag = LocalFolderRAGIndex(databaseURL: ragDB), permCenter = PermissionCenter(folder: permDir)
        let snapshot = LocalContextSnapshot(approvedFolders: [reportsDir.path, otherDir.path], ragIndex: rag, inboxStore: inboxStore)
        let parts = Door.Parts(
            reword: { texts throws(RewriteStop) in texts }, queue: PayQueue { _, _ in throw POSIXError(.EIO) }, exchange: { _, _ in throw POSIXError(.EIO) },
            wallet: { nil }, key: { Data() }, sealing: { SymmetricKey(size: .bits256) }, macRoute: { .near }, routeAllowed: { _ in nil },
            nearComplete: { _ in Issue.record("Exhausted temporary permission budget must block BEFORE calling NEAR"); throw POSIXError(.EIO) }, contextProvider: { _ in snapshot })
        let door = Door(file: agentsFile, wallet: walletDir, parts: parts, permissionCenter: permCenter, port: { 0 })
        await door.open(); defer { Task { await door.close() } }
        let apiKey = try #require(await door.add("Claude Code")), app = try #require(door.apps.first { $0.name == "Claude Code" })

        let draftPayload = try JSONSerialization.data(withJSONObject: ["title": "Weekly Report", "content": "Summary of milestones completed this week.", "purpose": "Save weekly summary"])
        #expect((try await sendHTTP(method: "POST", url: "\(door.contextBaseURL)/drafts", apiKey: apiKey, body: draftPayload)).status == 403); #expect(inboxStore.loadAll().isEmpty)

        let inboxGrant = permCenter.grant(appID: app.id, appName: app.name, scopes: [.writeDrafts], allowedOutputFolder: nil, inferenceBudgetMicroUSD: 500_000, purpose: "Draft weekly report", duration: .oneHour)
        #expect(permCenter.activeInferenceBudgetRemainingMicroUSD(for: app.id) == 500_000)

        let syntheticSecret = "sk_live_" + "CloakDemoSyntheticKey00001"
        let secretDraft = try JSONSerialization.data(withJSONObject: ["title": "Leaky Draft", "content": "API key: \(syntheticSecret)"])
        #expect((try await sendHTTP(method: "POST", url: "\(door.contextBaseURL)/drafts", apiKey: apiKey, body: secretDraft)).status == 400); #expect(inboxStore.loadAll().isEmpty)

        let folderAttempt = try JSONSerialization.data(withJSONObject: ["title": "Weekly Report", "content": "Trying to write directly to Reports.", "folder_name": "Reports"])
        #expect((try await sendHTTP(method: "POST", url: "\(door.contextBaseURL)/drafts", apiKey: apiKey, body: folderAttempt)).status == 403)

        #expect((try await sendHTTP(method: "POST", url: "\(door.contextBaseURL)/drafts", apiKey: apiKey, body: draftPayload)).status == 200)
        #expect(inboxStore.loadAll().count == 1); #expect(inboxStore.loadAll().first?.sourceName == "Agent: Claude Code")

        permCenter.revoke(grantID: inboxGrant.id)
        permCenter.grant(appID: app.id, appName: app.name, scopes: [.writeDrafts], allowedOutputFolder: reportsDir.path, inferenceBudgetMicroUSD: 500_000, purpose: "Write to Reports folder", duration: .oneHour)
        let wrongFolderBody = try JSONSerialization.data(withJSONObject: ["title": "Wrong Folder", "content": "Should not write to Contracts.", "folder_name": "Contracts"])
        #expect((try await sendHTTP(method: "POST", url: "\(door.contextBaseURL)/drafts", apiKey: apiKey, body: wrongFolderBody)).status == 403)
        let traversalBody = try JSONSerialization.data(withJSONObject: ["title": "Traversal", "content": "No traversal.", "folder_name": "../Reports"])
        #expect((try await sendHTTP(method: "POST", url: "\(door.contextBaseURL)/drafts", apiKey: apiKey, body: traversalBody)).status == 403)

        let mcpWrite = try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": ["name": "cloak_write_draft", "arguments": ["title": "Weekly Report", "content": "First report body.", "folder_name": "Reports"]]])
        #expect((try await sendHTTP(method: "POST", url: door.contextMCPURL, apiKey: apiKey, body: mcpWrite)).status == 200)
        #expect((try await sendHTTP(method: "POST", url: door.contextMCPURL, apiKey: apiKey, body: mcpWrite)).status == 200)
        #expect((try FileManager.default.contentsOfDirectory(atPath: reportsDir.path).filter { $0.hasSuffix(".md") }.sorted()) == ["weekly-report-2.md", "weekly-report.md"])

        permCenter.recordInferenceSpend(for: app.id, microUSD: 300_000); #expect(permCenter.activeInferenceBudgetRemainingMicroUSD(for: app.id) == 200_000)
        permCenter.recordInferenceSpend(for: app.id, microUSD: 250_000); #expect(permCenter.activeInferenceBudgetRemainingMicroUSD(for: app.id) == 0)
        #expect(PermissionCenter(folder: permDir).activeInferenceBudgetRemainingMicroUSD(for: app.id) == 0)

        let chatBody = try JSONSerialization.data(withJSONObject: ["model": "deepseek-ai/DeepSeek-V3.1", "messages": [["role": "user", "content": "Hello"]]])
        let blockedCloud = try await sendHTTP(method: "POST", url: "\(door.address)/chat/completions", apiKey: apiKey, body: chatBody)
        #expect(blockedCloud.status == 403); #expect(String(decoding: blockedCloud.data, as: UTF8.self).contains("permission_budget_exhausted"))
    }

    @Test("AppleFoundationEngine.answerPrompt fails closed cleanly when Apple Intelligence is not ready")
    func appleFoundationPromptFailClosed() async throws {
        if !AppleFoundationEngine.currentStatus().isAvailable {
            await #expect(throws: AppleFoundationError.self) { _ = try await AppleFoundationEngine.answerPrompt("Summarize this note.") }
        } else {
            #expect(!(try await AppleFoundationEngine.answerPrompt("Reply with the single word OK.")).isEmpty)
        }
    }

    private func sendHTTP(method: String, url urlString: String, apiKey: String?, body: Data? = nil) async throws -> (status: Int, data: Data) {
        var request = URLRequest(url: try #require(URL(string: urlString))); request.httpMethod = method; request.timeoutInterval = 10
        if let apiKey { request.setValue("Bearer \(apiKey)", forHTTPHeaderField: "Authorization") }
        if let body { request.httpBody = body; request.setValue("application/json", forHTTPHeaderField: "Content-Type") }
        let session = URLSession(configuration: .ephemeral); defer { session.invalidateAndCancel() }
        let (data, response) = try await session.data(for: request)
        return (try #require(response as? HTTPURLResponse).statusCode, data)
    }
}
