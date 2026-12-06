import Foundation

/// Safe, reversible 1-click config wirer for local coding agents detected on
/// this Mac (`Claude Code`, `Codex`, `Grok Build`, `OpenCode`, `Goose`, `Prime Agent`,
/// `fx`, `Hermes`, `Aider`, `Cline`, `Continue`, `Zed`).
///
/// Safety invariants:
/// - Always saves a timestamped/original backup under `backupDir` before modifying
///   any user config file so `unwire` restores prior settings cleanly.
/// - Never overwrites unrelated keys in JSON/YAML/TOML configs — only merges
///   Cloak's scoped keys or `# >>> cloak-managed >>>` blocks.
/// - Sensitive env files written under `~/.cloak/agents/` use `0600` permissions.
public enum AgentAutoWirer {
    public enum WiringMode: String, Sendable, Equatable {
        /// Modifies the tool's native config file directly with reversible backup.
        case nativeConfig
        /// Writes a scoped `0600` env file + ready-to-paste command (e.g., Grok Build CLI or GUI).
        case envProfile
    }

    public struct WireOutcome: Sendable, Equatable {
        public let toolID: String
        public let toolName: String
        public let mode: WiringMode
        public let configPath: String
        public let summary: String
        public let launchHint: String?

        public init(
            toolID: String,
            toolName: String,
            mode: WiringMode,
            configPath: String,
            summary: String,
            launchHint: String?
        ) {
            self.toolID = toolID
            self.toolName = toolName
            self.mode = mode
            self.configPath = configPath
            self.summary = summary
            self.launchHint = launchHint
        }
    }

    public struct ContextMCPWireOutcome: Sendable, Equatable {
        public let toolID: String
        public let toolName: String
        public let configPath: String
        public let summary: String

        public init(toolID: String, toolName: String, configPath: String, summary: String) {
            self.toolID = toolID
            self.toolName = toolName
            self.configPath = configPath
            self.summary = summary
        }
    }

    public static let contextMCPServerName = "cloak-context"

    private struct JSONBackup: Codable {
        let existed: Bool
        let previousValues: [String: String?]
    }

    private struct RawJSONEntryBackup: Codable {
        let existed: Bool
        let previousEntryJSON: Data?
    }

    private struct TextBackup: Codable {
        let existed: Bool
        let previousContent: String?
    }

    private static let managedStart = "# >>> cloak-managed >>>"
    private static let managedEnd = "# <<< cloak-managed <<<"
    private static let mcpManagedStart = "# >>> cloak-context-mcp >>>"
    private static let mcpManagedEnd = "# <<< cloak-context-mcp <<<"

    /// Returns whether `toolID` currently has an active Cloak config or env profile on disk.
    public static func isWired(
        toolID: String,
        baseURL: String,
        openAIBaseURL: String,
        home: URL = FileManager.default.homeDirectoryForCurrentUser
    ) -> Bool {
        let fm = FileManager.default
        switch toolID {
        case "claude-code":
            let path = home.appending(path: ".claude/settings.json")
            guard let data = try? Data(contentsOf: path),
                  let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let env = root["env"] as? [String: Any],
                  let configured = env["ANTHROPIC_BASE_URL"] as? String
            else { return false }
            return configured == baseURL
        case "opencode":
            let path = home.appending(path: ".config/opencode/opencode.json")
            guard let data = try? Data(contentsOf: path),
                  let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let providers = root["provider"] as? [String: Any],
                  let cloak = providers["cloak"] as? [String: Any],
                  let options = cloak["options"] as? [String: Any],
                  let configured = options["baseURL"] as? String
            else { return false }
            return configured == openAIBaseURL
        case "goose":
            let path = home.appending(path: ".config/goose/config.yaml")
            guard let text = try? String(contentsOf: path, encoding: .utf8) else { return false }
            return text.contains(managedStart) && text.contains(baseURL)
        case "codex":
            let path = home.appending(path: ".codex/config.toml")
            guard let text = try? String(contentsOf: path, encoding: .utf8) else { return false }
            return text.contains(managedStart) && text.contains(openAIBaseURL)
        case "prime-agent":
            let path = home.appending(path: ".prime/agent/models.json")
            guard let data = try? Data(contentsOf: path),
                  let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let providers = root["providers"] as? [String: Any],
                  let cloak = providers["cloak"] as? [String: Any],
                  let configured = cloak["baseUrl"] as? String
            else { return false }
            return configured == openAIBaseURL
        case "fx":
            let path = home.appending(path: ".fx/settings.json")
            guard let data = try? Data(contentsOf: path),
                  let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let providers = root["providers"] as? [String: Any],
                  let cloak = providers["cloak"] as? [String: Any],
                  let configured = cloak["base_url"] as? String
            else { return false }
            return configured == openAIBaseURL
        default:
            let envPath = home.appending(path: ".cloak/agents/\(toolID).env").path
            guard fm.fileExists(atPath: envPath),
                  let text = try? String(contentsOfFile: envPath, encoding: .utf8)
            else { return false }
            return text.contains(openAIBaseURL) || text.contains(baseURL)
        }
    }

