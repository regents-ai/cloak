import CloakControl
import CloakFFI
import Darwin
import Foundation
import Synchronization

/// Policy governing `MCPFirewallEngine` (backed by `cloak-core::mcp_firewall` via `CloakFFI`).
public struct MCPFirewallPolicy: Codable, Equatable, Sendable {
    public var blockSecretsInRequests: Bool
    public var scrubSecretsInResponses: Bool
    public var maskEntitiesInRequests: Bool
    public var readOnlyMode: Bool
    public var allowedTools: Set<String>
    public var deniedTools: Set<String>
    public var privateTerms: [String]
    public var maxMessageBytes: Int

    public init(
        blockSecretsInRequests: Bool = true,
        scrubSecretsInResponses: Bool = true,
        maskEntitiesInRequests: Bool = false,
        readOnlyMode: Bool = false,
        allowedTools: Set<String> = [],
        deniedTools: Set<String> = [],
        privateTerms: [String] = [],
        maxMessageBytes: Int = 8 * 1024 * 1024
    ) {
        self.blockSecretsInRequests = blockSecretsInRequests
        self.scrubSecretsInResponses = scrubSecretsInResponses
        self.maskEntitiesInRequests = maskEntitiesInRequests
        self.readOnlyMode = readOnlyMode
        self.allowedTools = Set(allowedTools.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }.filter { !$0.isEmpty })
        self.deniedTools = Set(deniedTools.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }.filter { !$0.isEmpty })
        self.privateTerms = privateTerms
        self.maxMessageBytes = maxMessageBytes
    }

    private struct NameReq: Encodable { let name: String }
    private struct MutatingRes: Decodable { let mutating: Bool }

    public static func tokenizeToolName(_ name: String) -> [String] {
        (try? CloakFFI.invoke("mcp_firewall.tokenize_tool_name", params: NameReq(name: name))) ?? []
    }

    public static func isLikelyMutatingTool(_ name: String) -> Bool {
        (try? CloakFFI.invoke("mcp_firewall.is_likely_mutating_tool", params: NameReq(name: name)) as MutatingRes)?.mutating ?? true
    }

    public func toolPolicyRefusal(for toolName: String) -> String? {
        let normalized = toolName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !normalized.isEmpty else { return "empty tool name" }
        if deniedTools.contains(normalized) { return "tool is explicitly denied by --deny-tools" }
        if !allowedTools.isEmpty { return allowedTools.contains(normalized) ? nil : "tool is not in --allow-tools allowlist" }
        if readOnlyMode && Self.isLikelyMutatingTool(toolName) {
            return "blocked by --read-only policy (mutating/side-effecting tool)"
        }
        return nil
    }
}

public struct MCPAuditEntry: Codable, Equatable, Sendable {
    public let timestamp: String
    public let serverName: String
    public let direction: String
    public let method: String
    public let toolName: String?
    public let verdict: String
    public let secretKinds: [String]
    public let redactionCount: Int
    public let payloadSHA256Prefix: String
    public let durationMicros: Int

    public init(
        timestamp: String, serverName: String, direction: String, method: String, toolName: String?,
        verdict: String, secretKinds: [String], redactionCount: Int, payloadSHA256Prefix: String, durationMicros: Int
    ) {
        self.timestamp = timestamp; self.serverName = serverName; self.direction = direction; self.method = method
        self.toolName = toolName; self.verdict = verdict; self.secretKinds = secretKinds
        self.redactionCount = redactionCount; self.payloadSHA256Prefix = payloadSHA256Prefix; self.durationMicros = durationMicros
    }
}

public enum MCPFirewallDecision: Equatable, Sendable {
    case forward(Data, audit: MCPAuditEntry?)
    case blockWithResponse(Data, audit: MCPAuditEntry)
    case drop(audit: MCPAuditEntry)
}

/// Thread-safe stdio MCP JSON-RPC 2.0 firewall engine delegating to `cloak-core::mcp_firewall` via `CloakFFIHandle`.
public final class MCPFirewallEngine: Sendable {
    public let policy: MCPFirewallPolicy
    public let serverName: String
    private let handle: CloakFFIHandle

