import Foundation

/// Safe, reversible 1-click config wirer for local coding agents detected on this Mac.
public enum AgentAutoWirer {
    public enum WiringMode: String, Sendable, Equatable { case nativeConfig, envProfile }

    public struct WireOutcome: Sendable, Equatable {
        public let toolID: String, toolName: String, mode: WiringMode, configPath: String, summary: String, launchHint: String?
        public init(toolID: String, toolName: String, mode: WiringMode, configPath: String, summary: String, launchHint: String?) {
            self.toolID = toolID; self.toolName = toolName; self.mode = mode; self.configPath = configPath; self.summary = summary; self.launchHint = launchHint
        }
    }

    public struct ContextMCPWireOutcome: Sendable, Equatable {
        public let toolID: String, toolName: String, configPath: String, summary: String
        public init(toolID: String, toolName: String, configPath: String, summary: String) { self.toolID = toolID; self.toolName = toolName; self.configPath = configPath; self.summary = summary }
    }

    public static let contextMCPServerName = "cloak-context"

    private struct JSONBackup: Codable { let existed: Bool, previousValues: [String: String?] }
    private struct RawJSONEntryBackup: Codable { let existed: Bool, previousEntryJSON: Data? }
    private struct TextBackup: Codable { let existed: Bool, previousContent: String? }

