import CloakFFI
import Foundation

/// Safe, reversible 1-click config wirer for local coding agents, backed by `cloak-core::agents` via `CloakFFI`.
public enum AgentAutoWirer {
    public enum WiringMode: String, Sendable, Equatable, Decodable { case nativeConfig, envProfile }

    public struct WireOutcome: Sendable, Equatable, Decodable {
        public let toolID: String, toolName: String, mode: WiringMode, configPath: String, summary: String, launchHint: String?
        private enum CodingKeys: String, CodingKey { case toolID = "toolId", toolName, mode, configPath, summary, launchHint }
    }

    public struct ContextMCPWireOutcome: Sendable, Equatable, Decodable {
        public let toolID: String, toolName: String, configPath: String, summary: String
        private enum CodingKeys: String, CodingKey { case toolID = "toolId", toolName, configPath, summary }
    }

    public struct SubagentDelegationConfig: Sendable, Equatable, Codable {
        public var enabled: Bool
        public var maxConcurrentThreadsPerSession: UInt32?
        public var defaultSubagentModel: String?
        public var defaultSubagentReasoningEffort: String?
        public var interruptMessage: Bool
        public var applyCodex: Bool
        public var applyClaudeCode: Bool
        public var applyPi: Bool

        public init(
            enabled: Bool = true,
            maxConcurrentThreadsPerSession: UInt32? = 4,
            defaultSubagentModel: String? = "cloak-local",
            defaultSubagentReasoningEffort: String? = "medium",
            interruptMessage: Bool = true,
            applyCodex: Bool = true,
            applyClaudeCode: Bool = false,
            applyPi: Bool = false
        ) {
            self.enabled = enabled
            self.maxConcurrentThreadsPerSession = maxConcurrentThreadsPerSession
            self.defaultSubagentModel = defaultSubagentModel
            self.defaultSubagentReasoningEffort = defaultSubagentReasoningEffort
            self.interruptMessage = interruptMessage
            self.applyCodex = applyCodex
            self.applyClaudeCode = applyClaudeCode
            self.applyPi = applyPi
        }
    }

    public struct SubagentDelegationStatus: Sendable, Equatable, Decodable {
        public let codexPath: String
        public let codexConfigured: Bool
        public let codexBackupExists: Bool
        public let claudePath: String
        public let claudeConfigured: Bool
        public let claudeSubagentModel: String?
        public let claudeBackupExists: Bool
        public let piPath: String
        public let piConfigured: Bool
        public let piCloakWired: Bool
        public let piWorkerModel: String?
        public let piBackupExists: Bool
        public let config: SubagentDelegationConfig
    }

    public struct SubagentDelegationOutcome: Sendable, Equatable, Decodable {
        public let updatedPaths: [String]
        public let summary: String
    }

    public struct PrimeModelCompat: Sendable, Equatable, Codable {
        public var supportsStore = false, supportsDeveloperRole = false, supportsReasoningEffort = false, supportsUsageInStreaming = false
        public var maxTokensField = "max_tokens"
        public var supportsStrictMode = false, sendSessionAffinityHeaders = false, supportsLongCacheRetention = false
    }

