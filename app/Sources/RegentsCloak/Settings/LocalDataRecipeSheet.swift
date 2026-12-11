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
    @State private var includeThinking = false; @State private var buildingMode: BuildMode?; @State private var importingAgents = false
    @State private var report: DataRecipeBuildReportDTO?; @State private var errorText: String?; @State private var warningsLimit = 4

    private enum BuildMode { case preview, export }
    private var isBusy: Bool { buildingMode != nil || importingAgents }

    static func formatAgentImportBadge(threads: Int, secrets: Int, pii: Int) -> String {
        "\(threads.formatted()) \(threads == 1 ? "thread" : "threads") · \(secrets.formatted()) \(secrets == 1 ? "secret" : "secrets") / \(pii.formatted()) PII scrubbed"
    }

    private enum FormatOption: String, CaseIterable, Identifiable {
        case chatml = "ChatML (SFT)", sharegpt = "ShareGPT", dpo = "DPO Pairs", grpo = "GRPO (RL)"
        var id: Self { self }
        var wireValue: String { switch self { case .chatml: "chatml"; case .sharegpt: "sharegpt"; case .dpo: "dpo"; case .grpo: "grpo" } }
    }

    var body: some View {
        ActionSheetChrome(
            title: "Data Recipes & Training Traces",
            subtitle: "Build privacy-scrubbed fine-tuning JSONL on this Mac (secrets & PII stripped before writing).",
            width: 560, minWidth: 320, minHeight: 440, height: 560,
            onDismissRequest: { if !isBusy { onClose() } }
        ) {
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
                    ViewThatFits(in: .horizontal) {
                        LabeledContent("Format") {
                            Picker("Format", selection: $format) {
                                ForEach(FormatOption.allCases) { Text($0.rawValue).tag($0) }
                            }.pickerStyle(.segmented).labelsHidden().fixedSize()
                        }
                        Picker("Format", selection: $format) {
                            ForEach(FormatOption.allCases) { Text($0.rawValue).tag($0) }
                        }.pickerStyle(.menu)
                    }
                    if effConvCount > 0 {
                        LabeledContent("Conversations") {
                            Text("\(effConvCount.formatted()) \(effConvCount == 1 ? "thread" : "threads") selected").foregroundStyle(.secondary).monospacedDigit()
                        }
                    }
                    LabeledContent("Local documents") {
                        HStack(spacing: 8) {
                            Text(effFileCount == 0 ? "None added" : "\(effFileCount.formatted()) \(effFileCount == 1 ? "file" : "files")").foregroundStyle(.secondary).monospacedDigit()
                            Button("Add Files…") { pickSourceFiles() }.controlSize(.small).fixedSize().disabled(isBusy)
                            if effFileCount > 0 {
                                Button("Clear") { sourceFiles.removeAll() }.controlSize(.small).fixedSize().disabled(isBusy)
                            }
                        }
                    }
                    LabeledContent("Agent sessions") {
                        let badgeLabel = effBadge ?? "Claude Code, Codex, Hermes, Pi"
                        HStack(spacing: 8) {
                            Text(badgeLabel).font(.caption).foregroundStyle(.secondary).monospacedDigit().lineLimit(2).help(badgeLabel)
                            Button(importingAgents ? "Importing…" : "Import & Scrub") { importAgentSessions() }.controlSize(.small).fixedSize().disabled(isBusy)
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
                    Section { Label(errorText, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true).textSelection(.enabled) }
                }

                if let report = effReport {
                    let shaTag = report.datasetSha256.isEmpty ? "" : " (sha256:\(report.datasetSha256.prefix(12)))"
                    Section("Dataset Report\(shaTag)") {
                        if report.rowCount == 0 {
                            HStack(spacing: 8) {
                                StatusPill("0 rows", .attention).fixedSize()
                                Text("No trainable rows matched the selected sources.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            }
                        } else {
                            TMFlowLayout(spacing: 8) {
                                StatusPill("\(report.rowCount.formatted()) \(report.rowCount == 1 ? "row" : "rows")", .ready)
                                StatusPill("\(report.secretsRedactedCount.formatted()) \(report.secretsRedactedCount == 1 ? "secret" : "secrets") scrubbed", .ready)
                                StatusPill("\(report.piiEntitiesMaskedCount.formatted()) PII masked", .ready)
                                if report.duplicateRowsDropped > 0 {
                                    StatusPill("\(report.duplicateRowsDropped.formatted()) \(report.duplicateRowsDropped == 1 ? "dupe" : "dupes") dropped", .off)
                                }
                            }
                            Text("Tokens: \(report.totalTokens.formatted()) total · p50 \(report.p50Tokens.formatted()) · p95 \(report.p95Tokens.formatted())")
                                .font(.caption.monospacedDigit()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            if let path = report.outputPath?.trimmingCharacters(in: .whitespacesAndNewlines), !path.isEmpty {
                                Text("Saved owner-only (0600): \(path)")
                                    .font(.caption2.monospaced()).foregroundStyle(.secondary)
                                    .lineLimit(1).truncationMode(.middle).help(path).textSelection(.enabled)
                            }
                            VStack(alignment: .leading, spacing: 4) {
                                HStack {
                                    Text("Apple Silicon MLX LoRA Command").font(.caption.weight(.semibold))
                                    Spacer()
                                    CopyButton("Copy Command", side: 20, text: report.mlxLoraCommand)
                                }
                                Text(report.mlxLoraCommand).font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        if !report.warnings.isEmpty {
                            let total = report.warnings.count
                            let shownCount = min(warningsLimit, total)
                            LazyVStack(alignment: .leading, spacing: 4) {
                                ForEach(Array(report.warnings.prefix(warningsLimit).enumerated()), id: \.offset) { _, w in
                                    let src = w.source.trimmingCharacters(in: .whitespacesAndNewlines)
                                    Text(src.isEmpty ? "• \(w.detail)" : "• \(src): \(w.detail)")
                                        .font(.caption2).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                                }
                            }
                            if total > 4 {
                                HStack(spacing: 10) {
                                    if total > warningsLimit {
                                        let rem = total - warningsLimit
                                        let step = min(20, rem)
                                        Button("+\(step.formatted()) more \(step == 1 ? "warning" : "warnings") (\(rem.formatted()) left)") { warningsLimit += 20 }
                                            .buttonStyle(.link).font(.caption2).monospacedDigit()
                                    }
                                    if warningsLimit > 4 {
                                        Button("Show fewer") { warningsLimit = 4 }.buttonStyle(.link).font(.caption2)
                                    }
                                    Spacer(minLength: 0)
                                    Text("Showing \(shownCount.formatted()) of \(total.formatted())").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                                }
                            }
                        }
                    }.id("dataset-report")
                }
            }.formStyle(.grouped)
                .onChange(of: report?.datasetSha256) { if report != nil { withAnimation { proxy.scrollTo("dataset-report", anchor: .bottom) } } }
            }
        } footer: {
            let closeBtn = Button("Close", role: .cancel) { if !isBusy { onClose() } }.keyboardShortcut(.cancelAction).disabled(isBusy).fixedSize()
            let previewBtn = Button(buildingMode == .preview ? "Building…" : "Preview Stats") { runBuild(saveToDisk: false) }.disabled(isBusy).fixedSize()
            let exportBtn = Button(buildingMode == .export ? "Exporting…" : "Export JSONL…") { runBuild(saveToDisk: true) }.buttonStyle(.cloakProminent).disabled(isBusy).fixedSize()
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) {
                    closeBtn; Spacer(minLength: 8); previewBtn; exportBtn
                }
                VStack(alignment: .trailing, spacing: 8) {
                    HStack(spacing: 8) { closeBtn; Spacer(minLength: 4); previewBtn }
                    exportBtn
                }
            }
        }
        .modalEditingGuard(isBusy)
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
        guard !isBusy else { return }
        let targetPath: String?
        if saveToDisk {
            let save = NSSavePanel(); save.nameFieldStringValue = "cloak-\(format.wireValue)-dataset.jsonl"
            guard save.runModal() == .OK, let url = save.url else { return }
            targetPath = url.path
        } else { targetPath = nil }
        buildingMode = saveToDisk ? .export : .preview; errorText = nil; warningsLimit = 4
        let convs = initialConversations.map { c in
            RecipeConversationInputDTO(id: c.id.uuidString, title: c.title, systemPrompt: nil, turns: c.turns.map { RecipeTurnInputDTO(user: $0.original, assistant: $0.answer, thinking: $0.thinking) })
        } + importedAgentConvs
        let files = sourceFiles.map(\.path), fmt = format.wireValue, playbooks = includePlaybooks, secrets = scrubSecrets, pii = maskPII, thinking = includeThinking
        let words = PrivacyShieldPolicy.parsePrivateTerms(settings.doorPrivateTerms)
        let ram = UInt64(max(MacHardwareProfile.current.memoryGiB, 8)) * 1_073_741_824, dataDir = Launch.layout.support.path
        Task { @MainActor in
            defer { buildingMode = nil }
            do {
                report = try await Task.detached(priority: .userInitiated) {
                    try CloakFFI.buildLocalDataRecipe(format: fmt, conversations: convs, sourceFiles: files, dataDir: dataDir, includeTaskmarketPlaybooks: playbooks, scrubSecrets: secrets, maskPII: pii, privateWords: words, includeThinking: thinking, hostRamBytes: ram, outputPath: targetPath)
                }.value
            } catch { errorText = error.localizedDescription }
        }
    }

    private func importAgentSessions() {
        guard !isBusy else { return }
        importingAgents = true; errorText = nil
        let home = FileManager.default.homeDirectoryForCurrentUser.path, words = PrivacyShieldPolicy.parsePrivateTerms(settings.doorPrivateTerms), sec = scrubSecrets, pii = maskPII
        Task { @MainActor in
            defer { importingAgents = false }
            do {
                let rep = try await Task.detached(priority: .userInitiated) {
                    try CloakFFI.importExternalAgentSessions(homeDir: home, scrubSecrets: sec, maskPII: pii, privateWords: words)
                }.value
                importedAgentConvs = rep.conversations
                agentImportBadge = Self.formatAgentImportBadge(threads: rep.conversations.count, secrets: rep.secretsRedacted, pii: rep.piiMasked)
            } catch { errorText = error.localizedDescription }
        }
    }
}
