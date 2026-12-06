import CloakChat
import CloakDoor
import SwiftUI

// MARK: - Connect App sheet (holds endpoint URLs & shell snippets)

private enum ClientPreset: String, CaseIterable, Identifiable {
    case claudeCode = "Claude Code"
    case openCode = "OpenCode"
    case goose = "Goose"
    case openAI = "OpenAI / Other"

    var id: Self { self }

    static func inferred(from appName: String) -> ClientPreset {
        let lower = appName.lowercased()
        if lower.contains("opencode") || lower.contains("open code") { return .openCode }
        if lower.contains("goose") { return .goose }
        if lower.contains("claude") { return .claudeCode }
        return .openAI
    }

    @MainActor
    func snippet(door: Door, pass: String) -> (title: String, text: String, note: String) {
        switch self {
        case .claudeCode:
            return (
                "Claude Code",
                "ANTHROPIC_BASE_URL=\(door.baseURL) ANTHROPIC_API_KEY=\(pass) CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 claude",
                "Runs Claude Code through Cloak with its telemetry off."
            )
        case .openCode:
            return (
                "OpenCode Setup",
                #"""
                {
                  "provider": {
                    "cloak": {
                      "npm": "@ai-sdk/openai-compatible",
                      "name": "Cloak",
                      "options": {
                        "baseURL": "\#(door.address)",
                        "apiKey": "\#(pass)"
                      }
                    }
                  }
                }
                """#,
                "Add to opencode.json (or ~/.config/opencode/opencode.json), then select the Cloak provider in OpenCode."
            )
        case .goose:
            return (
                "Goose Command",
                "GOOSE_PROVIDER=openai OPENAI_HOST=\(door.baseURL) OPENAI_BASE_PATH=v1/chat/completions OPENAI_API_KEY=\(pass) goose session",
                "Starts Goose with Cloak's OpenAI address on this Mac, or set these with `goose configure`."
            )
        case .openAI:
            return (
                "OpenAI Setup",
                "OPENAI_BASE_URL=\(door.address) OPENAI_API_KEY=\(pass)",
                "Works with Grok Build, Codex, Hermes, Cline, Continue, Aider, Zed ACP agents, and OpenAI SDKs."
            )
        }
    }
}

struct AddApp: View {
    private enum Step {
        case naming(stop: String?)
        case keeping
        case kept(name: String, pass: String)
    }

    let door: Door
    @Environment(\.dismiss) private var dismiss
    @State private var step: Step = .naming(stop: nil)
    @State private var creation: Task<Void, Never>?
    @State private var name = ""
    @State private var preset: ClientPreset = .claudeCode
    @State private var showContextMCP = false

    private static let quickNames = ["Claude Code", "Codex", "Grok Build", "OpenCode", "Goose"]

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            switch step {
            case .kept(let name, let pass):
                let guide = preset.snippet(door: door, pass: pass)
                Text(name)
                    .font(.headline)
                VStack(alignment: .leading, spacing: 4) {
                    Text("API Key")
                        .font(.subheadline.weight(.semibold))
                    Copyable(text: pass)
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text("OpenAI URL")
                        .font(.subheadline.weight(.semibold))
                    Copyable(text: door.address)
                }
                VStack(alignment: .leading, spacing: 8) {
                    Picker("Setup", selection: $preset) {
                        ForEach(ClientPreset.allCases) { item in
                            Text(item.rawValue).tag(item)
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    Text(guide.title)
                        .font(.subheadline.weight(.semibold))
                    Copyable(text: guide.text)
                    Text(guide.note)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                DisclosureGroup("Context API (MCP) setup", isExpanded: $showContextMCP) {
                    VStack(alignment: .leading, spacing: 6) {
                        Copyable(text: contextMCPSnippet(pass: pass))
                        Text("Gives \(name) scoped access to your Library, Portable AI Profile, Memory, and Projects once approved in Permissions.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    .padding(.top, 4)
                }
                Text("Copy the API key now. Cloak shows it only once. Rules… beside \(name) sets its route and spending limit.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                HStack {
                    Spacer()
                    Button("Done") { dismiss() }
                        .keyboardShortcut(.defaultAction)
                }
            case .naming(let stop):
                Text("Connect App")
                    .font(.headline)
                field
                HStack(spacing: 6) {
                    ForEach(Self.quickNames, id: \.self) { label in
                        Button(label) {
                            name = label
                            preset = ClientPreset.inferred(from: label)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                }
                if let stop {
                    Text(stop)
                        .foregroundStyle(.secondary)
                }
                HStack {
                    Spacer()
                    Button("Cancel") { dismiss() }
                        .keyboardShortcut(.cancelAction)
                    Button("Create Key", action: add)
                        .keyboardShortcut(.defaultAction)
                        .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            case .keeping:
                Text("Connect App")
                    .font(.headline)
                field
                    .disabled(true)
                HStack {
                    ProgressView("Creating API key…")
                        .controlSize(.small)
                    Spacer()
                    Button("Cancel") {
                        creation?.cancel()
                        dismiss()
                    }
                    .keyboardShortcut(.cancelAction)
                }
                Text("If macOS asks for Keychain access, choose Allow to continue.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(20)
        .frame(width: 520)
        .fixedSize(horizontal: false, vertical: true)
        .onDisappear { creation?.cancel() }
    }

    private var field: some View {
        TextField("Name", text: $name)
            .textFieldStyle(.roundedBorder)
            .accessibilityLabel("App name")
            .onSubmit(add)
    }

    private func contextMCPSnippet(pass: String) -> String {
        """
        {
          "mcpServers": {
            "cloak-context": {
              "type": "http",
              "url": "\(door.contextMCPURL)",
              "headers": {
                "Authorization": "Bearer \(pass)"
              }
            }
          }
        }
        """
    }

    private func add() {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard case .naming = step, !trimmed.isEmpty else { return }
        preset = ClientPreset.inferred(from: trimmed)
        step = .keeping
        creation = Task {
            let pass = await door.add(trimmed)
            guard !Task.isCancelled else { return }
            if let pass {
                step = .kept(name: trimmed, pass: pass)
            } else {
                step = .naming(stop: door.problem ?? "Cloak couldn’t create the API key.")
            }
        }
    }
}

/// Text to paste elsewhere, in full, with Copy.
struct Copyable: View {
    let text: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 4) {
            Text(text)
                .font(.body.monospaced())
                .textSelection(.enabled)
            CopyButton(text: text)
        }
    }
}
