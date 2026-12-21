import CloakChat
import CloakSupervisor
import SwiftUI

/// 1-click Codex / Astra, Claude Code, and Pi subagent worker delegation dialog.
/// Persists `[agents]` in `~/.codex/config.toml`, `env.CLAUDE_CODE_SUBAGENT_MODEL`
/// in `~/.claude/settings.json`, and a worker entry in `~/.pi/agent/models.json`
/// with automatic owner-only backups in `~/.cloak/agent-backups/`.
struct SubagentDelegationSheet: View {
    @Bindable var settings: AppSettings
    let supervisor: Supervisor
    let onClose: () -> Void

    private static let effortOptions: [(id: String, label: String)] = [
        ("", "Inherit"),
        ("minimal", "Minimal"),
        ("low", "Low"),
        ("medium", "Medium"),
        ("high", "High"),
        ("xhigh", "Extra High"),
    ]

    @State private var status: AgentAutoWirer.SubagentDelegationStatus?
    @State private var enabled = true
    @State private var workerModel = "cloak-local"
    @State private var reasoningEffort = "medium"
    @State private var limitConcurrency = true
    @State private var maxThreads = 4
    @State private var interruptMessage = true
    @State private var applyCodex = true
    @State private var applyClaudeCode = false
    @State private var applyPi = false
    @State private var showPreview = false
    @State private var busy = false
    @State private var feedback: String?
    @State private var errorMessage: String?
    @State private var opGen: UInt64 = 0

    private var installedLocalModelIDs: [String] {
        var ids: [String] = []
        if let ext = settings.externalLocalSelection?.modelID.trimmingCharacters(in: .whitespacesAndNewlines),
           !ext.isEmpty
        {
            ids.append(ext)
        }
        let manifest = Launch.manifest
        let installed = manifest.answerModels
            .filter { $0.name != manifest.model && supervisor.isModelInstalled($0) }
            .map(\.name)
        for id in installed where !ids.contains(id) {
            ids.append(id)
        }
        return Array(ids.prefix(3))
    }

    private var hasAnyRestoreTarget: Bool {
        guard let status else { return false }
        return status.codexConfigured
            || status.codexBackupExists
            || status.claudeConfigured
            || status.claudeBackupExists
            || status.piConfigured
            || status.piBackupExists
    }

    private var anyTargetSelected: Bool {
        applyCodex || applyClaudeCode || (applyPi && (status?.piCloakWired ?? false))
    }

