import CloakFFI
import Foundation

/// Safe, reversible 1-click config wirer for local coding agents, backed by `cloak-core::agents` via `CloakFFI`.
public enum AgentAutoWirer {
    public enum WiringMode: String, Sendable, Equatable, Decodable { case nativeConfig, envProfile }

    public struct WireOutcome: Sendable, Equatable, Decodable {
        public let toolID: String, toolName: String, mode: WiringMode, configPath: String, summary: String, launchHint: String?
        private enum CodingKeys: String, CodingKey { case toolID = "toolId", toolName, mode, configPath, summary, launchHint }
        public init(toolID: String, toolName: String, mode: WiringMode, configPath: String, summary: String, launchHint: String?) {
            self.toolID = toolID; self.toolName = toolName; self.mode = mode; self.configPath = configPath; self.summary = summary; self.launchHint = launchHint
        }
    }

    public struct ContextMCPWireOutcome: Sendable, Equatable, Decodable {
        public let toolID: String, toolName: String, configPath: String, summary: String
        private enum CodingKeys: String, CodingKey { case toolID = "toolId", toolName, configPath, summary }
        public init(toolID: String, toolName: String, configPath: String, summary: String) {
            self.toolID = toolID; self.toolName = toolName; self.configPath = configPath; self.summary = summary
        }
    }

    public static let contextMCPServerName = "cloak-context"

    private struct ToolDTO: Encodable { let id, name, path: String; let wired: Bool; let wsl: Bool }
    private struct IsWiredReq: Encodable { let toolId, baseUrl, openaiBaseUrl, home: String }
    private struct WiredRes: Decodable { let wired: Bool }
    private struct KeyReq: Encodable { let toolId, home: String }
    private struct KeyRes: Decodable { let apiKey: String? }
    private struct WireReq: Encodable { let tool: ToolDTO; let apiKey, baseUrl, openaiBaseUrl, home: String; let backupDir: String? }
    private struct UnwireReq: Encodable { let toolId, home: String; let backupDir: String? }
    private struct ChangedRes: Decodable { let changed: Bool }
    private struct SupportsReq: Encodable { let toolId: String }
    private struct SupportedRes: Decodable { let supported: Bool }
    private struct IsMCPReq: Encodable { let toolId, contextMcpUrl, home: String }
    private struct WireMCPReq: Encodable { let toolId, toolName, contextMcpUrl, apiKey, home: String; let backupDir: String? }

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
        home: URL = FileManager.default.homeDirectoryForCurrentUser, backupDir: URL? = nil
    ) throws -> WireOutcome {
        try CloakFFI.invoke("agents.wire", params: WireReq(
            tool: ToolDTO(id: tool.id, name: tool.name, path: tool.path, wired: false, wsl: false),
            apiKey: apiKey, baseUrl: baseURL, openaiBaseUrl: openAIBaseURL, home: home.path, backupDir: backupDir?.path))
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
}