    private static let managedStart = "# >>> cloak-managed >>>", managedEnd = "# <<< cloak-managed <<<"
    private static let mcpManagedStart = "# >>> cloak-context-mcp >>>", mcpManagedEnd = "# <<< cloak-context-mcp <<<"
    private static let claudeEnvKeys = ["ANTHROPIC_BASE_URL", "ANTHROPIC_API_KEY", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"]

    public static func isWired(toolID: String, baseURL: String, openAIBaseURL: String, home: URL = FileManager.default.homeDirectoryForCurrentUser) -> Bool {
        switch toolID {
        case "claude-code": jsonString(at: home.appending(path: ".claude/settings.json"), path: ["env", "ANTHROPIC_BASE_URL"]) == baseURL
        case "opencode": jsonString(at: home.appending(path: ".config/opencode/opencode.json"), path: ["provider", "cloak", "options", "baseURL"]) == openAIBaseURL
        case "goose": fileContains(home.appending(path: ".config/goose/config.yaml"), [managedStart, baseURL])
        case "codex": fileContains(home.appending(path: ".codex/config.toml"), [managedStart, openAIBaseURL])
        case "pi": jsonString(at: home.appending(path: ".pi/agent/models.json"), path: ["providers", "cloak", "baseUrl"]) == openAIBaseURL
        case "prime-agent": jsonString(at: home.appending(path: ".prime/agent/models.json"), path: ["providers", "cloak", "baseUrl"]) == openAIBaseURL
        case "fx": jsonString(at: home.appending(path: ".fx/settings.json"), path: ["providers", "cloak", "base_url"]) == openAIBaseURL
        default: ((try? String(contentsOf: home.appending(path: ".cloak/agents/\(toolID).env"), encoding: .utf8)).map { $0.contains(openAIBaseURL) || $0.contains(baseURL) }) ?? false
        }
    }

    public static func wiredAPIKey(toolID: String, home: URL = FileManager.default.homeDirectoryForCurrentUser) -> String? {
        switch toolID {
        case "claude-code": jsonString(at: home.appending(path: ".claude/settings.json"), path: ["env", "ANTHROPIC_API_KEY"]).flatMap { $0.isEmpty ? nil : $0 }
        case "opencode": jsonString(at: home.appending(path: ".config/opencode/opencode.json"), path: ["provider", "cloak", "options", "apiKey"]).flatMap { $0.isEmpty ? nil : $0 }
        case "goose": extractPrefixedLine(at: home.appending(path: ".config/goose/config.yaml"), prefixes: ["OPENAI_API_KEY:"])
        case "pi": jsonString(at: home.appending(path: ".pi/agent/models.json"), path: ["providers", "cloak", "apiKey"]).flatMap { $0.isEmpty ? nil : $0 }
        case "prime-agent": jsonString(at: home.appending(path: ".prime/agent/models.json"), path: ["providers", "cloak", "apiKey"]).flatMap { $0.isEmpty ? nil : $0 }
        default: extractPrefixedLine(at: home.appending(path: ".cloak/agents/\(toolID).env"), prefixes: ["export CLOAK_CODEX_API_KEY=", "export CLOAK_FX_API_KEY=", "export OPENAI_API_KEY="])
        }
    }

    public static func wire(
        tool: DetectedCodingTool, baseURL: String, openAIBaseURL: String, apiKey: String,
        home: URL = FileManager.default.homeDirectoryForCurrentUser, backupDir: URL? = nil
    ) throws -> WireOutcome {
        let backups = backupDir ?? home.appending(path: ".cloak/agent-backups")
        try FileManager.default.createDirectory(at: backups, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])

        func native(_ target: URL, _ summary: String, _ hint: String) -> WireOutcome {
            WireOutcome(toolID: tool.id, toolName: tool.name, mode: .nativeConfig, configPath: target.path, summary: summary, launchHint: hint)
        }
        func envOutcome(_ lines: [String], summary: String? = nil, hint: String) throws -> WireOutcome {
            let envFile = try writeEnvProfile(toolID: tool.id, lines: lines, home: home)
            return WireOutcome(toolID: tool.id, toolName: tool.name, mode: .envProfile, configPath: envFile.path,
                               summary: summary ?? "Saved owner-only Cloak profile to ~/.cloak/agents/\(tool.id).env (0600).", launchHint: hint)
        }

        switch tool.id {
        case "claude-code":
            let target = home.appending(path: ".claude/settings.json")
            try mergeClaudeCodeSettings(at: target, baseURL: baseURL, apiKey: apiKey, backupFile: backups.appending(path: "claude-code.json"))
            return native(target, "Configured ~/.claude/settings.json with Cloak's local Anthropic endpoint and nonessential telemetry disabled.",
                          "Run `claude` in any terminal — requests now route through Cloak automatically.")
        case "opencode":
            let target = home.appending(path: ".config/opencode/opencode.json")
            try mergeJSONDictionaryEntry(at: target, containerKey: "provider", entryKey: "cloak",
                                         entryValue: ["npm": "@ai-sdk/openai-compatible", "name": "Cloak", "options": ["baseURL": openAIBaseURL, "apiKey": apiKey]],
                                         backupFile: backups.appending(path: "opencode.json"))
            return native(target, "Added the `cloak` provider to ~/.config/opencode/opencode.json.", "Open OpenCode and select the Cloak provider.")
        case "goose":
            let target = home.appending(path: ".config/goose/config.yaml")
            let block = "\(managedStart)\nGOOSE_PROVIDER: openai\nOPENAI_HOST: \"\(baseURL)\"\nOPENAI_BASE_PATH: \"v1/chat/completions\"\nOPENAI_API_KEY: \"\(apiKey)\"\n\(managedEnd)"
            try mergeManagedBlock(at: target, block: block, backupFile: backups.appending(path: "goose.json"))
            return native(target, "Added Cloak's OpenAI settings for this Mac to ~/.config/goose/config.yaml.", "Run `goose session` — requests now route through Cloak.")
        case "codex":
            let target = home.appending(path: ".codex/config.toml")
            let envFile = try writeEnvProfile(toolID: tool.id, lines: ["export OPENAI_BASE_URL=\"\(openAIBaseURL)\"", "export OPENAI_API_KEY=\"\(apiKey)\"", "export CLOAK_CODEX_API_KEY=\"\(apiKey)\""], home: home)
            let block = "\(managedStart)\n[model_providers.cloak]\nname = \"Cloak\"\nbase_url = \"\(openAIBaseURL)\"\nenv_key = \"CLOAK_CODEX_API_KEY\"\nwire_api = \"chat\"\n\(managedEnd)"
            try mergeManagedBlock(at: target, block: block, backupFile: backups.appending(path: "codex.json"))
            return native(target, "Added `[model_providers.cloak]` to ~/.codex/config.toml and saved scoped env to \(envFile.path).", "Run `source ~/.cloak/agents/codex.env && codex -c model_provider=cloak`.")
        case "pi":
            let target = home.appending(path: ".pi/agent/models.json")
            try mergeJSONDictionaryEntry(at: target, containerKey: "providers", entryKey: "cloak",
                                         entryValue: ["name": "Regents Cloak", "baseUrl": openAIBaseURL, "api": "openai-completions", "apiKey": apiKey, "models": [["id": "cloak", "name": "Cloak (Active Rail)"]]],
                                         backupFile: backups.appending(path: "pi.json"))
            return native(target, "Added the `cloak` provider to ~/.pi/agent/models.json (0600).", "Run `pi --provider cloak --model cloak` (or select Cloak in `/model`) — requests now route through Cloak.")
        case "prime-agent":
            let target = home.appending(path: ".prime/agent/models.json")
            try mergeJSONDictionaryEntry(at: target, containerKey: "providers", entryKey: "cloak",
                                         entryValue: ["name": "Regents Cloak", "baseUrl": openAIBaseURL, "api": "openai-completions", "apiKey": apiKey, "models": [["id": "cloak", "name": "Cloak (Active Rail)"]]],
                                         backupFile: backups.appending(path: "prime-agent.json"))
            return native(target, "Added the `cloak` provider to ~/.prime/agent/models.json (0600).", "Run `prime-agent --provider cloak --model cloak` — requests now route through Cloak.")
        case "fx":
            let target = home.appending(path: ".fx/settings.json")
            let envFile = try writeEnvProfile(toolID: tool.id, lines: ["export CLOAK_FX_API_KEY=\"\(apiKey)\"", "export OPENAI_BASE_URL=\"\(openAIBaseURL)\"", "export OPENAI_API_KEY=\"\(apiKey)\""], home: home)
            try mergeJSONDictionaryEntry(at: target, containerKey: "providers", entryKey: "cloak",
                                         entryValue: ["protocol": "openai-chat-completions", "base_url": openAIBaseURL, "auth": ["type": "bearer", "env": "CLOAK_FX_API_KEY"],
                                                      "fetch_models": false, "model_defaults": ["context_window": 128_000, "max_output_tokens": 8_192, "supports_tool_use": true]],
                                         backupFile: backups.appending(path: "fx.json"))
            return native(target, "Added the `cloak` provider to ~/.fx/settings.json and saved scoped key to \(envFile.path) (0600).", "source ~/.cloak/agents/fx.env && fx --provider cloak")
        case "hermes": return try envOutcome(["export OPENAI_BASE_URL=\"\(openAIBaseURL)\"", "export OPENAI_API_KEY=\"\(apiKey)\""], hint: "source ~/.cloak/agents/hermes.env && hermes")
        case "aider": return try envOutcome(["export OPENAI_API_BASE=\"\(openAIBaseURL)\"", "export OPENAI_BASE_URL=\"\(openAIBaseURL)\"", "export OPENAI_API_KEY=\"\(apiKey)\""], hint: "source ~/.cloak/agents/aider.env && aider --model openai/cloak")
        case "cline": return try envOutcome(["export OPENAI_BASE_URL=\"\(openAIBaseURL)\"", "export OPENAI_API_KEY=\"\(apiKey)\"", "export ANTHROPIC_BASE_URL=\"\(baseURL)\"", "export ANTHROPIC_API_KEY=\"\(apiKey)\""], hint: "source ~/.cloak/agents/cline.env && cline (or set OpenAI-Compatible Base URL to \(openAIBaseURL))")
        case "continue": return try envOutcome(["export OPENAI_BASE_URL=\"\(openAIBaseURL)\"", "export OPENAI_API_KEY=\"\(apiKey)\""], hint: "source ~/.cloak/agents/continue.env && cn (or set apiBase: \(openAIBaseURL) in ~/.continue/config.yaml)")
        case "zed": return try envOutcome(["export OPENAI_BASE_URL=\"\(openAIBaseURL)\"", "export OPENAI_API_KEY=\"\(apiKey)\"", "export ANTHROPIC_BASE_URL=\"\(baseURL)\"", "export ANTHROPIC_API_KEY=\"\(apiKey)\""], hint: "In Zed Settings → Agent Panel → OpenAI Compatible, set api_url to \(openAIBaseURL) (or `source ~/.cloak/agents/zed.env`).")
        case "antigravity":
            let hint = tool.path.hasSuffix(".app") ? "In Antigravity Settings → Custom Provider / MCP, use \(openAIBaseURL) and your Cloak API key (or run `source ~/.cloak/agents/antigravity.env`)." : "source ~/.cloak/agents/antigravity.env && agy"
            return try envOutcome(["export OPENAI_BASE_URL=\"\(openAIBaseURL)\"", "export OPENAI_API_KEY=\"\(apiKey)\"", "export ANTHROPIC_BASE_URL=\"\(baseURL)\"", "export ANTHROPIC_API_KEY=\"\(apiKey)\""], summary: "Saved owner-only Cloak credentials to ~/.cloak/agents/antigravity.env (0600).", hint: hint)
        case "grok-build":
            let hint = tool.path.hasSuffix(".app") ? "In Grok Build Settings → Models → Override OpenAI Base URL, paste \(openAIBaseURL) and your Cloak API key (or run `source ~/.cloak/agents/grok-build.env`)." : "source ~/.cloak/agents/grok-build.env && grok"
            return try envOutcome(["export OPENAI_BASE_URL=\"\(openAIBaseURL)\"", "export OPENAI_API_KEY=\"\(apiKey)\"", "export XAI_API_BASE=\"\(openAIBaseURL)\"", "export XAI_API_KEY=\"\(apiKey)\""], summary: "Saved owner-only Cloak credentials to ~/.cloak/agents/grok-build.env (0600).", hint: hint)
        default: return try envOutcome(["export OPENAI_BASE_URL=\"\(openAIBaseURL)\"", "export OPENAI_API_KEY=\"\(apiKey)\""], hint: "source ~/.cloak/agents/\(tool.id).env")
        }
    }