    public struct PrimeModelProfile: Sendable, Equatable, Codable {
        public let name: String; public let contextWindow, maxTokens: UInt64; public let reasoning: Bool; public let input: [String]; public let compat: PrimeModelCompat
        public init(name: String, contextWindow: UInt64, maxTokens: UInt64, reasoning: Bool, input: [String], compat: PrimeModelCompat) {
            let ctx = max(contextWindow, 4_096), t = name.trimmingCharacters(in: .whitespacesAndNewlines)
            self.name = t.isEmpty ? "Cloak (Active Rail)" : t; self.contextWindow = ctx; self.maxTokens = min(max(maxTokens, 256), max(ctx / 2, 256))
            self.reasoning = reasoning; self.input = input.contains(where: { $0.caseInsensitiveCompare("image") == .orderedSame }) ? ["text", "image"] : ["text"]
            self.compat = PrimeModelCompat(
                supportsStore: false, supportsDeveloperRole: compat.supportsDeveloperRole, supportsReasoningEffort: compat.supportsReasoningEffort,
                supportsUsageInStreaming: compat.supportsUsageInStreaming, maxTokensField: compat.maxTokensField == "max_completion_tokens" ? "max_completion_tokens" : "max_tokens",
                supportsStrictMode: compat.supportsStrictMode, sendSessionAffinityHeaders: false, supportsLongCacheRetention: false)
        }
        public static func resolve(routeTitle: String, isLocal: Bool, isNear: Bool, modelID: String?, localRecord: TestedModelRecord? = nil, nearModel: NearModel? = nil, externalCaps: LocalModelCapabilities? = nil) -> PrimeModelProfile {
            let cleanID = (modelID?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
            let label = cleanID.map { "Cloak (\(routeTitle) · \($0))" } ?? "Cloak (\(routeTitle))"
            if isLocal {
                if let r = localRecord {
                    let ctx = UInt64(max(r.testedContextTokens, 4_096))
                    return PrimeModelProfile(name: "Cloak (\(routeTitle) · \(r.name))", contextWindow: ctx, maxTokens: ctx >= 32_768 ? 8_192 : 4_096,
                                             reasoning: r.capabilities.reasoningEffort, input: r.capabilities.images ? ["text", "image"] : ["text"], compat: .init(supportsReasoningEffort: r.capabilities.reasoningEffort))
                }
                if let e = externalCaps {
                    return PrimeModelProfile(name: label, contextWindow: 32_768, maxTokens: 4_096, reasoning: e.reasoningEffort, input: e.images ? ["text", "image"] : ["text"], compat: .init(supportsReasoningEffort: e.reasoningEffort))
                }
                return PrimeModelProfile(name: label, contextWindow: 32_768, maxTokens: 4_096, reasoning: false, input: ["text"], compat: .init())
            }
            if isNear {
                let m = nearModel ?? cleanID.flatMap { id in NearModel.defaultCatalog.first(where: { $0.id == id }) }
                return PrimeModelProfile(name: "Cloak (\(routeTitle) · \(m?.name ?? cleanID ?? "Active"))", contextWindow: UInt64(max(m?.contextLength ?? 128_000, 4_096)), maxTokens: 16_384,
                                         reasoning: m?.supportsReasoning ?? true, input: (m?.supportsImages ?? false) ? ["text", "image"] : ["text"], compat: .init(supportsReasoningEffort: false))
            }
            return PrimeModelProfile(name: label, contextWindow: 65_536, maxTokens: 8_192, reasoning: false, input: ["text"], compat: .init())
        }
    }

    public static let contextMCPServerName = "cloak-context"

    private struct ToolDTO: Encodable { let id, name, path: String; let wired: Bool; let wsl: Bool }
    private struct IsWiredReq: Encodable { let toolId, baseUrl, openaiBaseUrl, home: String }
    private struct WiredRes: Decodable { let wired: Bool }
    private struct KeyReq: Encodable { let toolId, home: String }
    private struct KeyRes: Decodable { let apiKey: String? }
    private struct WireReq: Encodable { let tool: ToolDTO; let apiKey, baseUrl, openaiBaseUrl, home: String; let backupDir: String?; let primeModel: PrimeModelProfile? }
    private struct SyncPrimeReq: Encodable { let openaiBaseUrl: String; let primeModel: PrimeModelProfile; let home: String; let backupDir: String? }
    private struct UnwireReq: Encodable { let toolId, home: String; let backupDir: String? }
    private struct ChangedRes: Decodable { let changed: Bool }
    private struct SupportsReq: Encodable { let toolId: String }
    private struct SupportedRes: Decodable { let supported: Bool }
    private struct IsMCPReq: Encodable { let toolId, contextMcpUrl, home: String }
    private struct WireMCPReq: Encodable { let toolId, toolName, contextMcpUrl, apiKey, home: String; let backupDir: String? }
    private struct SubagentReadReq: Encodable {
        let home: String
        let backupDir: String?
    }
    private struct SubagentWriteReq: Encodable {
        let config: SubagentDelegationConfig
        let home: String
        let backupDir: String?
    }

    public static func isWired(toolID: String, baseURL: String, openAIBaseURL: String, home: URL = FileManager.default.homeDirectoryForCurrentUser) -> Bool {
        let res: WiredRes? = try? CloakFFI.invoke("agents.is_wired", params: IsWiredReq(toolId: toolID, baseUrl: baseURL, openaiBaseUrl: openAIBaseURL, home: home.path))
        return res?.wired ?? false
    }

    public static func wiredAPIKey(toolID: String, home: URL = FileManager.default.homeDirectoryForCurrentUser) -> String? {
        let res: KeyRes? = try? CloakFFI.invoke("agents.wired_api_key", params: KeyReq(toolId: toolID, home: home.path))
        return res?.apiKey
    }