    /// Reads back the scoped Cloak API key written for `toolID`, if present.
    /// Used by the 1-click **Test** button in Connected Apps to verify real
    /// loopback authentication without spending cloud tokens.
    public static func wiredAPIKey(
        toolID: String,
        home: URL = FileManager.default.homeDirectoryForCurrentUser
    ) -> String? {
        switch toolID {
        case "claude-code":
            let path = home.appending(path: ".claude/settings.json")
            guard let data = try? Data(contentsOf: path),
                  let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let env = root["env"] as? [String: Any],
                  let key = env["ANTHROPIC_API_KEY"] as? String,
                  !key.isEmpty
            else { return nil }
            return key
        case "opencode":
            let path = home.appending(path: ".config/opencode/opencode.json")
            guard let data = try? Data(contentsOf: path),
                  let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let providers = root["provider"] as? [String: Any],
                  let cloak = providers["cloak"] as? [String: Any],
                  let options = cloak["options"] as? [String: Any],
                  let key = options["apiKey"] as? String,
                  !key.isEmpty
            else { return nil }
            return key
        case "goose":
            let path = home.appending(path: ".config/goose/config.yaml")
            guard let text = try? String(contentsOf: path, encoding: .utf8) else { return nil }
            for line in text.split(separator: "\n") {
                let trimmed = line.trimmingCharacters(in: .whitespaces)
                if trimmed.hasPrefix("OPENAI_API_KEY:") {
                    let raw = trimmed.dropFirst("OPENAI_API_KEY:".count)
                        .trimmingCharacters(in: .whitespaces)
                        .trimmingCharacters(in: CharacterSet(charactersIn: "\"'"))
                    if !raw.isEmpty { return raw }
                }
            }
            return nil
        case "prime-agent":
            let path = home.appending(path: ".prime/agent/models.json")
            guard let data = try? Data(contentsOf: path),
                  let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let providers = root["providers"] as? [String: Any],
                  let cloak = providers["cloak"] as? [String: Any],
                  let key = cloak["apiKey"] as? String,
                  !key.isEmpty
            else { return nil }
            return key
        default:
            let path = home.appending(path: ".cloak/agents/\(toolID).env")
            guard let text = try? String(contentsOf: path, encoding: .utf8) else { return nil }
            for prefix in ["export CLOAK_CODEX_API_KEY=", "export CLOAK_FX_API_KEY=", "export OPENAI_API_KEY="] {
                for line in text.split(separator: "\n") {
                    let trimmed = line.trimmingCharacters(in: .whitespaces)
                    if trimmed.hasPrefix(prefix) {
                        let raw = trimmed.dropFirst(prefix.count)
                            .trimmingCharacters(in: .whitespaces)
                            .trimmingCharacters(in: CharacterSet(charactersIn: "\"'"))
                        if !raw.isEmpty { return raw }
                    }
                }
            }
            return nil
        }
    }

    /// Safely wires `tool` to route through Cloak's localhost endpoint using its dedicated `apiKey`.
    public static func wire(
        tool: DetectedCodingTool,
        baseURL: String,
        openAIBaseURL: String,
        apiKey: String,
        home: URL = FileManager.default.homeDirectoryForCurrentUser,
        backupDir: URL? = nil
    ) throws -> WireOutcome {
        let backups = backupDir ?? home.appending(path: ".cloak/agent-backups")
        try FileManager.default.createDirectory(at: backups, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])