    @discardableResult
    public static func unwire(toolID: String, home: URL = FileManager.default.homeDirectoryForCurrentUser, backupDir: URL? = nil) throws -> Bool {
        let fm = FileManager.default, backups = backupDir ?? home.appending(path: ".cloak/agent-backups"); var changed = false
        func removeEnv(_ id: String, throwOnErr: Bool = false) throws {
            let envFile = home.appending(path: ".cloak/agents/\(id).env"); guard fm.fileExists(atPath: envFile.path) else { return }
            if throwOnErr { try fm.removeItem(at: envFile) } else { try? fm.removeItem(at: envFile) }; changed = true
        }
        switch toolID {
        case "claude-code": changed = try restoreClaudeCodeSettings(at: home.appending(path: ".claude/settings.json"), backupFile: backups.appending(path: "claude-code.json"))
        case "opencode": changed = try restoreJSONDictionaryEntry(at: home.appending(path: ".config/opencode/opencode.json"), containerKey: "provider", entryKey: "cloak", requireEntry: false, backupFile: backups.appending(path: "opencode.json"))
        case "goose": changed = try removeManagedBlock(at: home.appending(path: ".config/goose/config.yaml"), backupFile: backups.appending(path: "goose.json"))
        case "codex": changed = try removeManagedBlock(at: home.appending(path: ".codex/config.toml"), backupFile: backups.appending(path: "codex.json")); try removeEnv("codex")
        case "pi": changed = try restoreJSONDictionaryEntry(at: home.appending(path: ".pi/agent/models.json"), containerKey: "providers", entryKey: "cloak", requireEntry: false, backupFile: backups.appending(path: "pi.json"))
        case "prime-agent": changed = try restoreJSONDictionaryEntry(at: home.appending(path: ".prime/agent/models.json"), containerKey: "providers", entryKey: "cloak", requireEntry: false, backupFile: backups.appending(path: "prime-agent.json"))
        case "fx": changed = try restoreJSONDictionaryEntry(at: home.appending(path: ".fx/settings.json"), containerKey: "providers", entryKey: "cloak", requireEntry: false, backupFile: backups.appending(path: "fx.json")); try removeEnv("fx")
        default: try removeEnv(toolID, throwOnErr: true)
        }
        if (try? unwireContextMCP(toolID: toolID, home: home, backupDir: backups)) == true { changed = true }
        return changed
    }