    private var cleanedModel: String? {
        let trimmed = workerModel.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private var previewSnippet: String {
        var sections: [String] = []
        if applyCodex {
            var lines = ["[agents]", "enabled = \(enabled ? "true" : "false")"]
            if limitConcurrency {
                lines.append("max_concurrent_threads_per_session = \(maxThreads)")
            }
            if let model = cleanedModel {
                lines.append("default_subagent_model = \"\(model)\"")
            }
            if !reasoningEffort.isEmpty {
                lines.append("default_subagent_reasoning_effort = \"\(reasoningEffort)\"")
            }
            lines.append("interrupt_message = \(interruptMessage ? "true" : "false")")
            sections.append("# ~/.codex/config.toml\n" + lines.joined(separator: "\n"))
        }
        if applyClaudeCode {
            let val = enabled ? (cleanedModel ?? "(cleared)") : "(cleared)"
            sections.append("# ~/.claude/settings.json\nenv.CLAUDE_CODE_SUBAGENT_MODEL = \"\(val)\"")
        }
        if applyPi && (status?.piCloakWired ?? false) {
            let val = enabled ? (cleanedModel ?? "(cleared)") : "(cleared)"
            sections.append("# ~/.pi/agent/models.json\nproviders.cloak.models += { \"id\": \"\(val)\" }")
        }
        return sections.isEmpty ? "Select at least one target below." : sections.joined(separator: "\n\n")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: 10) {
                VStack(alignment: .leading, spacing: 3) {
                    Text("Subagent Delegation")
                        .font(.title3.weight(.semibold))
                    Text("Configure Codex / Astra, Claude Code, and Pi to delegate routine subtasks to Cloak in 1 click.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
                Button("Done", action: onClose)
                    .keyboardShortcut(.cancelAction)
            }
            .padding(.horizontal, 18)
            .padding(.top, 16)
            .padding(.bottom, 12)

            Divider()

            Form {
                Section("Worker Policy") {
                    Toggle("Enable subagent delegation", isOn: $enabled)
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 8) {
                            Text("Worker model")
                                .font(.callout)
                            Spacer(minLength: 8)
                            TextField("e.g. cloak-local", text: $workerModel)
                                .textFieldStyle(.roundedBorder)
                                .font(.callout.monospaced())
                                .frame(maxWidth: 220)
                        }
                        HStack(spacing: 6) {
                            modelPresetChip(id: "cloak-local", title: "Local AI ($0)")
                            modelPresetChip(id: "cloak", title: "Cloud Waterfall")
                            ForEach(installedLocalModelIDs, id: \.self) { id in
                                modelPresetChip(id: id, title: id)
                            }
                        }
                    }
                    Picker("Reasoning effort", selection: $reasoningEffort) {
                        ForEach(Self.effortOptions, id: \.id) { opt in
                            Text(opt.label).tag(opt.id)
                        }
                    }
                    HStack(spacing: 10) {
                        Toggle("Cap concurrent subagents", isOn: $limitConcurrency)
                        Spacer(minLength: 8)
                        if limitConcurrency {
                            Stepper(value: $maxThreads, in: 1...16) {
                                Text("\(maxThreads) \(maxThreads == 1 ? "thread" : "threads")")
                                    .font(.callout.monospacedDigit())
                            }
                        } else {
                            Text("Agent default")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    Toggle("Allow interrupt messages (Codex)", isOn: $interruptMessage)
                }

                Section {
                    targetRow(
                        title: "Codex / Astra",
                        subtitle: "~/.codex/config.toml · [agents]",
                        badge: status?.codexConfigured == true ? "Configured" : nil,
                        isOn: $applyCodex,
                        disabled: false
                    )
                    targetRow(
                        title: "Claude Code CLI",
                        subtitle: "~/.claude/settings.json · CLAUDE_CODE_SUBAGENT_MODEL",
                        badge: status?.claudeConfigured == true ? (status?.claudeSubagentModel ?? "Configured") : nil,
                        isOn: $applyClaudeCode,
                        disabled: false
                    )
                    targetRow(
                        title: "Pi",
                        subtitle: status?.piCloakWired == true
                            ? "~/.pi/agent/models.json · providers.cloak.models"
                            : "Connect Pi to Cloak in Apps first",
                        badge: status?.piConfigured == true ? (status?.piWorkerModel ?? "Configured") : nil,
                        isOn: $applyPi,
                        disabled: !(status?.piCloakWired ?? false)
                    )
                } header: {
                    Text("Target Agent Configs")
                } footer: {
                    Text("Cloak saves owner-only backups in ~/.cloak/agent-backups/ before editing. "
                        + "Your existing provider, MCP, and custom settings are preserved.")
                }

                Section {
                    DisclosureGroup("Preview config changes", isExpanded: $showPreview) {
                        Text(previewSnippet)
                            .font(.caption.monospaced())
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(8)
                            .background(
                                Color.primary.opacity(0.035),
                                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                            )
                            .padding(.top, 4)
                    }
                }

                if let feedback {
                    Section {
                        Label(feedback, systemImage: "checkmark.circle.fill")
                            .font(.callout)
                            .foregroundStyle(.green)
                    }
                }
                if let errorMessage {
                    Section {
                        Label(errorMessage, systemImage: "exclamationmark.triangle.fill")
                            .font(.callout)
                            .foregroundStyle(.orange)
                    }
                }
            }
            .formStyle(.grouped)

            Divider()

            HStack(spacing: 10) {
                Button("Restore Backups") {
                    restore()
                }
                .disabled(busy || !hasAnyRestoreTarget)
                Spacer()
                if busy {
                    ProgressView().controlSize(.small)
                }
                Button("Cancel", action: onClose)
                Button("Save to Agent Configs") {
                    save()
                }
                .buttonStyle(.cloakProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(busy || !anyTargetSelected)
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 12)
        }
        .frame(minWidth: 520, idealWidth: 560, minHeight: 490, idealHeight: 540)
        .task { await loadStatus() }
    }

    @ViewBuilder
    private func modelPresetChip(id: String, title: String) -> some View {
        let selected = cleanedModel == id
        Button {
            workerModel = id
        } label: {
            Text(title)
                .font(.caption2.weight(selected ? .semibold : .medium))
                .lineLimit(1)
                .padding(.horizontal, 8)
                .padding(.vertical, 3)
                .background(
                    selected ? Color.accentColor.opacity(0.18) : Color.primary.opacity(0.06),
                    in: Capsule()
                )
                .foregroundStyle(selected ? Color.accentColor : Color.primary)
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder
    private func targetRow(
        title: String,
        subtitle: String,
        badge: String?,
        isOn: Binding<Bool>,
        disabled: Bool
    ) -> some View {
        HStack(spacing: 8) {
            Toggle(isOn: isOn) {
                VStack(alignment: .leading, spacing: 1) {
                    Text(title).font(.callout.weight(.medium))
                    Text(subtitle)
                        .font(.caption2.monospaced())
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }
            .toggleStyle(.checkbox)
            .disabled(disabled)
            Spacer(minLength: 8)
            if let badge {
                Text(badge)
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(Color.green)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(Color.green.opacity(0.12), in: Capsule())
            }
        }
    }

    private func applyStatus(_ st: AgentAutoWirer.SubagentDelegationStatus, includeTargets: Bool) {
        status = st
        enabled = st.config.enabled
        workerModel = st.config.defaultSubagentModel ?? "cloak-local"
        reasoningEffort = st.config.defaultSubagentReasoningEffort ?? ""
        if let threads = st.config.maxConcurrentThreadsPerSession {
            limitConcurrency = true
            maxThreads = Int(min(max(threads, 1), 16))
        } else {
            limitConcurrency = false
        }
        interruptMessage = st.config.interruptMessage
        if includeTargets {
            applyCodex = st.config.applyCodex
            applyClaudeCode = st.config.applyClaudeCode
            applyPi = st.piCloakWired && st.config.applyPi
        }
    }

    private func loadStatus() async {
        opGen &+= 1
        let gen = opGen
        let loaded: Result<AgentAutoWirer.SubagentDelegationStatus, Error> = await Task.detached(
            priority: .userInitiated
        ) {
            Result { try AgentAutoWirer.readSubagentDelegation() }
        }.value
        guard gen == opGen else { return }
        switch loaded {
        case .success(let st):
            applyStatus(st, includeTargets: true)
        case .failure(let err):
            errorMessage = err.localizedDescription
        }
    }

    private func save() {
        guard !busy else { return }
        busy = true
        feedback = nil
        errorMessage = nil
        opGen &+= 1
        let gen = opGen
        let config = AgentAutoWirer.SubagentDelegationConfig(
            enabled: enabled,
            maxConcurrentThreadsPerSession: limitConcurrency ? UInt32(maxThreads) : nil,
            defaultSubagentModel: cleanedModel,
            defaultSubagentReasoningEffort: reasoningEffort.isEmpty ? nil : reasoningEffort,
            interruptMessage: interruptMessage,
            applyCodex: applyCodex,
            applyClaudeCode: applyClaudeCode,
            applyPi: applyPi && (status?.piCloakWired ?? false)
        )
        Task {
            let result: Result<(AgentAutoWirer.SubagentDelegationOutcome, AgentAutoWirer.SubagentDelegationStatus), Error> =
                await Task.detached(priority: .userInitiated) {
                    Result {
                        let out = try AgentAutoWirer.writeSubagentDelegation(config: config)
                        let fresh = try AgentAutoWirer.readSubagentDelegation()
                        return (out, fresh)
                    }
                }.value
            guard gen == opGen else { return }
            busy = false
            switch result {
            case .success(let (out, fresh)):
                status = fresh
                feedback = out.summary
            case .failure(let err):
                errorMessage = err.localizedDescription
            }
        }
    }

    private func restore() {
        guard !busy else { return }
        busy = true
        feedback = nil
        errorMessage = nil
        opGen &+= 1
        let gen = opGen
        Task {
            let result: Result<(AgentAutoWirer.SubagentDelegationOutcome, AgentAutoWirer.SubagentDelegationStatus), Error> =
                await Task.detached(priority: .userInitiated) {
                    Result {
                        let out = try AgentAutoWirer.restoreSubagentDelegation()
                        let fresh = try AgentAutoWirer.readSubagentDelegation()
                        return (out, fresh)
                    }
                }.value
            guard gen == opGen else { return }
            busy = false
            switch result {
            case .success(let (out, fresh)):
                applyStatus(fresh, includeTargets: false)
                feedback = out.summary
            case .failure(let err):
                errorMessage = err.localizedDescription
            }
        }
    }
}
