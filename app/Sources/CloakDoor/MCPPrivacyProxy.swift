import CloakControl
import CryptoKit
import Darwin
import Foundation
import Synchronization

/// Policy governing `MCPFirewallEngine` (Cloak's localhost stdio MCP Privacy Firewall).
///
/// Sits transparently between any MCP-speaking coding agent (`Claude Code`, `Codex`,
/// `Grok Build`, `Prime Agent`, `Goose`, `OpenCode`, `Zed`, `Cline`) and any local
/// stdio MCP server (`npx ...`, `uvx ...`, custom binary) over newline-delimited JSON-RPC 2.0.
public struct MCPFirewallPolicy: Equatable, Sendable {
    /// Hard-block outbound MCP requests (including `tools/call` arguments) containing
    /// credentials, private keys, JWTs, or `.env` secrets before they reach the MCP server.
    public var blockSecretsInRequests: Bool
    /// Scrub secrets returned by untrusted MCP tool responses before they re-enter
    /// the coding agent's LLM context (failing closed with JSON-RPC `-32003` if unredactable).
    public var scrubSecretsInResponses: Bool
    /// Optionally mask private entities (custom private terms, emails, ETH addresses,
    /// ENS names, home paths, non-loopback IPs) in outbound `tools/call` arguments.
    public var maskEntitiesInRequests: Bool
    /// Block mutating/destructive MCP tool names (write, delete, exec, push, transfer, etc.)
    /// unless explicitly allowlisted in `allowedTools`.
    public var readOnlyMode: Bool
    /// Optional strict allowlist of lowercased tool names. When non-empty, only tools in
    /// this set may run (and bypass `readOnlyMode` heuristics). `deniedTools` still wins.
    public var allowedTools: Set<String>
    /// Explicit denylist of lowercased tool names. Always wins over `allowedTools`.
    public var deniedTools: Set<String>
    /// Custom private terms masked when `maskEntitiesInRequests == true`.
    public var privateTerms: [String]
    /// Maximum single JSON-RPC line size in bytes (fail closed above limit).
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

    private static let mutatingTokens: Set<String> = [
        "write", "delete", "del", "remove", "rm", "unlink", "rmdir",
        "create", "add", "insert", "append", "mkdir", "touch",
        "update", "edit", "modify", "patch", "put", "post", "set", "reset",
        "push", "commit", "merge", "rebase", "cherry", "revert", "publish", "deploy", "release",
        "exec", "execute", "run", "shell", "bash", "sh", "zsh", "eval", "spawn", "kill",
        "send", "transfer", "pay", "sign", "approve", "revoke", "mint", "burn", "swap", "withdraw",
        "drop", "truncate", "alter", "migrate", "chmod", "chown", "mv", "move", "rename",
        "close", "archive", "closeissue", "openpr", "comment", "reply", "invite", "grant",
    ]

    /// Splits camelCase, snake_case, kebab-case, dot, colon, and slash identifiers into
    /// lowercase word tokens (`github_createIssue` -> `["github", "create", "issue"]`).
    public static func tokenizeToolName(_ name: String) -> [String] {
        var tokens: [String] = []
        var current = ""
        let chars = Array(name)
        for i in chars.indices {
            let ch = chars[i]
            if ch == "_" || ch == "-" || ch == "." || ch == "/" || ch == ":" || ch == " " {
                if !current.isEmpty {
                    tokens.append(current.lowercased())
                    current = ""
                }
                continue
            }
            if ch.isUppercase, !current.isEmpty {
                let prev = chars[i - 1]
                let nextIsLower = (i + 1 < chars.count) && chars[i + 1].isLowercase
                if prev.isLowercase || prev.isNumber || (prev.isUppercase && nextIsLower) {
                    tokens.append(current.lowercased())
                    current = ""
                }
            }
            current.append(ch)
        }
        if !current.isEmpty {
            tokens.append(current.lowercased())
        }
        return tokens
    }

    /// Returns `true` when an MCP tool name appears mutating, destructive, or side-effecting.
    public static func isLikelyMutatingTool(_ name: String) -> Bool {
        let tokens = tokenizeToolName(name)
        guard !tokens.isEmpty else { return true } // Fail closed on empty tool name.
        return tokens.contains { mutatingTokens.contains($0) }
    }

