import SwiftUI

extension AgentsView {
    // MARK: - 6. Advanced (URLs, headers, compatibility, port)

    @ViewBuilder
    func advancedConnectionSection(line: DoorLine) -> some View {
        let claudeBullets = [
            "Serves /v1/messages (including ?beta=true) and /v1/messages/count_tokens, on this Mac only.",
            "Translates Anthropic system, text, base64 images, tool_use, and tool_result blocks while rewriting only your prompts on-device.",
            "Unknown Claude model aliases automatically map to the app's configured destination default model (or model override).",
            "Run: ANTHROPIC_BASE_URL=\(door.baseURL) ANTHROPIC_API_KEY=<key> CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 claude",
        ]
        Section {
            DisclosureGroup("Connection Details", isExpanded: $showAdvancedDetails) {
                LabeledContent {
                    Copyable(text: door.address)
                } label: {
                    HStack(spacing: 2) {
                        Text("OpenAI URL")
                        InfoButton(
                            "About OpenAI URL",
                            hint: "Cloak's OpenAI-compatible address, open only to apps on this Mac."
                        ) {
                            BulletNote(
                                "OpenAI-Compatible Endpoint",
                                bullets: [
                                    "Serves /v1/chat/completions and /v1/models, on this Mac only.",
                                    "Rewrites user messages only (system, assistant, and tool payloads pass unchanged); up to 4,096 messages / 8 MiB rewritten.",
                                    "Accepts stream: true, waits for the complete answer, and returns it as a single SSE chunk + [DONE].",
                                    "Accepts Authorization: Bearer <key> or x-api-key: <key>.",
                                ])
                        }
                    }
                }
                LabeledContent {
                    Copyable(text: door.baseURL)
                } label: {
                    HStack(spacing: 2) {
                        Text("Claude Code URL")
                        InfoButton(
                            "About Claude Code Compatibility",
                            hint: "Anthropic Messages API endpoint for Claude Code (ANTHROPIC_BASE_URL)."
                        ) {
                            BulletNote("Claude Code / Anthropic Messages API", bullets: claudeBullets)
                        }
                    }
                }
                LabeledContent("Gateway") {
                    HStack(spacing: 10) {
                        switch line {
                        case .open:
                            StatusPill("Open", .ready)
                            Text("Port \(String(door.port))")
                                .foregroundStyle(.secondary)
                            Button {
                                checkingConnection = true
                                connectionCheck = nil
                                Task {
                                    let result = await door.verifyConnection()
                                    connectionCheck = result
                                    checkingConnection = false
                                }
                            } label: {
                                if checkingConnection {
                                    HStack(spacing: 4) {
                                        ProgressView()
                                            .controlSize(.mini)
                                        Text("Testing…")
                                    }
                                } else {
                                    Text("Test Connection")
                                }
                            }
                            .disabled(checkingConnection)
                        case .stopped:
                            StatusPill("Closed", .off)
                        case .opening:
                            StatusPill("Opening", .working)
                        case .refused:
                            StatusPill("Can't open", .blocked)
                        }
                    }
                }
                if let check = connectionCheck {
                    HStack(spacing: 6) {
                        Image(systemName: check.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                            .foregroundStyle(check.ok ? .green : .orange)
                            .accessibilityLabel(check.ok ? "Working" : "Failed")
                        Text(check.summary)
                            .font(.callout)
                            .foregroundStyle(.secondary)
                    }
                }
                LabeledContent("Port") {
                    Button("Change Port…", action: showDoorSettings)
                }
                LabeledContent {
                    Copyable(
                        text: settings.firewallLevel.mcpDefaultReadOnly
                            ? "cloak mcp-proxy --read-only -- <mcp-server-command>"
                            : "cloak mcp-proxy -- <mcp-server-command>"
                    )
                } label: {
                    HStack(spacing: 2) {
                        Text("MCP Firewall")
                        InfoButton(
                            "About MCP Firewall",
                            hint: "Puts any MCP server on this Mac behind the Firewall and a read-only tool rule."
                        ) {
                            BulletNote(
                                "MCP Firewall (cloak mcp-proxy)",
                                bullets: [
                                    "Sits between Claude Code, Codex, Grok Build, Prime Agent, Goose, or Zed and any local MCP server.",
                                    "Hard-blocks secrets/keys in outbound tools/call arguments (-32001) and scrubs secrets out of untrusted tool responses.",
                                    "Supports --read-only, --allow-tools, --deny-tools, --mask-entities, and owner-only redacted audit logs (mcp-audit.jsonl).",
                                    "Run `cloak mcp-proxy --print-config --read-only -- npx -y <server>` for a drop-in JSON snippet.",
                                ])
                        }
                    }
                }
                LabeledContent {
                    Copyable(text: "cloak scrub --install-hook")
                } label: {
                    HStack(spacing: 2) {
                        Text("Git Check")
                        InfoButton(
                            "About Git Check",
                            hint: "Runs the Firewall in Terminal, or before each Git commit."
                        ) {
                            BulletNote(
                                "Git Check (cloak scrub)",
                                bullets: [
                                    "Run `cloak scrub --install-hook` inside any Git repo to block accidental secret commits before they leave your Mac.",
                                    "Run `cloak scrub --check <files...>` or `cloak scrub --staged` (exits 2 on secret hit without echoing raw secrets).",
                                    "Pipe text through `cloak scrub --mask-entities` to scrub secrets and private words offline.",
                                ])
                        }
                    }
                }
            }
        } header: {
            Text("Advanced")
        }
    }
}