    public static func wire(
        tool: DetectedCodingTool, baseURL: String, openAIBaseURL: String, apiKey: String,
        home: URL = FileManager.default.homeDirectoryForCurrentUser, backupDir: URL? = nil,
        primeModel: PrimeModelProfile? = nil
    ) throws -> WireOutcome {
        try CloakFFI.invoke("agents.wire", params: WireReq(
            tool: ToolDTO(id: tool.id, name: tool.name, path: tool.path, wired: false, wsl: false),
            apiKey: apiKey, baseUrl: baseURL, openaiBaseUrl: openAIBaseURL, home: home.path, backupDir: backupDir?.path, primeModel: primeModel))
    }

    @discardableResult
    public static func syncPrimeAgentProfile(
        openAIBaseURL: String, profile: PrimeModelProfile,
        home: URL = FileManager.default.homeDirectoryForCurrentUser, backupDir: URL? = nil
    ) throws -> Bool {
        let res: ChangedRes = try CloakFFI.invoke("agents.sync_prime_profile", params: SyncPrimeReq(
            openaiBaseUrl: openAIBaseURL, primeModel: profile, home: home.path, backupDir: backupDir?.path))
        return res.changed
    }

    @discardableResult
    public static func unwire(toolID: String, home: URL = FileManager.default.homeDirectoryForCurrentUser, backupDir: URL? = nil) throws -> Bool {
        let res: ChangedRes = try CloakFFI.invoke("agents.unwire", params: UnwireReq(toolId: toolID, home: home.path, backupDir: backupDir?.path))
        return res.changed
    }

    public static func supportsNativeContextMCP(toolID: String) -> Bool {
        let res: SupportedRes? = try? CloakFFI.invoke("agents.supports_native_context_mcp", params: SupportsReq(toolId: toolID))
        return res?.supported ?? false
    }

    public static func isContextMCPWired(toolID: String, contextMCPURL: String, home: URL = FileManager.default.homeDirectoryForCurrentUser) -> Bool {
        let res: WiredRes? = try? CloakFFI.invoke("agents.is_context_mcp_wired", params: IsMCPReq(toolId: toolID, contextMcpUrl: contextMCPURL, home: home.path))
        return res?.wired ?? false
    }

    public static func wireContextMCP(
        toolID: String, toolName: String, contextMCPURL: String, apiKey: String,
        home: URL = FileManager.default.homeDirectoryForCurrentUser, backupDir: URL? = nil
    ) throws -> ContextMCPWireOutcome {
        try CloakFFI.invoke("agents.wire_context_mcp", params: WireMCPReq(
            toolId: toolID, toolName: toolName, contextMcpUrl: contextMCPURL, apiKey: apiKey, home: home.path, backupDir: backupDir?.path))
    }

    @discardableResult
    public static func unwireContextMCP(toolID: String, home: URL = FileManager.default.homeDirectoryForCurrentUser, backupDir: URL? = nil) throws -> Bool {
        let res: ChangedRes = try CloakFFI.invoke("agents.unwire_context_mcp", params: UnwireReq(toolId: toolID, home: home.path, backupDir: backupDir?.path))
        return res.changed
    }

    public static func readSubagentDelegation(
        home: URL = FileManager.default.homeDirectoryForCurrentUser,
        backupDir: URL? = nil
    ) throws -> SubagentDelegationStatus {
        try CloakFFI.invoke(
            "agents.read_subagent_delegation",
            params: SubagentReadReq(home: home.path, backupDir: backupDir?.path)
        )
    }

    public static func writeSubagentDelegation(
        config: SubagentDelegationConfig,
        home: URL = FileManager.default.homeDirectoryForCurrentUser,
        backupDir: URL? = nil
    ) throws -> SubagentDelegationOutcome {
        try CloakFFI.invoke(
            "agents.write_subagent_delegation",
            params: SubagentWriteReq(config: config, home: home.path, backupDir: backupDir?.path)
        )
    }

    public static func restoreSubagentDelegation(
        home: URL = FileManager.default.homeDirectoryForCurrentUser,
        backupDir: URL? = nil
    ) throws -> SubagentDelegationOutcome {
        try CloakFFI.invoke(
            "agents.restore_subagent_delegation",
            params: SubagentReadReq(home: home.path, backupDir: backupDir?.path)
        )
    }
}
