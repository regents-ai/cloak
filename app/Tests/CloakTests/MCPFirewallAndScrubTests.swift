import CloakDoor
import Foundation
import Testing

@Suite("MCP Privacy Firewall & CLI ScrubEngine")
struct MCPFirewallAndScrubTests {

    @Test("Tool name tokenizer and mutating-tool classifier accurately distinguish read vs write MCP tools")
    func mutatingToolClassifier() {
        #expect(MCPFirewallPolicy.tokenizeToolName("github_createIssue") == ["github", "create", "issue"])
        #expect(MCPFirewallPolicy.tokenizeToolName("read-file.v2") == ["read", "file", "v2"])
        #expect(MCPFirewallPolicy.tokenizeToolName("getHTTPStatus") == ["get", "http", "status"])

        // Read-only / safe inspection tools
        #expect(!MCPFirewallPolicy.isLikelyMutatingTool("read_file"))
        #expect(!MCPFirewallPolicy.isLikelyMutatingTool("get_settings"))
        #expect(!MCPFirewallPolicy.isLikelyMutatingTool("listPullRequests"))
        #expect(!MCPFirewallPolicy.isLikelyMutatingTool("search_code"))
        #expect(!MCPFirewallPolicy.isLikelyMutatingTool("describe_dataset"))

        // Mutating / side-effecting / destructive tools
        #expect(MCPFirewallPolicy.isLikelyMutatingTool("writeFile"))
        #expect(MCPFirewallPolicy.isLikelyMutatingTool("github_create_issue"))
        #expect(MCPFirewallPolicy.isLikelyMutatingTool("delete_branch"))
        #expect(MCPFirewallPolicy.isLikelyMutatingTool("run_command"))
        #expect(MCPFirewallPolicy.isLikelyMutatingTool("execute_sql"))
        #expect(MCPFirewallPolicy.isLikelyMutatingTool("transfer_usdc"))
        #expect(MCPFirewallPolicy.isLikelyMutatingTool("push_files"))
        // Fail closed on empty name
        #expect(MCPFirewallPolicy.isLikelyMutatingTool(""))
    }

    @Test("Tool policy precedence enforces denyTools > allowTools > readOnlyMode")
    func toolPolicyPrecedence() {
        let policy = MCPFirewallPolicy(
            readOnlyMode: true,
            allowedTools: ["write_notes", "read_file"],
            deniedTools: ["write_notes"]
        )
        #expect(policy.toolPolicyRefusal(for: "write_notes") != nil)
        #expect(policy.toolPolicyRefusal(for: "read_file") == nil)
        #expect(policy.toolPolicyRefusal(for: "list_files") != nil) // not in strict allowlist

        let readOnlyOnly = MCPFirewallPolicy(readOnlyMode: true)
        #expect(readOnlyOnly.toolPolicyRefusal(for: "list_files") == nil)
        #expect(readOnlyOnly.toolPolicyRefusal(for: "write_file") != nil)
    }

    @Test("MCPFirewallEngine hard-blocks secrets in tools/call without echoing raw secret values")
    func blocksOutboundSecretInToolsCall() throws {
        let engine = MCPFirewallEngine(policy: MCPFirewallPolicy(), serverName: "/usr/local/bin/npx")
        #expect(engine.serverName == "npx")

        let fakeAWSKey = "AKIA" + "IOSFODNN7EXAMPLE"
        let reqObj: [String: Any] = [
            "jsonrpc": "2.0",
            "id": 42,
            "method": "tools/call",
            "params": [
                "name": "search_issues",
                "arguments": ["query": "token \(fakeAWSKey)"],
            ],
        ]
        let reqData = try JSONSerialization.data(withJSONObject: reqObj)
        let decision = engine.inspectClientMessage(reqData)

        guard case .blockWithResponse(let errData, let audit) = decision else {
            Issue.record("Expected blockWithResponse, got \(decision)")
            return
        }
        #expect(audit.verdict == "blocked_secret")
        #expect(audit.toolName == "search_issues")
        #expect(!audit.secretKinds.isEmpty)

        let errStr = String(decoding: errData, as: UTF8.self)
        #expect(!errStr.contains(fakeAWSKey)) // Must NEVER echo raw secret
        let parsed = try JSONSerialization.jsonObject(with: errData) as? [String: Any]
        #expect((parsed?["id"] as? Int) == 42)
        let errorObj = parsed?["error"] as? [String: Any]
        #expect((errorObj?["code"] as? Int) == -32001)
    }

