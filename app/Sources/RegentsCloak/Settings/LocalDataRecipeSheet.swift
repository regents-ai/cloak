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

    @State private var format: FormatOption = .chatml; @State private var sourceFiles: [URL] = []
    @State private var importedAgentConvs: [RecipeConversationInputDTO] = []; @State private var agentImportBadge: String?
    @State private var includePlaybooks = true; @State private var scrubSecrets = true; @State private var maskPII = true
    @State private var includeThinking = false; @State private var building = false; @State private var report: DataRecipeBuildReportDTO?
    @State private var errorText: String?; @State private var showAllWarnings = false

    static func formatAgentImportBadge(threads: Int, secrets: Int, pii: Int) -> String {
        "\(threads.formatted()) \(threads == 1 ? "thread" : "threads") · \(secrets.formatted()) \(secrets == 1 ? "secret" : "secrets") / \(pii.formatted()) PII scrubbed"
    }

    private enum FormatOption: String, CaseIterable, Identifiable {
        case chatml = "ChatML (SFT)", sharegpt = "ShareGPT", dpo = "DPO Pairs", grpo = "GRPO (RL)"
        var id: Self { self }
        var wireValue: String { switch self { case .chatml: "chatml"; case .sharegpt: "sharegpt"; case .dpo: "dpo"; case .grpo: "grpo" } }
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

            ScrollViewReader { proxy in
            Form {
                #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                let ov = BreakUIStore.shared.dataRecipeOverlay
                #else
                let ov: (report: DataRecipeBuildReportDTO?, badge: String?, convCount: Int, fileCount: Int)? = nil
                #endif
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
                            Text("\(effConvCount.formatted()) \(effConvCount == 1 ? "thread" : "threads") selected").foregroundStyle(.secondary)
                        }
                    }
                    LabeledContent("Local documents") {
                        HStack(spacing: 8) {
                            Text(effFileCount == 0 ? "None added" : "\(effFileCount.formatted()) \(effFileCount == 1 ? "file" : "files")").foregroundStyle(.secondary)
                            Button("Add Files…") { pickSourceFiles() }.controlSize(.small).fixedSize()
                            if effFileCount > 0 {
                                Button("Clear") { sourceFiles.removeAll() }.controlSize(.small).fixedSize()
                            }
                        }
                    }
                    LabeledContent("Agent sessions") {
                        HStack(spacing: 8) {
                            Text(effBadge ?? "Claude Code, Codex, Hermes, Pi").font(.caption).foregroundStyle(.secondary).lineLimit(2)
                            Button("Import & Scrub") { importAgentSessions() }.controlSize(.small).fixedSize()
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
                    Section { Label(errorText, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.red) }
                }

                if let report = effReport {
                    let shaTag = report.datasetSha256.isEmpty ? "" : " (sha256:\(report.datasetSha256.prefix(12)))"
                    Section("Dataset Report\(shaTag)") {
                        if report.rowCount == 0 {
                            HStack(spacing: 8) {
                                StatusPill("0 rows", .attention).fixedSize()
                                Text("No trainable rows matched the selected sources.").font(.caption).foregroundStyle(.secondary)
                            }
                        } else {
                            TMFlowLayout(spacing: 8) {
                                StatusPill("\(report.rowCount.formatted()) \(report.rowCount == 1 ? "row" : "rows")", .ready).fixedSize()
                                StatusPill("\(report.secretsRedactedCount.formatted()) \(report.secretsRedactedCount == 1 ? "secret" : "secrets") scrubbed", .ready).fixedSize()
                                StatusPill("\(report.piiEntitiesMaskedCount.formatted()) PII masked", .ready).fixedSize()
                                if report.duplicateRowsDropped > 0 {
                                    StatusPill("\(report.duplicateRowsDropped.formatted()) \(report.duplicateRowsDropped == 1 ? "dupe" : "dupes") dropped", .off).fixedSize()
                                }
                            }
                            Text("Tokens: \(report.totalTokens.formatted()) total · p50 \(report.p50Tokens.formatted()) · p95 \(report.p95Tokens.formatted())")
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
                        }
                        if !report.warnings.isEmpty {
                            let shown = showAllWarnings ? report.warnings.prefix(50) : report.warnings.prefix(4)
                            ForEach(shown) { w in Text("• \(w.source): \(w.detail)").font(.caption2).foregroundStyle(.orange) }
                            if !showAllWarnings && report.warnings.count > 4 {
                                Button("+\((report.warnings.count - 4).formatted()) more warnings") { showAllWarnings = true }.buttonStyle(.link).font(.caption2)
                            }
                        }
                    }.id("dataset-report")
                }
            }.formStyle(.grouped)
                .onChange(of: report?.datasetSha256) { if report != nil { withAnimation { proxy.scrollTo("dataset-report", anchor: .bottom) } } }
            }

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
        .frame(minWidth: 520, idealWidth: 560, minHeight: 480, idealHeight: 560)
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
            guard let rep = try? CloakFFI.importExternalAgentSessions(homeDir: home, scrubSecrets: sec, maskPII: pii, privateWords: words) else { return }
            await MainActor.run { importedAgentConvs = rep.conversations; agentImportBadge = Self.formatAgentImportBadge(threads: rep.conversations.count, secrets: rep.secretsRedacted, pii: rep.piiMasked) }
        }
    }
}