        switch tool.id {
        case "claude-code":
            let target = home.appending(path: ".claude/settings.json")
            try mergeClaudeCodeSettings(at: target, baseURL: baseURL, apiKey: apiKey, backupFile: backups.appending(path: "claude-code.json"))
            return WireOutcome(
                toolID: tool.id,
                toolName: tool.name,
                mode: .nativeConfig,
                configPath: target.path,
                summary: "Configured ~/.claude/settings.json with Cloak's local Anthropic endpoint and nonessential telemetry disabled.",
                launchHint: "Run `claude` in any terminal — requests now route through Cloak automatically."
            )

        case "opencode":
            let target = home.appending(path: ".config/opencode/opencode.json")
            try mergeOpenCodeSettings(at: target, openAIBaseURL: openAIBaseURL, apiKey: apiKey, backupFile: backups.appending(path: "opencode.json"))
            return WireOutcome(
                toolID: tool.id,
                toolName: tool.name,
                mode: .nativeConfig,
                configPath: target.path,
                summary: "Added the `cloak` provider to ~/.config/opencode/opencode.json.",
                launchHint: "Open OpenCode and select the Cloak provider."
            )

        case "goose":
            let target = home.appending(path: ".config/goose/config.yaml")
            let block = """
            \(managedStart)
            GOOSE_PROVIDER: openai
            OPENAI_HOST: "\(baseURL)"
            OPENAI_BASE_PATH: "v1/chat/completions"
            OPENAI_API_KEY: "\(apiKey)"
            \(managedEnd)
            """
            try mergeManagedBlock(at: target, block: block, backupFile: backups.appending(path: "goose.json"))
            return WireOutcome(
                toolID: tool.id,
                toolName: tool.name,
                mode: .nativeConfig,
                configPath: target.path,
                summary: "Added Cloak's OpenAI settings for this Mac to ~/.config/goose/config.yaml.",
                launchHint: "Run `goose session` — requests now route through Cloak."
            )

        case "codex":
            let target = home.appending(path: ".codex/config.toml")
            let envFile = try writeEnvProfile(
                toolID: tool.id,
                lines: [
                    "export OPENAI_BASE_URL=\"\(openAIBaseURL)\"",
                    "export OPENAI_API_KEY=\"\(apiKey)\"",
                    "export CLOAK_CODEX_API_KEY=\"\(apiKey)\"",
                ],
                home: home
            )
            let block = """
            \(managedStart)
            [model_providers.cloak]
            name = "Cloak"
            base_url = "\(openAIBaseURL)"
            env_key = "CLOAK_CODEX_API_KEY"
            wire_api = "chat"
            \(managedEnd)
            """
            try mergeManagedBlock(at: target, block: block, backupFile: backups.appending(path: "codex.json"))
            return WireOutcome(
                toolID: tool.id,
                toolName: tool.name,
                mode: .nativeConfig,
                configPath: target.path,
                summary: "Added `[model_providers.cloak]` to ~/.codex/config.toml and saved scoped env to \(envFile.path).",
                launchHint: "Run `source ~/.cloak/agents/codex.env && codex -c model_provider=cloak`."
            )

        case "prime-agent":
            let target = home.appending(path: ".prime/agent/models.json")
            try mergePrimeAgentModels(at: target, openAIBaseURL: openAIBaseURL, apiKey: apiKey, backupFile: backups.appending(path: "prime-agent.json"))
            return WireOutcome(
                toolID: tool.id,
                toolName: tool.name,
                mode: .nativeConfig,
                configPath: target.path,
                summary: "Added the `cloak` provider to ~/.prime/agent/models.json (0600).",
                launchHint: "Run `prime-agent --provider cloak --model cloak` — requests now route through Cloak."
            )

        case "fx":
            let target = home.appending(path: ".fx/settings.json")
            let envFile = try writeEnvProfile(
                toolID: tool.id,
                lines: [
                    "export CLOAK_FX_API_KEY=\"\(apiKey)\"",
                    "export OPENAI_BASE_URL=\"\(openAIBaseURL)\"",
                    "export OPENAI_API_KEY=\"\(apiKey)\"",
                ],
                home: home
            )
            try mergeFxSettings(at: target, openAIBaseURL: openAIBaseURL, backupFile: backups.appending(path: "fx.json"))
            return WireOutcome(
                toolID: tool.id,
                toolName: tool.name,
                mode: .nativeConfig,
                configPath: target.path,
                summary: "Added the `cloak` provider to ~/.fx/settings.json and saved scoped key to \(envFile.path) (0600).",
                launchHint: "source ~/.cloak/agents/fx.env && fx --provider cloak"
            )

        case "hermes":
            let envFile = try writeEnvProfile(
                toolID: tool.id,
                lines: [
                    "export OPENAI_BASE_URL=\"\(openAIBaseURL)\"",
                    "export OPENAI_API_KEY=\"\(apiKey)\"",
                ],
                home: home
            )
            return WireOutcome(
                toolID: tool.id,
                toolName: tool.name,
                mode: .envProfile,
                configPath: envFile.path,
                summary: "Saved owner-only Cloak profile to ~/.cloak/agents/hermes.env (0600).",
                launchHint: "source ~/.cloak/agents/hermes.env && hermes"
            )

        case "aider":
            let envFile = try writeEnvProfile(
                toolID: tool.id,
                lines: [
                    "export OPENAI_API_BASE=\"\(openAIBaseURL)\"",
                    "export OPENAI_BASE_URL=\"\(openAIBaseURL)\"",
                    "export OPENAI_API_KEY=\"\(apiKey)\"",
                ],
                home: home
            )
            return WireOutcome(
                toolID: tool.id,
                toolName: tool.name,
                mode: .envProfile,
                configPath: envFile.path,
                summary: "Saved owner-only Cloak profile to ~/.cloak/agents/aider.env (0600).",
                launchHint: "source ~/.cloak/agents/aider.env && aider --model openai/cloak"
            )

        case "cline":
            let envFile = try writeEnvProfile(
                toolID: tool.id,
                lines: [
                    "export OPENAI_BASE_URL=\"\(openAIBaseURL)\"",
                    "export OPENAI_API_KEY=\"\(apiKey)\"",
                    "export ANTHROPIC_BASE_URL=\"\(baseURL)\"",
                    "export ANTHROPIC_API_KEY=\"\(apiKey)\"",
                ],
                home: home
            )
            return WireOutcome(
                toolID: tool.id,
                toolName: tool.name,
                mode: .envProfile,
                configPath: envFile.path,
                summary: "Saved owner-only Cloak profile to ~/.cloak/agents/cline.env (0600).",
                launchHint: "source ~/.cloak/agents/cline.env && cline (or set OpenAI-Compatible Base URL to \(openAIBaseURL))"
            )

        case "continue":
            let envFile = try writeEnvProfile(
                toolID: tool.id,
                lines: [
                    "export OPENAI_BASE_URL=\"\(openAIBaseURL)\"",
                    "export OPENAI_API_KEY=\"\(apiKey)\"",
                ],
                home: home
            )
            return WireOutcome(
                toolID: tool.id,
                toolName: tool.name,
                mode: .envProfile,
                configPath: envFile.path,
                summary: "Saved owner-only Cloak profile to ~/.cloak/agents/continue.env (0600).",
                launchHint: "source ~/.cloak/agents/continue.env && cn (or set apiBase: \(openAIBaseURL) in ~/.continue/config.yaml)"
            )

        case "zed":
            let envFile = try writeEnvProfile(
                toolID: tool.id,
                lines: [
                    "export OPENAI_BASE_URL=\"\(openAIBaseURL)\"",
                    "export OPENAI_API_KEY=\"\(apiKey)\"",
                    "export ANTHROPIC_BASE_URL=\"\(baseURL)\"",
                    "export ANTHROPIC_API_KEY=\"\(apiKey)\"",
                ],
                home: home
            )
            return WireOutcome(
                toolID: tool.id,
                toolName: tool.name,
                mode: .envProfile,
                configPath: envFile.path,
                summary: "Saved owner-only Cloak profile to ~/.cloak/agents/zed.env (0600).",
                launchHint: "In Zed Settings → Agent Panel → OpenAI Compatible, set api_url to \(openAIBaseURL) (or `source ~/.cloak/agents/zed.env`)."
            )

        case "grok-build":
            let envFile = try writeEnvProfile(
                toolID: tool.id,
                lines: [
                    "export OPENAI_BASE_URL=\"\(openAIBaseURL)\"",
                    "export OPENAI_API_KEY=\"\(apiKey)\"",
                    "export XAI_API_BASE=\"\(openAIBaseURL)\"",
                    "export XAI_API_KEY=\"\(apiKey)\"",
                ],
                home: home
            )
            let isAppBundle = tool.path.hasSuffix(".app")
            let hint = isAppBundle
                ? "In Grok Build Settings → Models → Override OpenAI Base URL, paste \(openAIBaseURL) and your Cloak API key (or run `source ~/.cloak/agents/grok-build.env`)."
                : "source ~/.cloak/agents/grok-build.env && grok"
            return WireOutcome(
                toolID: tool.id,
                toolName: tool.name,
                mode: .envProfile,
                configPath: envFile.path,
                summary: "Saved owner-only Cloak credentials to ~/.cloak/agents/grok-build.env (0600).",
                launchHint: hint
            )

        default:
            let envFile = try writeEnvProfile(
                toolID: tool.id,
                lines: [
                    "export OPENAI_BASE_URL=\"\(openAIBaseURL)\"",
                    "export OPENAI_API_KEY=\"\(apiKey)\"",
                ],
                home: home
            )
            return WireOutcome(
                toolID: tool.id,
                toolName: tool.name,
                mode: .envProfile,
                configPath: envFile.path,
                summary: "Saved owner-only Cloak profile to ~/.cloak/agents/\(tool.id).env (0600).",
                launchHint: "source ~/.cloak/agents/\(tool.id).env"
            )
        }
    }

    /// Reverses Cloak's wiring for `toolID`, restoring any backed-up values cleanly.
    @discardableResult
    public static func unwire(
        toolID: String,
        home: URL = FileManager.default.homeDirectoryForCurrentUser,
        backupDir: URL? = nil
    ) throws -> Bool {
        let fm = FileManager.default
        let backups = backupDir ?? home.appending(path: ".cloak/agent-backups")
        var changed = false

        switch toolID {
        case "claude-code":
            let target = home.appending(path: ".claude/settings.json")
            let backupFile = backups.appending(path: "claude-code.json")
            changed = try restoreClaudeCodeSettings(at: target, backupFile: backupFile)
        case "opencode":
            let target = home.appending(path: ".config/opencode/opencode.json")
            let backupFile = backups.appending(path: "opencode.json")
            changed = try restoreOpenCodeSettings(at: target, backupFile: backupFile)
        case "goose":
            let target = home.appending(path: ".config/goose/config.yaml")
            changed = try removeManagedBlock(at: target, backupFile: backups.appending(path: "goose.json"))
        case "codex":
            let target = home.appending(path: ".codex/config.toml")
            changed = try removeManagedBlock(at: target, backupFile: backups.appending(path: "codex.json"))
            let envFile = home.appending(path: ".cloak/agents/codex.env")
            if fm.fileExists(atPath: envFile.path) {
                try? fm.removeItem(at: envFile)
                changed = true
            }
        case "prime-agent":
            let target = home.appending(path: ".prime/agent/models.json")
            changed = try restorePrimeAgentModels(at: target, backupFile: backups.appending(path: "prime-agent.json"))
        case "fx":
            let target = home.appending(path: ".fx/settings.json")
            changed = try restoreFxSettings(at: target, backupFile: backups.appending(path: "fx.json"))
            let envFile = home.appending(path: ".cloak/agents/fx.env")
            if fm.fileExists(atPath: envFile.path) {
                try? fm.removeItem(at: envFile)
                changed = true
            }
        default:
            let envFile = home.appending(path: ".cloak/agents/\(toolID).env")
            if fm.fileExists(atPath: envFile.path) {
                try fm.removeItem(at: envFile)
                changed = true
            }
        }
        if (try? unwireContextMCP(toolID: toolID, home: home, backupDir: backups)) == true {
            changed = true
        }
        return changed
    }

    // MARK: - Reversible 1-Click Context API (MCP) Wiring

    /// True when Cloak natively edits this tool's own MCP config file with reversible backup.
    public static func supportsNativeContextMCP(toolID: String) -> Bool {
        ["claude-code", "opencode", "codex"].contains(toolID)
    }

    /// Returns whether `toolID` currently has Cloak's `cloak-context` Streamable HTTP MCP server wired.
    public static func isContextMCPWired(
        toolID: String,
        contextMCPURL: String,
        home: URL = FileManager.default.homeDirectoryForCurrentUser
    ) -> Bool {
        switch toolID {
        case "claude-code":
            let path = home.appending(path: ".claude.json")
            guard let data = try? Data(contentsOf: path),
                  let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let servers = root["mcpServers"] as? [String: Any],
                  let entry = servers[contextMCPServerName] as? [String: Any],
                  let url = entry["url"] as? String
            else { return false }
            return url == contextMCPURL
        case "opencode":
            let path = home.appending(path: ".config/opencode/opencode.json")
            guard let data = try? Data(contentsOf: path),
                  let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let mcp = root["mcp"] as? [String: Any],
                  let entry = mcp[contextMCPServerName] as? [String: Any],
                  let url = entry["url"] as? String
            else { return false }
            return url == contextMCPURL
        case "codex":
            let path = home.appending(path: ".codex/config.toml")
            guard let text = try? String(contentsOf: path, encoding: .utf8) else { return false }
            return text.contains(mcpManagedStart) && text.contains(contextMCPURL)
        default:
            let path = home.appending(path: ".cloak/agents/\(toolID)-mcp.json")
            guard let data = try? Data(contentsOf: path),
                  let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let servers = root["mcpServers"] as? [String: Any],
                  let entry = servers[contextMCPServerName] as? [String: Any],
                  let url = entry["url"] as? String
            else { return false }
            return url == contextMCPURL
        }
    }

    /// Safely wires Cloak's localhost Streamable HTTP Context MCP server (`127.0.0.1:<port>/v1/context/mcp`)
    /// into `toolID`'s config without disturbing existing MCP servers or unrelated keys.
    public static func wireContextMCP(
        toolID: String,
        toolName: String,
        contextMCPURL: String,
        apiKey: String,
        home: URL = FileManager.default.homeDirectoryForCurrentUser,
        backupDir: URL? = nil
    ) throws -> ContextMCPWireOutcome {
        let backups = backupDir ?? home.appending(path: ".cloak/agent-backups")
        try FileManager.default.createDirectory(at: backups, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])

        switch toolID {
        case "claude-code":
            let target = home.appending(path: ".claude.json")
            let entry: [String: Any] = [
                "type": "http",
                "url": contextMCPURL,
                "headers": ["Authorization": "Bearer \(apiKey)"],
            ]
            try mergeJSONDictionaryEntry(
                at: target,
                containerKey: "mcpServers",
                entryKey: contextMCPServerName,
                entryValue: entry,
                backupFile: backups.appending(path: "claude-code-mcp.json")
            )
            return ContextMCPWireOutcome(
                toolID: toolID,
                toolName: toolName,
                configPath: target.path,
                summary: "Added `\(contextMCPServerName)` Streamable HTTP MCP server to ~/.claude.json (0600)."
            )

        case "opencode":
            let target = home.appending(path: ".config/opencode/opencode.json")
            let entry: [String: Any] = [
                "type": "remote",
                "url": contextMCPURL,
                "headers": ["Authorization": "Bearer \(apiKey)"],
                "enabled": true,
            ]
            try mergeJSONDictionaryEntry(
                at: target,
                containerKey: "mcp",
                entryKey: contextMCPServerName,
                entryValue: entry,
                backupFile: backups.appending(path: "opencode-mcp.json")
            )
            return ContextMCPWireOutcome(
                toolID: toolID,
                toolName: toolName,
                configPath: target.path,
                summary: "Added `\(contextMCPServerName)` remote MCP server to ~/.config/opencode/opencode.json (0600)."
            )

        case "codex":
            let target = home.appending(path: ".codex/config.toml")
            let block = """
            \(mcpManagedStart)
            [mcp_servers.cloak_context]
            url = "\(contextMCPURL)"
            bearer_token_env_var = "CLOAK_CODEX_API_KEY"
            \(mcpManagedEnd)
            """
            try mergeCustomManagedBlock(
                at: target,
                startMarker: mcpManagedStart,
                endMarker: mcpManagedEnd,
                block: block,
                backupFile: backups.appending(path: "codex-mcp.json")
            )
            return ContextMCPWireOutcome(
                toolID: toolID,
                toolName: toolName,
                configPath: target.path,
                summary: "Added `[mcp_servers.cloak_context]` to ~/.codex/config.toml (uses CLOAK_CODEX_API_KEY)."
            )

        default:
            let dir = home.appending(path: ".cloak/agents")
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            let target = dir.appending(path: "\(toolID)-mcp.json")
            let root: [String: Any] = [
                "mcpServers": [
                    contextMCPServerName: [
                        "type": "http",
                        "url": contextMCPURL,
                        "headers": ["Authorization": "Bearer \(apiKey)"],
                    ],
                ],
            ]
            let data = try JSONSerialization.data(withJSONObject: root, options: [.prettyPrinted, .sortedKeys])
            try writeAtomic(data + Data("\n".utf8), to: target, permissions: 0o600)
            return ContextMCPWireOutcome(
                toolID: toolID,
                toolName: toolName,
                configPath: target.path,
                summary: "Saved owner-only Context MCP config to ~/.cloak/agents/\(toolID)-mcp.json (0600)."
            )
        }
    }

    /// Reverses Cloak's Context MCP wiring for `toolID`, restoring any prior entry cleanly.
    @discardableResult
    public static func unwireContextMCP(
        toolID: String,
        home: URL = FileManager.default.homeDirectoryForCurrentUser,
        backupDir: URL? = nil
    ) throws -> Bool {
        let fm = FileManager.default
        let backups = backupDir ?? home.appending(path: ".cloak/agent-backups")
        switch toolID {
        case "claude-code":
            let target = home.appending(path: ".claude.json")
            return try restoreJSONDictionaryEntry(
                at: target,
                containerKey: "mcpServers",
                entryKey: contextMCPServerName,
                backupFile: backups.appending(path: "claude-code-mcp.json")
            )
        case "opencode":
            let target = home.appending(path: ".config/opencode/opencode.json")
            return try restoreJSONDictionaryEntry(
                at: target,
                containerKey: "mcp",
                entryKey: contextMCPServerName,
                backupFile: backups.appending(path: "opencode-mcp.json")
            )
        case "codex":
            let target = home.appending(path: ".codex/config.toml")
            return try removeCustomManagedBlock(
                at: target,
                startMarker: mcpManagedStart,
                endMarker: mcpManagedEnd,
                backupFile: backups.appending(path: "codex-mcp.json")
            )
        default:
            let target = home.appending(path: ".cloak/agents/\(toolID)-mcp.json")
            if fm.fileExists(atPath: target.path) {
                try fm.removeItem(at: target)
                return true
            }
            return false
        }
    }

    // MARK: - Helpers

    private static func writeEnvProfile(toolID: String, lines: [String], home: URL) throws -> URL {
        let dir = home.appending(path: ".cloak/agents")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let file = dir.appending(path: "\(toolID).env")
        let content = "# Generated by Regents Cloak (127.0.0.1 local privacy gateway)\n" + lines.joined(separator: "\n") + "\n"
        try writeAtomic(Data(content.utf8), to: file, permissions: 0o600)
        return file
    }

    private static func mergeClaudeCodeSettings(at target: URL, baseURL: String, apiKey: String, backupFile: URL) throws {
        let fm = FileManager.default
        let existed = fm.fileExists(atPath: target.path)
        var root: [String: Any] = [:]
        if existed, let data = try? Data(contentsOf: target),
           let parsed = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            root = parsed
        }
        var env = (root["env"] as? [String: Any]) ?? [:]

        // Save original values once (don't overwrite original backup on re-wire).
        if !fm.fileExists(atPath: backupFile.path) {
            let backup = JSONBackup(
                existed: existed,
                previousValues: [
                    "ANTHROPIC_BASE_URL": env["ANTHROPIC_BASE_URL"] as? String,
                    "ANTHROPIC_API_KEY": env["ANTHROPIC_API_KEY"] as? String,
                    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": env["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"] as? String,
                ]
            )
            try writeAtomic(try JSONEncoder().encode(backup), to: backupFile, permissions: 0o600)
        }

        env["ANTHROPIC_BASE_URL"] = baseURL
        env["ANTHROPIC_API_KEY"] = apiKey
        env["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"] = "1"
        root["env"] = env

        let jsonData = try JSONSerialization.data(withJSONObject: root, options: [.prettyPrinted, .sortedKeys])
        try fm.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try writeAtomic(jsonData + Data("\n".utf8), to: target, permissions: 0o600)
    }

    private static func restoreClaudeCodeSettings(at target: URL, backupFile: URL) throws -> Bool {
        let fm = FileManager.default
        guard fm.fileExists(atPath: target.path),
              let data = try? Data(contentsOf: target),
              var root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              var env = root["env"] as? [String: Any]
        else { return false }

        let backup: JSONBackup? = (try? Data(contentsOf: backupFile)).flatMap { try? JSONDecoder().decode(JSONBackup.self, from: $0) }
        for key in ["ANTHROPIC_BASE_URL", "ANTHROPIC_API_KEY", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"] {
            if let prev = backup?.previousValues[key], let value = prev {
                env[key] = value
            } else {
                env.removeValue(forKey: key)
            }
        }
        if env.isEmpty {
            root.removeValue(forKey: "env")
        } else {
            root["env"] = env
        }
        if root.isEmpty && backup?.existed == false {
            try? fm.removeItem(at: target)
        } else {
            let jsonData = try JSONSerialization.data(withJSONObject: root, options: [.prettyPrinted, .sortedKeys])
            try writeAtomic(jsonData + Data("\n".utf8), to: target, permissions: 0o600)
        }
        try? fm.removeItem(at: backupFile)
        return true
    }

    private static func mergeOpenCodeSettings(at target: URL, openAIBaseURL: String, apiKey: String, backupFile: URL) throws {
        let fm = FileManager.default
        let existed = fm.fileExists(atPath: target.path)
        var root: [String: Any] = [:]
        if existed, let data = try? Data(contentsOf: target),
           let parsed = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            root = parsed
        }
        if !fm.fileExists(atPath: backupFile.path) {
            let prevContent = existed ? (try? String(contentsOf: target, encoding: .utf8)) : nil
            let backup = TextBackup(existed: existed, previousContent: prevContent)
            try writeAtomic(try JSONEncoder().encode(backup), to: backupFile, permissions: 0o600)
        }
        var providers = (root["provider"] as? [String: Any]) ?? [:]
        providers["cloak"] = [
            "npm": "@ai-sdk/openai-compatible",
            "name": "Cloak",
            "options": [
                "baseURL": openAIBaseURL,
                "apiKey": apiKey,
            ],
        ]
        root["provider"] = providers

        let jsonData = try JSONSerialization.data(withJSONObject: root, options: [.prettyPrinted, .sortedKeys])
        try fm.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try writeAtomic(jsonData + Data("\n".utf8), to: target, permissions: 0o600)
    }

    private static func restoreOpenCodeSettings(at target: URL, backupFile: URL) throws -> Bool {
        let fm = FileManager.default
        guard fm.fileExists(atPath: target.path),
              let data = try? Data(contentsOf: target),
              var root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              var providers = root["provider"] as? [String: Any]
        else { return false }

        let backup: TextBackup? = (try? Data(contentsOf: backupFile)).flatMap { try? JSONDecoder().decode(TextBackup.self, from: $0) }
        providers.removeValue(forKey: "cloak")
        if providers.isEmpty {
            root.removeValue(forKey: "provider")
        } else {
            root["provider"] = providers
        }
        if root.isEmpty && backup?.existed == false {
            try? fm.removeItem(at: target)
        } else {
            let jsonData = try JSONSerialization.data(withJSONObject: root, options: [.prettyPrinted, .sortedKeys])
            try writeAtomic(jsonData + Data("\n".utf8), to: target, permissions: 0o600)
        }
        try? fm.removeItem(at: backupFile)
        return true
    }

    private static func mergePrimeAgentModels(at target: URL, openAIBaseURL: String, apiKey: String, backupFile: URL) throws {
        let fm = FileManager.default
        let existed = fm.fileExists(atPath: target.path)
        var root: [String: Any] = [:]
        if existed, let data = try? Data(contentsOf: target),
           let parsed = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            root = parsed
        }
        if !fm.fileExists(atPath: backupFile.path) {
            let prevContent = existed ? (try? String(contentsOf: target, encoding: .utf8)) : nil
            let backup = TextBackup(existed: existed, previousContent: prevContent)
            try writeAtomic(try JSONEncoder().encode(backup), to: backupFile, permissions: 0o600)
        }
        var providers = (root["providers"] as? [String: Any]) ?? [:]
        providers["cloak"] = [
            "name": "Regents Cloak",
            "baseUrl": openAIBaseURL,
            "api": "openai-completions",
            "apiKey": apiKey,
            "models": [
                [
                    "id": "cloak",
                    "name": "Cloak (Active Rail)",
                ]
            ],
        ]
        root["providers"] = providers

        let jsonData = try JSONSerialization.data(withJSONObject: root, options: [.prettyPrinted, .sortedKeys])
        try fm.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try writeAtomic(jsonData + Data("\n".utf8), to: target, permissions: 0o600)
    }

    private static func restorePrimeAgentModels(at target: URL, backupFile: URL) throws -> Bool {
        let fm = FileManager.default
        guard fm.fileExists(atPath: target.path),
              let data = try? Data(contentsOf: target),
              var root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              var providers = root["providers"] as? [String: Any]
        else { return false }

        let backup: TextBackup? = (try? Data(contentsOf: backupFile)).flatMap { try? JSONDecoder().decode(TextBackup.self, from: $0) }
        providers.removeValue(forKey: "cloak")
        if providers.isEmpty {
            root.removeValue(forKey: "providers")
        } else {
            root["providers"] = providers
        }
        if root.isEmpty && backup?.existed == false {
            try? fm.removeItem(at: target)
        } else {
            let jsonData = try JSONSerialization.data(withJSONObject: root, options: [.prettyPrinted, .sortedKeys])
            try writeAtomic(jsonData + Data("\n".utf8), to: target, permissions: 0o600)
        }
        try? fm.removeItem(at: backupFile)
        return true
    }

    private static func mergeFxSettings(at target: URL, openAIBaseURL: String, backupFile: URL) throws {
        let fm = FileManager.default
        let existed = fm.fileExists(atPath: target.path)
        var root: [String: Any] = [:]
        if existed, let data = try? Data(contentsOf: target),
           let parsed = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            root = parsed
        }
        if !fm.fileExists(atPath: backupFile.path) {
            let prevContent = existed ? (try? String(contentsOf: target, encoding: .utf8)) : nil
            let backup = TextBackup(existed: existed, previousContent: prevContent)
            try writeAtomic(try JSONEncoder().encode(backup), to: backupFile, permissions: 0o600)
        }
        var providers = (root["providers"] as? [String: Any]) ?? [:]
        providers["cloak"] = [
            "protocol": "openai-chat-completions",
            "base_url": openAIBaseURL,
            "auth": [
                "type": "bearer",
                "env": "CLOAK_FX_API_KEY",
            ],
            "fetch_models": false,
            "model_defaults": [
                "context_window": 128_000,
                "max_output_tokens": 8_192,
                "supports_tool_use": true,
            ],
        ]
        root["providers"] = providers

        let jsonData = try JSONSerialization.data(withJSONObject: root, options: [.prettyPrinted, .sortedKeys])
        try fm.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try writeAtomic(jsonData + Data("\n".utf8), to: target, permissions: 0o600)
    }

    private static func restoreFxSettings(at target: URL, backupFile: URL) throws -> Bool {
        let fm = FileManager.default
        guard fm.fileExists(atPath: target.path),
              let data = try? Data(contentsOf: target),
              var root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              var providers = root["providers"] as? [String: Any]
        else { return false }

        let backup: TextBackup? = (try? Data(contentsOf: backupFile)).flatMap { try? JSONDecoder().decode(TextBackup.self, from: $0) }
        providers.removeValue(forKey: "cloak")
        if providers.isEmpty {
            root.removeValue(forKey: "providers")
        } else {
            root["providers"] = providers
        }
        if root.isEmpty && backup?.existed == false {
            try? fm.removeItem(at: target)
        } else {
            let jsonData = try JSONSerialization.data(withJSONObject: root, options: [.prettyPrinted, .sortedKeys])
            try writeAtomic(jsonData + Data("\n".utf8), to: target, permissions: 0o600)
        }
        try? fm.removeItem(at: backupFile)
        return true
    }

    private static func mergeManagedBlock(at target: URL, block: String, backupFile: URL) throws {
        let fm = FileManager.default
        let existed = fm.fileExists(atPath: target.path)
        let existing = existed ? (try String(contentsOf: target, encoding: .utf8)) : ""
        if !fm.fileExists(atPath: backupFile.path) {
            let backup = TextBackup(existed: existed, previousContent: existed ? existing : nil)
            try writeAtomic(try JSONEncoder().encode(backup), to: backupFile, permissions: 0o600)
        }
        let cleaned = stripManagedBlock(from: existing)
        let separator = cleaned.isEmpty ? "" : (cleaned.hasSuffix("\n") ? "\n" : "\n\n")
        let updated = cleaned + separator + block + "\n"
        try fm.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try writeAtomic(Data(updated.utf8), to: target, permissions: 0o600)
    }

    private static func removeManagedBlock(at target: URL, backupFile: URL) throws -> Bool {
        let fm = FileManager.default
        guard fm.fileExists(atPath: target.path) else { return false }
        let existing = try String(contentsOf: target, encoding: .utf8)
        guard existing.contains(managedStart) else { return false }
        let backup: TextBackup? = (try? Data(contentsOf: backupFile)).flatMap { try? JSONDecoder().decode(TextBackup.self, from: $0) }
        let cleaned = stripManagedBlock(from: existing).trimmingCharacters(in: .whitespacesAndNewlines)
        if cleaned.isEmpty && backup?.existed == false {
            try? fm.removeItem(at: target)
        } else {
            try writeAtomic(Data((cleaned.isEmpty ? "" : cleaned + "\n").utf8), to: target, permissions: 0o600)
        }
        try? fm.removeItem(at: backupFile)
        return true
    }

    private static func stripManagedBlock(from text: String) -> String {
        guard let startRange = text.range(of: managedStart),
              let endRange = text.range(of: managedEnd, range: startRange.upperBound..<text.endIndex)
        else { return text }
        var result = text
        var removalEnd = endRange.upperBound
        if removalEnd < result.endIndex && result[removalEnd] == "\n" {
            removalEnd = result.index(after: removalEnd)
        }
        result.removeSubrange(startRange.lowerBound..<removalEnd)
        return result.trimmingCharacters(in: .newlines)
    }

    private static func mergeJSONDictionaryEntry(
        at target: URL,
        containerKey: String,
        entryKey: String,
        entryValue: [String: Any],
        backupFile: URL
    ) throws {
        let fm = FileManager.default
        let existed = fm.fileExists(atPath: target.path)
        var root: [String: Any] = [:]
        if existed, let data = try? Data(contentsOf: target),
           let parsed = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        {
            root = parsed
        }
        var container = (root[containerKey] as? [String: Any]) ?? [:]
        if !fm.fileExists(atPath: backupFile.path) {
            let prevData: Data? = container[entryKey].flatMap {
                try? JSONSerialization.data(withJSONObject: $0, options: [.sortedKeys])
            }
            let backup = RawJSONEntryBackup(existed: existed, previousEntryJSON: prevData)
            try writeAtomic(try JSONEncoder().encode(backup), to: backupFile, permissions: 0o600)
        }
        container[entryKey] = entryValue
        root[containerKey] = container
        let jsonData = try JSONSerialization.data(withJSONObject: root, options: [.prettyPrinted, .sortedKeys])
        try fm.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try writeAtomic(jsonData + Data("\n".utf8), to: target, permissions: 0o600)
    }

    private static func restoreJSONDictionaryEntry(
        at target: URL,
        containerKey: String,
        entryKey: String,
        backupFile: URL
    ) throws -> Bool {
        let fm = FileManager.default
        guard fm.fileExists(atPath: target.path),
              let data = try? Data(contentsOf: target),
              var root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              var container = root[containerKey] as? [String: Any],
              container[entryKey] != nil
        else { return false }

        let backup: RawJSONEntryBackup? = (try? Data(contentsOf: backupFile)).flatMap {
            try? JSONDecoder().decode(RawJSONEntryBackup.self, from: $0)
        }
        if let prevData = backup?.previousEntryJSON,
           let prevObj = try? JSONSerialization.jsonObject(with: prevData)
        {
            container[entryKey] = prevObj
            root[containerKey] = container
        } else {
            container.removeValue(forKey: entryKey)
            if container.isEmpty {
                root.removeValue(forKey: containerKey)
            } else {
                root[containerKey] = container
            }
        }
        if root.isEmpty && backup?.existed == false {
            try? fm.removeItem(at: target)
        } else {
            let jsonData = try JSONSerialization.data(withJSONObject: root, options: [.prettyPrinted, .sortedKeys])
            try writeAtomic(jsonData + Data("\n".utf8), to: target, permissions: 0o600)
        }
        try? fm.removeItem(at: backupFile)
        return true
    }

    private static func mergeCustomManagedBlock(
        at target: URL,
        startMarker: String,
        endMarker: String,
        block: String,
        backupFile: URL
    ) throws {
        let fm = FileManager.default
        let existed = fm.fileExists(atPath: target.path)
        let existing = existed ? ((try? String(contentsOf: target, encoding: .utf8)) ?? "") : ""
        if !fm.fileExists(atPath: backupFile.path) {
            let backup = TextBackup(existed: existed, previousContent: existed ? existing : nil)
            try writeAtomic(try JSONEncoder().encode(backup), to: backupFile, permissions: 0o600)
        }
        let cleaned = stripCustomManagedBlock(from: existing, startMarker: startMarker, endMarker: endMarker)
        let separator = cleaned.isEmpty ? "" : (cleaned.hasSuffix("\n") ? "\n" : "\n\n")
        let updated = cleaned + separator + block + "\n"
        try fm.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try writeAtomic(Data(updated.utf8), to: target, permissions: 0o600)
    }

    private static func removeCustomManagedBlock(
        at target: URL,
        startMarker: String,
        endMarker: String,
        backupFile: URL
    ) throws -> Bool {
        let fm = FileManager.default
        guard fm.fileExists(atPath: target.path) else { return false }
        let existing = try String(contentsOf: target, encoding: .utf8)
        guard existing.contains(startMarker) else { return false }
        let backup: TextBackup? = (try? Data(contentsOf: backupFile)).flatMap { try? JSONDecoder().decode(TextBackup.self, from: $0) }
        let cleaned = stripCustomManagedBlock(from: existing, startMarker: startMarker, endMarker: endMarker)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if cleaned.isEmpty && backup?.existed == false {
            try? fm.removeItem(at: target)
        } else {
            try writeAtomic(Data((cleaned.isEmpty ? "" : cleaned + "\n").utf8), to: target, permissions: 0o600)
        }
        try? fm.removeItem(at: backupFile)
        return true
    }

    private static func stripCustomManagedBlock(from text: String, startMarker: String, endMarker: String) -> String {
        guard let startRange = text.range(of: startMarker),
              let endRange = text.range(of: endMarker, range: startRange.upperBound..<text.endIndex)
        else { return text }
        var result = text
        var removalEnd = endRange.upperBound
        if removalEnd < result.endIndex && result[removalEnd] == "\n" {
            removalEnd = result.index(after: removalEnd)
        }
        result.removeSubrange(startRange.lowerBound..<removalEnd)
        return result.trimmingCharacters(in: .newlines)
    }

    private static func writeAtomic(_ data: Data, to url: URL, permissions: Int) throws {
        let fm = FileManager.default
        let dir = url.deletingLastPathComponent()
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        let temp = dir.appending(path: ".\(url.lastPathComponent).\(UUID().uuidString).tmp")
        try data.write(to: temp, options: .withoutOverwriting)
        try fm.setAttributes([.posixPermissions: permissions], ofItemAtPath: temp.path)
        guard rename(temp.path, url.path) == 0 else {
            let err = errno
            try? fm.removeItem(at: temp)
            throw POSIXError(.init(rawValue: err) ?? .EIO)
        }
    }
}
