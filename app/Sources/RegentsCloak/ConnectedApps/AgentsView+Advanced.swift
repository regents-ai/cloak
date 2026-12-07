import SwiftUI

extension AgentsView {
    @ViewBuilder
    func advancedConnectionSection(line: DoorLine) -> some View {
        Section("Advanced") {
            DisclosureGroup("Connection Details", isExpanded: $showAdvancedDetails) {
                copyableInfoRow("OpenAI URL", value: door.address, about: "About OpenAI URL",
                                hint: "Cloak's OpenAI-compatible address, open only to apps on this Mac.",
                                noteTitle: "OpenAI-Compatible Endpoint", bullets: [
                                    "Serves /v1/chat/completions and /v1/models, on this Mac only.",
                                    "Rewrites user messages only (system, assistant, and tool payloads pass unchanged); up to 4,096 messages / 8 MiB rewritten.",
                                    "Accepts stream: true, waits for the complete answer, and returns it as a single SSE chunk + [DONE].",
                                    "Accepts Authorization: Bearer <key> or x-api-key: <key>.",
                                ])
                copyableInfoRow("Claude Code URL", value: door.baseURL, about: "About Claude Code Compatibility",
                                hint: "Anthropic Messages API endpoint for Claude Code (ANTHROPIC_BASE_URL).",
                                noteTitle: "Claude Code / Anthropic Messages API", bullets: [
                                    "Serves /v1/messages (including ?beta=true) and /v1/messages/count_tokens, on this Mac only.",
                                    "Translates Anthropic system, text, base64 images, tool_use, and tool_result blocks while rewriting only your prompts on-device.",
                                    "Unknown Claude model aliases automatically map to the app's configured destination default model (or model override).",
                                    "Run: ANTHROPIC_BASE_URL=\(door.baseURL) ANTHROPIC_API_KEY=<key> CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 claude",
                                ])
                copyableInfoRow("Context API URL", value: door.contextBaseURL, about: "About Local Context API",
                                hint: "Loopback REST endpoint letting permissioned agents query your Library, AI Profile, Memory, and Projects.",
                                noteTitle: "Local Context API", bullets: [
                                    "Serves /v1/context/capabilities, /v1/context/profile, /v1/context/memory, /v1/context/projects, and /v1/context/search on 127.0.0.1 only.",
                                    "Enforced at the execution boundary by Cloak's Personal Permission Center.",
                                    "Uses your Connected App Bearer key and optional X-Cloak-Purpose header.",
                                ])
                copyableInfoRow("Context MCP URL", value: door.contextMCPURL, about: "About Context MCP Endpoint",
                                hint: "Streamable HTTP MCP JSON-RPC 2.0 endpoint for Claude Code, Antigravity, ChatGPT, Pi, Hermes, and MCP clients.",
                                noteTitle: "Context MCP Server", bullets: [
                                    "Exposes cloak_get_profile, cloak_search_library, cloak_get_memory, and cloak_get_projects.",
                                    "Every tool call checks active grants or asks for approval before reading personal data.",
                                    "Manage grants, prompts, and access logs in Local AI & Data → Permissions.",
                                ])
                LabeledContent("Gateway") {
                    HStack(spacing: 10) {
                        switch line {
                        case .open:
                            StatusPill("Open", .ready)
                            Text("Port \(String(door.port))").foregroundStyle(.secondary)
                            Button {
                                checkingConnection = true; connectionCheck = nil
                                Task { connectionCheck = await door.verifyConnection(); checkingConnection = false }
                            } label: {
                                if checkingConnection { HStack(spacing: 4) { ProgressView().controlSize(.mini); Text("Testing…") } }
                                else { Text("Test Connection") }
                            }.disabled(checkingConnection)
                        case .stopped: StatusPill("Closed", .off)
                        case .opening: StatusPill("Opening", .working)
                        case .refused: StatusPill("Can't open", .blocked)
                        }
                    }
                }
                if let check = connectionCheck {
                    HStack(spacing: 6) {
                        Image(systemName: check.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                            .foregroundStyle(check.ok ? .green : .orange).accessibilityLabel(check.ok ? "Working" : "Failed")
                        Text(check.summary).font(.callout).foregroundStyle(.secondary)
                    }
                }
                LabeledContent("Port") { Button("Change Port…", action: showDoorSettings) }
                copyableInfoRow("MCP Firewall",
                                value: settings.firewallLevel.mcpDefaultReadOnly
                                    ? "cloak mcp-proxy --read-only -- <mcp-server-command>"
                                    : "cloak mcp-proxy -- <mcp-server-command>",
                                about: "About MCP Firewall",
                                hint: "Puts any MCP server on this Mac behind the Firewall and a read-only tool rule.",
                                noteTitle: "MCP Firewall (cloak mcp-proxy)", bullets: [
                                    "Sits between Claude Code, Antigravity, ChatGPT, Pi, Grok Build, Prime Agent, Goose, or Zed and any local MCP server.",
                                    "Hard-blocks secrets/keys in outbound tools/call arguments (-32001) and scrubs secrets out of untrusted tool responses.",
                                    "Supports --read-only, --allow-tools, --deny-tools, --mask-entities, and owner-only redacted audit logs (mcp-audit.jsonl).",
                                    "Run `cloak mcp-proxy --print-config --read-only -- npx -y <server>` for a drop-in JSON snippet.",
                                ])
                copyableInfoRow("Git Check", value: "cloak scrub --install-hook", about: "About Git Check",
                                hint: "Runs the Firewall in Terminal, or before each Git commit.",
                                noteTitle: "Git Check (cloak scrub)", bullets: [
                                    "Run `cloak scrub --install-hook` inside any Git repo to block accidental secret commits before they leave your Mac.",
                                    "Run `cloak scrub --check <files...>` or `cloak scrub --staged` (exits 2 on secret hit without echoing raw secrets).",
                                    "Pipe text through `cloak scrub --mask-entities` to scrub secrets and private words offline.",
                                ])
            }
        }
    }

    private func copyableInfoRow(_ title: String, value: String, about: String, hint: String, noteTitle: String, bullets: [String]) -> some View {
        LabeledContent {
            Copyable(text: value)
        } label: {
            HStack(spacing: 2) {
                Text(title)
                InfoButton(about, hint: hint) { BulletNote(noteTitle, bullets: bullets) }
            }
        }
    }
}