    private struct OpenCfg: Encodable { let policy: MCPFirewallPolicy; let serverName: String }
    private struct LineReq: Encodable { let lineBase64: String }
    private struct WireDecision: Decodable {
        let kind: String; let payloadBase64: String?; let responseBase64: String?; let audit: MCPAuditEntry?
    }
    private struct SnippetReq: Encodable {
        let cloakPath: String; let serverName: String; let upstreamCommand: [String]; let policyFlags: [String]
    }
    private struct SnippetRes: Decodable { let snippet: String }

    public init(policy: MCPFirewallPolicy = MCPFirewallPolicy(), serverName: String) {
        self.policy = policy
        let base = URL(fileURLWithPath: serverName).lastPathComponent
        let clean = base.isEmpty ? "mcp-server" : base
        self.serverName = clean
        self.handle = try! CloakFFIHandle(kind: "mcp_firewall", config: OpenCfg(policy: policy, serverName: clean))
    }

    public func inspectClientMessage(_ line: Data) -> MCPFirewallDecision {
        inspect(op: "inspect_client_message", line: line, direction: "request")
    }

    public func inspectServerMessage(_ line: Data) -> MCPFirewallDecision {
        inspect(op: "inspect_server_message", line: line, direction: "response")
    }

    private func inspect(op: String, line: Data, direction: String) -> MCPFirewallDecision {
        let fallbackAudit = MCPAuditEntry(
            timestamp: ISO8601DateFormatter().string(from: .now), serverName: serverName, direction: direction,
            method: "unknown", toolName: nil, verdict: "blocked_invalid", secretKinds: [],
            redactionCount: 0, payloadSHA256Prefix: "", durationMicros: 0
        )
        guard let wire: WireDecision = try? handle.call(op, params: LineReq(lineBase64: line.base64EncodedString())) else {
            return .drop(audit: fallbackAudit)
        }
        switch wire.kind {
        case "forward":
            let payload = wire.payloadBase64.flatMap { Data(base64Encoded: $0) } ?? line
            return .forward(payload, audit: wire.audit)
        case "blockWithResponse":
            let resp = wire.responseBase64.flatMap { Data(base64Encoded: $0) } ?? Data()
            return .blockWithResponse(resp, audit: wire.audit ?? fallbackAudit)
        default:
            return .drop(audit: wire.audit ?? fallbackAudit)
        }
    }

    public static func configSnippet(
        cloakExecutable: String = "/Applications/Cloak.app/Contents/MacOS/cloak",
        serverName: String,
        serverCommand: [String],
        policyFlags: [String] = []
    ) -> String {
        (try? CloakFFI.invoke(
            "mcp_firewall.config_snippet",
            params: SnippetReq(cloakPath: cloakExecutable, serverName: serverName, upstreamCommand: serverCommand, policyFlags: policyFlags)
        ) as SnippetRes)?.snippet ?? "{}"
    }
}

/// Owner-only (`0600`) append-only JSONL writer for redacted MCP firewall audit records.
public final class MCPAuditLogger: Sendable {
    public static var defaultLogURL: URL { Places.support.appending(path: "mcp-audit.jsonl") }
    public let logURL: URL
    private let lock = Mutex(())

    public init(logURL: URL = MCPAuditLogger.defaultLogURL) { self.logURL = logURL }

    public func append(_ entry: MCPAuditEntry) {
        let encoder = JSONEncoder(); encoder.outputFormatting = [.sortedKeys]
        guard var data = try? encoder.encode(entry) else { return }
        data.append(0x0A)
        lock.withLock { _ in
            let parent = logURL.deletingLastPathComponent().standardizedFileURL, supportPath = Places.support.standardizedFileURL.path
            if parent.path == supportPath || parent.path.hasPrefix(supportPath + "/") { try? Places.makeOwnerOnly(parent) }
            else { try? FileManager.default.createDirectory(at: parent, withIntermediateDirectories: true) }
            let fd = Darwin.open(logURL.path, O_WRONLY | O_CREAT | O_APPEND | O_NOFOLLOW, 0o600)
            guard fd >= 0 else { return }
            defer { Darwin.close(fd) }; _ = Darwin.fchmod(fd, 0o600)
            data.withUnsafeBytes { raw in
                guard let base = raw.baseAddress else { return }
                var written = 0
                while written < raw.count {
                    let n = Darwin.write(fd, base.advanced(by: written), raw.count - written)
                    if n <= 0 { break }
                    written += n
                }
            }
        }
    }
}