    /// Evaluates tool access policy (`deniedTools` > `allowedTools` > `readOnlyMode`).
    /// Returns `nil` when allowed, or a concise refusal reason when blocked.
    public func toolPolicyRefusal(for toolName: String) -> String? {
        let normalized = toolName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !normalized.isEmpty else { return "empty tool name" }
        if deniedTools.contains(normalized) {
            return "tool is explicitly denied by --deny-tools"
        }
        if !allowedTools.isEmpty {
            if !allowedTools.contains(normalized) {
                return "tool is not in --allow-tools allowlist"
            }
            return nil
        }
        if readOnlyMode && Self.isLikelyMutatingTool(toolName) {
            return "blocked by --read-only policy (mutating/side-effecting tool)"
        }
        return nil
    }
}

/// Structurally redacted audit record written as one JSON line per inspected MCP event.
/// Never stores raw tool arguments, raw tool responses, secrets, or CLI arguments.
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
        timestamp: String,
        serverName: String,
        direction: String,
        method: String,
        toolName: String?,
        verdict: String,
        secretKinds: [String],
        redactionCount: Int,
        payloadSHA256Prefix: String,
        durationMicros: Int
    ) {
        self.timestamp = timestamp
        self.serverName = serverName
        self.direction = direction
        self.method = method
        self.toolName = toolName
        self.verdict = verdict
        self.secretKinds = secretKinds
        self.redactionCount = redactionCount
        self.payloadSHA256Prefix = payloadSHA256Prefix
        self.durationMicros = durationMicros
    }
}

/// Outcome of inspecting one newline-delimited JSON-RPC 2.0 MCP message.
public enum MCPFirewallDecision: Equatable, Sendable {
    /// Forward `payload` (possibly scrubbed/masked) to the peer.
    case forward(Data, audit: MCPAuditEntry?)
    /// Do not forward; synthesize and emit `errorResponse` back to the caller.
    case blockWithResponse(Data, audit: MCPAuditEntry)
    /// Drop message silently (used for blocked JSON-RPC notifications without an `id`).
    case drop(audit: MCPAuditEntry)
}

/// Pure, thread-safe stdio MCP JSON-RPC 2.0 firewall engine powered by Cloak's `PrivacyShield`.
public final class MCPFirewallEngine: Sendable {
    public let policy: MCPFirewallPolicy
    public let serverName: String

    private struct State: Sendable {
        var pendingToolsByID: [String: String] = [:]
        var redactionMap = RedactionMap()
    }

    private let state = Mutex(State())

    public init(policy: MCPFirewallPolicy = MCPFirewallPolicy(), serverName: String) {
        self.policy = policy
        let base = URL(fileURLWithPath: serverName).lastPathComponent
        self.serverName = base.isEmpty ? "mcp-server" : base
    }

