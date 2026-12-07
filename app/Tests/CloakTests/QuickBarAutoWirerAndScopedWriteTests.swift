import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import CryptoKit
import Foundation
import Testing

@Suite("Quick Bar FM, Context MCP Auto-Wiring, Scoped Draft Writes, and Temporary Inference Budgets")
struct QuickBarAutoWirerAndScopedWriteTests {
    // MARK: - 1. Reversible Context MCP Auto-Wiring

    @Test("AgentAutoWirer wires and cleanly unwinds Context MCP for Claude Code, OpenCode, Codex, and Hermes without clobbering existing configs")
    func reversibleContextMCPAutoWiring() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-mcp-wire-\(UUID().uuidString)")
        let home = root.appending(path: "home", directoryHint: .isDirectory)
        let backups = root.appending(path: "backups", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let mcpURL = "http://127.0.0.1:41932/v1/context/mcp"
        let apiKey = "cloak-test-key-1234567890"

        // A. Claude Code (~/.claude.json) preserves unrelated keys and existing MCP servers.
        let claudeFile = home.appending(path: ".claude.json")
        let initialClaude: [String: Any] = [
            "theme": "dark",
            "mcpServers": [
                "existing-server": ["type": "stdio", "command": "npx"],
            ],
        ]
        try JSONSerialization.data(withJSONObject: initialClaude, options: [.prettyPrinted])
            .write(to: claudeFile, options: .atomic)

        let claudeOut = try AgentAutoWirer.wireContextMCP(
            toolID: "claude-code",
            toolName: "Claude Code",
            contextMCPURL: mcpURL,
            apiKey: apiKey,
            home: home,
            backupDir: backups
        )
        #expect(claudeOut.configPath == claudeFile.path)
        #expect(AgentAutoWirer.isContextMCPWired(toolID: "claude-code", contextMCPURL: mcpURL, home: home))
        let wiredClaude = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: claudeFile)) as? [String: Any])
        #expect(wiredClaude["theme"] as? String == "dark")
        let claudeServers = try #require(wiredClaude["mcpServers"] as? [String: Any])
        #expect(claudeServers["existing-server"] != nil)
        let cloakEntry = try #require(claudeServers[AgentAutoWirer.contextMCPServerName] as? [String: Any])
        #expect(cloakEntry["url"] as? String == mcpURL)

        let claudeRemoved = try AgentAutoWirer.unwireContextMCP(toolID: "claude-code", home: home, backupDir: backups)
        #expect(claudeRemoved)
        #expect(!AgentAutoWirer.isContextMCPWired(toolID: "claude-code", contextMCPURL: mcpURL, home: home))
        let restoredClaude = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: claudeFile)) as? [String: Any])
        #expect(restoredClaude["theme"] as? String == "dark")
        let restoredServers = try #require(restoredClaude["mcpServers"] as? [String: Any])
        #expect(restoredServers["existing-server"] != nil)
        #expect(restoredServers[AgentAutoWirer.contextMCPServerName] == nil)

        // B. OpenCode (~/.config/opencode/opencode.json) preserves provider.cloak when toggling mcp.cloak-context.
        let ocDir = home.appending(path: ".config/opencode", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: ocDir, withIntermediateDirectories: true)
        let ocFile = ocDir.appending(path: "opencode.json")
        let initialOC: [String: Any] = [
            "provider": ["cloak": ["name": "Cloak"]],
        ]
        try JSONSerialization.data(withJSONObject: initialOC).write(to: ocFile, options: .atomic)
        _ = try AgentAutoWirer.wireContextMCP(
            toolID: "opencode",
            toolName: "OpenCode",
            contextMCPURL: mcpURL,
            apiKey: apiKey,
            home: home,
            backupDir: backups
        )
        #expect(AgentAutoWirer.isContextMCPWired(toolID: "opencode", contextMCPURL: mcpURL, home: home))
        #expect(try AgentAutoWirer.unwireContextMCP(toolID: "opencode", home: home, backupDir: backups))
        let restoredOC = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: ocFile)) as? [String: Any])
        #expect(restoredOC["provider"] != nil)
        #expect(restoredOC["mcp"] == nil)

        // C. Codex (~/.codex/config.toml) keeps MCP block independent of LLM provider block.
        let codexTool = DetectedCodingTool(id: "codex", name: "Codex", path: "/usr/local/bin/codex")
        _ = try AgentAutoWirer.wire(
            tool: codexTool,
            baseURL: "http://127.0.0.1:41932",
            openAIBaseURL: "http://127.0.0.1:41932/v1",
            apiKey: apiKey,
            home: home,
            backupDir: backups
        )
        _ = try AgentAutoWirer.wireContextMCP(
            toolID: "codex",
            toolName: "Codex",
            contextMCPURL: mcpURL,
            apiKey: apiKey,
            home: home,
            backupDir: backups
        )
        #expect(AgentAutoWirer.isContextMCPWired(toolID: "codex", contextMCPURL: mcpURL, home: home))
        // Unwiring MCP leaves LLM wiring intact!
        #expect(try AgentAutoWirer.unwireContextMCP(toolID: "codex", home: home, backupDir: backups))
        #expect(!AgentAutoWirer.isContextMCPWired(toolID: "codex", contextMCPURL: mcpURL, home: home))
        #expect(AgentAutoWirer.isWired(
            toolID: "codex",
            baseURL: "http://127.0.0.1:41932",
            openAIBaseURL: "http://127.0.0.1:41932/v1",
            home: home
        ))

        // D. Antigravity (~/.gemini/config/mcp_config.json) preserves existing MCP servers on wire/unwire.
        let agyDir = home.appending(path: ".gemini/config", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: agyDir, withIntermediateDirectories: true)
        let agyMCPFile = agyDir.appending(path: "mcp_config.json")
        let initialAgy: [String: Any] = [
            "mcpServers": [
                "existing-tool": ["command": "node", "args": ["server.js"]],
            ],
        ]
        try JSONSerialization.data(withJSONObject: initialAgy, options: [.prettyPrinted])
            .write(to: agyMCPFile, options: .atomic)
        #expect(AgentAutoWirer.supportsNativeContextMCP(toolID: "antigravity"))
        let agyOut = try AgentAutoWirer.wireContextMCP(
            toolID: "antigravity",
            toolName: "Antigravity",
            contextMCPURL: mcpURL,
            apiKey: apiKey,
            home: home,
            backupDir: backups
        )
        #expect(agyOut.configPath == agyMCPFile.path)
        #expect(AgentAutoWirer.isContextMCPWired(toolID: "antigravity", contextMCPURL: mcpURL, home: home))
        #expect(try AgentAutoWirer.unwireContextMCP(toolID: "antigravity", home: home, backupDir: backups))
        #expect(!AgentAutoWirer.isContextMCPWired(toolID: "antigravity", contextMCPURL: mcpURL, home: home))
        let restoredAgy = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: agyMCPFile)) as? [String: Any])
        let restoredAgyServers = try #require(restoredAgy["mcpServers"] as? [String: Any])
        #expect(restoredAgyServers["existing-tool"] != nil)
        #expect(restoredAgyServers[AgentAutoWirer.contextMCPServerName] == nil)

        // E. Pi (~/.pi/agent/models.json) wires & cleanly unwinds native provider config, and LocalToolDetector detects Antigravity, ChatGPT, and Pi.
        try FileManager.default.createDirectory(at: home.appending(path: ".gemini/antigravity"), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: home.appending(path: ".pi/agent"), withIntermediateDirectories: true)
        let binDir = root.appending(path: "bin", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: binDir, withIntermediateDirectories: true)
        let codexBin = binDir.appending(path: "codex")
        try Data("#!/bin/sh\nexit 0\n".utf8).write(to: codexBin)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: codexBin.path)
        let detected = LocalToolDetector.detectInstalled(
            specs: LocalToolDetector.knownSpecs.filter { ["antigravity", "codex", "pi"].contains($0.id) },
            searchDirectories: [binDir],
            checkAppBundles: true,
            home: home
        )
        #expect(detected.map(\.id) == ["antigravity", "codex", "pi"])
        #expect(detected.map(\.name) == ["Antigravity", "ChatGPT", "Pi"])

        let piTool = DetectedCodingTool(id: "pi", name: "Pi", path: home.appending(path: ".pi/agent").path)
        let piOut = try AgentAutoWirer.wire(
            tool: piTool,
            baseURL: "http://127.0.0.1:41932",
            openAIBaseURL: "http://127.0.0.1:41932/v1",
            apiKey: apiKey,
            home: home,
            backupDir: backups
        )
        #expect(piOut.mode == .nativeConfig)
        #expect(AgentAutoWirer.isWired(toolID: "pi", baseURL: "http://127.0.0.1:41932", openAIBaseURL: "http://127.0.0.1:41932/v1", home: home))
        #expect(AgentAutoWirer.wiredAPIKey(toolID: "pi", home: home) == apiKey)
        #expect(try AgentAutoWirer.unwire(toolID: "pi", home: home, backupDir: backups))
        #expect(!AgentAutoWirer.isWired(toolID: "pi", baseURL: "http://127.0.0.1:41932", openAIBaseURL: "http://127.0.0.1:41932/v1", home: home))

        // F. Non-native agent (Hermes) writes owner-only ~/.cloak/agents/hermes-mcp.json and removes cleanly.
        _ = try AgentAutoWirer.wireContextMCP(
            toolID: "hermes",
            toolName: "Hermes",
            contextMCPURL: mcpURL,
            apiKey: apiKey,
            home: home,
            backupDir: backups
        )
        #expect(AgentAutoWirer.isContextMCPWired(toolID: "hermes", contextMCPURL: mcpURL, home: home))
        #expect(try AgentAutoWirer.unwireContextMCP(toolID: "hermes", home: home, backupDir: backups))
        #expect(!AgentAutoWirer.isContextMCPWired(toolID: "hermes", contextMCPURL: mcpURL, home: home))
    }

    // MARK: - 2. Scoped Write Drafts & Temporary Inference Spend Budget

    @Test("Context API enforces scoped write_drafts (Private Inbox vs approved output folder, zero overwrites, secret rejection) and Door enforces temporary inference budgets")
    @MainActor
    func scopedDraftWriteAndTemporaryInferenceBudgetEnforcement() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "cloak-write-budget-\(UUID().uuidString)")
        let reportsDir = root.appending(path: "Reports", directoryHint: .isDirectory)
        let otherDir = root.appending(path: "Contracts", directoryHint: .isDirectory)
        let inboxDir = root.appending(path: "inbox", directoryHint: .isDirectory)
        let permDir = root.appending(path: "permissions", directoryHint: .isDirectory)
        let walletDir = root.appending(path: "wallet", directoryHint: .isDirectory)
        let agentsFile = root.appending(path: "agents")
        let ragDB = root.appending(path: "rag.sqlite")
        try FileManager.default.createDirectory(at: reportsDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: otherDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: walletDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let inboxStore = PrivateInboxStore(folder: inboxDir)
        let rag = LocalFolderRAGIndex(databaseURL: ragDB)
        let permCenter = PermissionCenter(folder: permDir)
        let snapshot = LocalContextSnapshot(
            approvedFolders: [reportsDir.path, otherDir.path],
            ragIndex: rag,
            inboxStore: inboxStore
        )

        let parts = Door.Parts(
            reword: { texts throws(RewriteStop) in texts },
            queue: PayQueue { _, _ in throw POSIXError(.EIO) },
            exchange: { _, _ in throw POSIXError(.EIO) },
            wallet: { nil },
            key: { Data() },
            sealing: { SymmetricKey(size: .bits256) },
            macRoute: { .near },
            routeAllowed: { _ in nil },
            nearComplete: { _ in
                Issue.record("Exhausted temporary permission budget must block BEFORE calling NEAR")
                throw POSIXError(.EIO)
            },
            contextProvider: { _ in snapshot }
        )
        let door = Door(file: agentsFile, wallet: walletDir, parts: parts, permissionCenter: permCenter, port: { 0 })
        await door.open()
        defer { Task { await door.close() } }

        let apiKey = try #require(await door.add("Claude Code"))
        let app = try #require(door.apps.first { $0.name == "Claude Code" })

        // 1. Without `.writeDrafts` grant, POST /v1/context/drafts fails closed with 403.
        let draftPayload = try JSONSerialization.data(withJSONObject: [
            "title": "Weekly Report",
            "content": "Summary of milestones completed this week.",
            "purpose": "Save weekly summary",
        ])
        let deniedWrite = try await sendHTTP(method: "POST", url: "\(door.contextBaseURL)/drafts", apiKey: apiKey, body: draftPayload)
        #expect(deniedWrite.status == 403)
        #expect(inboxStore.loadAll().isEmpty)

        // 2. Grant Private Inbox `.writeDrafts` (allowedOutputFolder == nil) + $0.50 temporary inference budget.
        let inboxGrant = permCenter.grant(
            appID: app.id,
            appName: app.name,
            scopes: [.writeDrafts],
            allowedOutputFolder: nil,
            inferenceBudgetMicroUSD: 500_000,
            purpose: "Draft weekly report",
            duration: .oneHour
        )
        #expect(permCenter.activeInferenceBudgetRemainingMicroUSD(for: app.id) == 500_000)

        // Secret-bearing draft is rejected with 400 secret_detected before writing anything!
        let syntheticSecret = "sk_live_" + "CloakDemoSyntheticKey00001"
        let secretDraft = try JSONSerialization.data(withJSONObject: [
            "title": "Leaky Draft",
            "content": "API key: \(syntheticSecret)",
        ])
        let secretRes = try await sendHTTP(method: "POST", url: "\(door.contextBaseURL)/drafts", apiKey: apiKey, body: secretDraft)
        #expect(secretRes.status == 400)
        #expect(inboxStore.loadAll().isEmpty)

        // Writing into a Library folder under a Private-Inbox-only grant fails closed with 403!
        let folderAttempt = try JSONSerialization.data(withJSONObject: [
            "title": "Weekly Report",
            "content": "Trying to write directly to Reports.",
            "folder_name": "Reports",
        ])
        let folderDenied = try await sendHTTP(method: "POST", url: "\(door.contextBaseURL)/drafts", apiKey: apiKey, body: folderAttempt)
        #expect(folderDenied.status == 403)

        // Writing to Private Inbox succeeds!
        let inboxOK = try await sendHTTP(method: "POST", url: "\(door.contextBaseURL)/drafts", apiKey: apiKey, body: draftPayload)
        #expect(inboxOK.status == 200)
        #expect(inboxStore.loadAll().count == 1)
        #expect(inboxStore.loadAll().first?.sourceName == "Agent: Claude Code")

        // 3. Replace with folder-scoped grant for `Reports` -> allows collision-safe new files in Reports ONLY.
        permCenter.revoke(grantID: inboxGrant.id)
        permCenter.grant(
            appID: app.id,
            appName: app.name,
            scopes: [.writeDrafts],
            allowedOutputFolder: reportsDir.path,
            inferenceBudgetMicroUSD: 500_000,
            purpose: "Write to Reports folder",
            duration: .oneHour
        )

        // Path traversal or wrong approved folder (`Contracts`) is rejected with 403.
        let wrongFolderBody = try JSONSerialization.data(withJSONObject: [
            "title": "Wrong Folder",
            "content": "Should not write to Contracts.",
            "folder_name": "Contracts",
        ])
        let wrongFolderRes = try await sendHTTP(method: "POST", url: "\(door.contextBaseURL)/drafts", apiKey: apiKey, body: wrongFolderBody)
        #expect(wrongFolderRes.status == 403)

        let traversalBody = try JSONSerialization.data(withJSONObject: [
            "title": "Traversal",
            "content": "No traversal.",
            "folder_name": "../Reports",
        ])
        let traversalRes = try await sendHTTP(method: "POST", url: "\(door.contextBaseURL)/drafts", apiKey: apiKey, body: traversalBody)
        #expect(traversalRes.status == 403)

        // Two writes with identical title create two separate files (zero overwrites) via MCP `cloak_write_draft`!
        let mcpWrite = try JSONSerialization.data(withJSONObject: [
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": [
                "name": "cloak_write_draft",
                "arguments": [
                    "title": "Weekly Report",
                    "content": "First report body.",
                    "folder_name": "Reports",
                ],
            ],
        ])
        let write1 = try await sendHTTP(method: "POST", url: door.contextMCPURL, apiKey: apiKey, body: mcpWrite)
        #expect(write1.status == 200)
        let write2 = try await sendHTTP(method: "POST", url: door.contextMCPURL, apiKey: apiKey, body: mcpWrite)
        #expect(write2.status == 200)
        let files = try FileManager.default.contentsOfDirectory(atPath: reportsDir.path).filter { $0.hasSuffix(".md") }.sorted()
        #expect(files == ["weekly-report-2.md", "weekly-report.md"])

        // 4. Temporary inference budget deducts, persists across reload, and blocks Door cloud calls at $0 remaining!
        permCenter.recordInferenceSpend(for: app.id, microUSD: 300_000)
        #expect(permCenter.activeInferenceBudgetRemainingMicroUSD(for: app.id) == 200_000)
        permCenter.recordInferenceSpend(for: app.id, microUSD: 250_000)
        #expect(permCenter.activeInferenceBudgetRemainingMicroUSD(for: app.id) == 0)

        let reloaded = PermissionCenter(folder: permDir)
        #expect(reloaded.activeInferenceBudgetRemainingMicroUSD(for: app.id) == 0)

        // Cloud completion attempt through Door is blocked with 403 permission_budget_exhausted BEFORE calling NEAR!
        let chatBody = try JSONSerialization.data(withJSONObject: [
            "model": "deepseek-ai/DeepSeek-V3.1",
            "messages": [["role": "user", "content": "Hello"]],
        ])
        let blockedCloud = try await sendHTTP(method: "POST", url: "\(door.address)/chat/completions", apiKey: apiKey, body: chatBody)
        #expect(blockedCloud.status == 403)
        let blockedText = String(decoding: blockedCloud.data, as: UTF8.self)
        #expect(blockedText.contains("permission_budget_exhausted"))
    }

    // MARK: - 3. AppleFoundationEngine Quick Bar Prompt Path

    @Test("AppleFoundationEngine.answerPrompt fails closed cleanly when Apple Intelligence is not ready")
    func appleFoundationPromptFailClosed() async throws {
        let status = AppleFoundationEngine.currentStatus()
        if !status.isAvailable {
            await #expect(throws: AppleFoundationError.self) {
                _ = try await AppleFoundationEngine.answerPrompt("Summarize this note.")
            }
        } else {
            let reply = try await AppleFoundationEngine.answerPrompt("Reply with the single word OK.")
            #expect(!reply.isEmpty)
        }
    }

    // MARK: - HTTP Helper

    private func sendHTTP(
        method: String,
        url urlString: String,
        apiKey: String?,
        body: Data? = nil
    ) async throws -> (status: Int, data: Data) {
        let url = try #require(URL(string: urlString))
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.timeoutInterval = 10
        if let apiKey {
            request.setValue("Bearer \(apiKey)", forHTTPHeaderField: "Authorization")
        }
        if let body {
            request.httpBody = body
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        let session = URLSession(configuration: .ephemeral)
        defer { session.invalidateAndCancel() }
        let (data, response) = try await session.data(for: request)
        let http = try #require(response as? HTTPURLResponse)
        return (http.statusCode, data)
    }
}