    // MARK: - Reversible 1-Click Context API (MCP) Wiring

    public static func supportsNativeContextMCP(toolID: String) -> Bool { ["claude-code", "antigravity", "opencode", "codex"].contains(toolID) }

    public static func isContextMCPWired(toolID: String, contextMCPURL: String, home: URL = FileManager.default.homeDirectoryForCurrentUser) -> Bool {
        switch toolID {
        case "claude-code": jsonString(at: home.appending(path: ".claude.json"), path: ["mcpServers", contextMCPServerName, "url"]) == contextMCPURL
        case "antigravity": jsonString(at: home.appending(path: ".gemini/config/mcp_config.json"), path: ["mcpServers", contextMCPServerName, "url"]) == contextMCPURL
        case "opencode": jsonString(at: home.appending(path: ".config/opencode/opencode.json"), path: ["mcp", contextMCPServerName, "url"]) == contextMCPURL
        case "codex": fileContains(home.appending(path: ".codex/config.toml"), [mcpManagedStart, contextMCPURL])
        default: jsonString(at: home.appending(path: ".cloak/agents/\(toolID)-mcp.json"), path: ["mcpServers", contextMCPServerName, "url"]) == contextMCPURL
        }
    }

    public static func wireContextMCP(
        toolID: String, toolName: String, contextMCPURL: String, apiKey: String,
        home: URL = FileManager.default.homeDirectoryForCurrentUser, backupDir: URL? = nil
    ) throws -> ContextMCPWireOutcome {
        let backups = backupDir ?? home.appending(path: ".cloak/agent-backups")
        try FileManager.default.createDirectory(at: backups, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        switch toolID {
        case "claude-code":
            let target = home.appending(path: ".claude.json")
            try mergeJSONDictionaryEntry(at: target, containerKey: "mcpServers", entryKey: contextMCPServerName,
                                         entryValue: ["type": "http", "url": contextMCPURL, "headers": ["Authorization": "Bearer \(apiKey)"]], backupFile: backups.appending(path: "claude-code-mcp.json"))
            return ContextMCPWireOutcome(toolID: toolID, toolName: toolName, configPath: target.path, summary: "Added `\(contextMCPServerName)` Streamable HTTP MCP server to ~/.claude.json (0600).")
        case "antigravity":
            let target = home.appending(path: ".gemini/config/mcp_config.json")
            try mergeJSONDictionaryEntry(at: target, containerKey: "mcpServers", entryKey: contextMCPServerName,
                                         entryValue: ["url": contextMCPURL, "headers": ["Authorization": "Bearer \(apiKey)"]], backupFile: backups.appending(path: "antigravity-mcp.json"))
            return ContextMCPWireOutcome(toolID: toolID, toolName: toolName, configPath: target.path, summary: "Added `\(contextMCPServerName)` Streamable HTTP MCP server to ~/.gemini/config/mcp_config.json (0600).")
        case "opencode":
            let target = home.appending(path: ".config/opencode/opencode.json")
            try mergeJSONDictionaryEntry(at: target, containerKey: "mcp", entryKey: contextMCPServerName,
                                         entryValue: ["type": "remote", "url": contextMCPURL, "headers": ["Authorization": "Bearer \(apiKey)"], "enabled": true], backupFile: backups.appending(path: "opencode-mcp.json"))
            return ContextMCPWireOutcome(toolID: toolID, toolName: toolName, configPath: target.path, summary: "Added `\(contextMCPServerName)` remote MCP server to ~/.config/opencode/opencode.json (0600).")
        case "codex":
            let target = home.appending(path: ".codex/config.toml")
            let block = "\(mcpManagedStart)\n[mcp_servers.cloak_context]\nurl = \"\(contextMCPURL)\"\nbearer_token_env_var = \"CLOAK_CODEX_API_KEY\"\n\(mcpManagedEnd)"
            try mergeManagedBlock(at: target, start: mcpManagedStart, end: mcpManagedEnd, block: block, backupFile: backups.appending(path: "codex-mcp.json"))
            return ContextMCPWireOutcome(toolID: toolID, toolName: toolName, configPath: target.path, summary: "Added `[mcp_servers.cloak_context]` to ~/.codex/config.toml (uses CLOAK_CODEX_API_KEY).")
        default:
            let dir = home.appending(path: ".cloak/agents")
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            let target = dir.appending(path: "\(toolID)-mcp.json")
            try writeJSON(["mcpServers": [contextMCPServerName: ["type": "http", "url": contextMCPURL, "headers": ["Authorization": "Bearer \(apiKey)"]]]], to: target)
            return ContextMCPWireOutcome(toolID: toolID, toolName: toolName, configPath: target.path, summary: "Saved owner-only Context MCP config to ~/.cloak/agents/\(toolID)-mcp.json (0600).")
        }
    }

    @discardableResult
    public static func unwireContextMCP(toolID: String, home: URL = FileManager.default.homeDirectoryForCurrentUser, backupDir: URL? = nil) throws -> Bool {
        let backups = backupDir ?? home.appending(path: ".cloak/agent-backups")
        switch toolID {
        case "claude-code": return try restoreJSONDictionaryEntry(at: home.appending(path: ".claude.json"), containerKey: "mcpServers", entryKey: contextMCPServerName, backupFile: backups.appending(path: "claude-code-mcp.json"))
        case "antigravity": return try restoreJSONDictionaryEntry(at: home.appending(path: ".gemini/config/mcp_config.json"), containerKey: "mcpServers", entryKey: contextMCPServerName, backupFile: backups.appending(path: "antigravity-mcp.json"))
        case "opencode": return try restoreJSONDictionaryEntry(at: home.appending(path: ".config/opencode/opencode.json"), containerKey: "mcp", entryKey: contextMCPServerName, backupFile: backups.appending(path: "opencode-mcp.json"))
        case "codex": return try removeManagedBlock(at: home.appending(path: ".codex/config.toml"), start: mcpManagedStart, end: mcpManagedEnd, backupFile: backups.appending(path: "codex-mcp.json"))
        default:
            let target = home.appending(path: ".cloak/agents/\(toolID)-mcp.json")
            guard FileManager.default.fileExists(atPath: target.path) else { return false }
            try FileManager.default.removeItem(at: target); return true
        }
    }

    // MARK: - Helpers

    private static func fileContains(_ url: URL, _ needles: [String]) -> Bool {
        ((try? String(contentsOf: url, encoding: .utf8)).map { text in needles.allSatisfy(text.contains) }) ?? false
    }

    private static func jsonString(at url: URL, path: [String]) -> String? {
        guard let data = try? Data(contentsOf: url), var current: Any = try? JSONSerialization.jsonObject(with: data) else { return nil }
        for key in path { guard let dict = current as? [String: Any], let next = dict[key] else { return nil }; current = next }
        return current as? String
    }

    private static func extractPrefixedLine(at url: URL, prefixes: [String]) -> String? {
        guard let text = try? String(contentsOf: url, encoding: .utf8) else { return nil }
        let lines = text.split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }
        for prefix in prefixes {
            for line in lines where line.hasPrefix(prefix) {
                let raw = line.dropFirst(prefix.count).trimmingCharacters(in: .whitespaces).trimmingCharacters(in: CharacterSet(charactersIn: "\"'"))
                if !raw.isEmpty { return raw }
            }
        }
        return nil
    }