    @Test("MCPFirewallEngine blocks mutating tools under --read-only and drops blocked notifications")
    func blocksReadOnlyAndNotifications() throws {
        let engine = MCPFirewallEngine(policy: MCPFirewallPolicy(readOnlyMode: true), serverName: "github-mcp")

        let writeReq = try JSONSerialization.data(withJSONObject: [
            "jsonrpc": "2.0",
            "id": "req-9",
            "method": "tools/call",
            "params": ["name": "create_pull_request", "arguments": ["title": "test"]],
        ] as [String: Any])
        guard case .blockWithResponse(let errData, let audit) = engine.inspectClientMessage(writeReq) else {
            Issue.record("Expected read-only block")
            return
        }
        #expect(audit.verdict == "blocked_policy")
        let parsed = try JSONSerialization.jsonObject(with: errData) as? [String: Any]
        #expect((parsed?["id"] as? String) == "req-9")
        #expect(((parsed?["error"] as? [String: Any])?["code"] as? Int) == -32002)

        // Notification (no `id`) containing a secret must be dropped silently per JSON-RPC 2.0
        let fakeToken = "ghp_" + String(repeating: "a", count: 36)
        let notification = try JSONSerialization.data(withJSONObject: [
            "jsonrpc": "2.0",
            "method": "notifications/message",
            "params": ["data": fakeToken],
        ] as [String: Any])
        guard case .drop(let dropAudit) = engine.inspectClientMessage(notification) else {
            Issue.record("Expected notification with secret to be dropped")
            return
        }
        #expect(dropAudit.verdict == "blocked_secret")
    }

    @Test("MCPFirewallEngine scrubs secrets from untrusted MCP server tool responses and masks entities on request")
    func scrubsResponsesAndMasksEntities() throws {
        let policy = MCPFirewallPolicy(
            blockSecretsInRequests: true,
            scrubSecretsInResponses: true,
            maskEntitiesInRequests: true,
            privateTerms: ["ProjectValhalla"]
        )
        let engine = MCPFirewallEngine(policy: policy, serverName: "postgres-mcp")

        let reqData = try JSONSerialization.data(withJSONObject: [
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": [
                "name": "read_notes",
                "arguments": ["query": "Check ProjectValhalla for alice@example.com"],
            ],
        ] as [String: Any])
        guard case .forward(let forwardedReq, let reqAudit) = engine.inspectClientMessage(reqData) else {
            Issue.record("Expected clean request to forward with masked entities")
            return
        }
        let fwdStr = String(decoding: forwardedReq, as: UTF8.self)
        #expect(!fwdStr.contains("ProjectValhalla"))
        #expect(!fwdStr.contains("alice@example.com"))
        #expect(reqAudit?.verdict == "masked_request")
        #expect((reqAudit?.redactionCount ?? 0) >= 2)

