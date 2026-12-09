import AppKit
import CloakChat
import CloakDoor
import CloakFFI
import CloakSupervisor
import SwiftUI

/// Privacy-Scrubbed Data Recipes & Coding Trace Studio: builds verified ChatML / ShareGPT / DPO / GRPO
/// training JSONL from local conversations, documents (PDF/DOCX/MD/CSV/JSON/TXT), and Taskmarket playbooks
/// with mandatory Privacy Shield secret redaction, PII masking, dedup, token stats & Apple Silicon MLX command.
struct LocalDataRecipeSheet: View {
    @Bindable var settings: AppSettings
    let initialConversations: [Conversation]
    let onClose: () -> Void

    @State private var format: FormatOption = .chatml
    @State private var sourceFiles: [URL] = []
    @State private var importedAgentConvs: [RecipeConversationInputDTO] = []
    @State private var agentImportBadge: String?
    @State private var includePlaybooks = true
    @State private var scrubSecrets = true
    @State private var maskPII = true
    @State private var includeThinking = false
    @State private var building = false
    @State private var report: DataRecipeBuildReportDTO?
    @State private var errorText: String?

    private enum FormatOption: String, CaseIterable, Identifiable {
        case chatml = "ChatML (SFT)"
        case sharegpt = "ShareGPT"
        case dpo = "DPO Pairs"
        case grpo = "GRPO (RL)"
        var id: Self { self }
        var wireValue: String {
            switch self { case .chatml: "chatml"; case .sharegpt: "sharegpt"; case .dpo: "dpo"; case .grpo: "grpo" }
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Data Recipes & Training Traces").font(.headline)
                    Text("Build privacy-scrubbed fine-tuning JSONL on this Mac (secrets & PII stripped before writing).").font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
            }.padding(.horizontal, 18).padding(.vertical, 14)

            Divider()

            Form {
                let ov: (report: DataRecipeBuildReportDTO?, badge: String?, convCount: Int, fileCount: Int)? = {
                    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                    return BreakUIStore.shared.dataRecipeOverlay
                    #else
                    return nil
                    #endif
                }()
                let effConvCount = ov?.convCount ?? initialConversations.count
                let effFileCount = ov?.fileCount ?? sourceFiles.count
                let effBadge = ov?.badge ?? agentImportBadge
                let effReport = ov?.report ?? report
                Section("Dataset Format & Sources") {
                    Picker("Format", selection: $format) {
                        ForEach(FormatOption.allCases) { Text($0.rawValue).tag($0) }
                    }.pickerStyle(.segmented)
                    if effConvCount > 0 {
                        LabeledContent("Conversations") {
                            Text("\(effConvCount) thread\(effConvCount == 1 ? "" : "s") selected").foregroundStyle(.secondary)
                        }
                    }
                    LabeledContent("Local documents") {
                        HStack(spacing: 8) {
                            Text(effFileCount == 0 ? "None added" : "\(effFileCount) file\(effFileCount == 1 ? "" : "s")").foregroundStyle(.secondary)
                            Button("Add Files…") { pickSourceFiles() }.controlSize(.small)
                            if effFileCount > 0 {
                                Button("Clear") { sourceFiles.removeAll() }.controlSize(.small)
                            }
                        }
                    }
                    LabeledContent("Agent sessions") {
                        HStack(spacing: 8) {
                            Text(effBadge ?? "Claude Code, Codex, Hermes, Pi").font(.caption).foregroundStyle(.secondary)
                            Button("Import & Scrub") { importAgentSessions() }.controlSize(.small)
                                .tip("Imports local coding sessions and scrubs secrets/PII with Privacy Shield before building JSONL.")
                        }
                    }
                    Toggle("Taskmarket playbooks", isOn: $includePlaybooks)
                        .tip("Adds accepted winning Taskmarket workflows stored locally on this Mac.")
                    Toggle("Include <think> traces", isOn: $includeThinking)
                        .tip("Preserves model thought blocks in assistant turns for reasoning fine-tuning.")
                }

                Section("Privacy Shield Scrubbing") {
                    Toggle("Block & redact credentials / API keys (recommended)", isOn: $scrubSecrets)
                    Toggle("Mask emails, phones, IPs, wallet addresses & local paths", isOn: $maskPII)
                }

                if let errorText {
                    Section {
                        Label(errorText, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.red)
                    }
                }

                if let report = effReport {
                    Section("Dataset Report (sha256:\(report.datasetSha256.prefix(12)))") {
                        HStack(spacing: 12) {
                            StatusPill("\(report.rowCount) rows", report.rowCount > 0 ? .ready : .attention)
                            StatusPill("\(report.secretsRedactedCount) secrets scrubbed", .ready)
                            StatusPill("\(report.piiEntitiesMaskedCount) PII masked", .ready)
                            if report.duplicateRowsDropped > 0 {
                                StatusPill("\(report.duplicateRowsDropped) dupes dropped", .off)
                            }
                        }
                        Text("Tokens: \(report.totalTokens.formatted()) total · p50 \(report.p50Tokens) · p95 \(report.p95Tokens)")
                            .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                        if let path = report.outputPath {
                            Text("Saved owner-only (0600): \(path)").font(.caption2.monospaced()).foregroundStyle(.secondary)
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            HStack {
                                Text("Apple Silicon MLX LoRA Command").font(.caption.weight(.semibold))
                                Spacer()
                                CopyButton("Copy Command", side: 20, text: report.mlxLoraCommand)
                            }
                            Text(report.mlxLoraCommand).font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                        }
                        if !report.warnings.isEmpty {
                            ForEach(report.warnings.prefix(4)) { w in
                                Text("• \(w.source): \(w.detail)").font(.caption2).foregroundStyle(.orange)
                            }
                        }
                    }
                }
            }.formStyle(.grouped)

