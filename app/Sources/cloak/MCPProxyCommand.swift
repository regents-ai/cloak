import ArgumentParser
import CloakDoor
import Darwin
import Foundation

/// `cloak mcp-proxy`: Localhost stdio MCP Privacy Firewall sitting between any coding agent
/// (`Claude Code`, `Codex`, `Grok Build`, `Prime Agent`, `Goose`, `OpenCode`, `Zed`, `Cline`)
/// and any stdio MCP server (`npx`, `uvx`, or custom binary).
///
/// Protocol discipline: `stdout` carries ONLY newline-delimited JSON-RPC 2.0 MCP traffic.
/// Diagnostics and warnings go strictly to `stderr`; raw secrets are never printed.
struct MCPProxyCommand: ParsableCommand {
    static let configuration = CommandConfiguration(
        commandName: "mcp-proxy",
        abstract: "Wrap a stdio MCP server behind Cloak's local Privacy Shield, secret tripwire, and read-only tool policy."
    )

    @Flag(name: .long, help: "Block mutating/destructive MCP tool calls (write, delete, exec, push, transfer, etc.) unless allowlisted.")
    var readOnly = false

    @Flag(name: .long, inversion: .prefixedNo, help: "Block outbound MCP requests containing detected secrets (default: enabled).")
    var blockSecrets = true

    @Flag(name: .long, inversion: .prefixedNo, help: "Scrub detected secrets from MCP server responses before returning them to the agent (default: enabled).")
    var scrubResponses = true

    @Flag(name: .long, help: "Mask private entities (emails, ETH addresses, ENS names, home paths, private terms) in outbound tools/call arguments.")
    var maskEntities = false

    @Option(name: .long, parsing: .upToNextOption, help: "Comma-separated or repeated strict tool allowlist.")
    var allowTools: [String] = []

    @Option(name: .long, parsing: .upToNextOption, help: "Comma-separated or repeated tool denylist (always wins).")
    var denyTools: [String] = []

    @Option(name: .long, parsing: .upToNextOption, help: "Private terms to mask when --mask-entities is set.")
    var privateTerm: [String] = []

    @Option(name: .long, help: "Custom path for redacted owner-only JSONL audit log (default: Cloak Application Support mcp-audit.jsonl).")
    var auditLog: String?

    @Flag(name: .long, help: "Disable writing redacted MCP audit logs.")
    var noAuditLog = false

    @Flag(name: .long, help: "Print a drop-in MCP JSON config snippet for the wrapped command instead of running it.")
    var printConfig = false

    @Option(name: .long, help: "Server name key used with --print-config (defaults to the wrapped command basename).")
    var serverName: String?

    @Argument(parsing: .captureForPassthrough, help: "Wrapped stdio MCP server command and arguments (pass after `--`).")
    var command: [String] = []