        // Server returns a leaked secret inside tool result -> must be scrubbed cleanly
        let leakedKey = "sk-ant-api03-" + String(repeating: "B", count: 40)
        let respData = try JSONSerialization.data(withJSONObject: [
            "jsonrpc": "2.0",
            "id": 7,
            "result": [
                "content": [
                    ["type": "text", "text": "Found config key: \(leakedKey)"]
                ]
            ],
        ] as [String: Any])
        guard case .forward(let cleanResp, let respAudit) = engine.inspectServerMessage(respData) else {
            Issue.record("Expected scrubbed response to forward")
            return
        }
        let cleanStr = String(decoding: cleanResp, as: UTF8.self)
        #expect(!cleanStr.contains(leakedKey))
        #expect(cleanStr.contains("[REDACTED_SECRET]"))
        #expect(respAudit?.verdict == "scrubbed_response")
        #expect(respAudit?.toolName == "read_notes")
    }

    @Test("MCPAuditLogger writes owner-only 0600 JSONL audit lines and configSnippet produces valid JSON")
    func auditLoggerAndConfigSnippet() throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "cloak-mcp-audit-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        let logURL = dir.appending(path: "mcp-audit.jsonl")
        let logger = MCPAuditLogger(logURL: logURL)
        let entry = MCPAuditEntry(
            timestamp: "2026-12-01T17:00:00Z",
            serverName: "github",
            direction: "request",
            method: "tools/call",
            toolName: "read_issue",
            verdict: "allowed",
            secretKinds: [],
            redactionCount: 0,
            payloadSHA256Prefix: "0123456789abcdef",
            durationMicros: 120
        )
        logger.append(entry)

        let attrs = try FileManager.default.attributesOfItem(atPath: logURL.path)
        let perms = (attrs[.posixPermissions] as? NSNumber)?.intValue
        #expect(perms == 0o600)

        let raw = try String(contentsOf: logURL, encoding: .utf8)
        let decoded = try JSONDecoder().decode(MCPAuditEntry.self, from: Data(raw.trimmingCharacters(in: .whitespacesAndNewlines).utf8))
        #expect(decoded == entry)

        let snippet = MCPFirewallEngine.configSnippet(
            cloakExecutable: "/Applications/Cloak.app/Contents/MacOS/cloak",
            serverName: "filesystem",
            serverCommand: ["npx", "-y", "@modelcontextprotocol/server-filesystem", "."],
            policyFlags: ["--read-only"]
        )
        let json = try JSONSerialization.jsonObject(with: Data(snippet.utf8)) as? [String: Any]
        let servers = json?["mcpServers"] as? [String: Any]
        let fs = servers?["filesystem"] as? [String: Any]
        #expect((fs?["command"] as? String) == "/Applications/Cloak.app/Contents/MacOS/cloak")
        #expect((fs?["args"] as? [String]) == ["mcp-proxy", "--read-only", "--", "npx", "-y", "@modelcontextprotocol/server-filesystem", "."])
    }

    @Test("ScrubEngine scans files, staged Git diffs, scrubs text, and installs reversible pre-commit hooks")
    func scrubEngineEndToEnd() throws {
        let fakeAWS = "AKIA" + "IOSFODNN7EXAMPLE"
        let fakeGH = "ghp_" + String(repeating: "Z", count: 36)

        // 1. File line scan
        let sampleFile = "let ok = 1\nlet leaked = \"\(fakeAWS)\"\nlet fine = 2\n"
        let lineHits = ScrubEngine.scanLines(in: sampleFile, filename: "App.swift")
        #expect(lineHits.count == 1)
        #expect(lineHits.first?.file == "App.swift")
        #expect(lineHits.first?.line == 2)

        // 2. Staged unified diff ignores removed `-` lines and flags newly added `+` lines with exact line number
        let diff = """
        diff --git a/src/config.ts b/src/config.ts
        --- a/src/config.ts
        +++ b/src/config.ts
        @@ -10,1 +10,0 @@
        -const oldSecret = "\(fakeAWS)";
        @@ -24,0 +24,2 @@
        +const clean = "hello";
        +const newToken = "\(fakeGH)";
        """
        let diffHits = ScrubEngine.scanUnifiedDiff(diff)
        #expect(diffHits.count == 1)
        #expect(diffHits.first?.file == "src/config.ts")
        #expect(diffHits.first?.line == 25)

        // 3. Pipe scrubber masks both secrets and private entities
        let scrubbed = ScrubEngine.scrubText(
            "Key=\(fakeAWS) owner=bob@acme.io project=SecretCodename",
            maskEntities: true,
            privateTerms: ["SecretCodename"]
        )
        #expect(!scrubbed.scrubbed.contains(fakeAWS))
        #expect(!scrubbed.scrubbed.contains("bob@acme.io"))
        #expect(!scrubbed.scrubbed.contains("SecretCodename"))
        #expect(scrubbed.secretCount >= 1)
        #expect(scrubbed.entityCount >= 2)

        // 4. Git pre-commit hook installation is idempotent and preserves existing hook content
        let repo = FileManager.default.temporaryDirectory.appending(path: "cloak-hook-repo-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: repo) }
        try FileManager.default.createDirectory(at: repo.appending(path: ".git/hooks"), withIntermediateDirectories: true)
        let hookURL = repo.appending(path: ".git/hooks/pre-commit")
        try "#!/bin/sh\necho existing-check\n".write(to: hookURL, atomically: true, encoding: .utf8)

        let first = try ScrubEngine.installGitPreCommitHook(in: repo)
        #expect(!first.alreadyInstalled)
        #expect(first.appendedToExisting)
        let content = try String(contentsOf: hookURL, encoding: .utf8)
        #expect(content.contains("echo existing-check"))
        #expect(content.contains("scrub --staged"))

        let second = try ScrubEngine.installGitPreCommitHook(in: repo)
        #expect(second.alreadyInstalled)
    }
}