            Divider()

            HStack {
                Button("Close", role: .cancel, action: onClose).keyboardShortcut(.cancelAction)
                Spacer()
                Button(building ? "Building…" : "Preview Stats") { runBuild(saveToDisk: false) }
                    .disabled(building)
                Button(building ? "Exporting…" : "Export JSONL…") { runBuild(saveToDisk: true) }
                    .buttonStyle(.borderedProminent).disabled(building)
            }.padding(.horizontal, 18).padding(.vertical, 12)
        }
        .frame(width: 560, height: 540)
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        .environment(\.layoutDirection, BreakUIStore.shared.layoutDirection)
        #endif
    }

    private func pickSourceFiles() {
        let panel = NSOpenPanel()
        panel.title = "Select Documents for Data Recipe"; panel.canChooseFiles = true; panel.canChooseDirectories = false; panel.allowsMultipleSelection = true
        panel.message = "Choose PDF, DOCX, ODT, RTF, Markdown, CSV, JSON, JSONL, or TXT files (.env and key files are automatically refused)."
        if panel.runModal() == .OK { for url in panel.urls where !sourceFiles.contains(url) { sourceFiles.append(url) } }
    }

    private func runBuild(saveToDisk: Bool) {
        let targetPath: String?
        if saveToDisk {
            let save = NSSavePanel(); save.nameFieldStringValue = "cloak-\(format.wireValue)-dataset.jsonl"
            guard save.runModal() == .OK, let url = save.url else { return }
            targetPath = url.path
        } else { targetPath = nil }
        building = true; errorText = nil
        let convs = initialConversations.map { c in
            RecipeConversationInputDTO(id: c.id.uuidString, title: c.title, systemPrompt: nil, turns: c.turns.map { RecipeTurnInputDTO(user: $0.original, assistant: $0.answer, thinking: $0.thinking) })
        } + importedAgentConvs
        let files = sourceFiles.map(\.path), fmt = format.wireValue, playbooks = includePlaybooks, secrets = scrubSecrets, pii = maskPII, thinking = includeThinking
        let words = PrivacyShieldPolicy.parsePrivateTerms(settings.doorPrivateTerms)
        let ram = UInt64(max(MacHardwareProfile.current.memoryGiB, 8)) * 1_073_741_824, dataDir = Launch.layout.support.path
        Task { @MainActor in
            defer { building = false }
            do {
                report = try await Task.detached(priority: .userInitiated) {
                    try CloakFFI.buildLocalDataRecipe(format: fmt, conversations: convs, sourceFiles: files, dataDir: dataDir, includeTaskmarketPlaybooks: playbooks, scrubSecrets: secrets, maskPII: pii, privateWords: words, includeThinking: thinking, hostRamBytes: ram, outputPath: targetPath)
                }.value
            } catch { errorText = error.localizedDescription }
        }
    }

    private func importAgentSessions() {
        let home = FileManager.default.homeDirectoryForCurrentUser.path, words = PrivacyShieldPolicy.parsePrivateTerms(settings.doorPrivateTerms), sec = scrubSecrets, pii = maskPII
        Task.detached(priority: .userInitiated) {
            let rep = try? CloakFFI.importExternalAgentSessions(homeDir: home, scrubSecrets: sec, maskPII: pii, privateWords: words)
            await MainActor.run {
                if let rep {
                    importedAgentConvs = rep.conversations
                    agentImportBadge = "\(rep.conversations.count) threads · \(rep.secretsRedacted) secrets / \(rep.piiMasked) PII scrubbed"
                }
            }
        }
    }
}