    func run() throws {
        var wrapped = command
        if wrapped.first == "--" {
            wrapped.removeFirst()
        }
        guard let executable = wrapped.first, !executable.isEmpty else {
            fputs("cloak mcp-proxy: pass the wrapped MCP server command after `--`, e.g.:\n  cloak mcp-proxy --read-only -- npx -y @modelcontextprotocol/server-filesystem .\n", stderr)
            throw ExitCode.failure
        }

        let resolvedServerName = serverName ?? URL(fileURLWithPath: executable).lastPathComponent

        if printConfig {
            var flags: [String] = []
            if readOnly { flags.append("--read-only") }
            if !blockSecrets { flags.append("--no-block-secrets") }
            if !scrubResponses { flags.append("--no-scrub-responses") }
            if maskEntities { flags.append("--mask-entities") }
            for t in parseList(allowTools) { flags.append(contentsOf: ["--allow-tools", t]) }
            for t in parseList(denyTools) { flags.append(contentsOf: ["--deny-tools", t]) }
            for term in privateTerm { flags.append(contentsOf: ["--private-term", term]) }
            if let auditLog { flags.append(contentsOf: ["--audit-log", auditLog]) }
            if noAuditLog { flags.append("--no-audit-log") }

            let exePath = URL(fileURLWithPath: CommandLine.arguments[0]).resolvingSymlinksInPath().path
            print(MCPFirewallEngine.configSnippet(
                cloakExecutable: exePath,
                serverName: resolvedServerName,
                serverCommand: wrapped,
                policyFlags: flags
            ))
            return
        }

        let policy = MCPFirewallPolicy(
            blockSecretsInRequests: blockSecrets,
            scrubSecretsInResponses: scrubResponses,
            maskEntitiesInRequests: maskEntities,
            readOnlyMode: readOnly,
            allowedTools: Set(parseList(allowTools)),
            deniedTools: Set(parseList(denyTools)),
            privateTerms: privateTerm.flatMap { PrivacyShieldPolicy.parsePrivateTerms($0) }
        )
        let engine = MCPFirewallEngine(policy: policy, serverName: resolvedServerName)
        let logger: MCPAuditLogger? = noAuditLog
            ? nil
            : MCPAuditLogger(logURL: auditLog.map { URL(fileURLWithPath: $0) } ?? MCPAuditLogger.defaultLogURL)

        let child = Process()
        let childIn = Pipe()
        let childOut = Pipe()
        child.standardInput = childIn
        child.standardOutput = childOut
        child.standardError = FileHandle.standardError

        if executable.contains("/") {
            child.executableURL = URL(fileURLWithPath: executable)
            child.arguments = Array(wrapped.dropFirst())
        } else {
            child.executableURL = URL(fileURLWithPath: "/usr/bin/env")
            child.arguments = wrapped
        }

        do {
            try child.run()
        } catch {
            fputs("cloak mcp-proxy: failed to launch '\(executable)': \(error.localizedDescription)\n", stderr)
            throw ExitCode.failure
        }

        let stdoutLock = NSLock()
        let writeToClientStdout: @Sendable (Data) -> Void = { line in
            stdoutLock.lock()
            defer { stdoutLock.unlock() }
            var packet = line
            packet.append(0x0A)
            try? FileHandle.standardOutput.write(contentsOf: packet)
        }
        let writeToChildStdin: @Sendable (Data) -> Void = { line in
            var packet = line
            packet.append(0x0A)
            try? childIn.fileHandleForWriting.write(contentsOf: packet)
        }

        let group = DispatchGroup()

        // Pump 1: Agent stdin -> MCPFirewallEngine -> Child MCP server stdin (or synthetic JSON-RPC error -> stdout).
        group.enter()
        DispatchQueue.global(qos: .userInitiated).async {
            defer {
                try? childIn.fileHandleForWriting.close()
                group.leave()
            }
            Self.pumpLines(from: FileHandle.standardInput, maxBytes: policy.maxMessageBytes) { line in
                switch engine.inspectClientMessage(line) {
                case .forward(let payload, let audit):
                    if let audit { logger?.append(audit) }
                    writeToChildStdin(payload)
                case .blockWithResponse(let errResp, let audit):
                    logger?.append(audit)
                    fputs("cloak mcp-proxy: blocked \(audit.verdict) on \(audit.toolName ?? audit.method)\n", stderr)
                    writeToClientStdout(errResp)
                case .drop(let audit):
                    logger?.append(audit)
                    fputs("cloak mcp-proxy: dropped \(audit.verdict) on \(audit.toolName ?? audit.method)\n", stderr)
                }
            }
        }

        // Pump 2: Child MCP server stdout -> MCPFirewallEngine -> Agent stdout.
        group.enter()
        DispatchQueue.global(qos: .userInitiated).async {
            defer { group.leave() }
            Self.pumpLines(from: childOut.fileHandleForReading, maxBytes: policy.maxMessageBytes) { line in
                switch engine.inspectServerMessage(line) {
                case .forward(let payload, let audit):
                    if let audit {
                        logger?.append(audit)
                        fputs("cloak mcp-proxy: \(audit.verdict) (\(audit.redactionCount) redactions)\n", stderr)
                    }
                    writeToClientStdout(payload)
                case .blockWithResponse(let errResp, let audit):
                    logger?.append(audit)
                    fputs("cloak mcp-proxy: blocked response \(audit.verdict)\n", stderr)
                    writeToClientStdout(errResp)
                case .drop(let audit):
                    logger?.append(audit)
                }
            }
        }

        child.waitUntilExit()
        group.wait()
        if child.terminationStatus != 0 {
            throw ExitCode(child.terminationStatus)
        }
    }

    private func parseList(_ values: [String]) -> [String] {
        values
            .flatMap { $0.split(separator: ",").map(String.init) }
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
    }

    /// Reads newline-delimited JSON lines from `handle` without buffering unbounded memory.
    private static func pumpLines(from handle: FileHandle, maxBytes: Int, onLine: (Data) -> Void) {
        var buffer = Data()
        while true {
            let chunk: Data
            do {
                guard let read = try handle.read(upToCount: 64 * 1024), !read.isEmpty else {
                    break
                }
                chunk = read
            } catch {
                break
            }
            buffer.append(chunk)
            while let nlIndex = buffer.firstIndex(of: 0x0A) {
                var line = buffer[..<nlIndex]
                if line.last == 0x0D {
                    line = line.dropLast()
                }
                let lineData = Data(line)
                buffer.removeSubrange(...nlIndex)
                if !lineData.isEmpty {
                    onLine(lineData)
                }
            }
            if buffer.count > maxBytes + 1024 {
                // Fail closed on runaway line without newline.
                buffer.removeAll(keepingCapacity: false)
            }
        }
        if !buffer.isEmpty {
            let trimmed = buffer.last == 0x0D ? Data(buffer.dropLast()) : buffer
            if !trimmed.isEmpty {
                onLine(trimmed)
            }
        }
    }
}