    private static func loadJSONRoot(at url: URL) -> (existed: Bool, root: [String: Any]) {
        let existed = FileManager.default.fileExists(atPath: url.path)
        return (existed, existed ? ((try? Data(contentsOf: url)).flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]) : [:])
    }

    private static func writeJSON(_ root: [String: Any], to target: URL) throws {
        try writeAtomic(try JSONSerialization.data(withJSONObject: root, options: [.prettyPrinted, .sortedKeys]) + Data("\n".utf8), to: target, permissions: 0o600)
    }

    private static func saveBackupOnce<T: Encodable>(_ make: () -> T, to backupFile: URL) throws {
        guard !FileManager.default.fileExists(atPath: backupFile.path) else { return }
        try writeAtomic(try JSONEncoder().encode(make()), to: backupFile, permissions: 0o600)
    }

    private static func finalizeRestore(root: [String: Any], existedBefore: Bool?, target: URL, backupFile: URL) throws {
        if root.isEmpty && existedBefore == false { try? FileManager.default.removeItem(at: target) } else { try writeJSON(root, to: target) }
        try? FileManager.default.removeItem(at: backupFile)
    }

    private static func writeEnvProfile(toolID: String, lines: [String], home: URL) throws -> URL {
        let dir = home.appending(path: ".cloak/agents")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let file = dir.appending(path: "\(toolID).env")
        try writeAtomic(Data(("# Generated by Regents Cloak (127.0.0.1 local privacy gateway)\n" + lines.joined(separator: "\n") + "\n").utf8), to: file, permissions: 0o600)
        return file
    }

    private static func mergeClaudeCodeSettings(at target: URL, baseURL: String, apiKey: String, backupFile: URL) throws {
        var (existed, root) = loadJSONRoot(at: target), env = (root["env"] as? [String: Any]) ?? [:]
        try saveBackupOnce({ JSONBackup(existed: existed, previousValues: Dictionary(uniqueKeysWithValues: claudeEnvKeys.map { ($0, env[$0] as? String) })) }, to: backupFile)
        env["ANTHROPIC_BASE_URL"] = baseURL; env["ANTHROPIC_API_KEY"] = apiKey; env["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"] = "1"
        root["env"] = env; try writeJSON(root, to: target)
    }

    private static func restoreClaudeCodeSettings(at target: URL, backupFile: URL) throws -> Bool {
        guard FileManager.default.fileExists(atPath: target.path), let data = try? Data(contentsOf: target),
              var root = try? JSONSerialization.jsonObject(with: data) as? [String: Any], var env = root["env"] as? [String: Any] else { return false }
        let backup = (try? Data(contentsOf: backupFile)).flatMap { try? JSONDecoder().decode(JSONBackup.self, from: $0) }
        for key in claudeEnvKeys { if let prev = backup?.previousValues[key], let value = prev { env[key] = value } else { env.removeValue(forKey: key) } }
        if env.isEmpty { root.removeValue(forKey: "env") } else { root["env"] = env }
        try finalizeRestore(root: root, existedBefore: backup?.existed, target: target, backupFile: backupFile); return true
    }

    private static func mergeJSONDictionaryEntry(at target: URL, containerKey: String, entryKey: String, entryValue: [String: Any], backupFile: URL) throws {
        var (existed, root) = loadJSONRoot(at: target), container = (root[containerKey] as? [String: Any]) ?? [:]
        try saveBackupOnce({ RawJSONEntryBackup(existed: existed, previousEntryJSON: container[entryKey].flatMap { try? JSONSerialization.data(withJSONObject: $0, options: [.sortedKeys]) }) }, to: backupFile)
        container[entryKey] = entryValue; root[containerKey] = container; try writeJSON(root, to: target)
    }

    private static func restoreJSONDictionaryEntry(at target: URL, containerKey: String, entryKey: String, requireEntry: Bool = true, backupFile: URL) throws -> Bool {
        guard FileManager.default.fileExists(atPath: target.path), let data = try? Data(contentsOf: target),
              var root = try? JSONSerialization.jsonObject(with: data) as? [String: Any], var container = root[containerKey] as? [String: Any],
              !requireEntry || container[entryKey] != nil else { return false }
        let backup = (try? Data(contentsOf: backupFile)).flatMap { try? JSONDecoder().decode(RawJSONEntryBackup.self, from: $0) }
        if let prevData = backup?.previousEntryJSON, let prevObj = try? JSONSerialization.jsonObject(with: prevData) {
            container[entryKey] = prevObj; root[containerKey] = container
        } else {
            container.removeValue(forKey: entryKey)
            if container.isEmpty { root.removeValue(forKey: containerKey) } else { root[containerKey] = container }
        }
        try finalizeRestore(root: root, existedBefore: backup?.existed, target: target, backupFile: backupFile); return true
    }

    private static func mergeManagedBlock(at target: URL, start: String = managedStart, end: String = managedEnd, block: String, backupFile: URL) throws {
        let existed = FileManager.default.fileExists(atPath: target.path), existing = existed ? ((try? String(contentsOf: target, encoding: .utf8)) ?? "") : ""
        try saveBackupOnce({ TextBackup(existed: existed, previousContent: existed ? existing : nil) }, to: backupFile)
        let cleaned = stripBlock(from: existing, start: start, end: end), sep = cleaned.isEmpty ? "" : (cleaned.hasSuffix("\n") ? "\n" : "\n\n")
        try writeAtomic(Data((cleaned + sep + block + "\n").utf8), to: target, permissions: 0o600)
    }

    private static func removeManagedBlock(at target: URL, start: String = managedStart, end: String = managedEnd, backupFile: URL) throws -> Bool {
        let fm = FileManager.default; guard fm.fileExists(atPath: target.path) else { return false }
        let existing = try String(contentsOf: target, encoding: .utf8); guard existing.contains(start) else { return false }
        let backup = (try? Data(contentsOf: backupFile)).flatMap { try? JSONDecoder().decode(TextBackup.self, from: $0) }
        let cleaned = stripBlock(from: existing, start: start, end: end).trimmingCharacters(in: .whitespacesAndNewlines)
        if cleaned.isEmpty && backup?.existed == false { try? fm.removeItem(at: target) }
        else { try writeAtomic(Data((cleaned.isEmpty ? "" : cleaned + "\n").utf8), to: target, permissions: 0o600) }
        try? fm.removeItem(at: backupFile); return true
    }

    private static func stripBlock(from text: String, start: String, end: String) -> String {
        guard let s = text.range(of: start), let e = text.range(of: end, range: s.upperBound..<text.endIndex) else { return text }
        var result = text, removalEnd = e.upperBound
        if removalEnd < result.endIndex && result[removalEnd] == "\n" { removalEnd = result.index(after: removalEnd) }
        result.removeSubrange(s.lowerBound..<removalEnd); return result.trimmingCharacters(in: .newlines)
    }

    private static func writeAtomic(_ data: Data, to url: URL, permissions: Int) throws {
        let fm = FileManager.default, dir = url.deletingLastPathComponent()
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        let temp = dir.appending(path: ".\(url.lastPathComponent).\(UUID().uuidString).tmp")
        try data.write(to: temp, options: .withoutOverwriting); try fm.setAttributes([.posixPermissions: permissions], ofItemAtPath: temp.path)
        guard rename(temp.path, url.path) == 0 else { let err = errno; try? fm.removeItem(at: temp); throw POSIXError(.init(rawValue: err) ?? .EIO) }
    }
}