    /// Inspects one client -> MCP server JSON-RPC message line (without trailing newline).
    public func inspectClientMessage(_ line: Data) -> MCPFirewallDecision {
        let started = ContinuousClock.now
        let digest = Self.sha256Prefix(line)

        guard line.count <= policy.maxMessageBytes else {
            let entry = makeAudit(
                direction: "request", method: "oversized", toolName: nil,
                verdict: "blocked_invalid", secretKinds: [], redactionCount: 0,
                digest: digest, started: started)
            return .drop(audit: entry)
        }

        guard let obj = try? JSONSerialization.jsonObject(with: line) as? [String: Any] else {
            // Fail closed on malformed/unparseable payloads containing secrets.
            if policy.blockSecretsInRequests {
                let raw = String(decoding: line, as: UTF8.self)
                let findings = PrivacyShield.detectSecrets(in: raw)
                if !findings.isEmpty {
                    let kinds = findings.map(\.kind)
                    let entry = makeAudit(
                        direction: "request", method: "unparseable", toolName: nil,
                        verdict: "blocked_secret", secretKinds: kinds, redactionCount: 0,
                        digest: digest, started: started)
                    return .drop(audit: entry)
                }
            }
            return .forward(line, audit: nil)
        }

        let method = (obj["method"] as? String) ?? ""
        let rawID = obj["id"]
        let idKey = Self.canonicalIDKey(rawID)
        let params = obj["params"] as? [String: Any]

        // 1. Policy check for `tools/call`.
        var toolName: String?
        if method == "tools/call" {
            let name = (params?["name"] as? String) ?? ""
            toolName = name.isEmpty ? nil : name
            if let refusal = policy.toolPolicyRefusal(for: name) {
                let entry = makeAudit(
                    direction: "request", method: method, toolName: toolName,
                    verdict: "blocked_policy", secretKinds: [], redactionCount: 0,
                    digest: digest, started: started)
                if let err = Self.jsonRPCError(
                    id: rawID,
                    code: -32002,
                    message: "Cloak MCP Firewall blocked tool '\(name)': \(refusal)."
                ) {
                    return .blockWithResponse(err, audit: entry)
                }
                return .drop(audit: entry)
            }
        }

        // 2. Deterministic Secret Tripwire across the entire outbound request JSON.
        if policy.blockSecretsInRequests {
            let findings = PrivacyShield.scanRequestJSONForSecrets(line)
            if !findings.isEmpty {
                let kinds = findings.map(\.kind)
                let entry = makeAudit(
                    direction: "request", method: method.isEmpty ? "unknown" : method,
                    toolName: toolName, verdict: "blocked_secret",
                    secretKinds: kinds, redactionCount: 0, digest: digest, started: started)
                let label = toolName.map { "tool '\($0)'" } ?? "MCP request '\(method)'"
                if let err = Self.jsonRPCError(
                    id: rawID,
                    code: -32001,
                    message: "Cloak MCP Firewall blocked \(label): detected secret(s): \(kinds.joined(separator: ", ")). Remove credentials before calling MCP tools."
                ) {
                    return .blockWithResponse(err, audit: entry)
                }
                return .drop(audit: entry)
            }
        }

        // 3. Optional reversible entity masking on `tools/call` arguments.
        var outbound = line
        var redactions = 0
        if policy.maskEntitiesInRequests, method == "tools/call", let arguments = params?["arguments"] {
            let maskedResult: (data: Data?, count: Int) = state.withLock { st in
                var count = 0
                let cleaned = Self.maskObjectStrings(arguments, map: &st.redactionMap, privateTerms: policy.privateTerms, count: &count)
                guard count > 0 else { return (nil, 0) }
                var maskedObj = obj
                var maskedParams = params ?? [:]
                maskedParams["arguments"] = cleaned
                maskedObj["params"] = maskedParams
                let encoded = try? JSONSerialization.data(withJSONObject: maskedObj, options: [])
                return (encoded, count)
            }
            if let reencoded = maskedResult.data, maskedResult.count > 0 {
                outbound = reencoded
                redactions = maskedResult.count
            }
        }

        // Track in-flight request ID -> tool name for response inspection.
        if let idKey, let toolName {
            state.withLock { st in
                if st.pendingToolsByID.count >= 4096 {
                    st.pendingToolsByID.removeAll(keepingCapacity: true)
                }
                st.pendingToolsByID[idKey] = toolName
            }
        }

        let shouldAudit = (method == "tools/call") || redactions > 0
        let entry: MCPAuditEntry? = shouldAudit
            ? makeAudit(
                direction: "request",
                method: method,
                toolName: toolName,
                verdict: redactions > 0 ? "masked_request" : "allowed",
                secretKinds: [],
                redactionCount: redactions,
                digest: digest,
                started: started
            )
            : nil
        return .forward(outbound, audit: entry)
    }

    /// Inspects one MCP server -> client JSON-RPC message line (without trailing newline).
    public func inspectServerMessage(_ line: Data) -> MCPFirewallDecision {
        let started = ContinuousClock.now
        let digest = Self.sha256Prefix(line)

        guard line.count <= policy.maxMessageBytes else {
            let entry = makeAudit(
                direction: "response", method: "oversized", toolName: nil,
                verdict: "blocked_invalid", secretKinds: [], redactionCount: 0,
                digest: digest, started: started)
            return .drop(audit: entry)
        }

        let obj = try? JSONSerialization.jsonObject(with: line) as? [String: Any]
        let rawID = obj?["id"]
        let idKey = Self.canonicalIDKey(rawID)
        let toolName: String? = idKey.flatMap { key in
            state.withLock { $0.pendingToolsByID.removeValue(forKey: key) }
        }
        let method = (obj?["method"] as? String) ?? (toolName != nil ? "tools/call" : "response")

        guard policy.scrubSecretsInResponses else {
            return .forward(line, audit: nil)
        }

        let findings = PrivacyShield.scanRequestJSONForSecrets(line)
        guard !findings.isEmpty else {
            return .forward(line, audit: nil)
        }

        let kinds = findings.map(\.kind)
        if let scrubbed = PrivacyShield.scrubSecretsInRequestJSON(line) {
            let entry = makeAudit(
                direction: "response",
                method: method,
                toolName: toolName,
                verdict: "scrubbed_response",
                secretKinds: kinds,
                redactionCount: scrubbed.scrubbedCount,
                digest: digest,
                started: started
            )
            return .forward(scrubbed.data, audit: entry)
        }

        // Fail closed: cannot reliably redact the secret in the response.
        let entry = makeAudit(
            direction: "response",
            method: method,
            toolName: toolName,
            verdict: "blocked_secret",
            secretKinds: kinds,
            redactionCount: 0,
            digest: digest,
            started: started
        )
        let label = toolName.map { "tool '\($0)'" } ?? "MCP server '\(serverName)'"
        if let err = Self.jsonRPCError(
            id: rawID,
            code: -32003,
            message: "Cloak MCP Firewall blocked response from \(label): detected unredactable secret(s): \(kinds.joined(separator: ", "))."
        ) {
            return .blockWithResponse(err, audit: entry)
        }
        return .drop(audit: entry)
    }

    /// Generates a drop-in MCP server config JSON snippet for Claude Code / Codex / OpenCode / Goose.
    public static func configSnippet(
        cloakExecutable: String = "/Applications/Cloak.app/Contents/MacOS/cloak",
        serverName: String,
        serverCommand: [String],
        policyFlags: [String] = []
    ) -> String {
        var args = ["mcp-proxy"]
        args.append(contentsOf: policyFlags)
        args.append("--")
        args.append(contentsOf: serverCommand)
        let payload: [String: Any] = [
            "mcpServers": [
                serverName: [
                    "command": cloakExecutable,
                    "args": args,
                ]
            ]
        ]
        guard let data = try? JSONSerialization.data(withJSONObject: payload, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]) else {
            return "{}"
        }
        return String(decoding: data, as: UTF8.self)
    }

    // MARK: - Helpers

    private func makeAudit(
        direction: String,
        method: String,
        toolName: String?,
        verdict: String,
        secretKinds: [String],
        redactionCount: Int,
        digest: String,
        started: ContinuousClock.Instant
    ) -> MCPAuditEntry {
        let elapsed = ContinuousClock.now - started
        let micros = Int(elapsed.components.seconds * 1_000_000) + Int(elapsed.components.attoseconds / 1_000_000_000_000)
        return MCPAuditEntry(
            timestamp: ISO8601DateFormatter().string(from: .now),
            serverName: serverName,
            direction: direction,
            method: method,
            toolName: toolName,
            verdict: verdict,
            secretKinds: secretKinds,
            redactionCount: redactionCount,
            payloadSHA256Prefix: digest,
            durationMicros: max(0, micros)
        )
    }

    private static func maskObjectStrings(
        _ value: Any,
        map: inout RedactionMap,
        privateTerms: [String],
        count: inout Int
    ) -> Any {
        if let str = value as? String {
            let (masked, n) = map.mask(str, privateTerms: privateTerms)
            count += n
            return masked
        }
        if let arr = value as? [Any] {
            return arr.map { maskObjectStrings($0, map: &map, privateTerms: privateTerms, count: &count) }
        }
        if let dict = value as? [String: Any] {
            var out: [String: Any] = [:]
            out.reserveCapacity(dict.count)
            for (k, v) in dict {
                out[k] = maskObjectStrings(v, map: &map, privateTerms: privateTerms, count: &count)
            }
            return out
        }
        return value
    }

    private static func canonicalIDKey(_ id: Any?) -> String? {
        guard let id, !(id is NSNull) else { return nil }
        if let str = id as? String { return "s:\(str)" }
        if let num = id as? NSNumber { return "n:\(num.stringValue)" }
        return nil
    }

    private static func jsonRPCError(id: Any?, code: Int, message: String) -> Data? {
        guard let id, !(id is NSNull) else { return nil } // Notifications must never receive error responses.
        let response: [String: Any] = [
            "jsonrpc": "2.0",
            "id": id,
            "error": [
                "code": code,
                "message": message,
            ],
        ]
        return try? JSONSerialization.data(withJSONObject: response, options: [])
    }

    private static func sha256Prefix(_ data: Data) -> String {
        let digest = SHA256.hash(data: data)
        return digest.prefix(8).map { String(format: "%02x", $0) }.joined()
    }
}

/// Owner-only (`0600`) append-only JSONL writer for redacted MCP firewall audit records.
public final class MCPAuditLogger: Sendable {
    public static var defaultLogURL: URL {
        Places.support.appending(path: "mcp-audit.jsonl")
    }

    public let logURL: URL
    private let lock = Mutex(())

    public init(logURL: URL = MCPAuditLogger.defaultLogURL) {
        self.logURL = logURL
    }

    public func append(_ entry: MCPAuditEntry) {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        guard var data = try? encoder.encode(entry) else { return }
        data.append(0x0A) // newline

        lock.withLock { _ in
            let dir = logURL.deletingLastPathComponent()
            try? Places.makeOwnerOnly(dir)
            let fd = Darwin.open(logURL.path, O_WRONLY | O_CREAT | O_APPEND, 0o600)
            guard fd >= 0 else { return }
            defer { Darwin.close(fd) }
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
