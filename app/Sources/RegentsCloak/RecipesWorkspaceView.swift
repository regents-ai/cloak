import AppKit
import CloakChat
import CloakDoor
import SwiftUI
import Translation
import UniformTypeIdentifiers

struct RecipesWorkspaceView: View {
    let chat: Chat
    let showChat: () -> Void
    var openLibrary: (() -> Void)? = nil
    var openModels: (() -> Void)? = nil
    let runWithAgent: @MainActor (URL, String) async throws -> String
    var compareWithAgent: (
        @MainActor (
            URL,
            String,
            [LocalFolderRAGHit],
            (@MainActor @Sendable (WorkspaceAnswerStage) -> Void)?,
            (@MainActor @Sendable (String) -> Void)?
        ) async throws -> WorkspaceGroundedResult
    )? = nil

    private enum Pane: String, CaseIterable {
        case run = "Run recipe"
        case draft = "Draft recipe"
        case offline = "Offline readiness"
        case translate = "Translate"
    }

    private enum Job: String, CaseIterable {
        case library = "Document search"
        case renewal = "Renewal report"
        case model = "Local model"
        case voice = "English transcription"
        case translation = "English to French"
    }

    private struct CheckOutcome: Equatable {
        let tone: Tone
        let label: String
        let detail: String
    }

    @State private var pane: Pane = .run
    @State private var folder = ""
    @State private var recipes = [RenewalRecipe.builtIn]
    @State private var pickedID = RenewalRecipe.builtIn.id
    @State private var sources: [RenewalRecipe.Source]?
    @State private var citation: LocalFolderRAGHit?
    @State private var groundedComparison: WorkspaceGroundedResult?
    @State private var comparisonStage: WorkspaceAnswerStage?
    @State private var comparisonPartial = ""
    @State private var copiedComparison = false
    @State private var brief = ""
    @State private var cloudReview: RecipeCloudReview?
    @State private var draftTitle = ""
    @State private var draftPhrasesText = ""
    @State private var editingRecipeID: String?
    @State private var showingDraftEditor = false
    @State private var deletingRecipe: RenewalRecipe?
    @State private var selectedJobs: Set<Job> = [.library, .renewal]
    @State private var checks: [Job: CheckOutcome] = [:]
    @State private var english = ""
    @State private var french = ""
    @State private var copiedFrench = false
    @State private var installing: TranslationSession.Configuration?
    @State private var operation: Task<Void, Never>?
    @State private var runID = UUID()
    @State private var status = ""
    @State private var statusTone: Tone = .off

    private var folders: [String] { chat.settings.localContextOptions.approvedFolders }
    private var recipe: RenewalRecipe { recipes.first { $0.id == pickedID } ?? .builtIn }
    private var working: Bool { operation != nil }
    private var isLocalModelReady: Bool { WorkspaceAnswer.isReady(chat: chat) }
    private var briefSecretKinds: [String] {
        PrivacyShield.detectSecrets(in: brief).map(\.kind)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 10) {
                Text("Recipes")
                    .font(.title.weight(.semibold))
                Spacer()
                modelStatusPill
            }

            Picker("Workspace", selection: $pane) {
                ForEach(Pane.allCases, id: \.self) { Text($0.rawValue).tag($0) }
            }
            .pickerStyle(.segmented)

            ScrollView {
                VStack(alignment: .leading, spacing: 15) {
                    switch pane {
                    case .run: runPage
                    case .draft: draftPage
                    case .offline: readinessPage
                    case .translate: translatePage
                    }

                    if !status.isEmpty {
                        HStack(spacing: 8) {
                            StatusPill(
                                statusTone == .blocked ? "Error" : (statusTone == .ready ? "Done" : "Notice"),
                                statusTone
                            )
                            Text(status)
                                .font(.callout)
                                .foregroundStyle(.secondary)
                                .textSelection(.enabled)
                        }
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(statusTone.color.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
                    }

                    if working {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small)
                            if let stage = comparisonStage {
                                StatusPill(stage.label, .working)
                            }
                            Button("Cancel") { invalidate() }
                                .keyboardShortcut(.cancelAction)
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(18)
        .onAppear {
            if !folders.contains(folder) { folder = folders.first ?? "" }
            reloadRecipes()
        }
        .onChange(of: pane) { cancelOperation() }
        .onChange(of: folder) { clearScopedContent() }
        .onChange(of: pickedID) { clearScopedContent() }
        .onChange(of: chat.recipeCloudPolicy) {
            clearScopedContent()
            if !folders.contains(folder) { folder = folders.first ?? "" }
        }
        .onDisappear { clearScopedContent() }
        .sheet(item: $citation) { hit in
            let canonicalSelected = LocalFolderRAGIndex.canonicalPath(folder)
            let isApproved = folders.contains { LocalFolderRAGIndex.canonicalPath($0) == canonicalSelected }
            if !canonicalSelected.isEmpty && isApproved { LibrarySourceView(hit: hit) }
        }
        .sheet(item: $cloudReview) { review in
            CloudRequestReviewSheet(
                prepared: review.prepared,
                staleNotice: nil,
                onRefresh: { reviewDraft() },
                onSend: { sendDraft(review) },
                onCancel: { cloudReview = nil }
            )
        }
        .confirmationDialog(
            "Delete “\(deletingRecipe?.title ?? "")”",
            isPresented: Binding(get: { deletingRecipe != nil }, set: { if !$0 { deletingRecipe = nil } }),
            presenting: deletingRecipe
        ) { target in
            Button("Delete Recipe", role: .destructive) {
                deleteRecipe(target)
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("Removes this saved recipe from Cloak. None of your documents or reports are deleted.")
        }
        .translationTask(installing, action: Self.prepareLanguages(requested: installing != nil) { result, ok in
            installing = nil
            status = result
            statusTone = ok ? .ready : .attention
        })
    }

    @ViewBuilder
    private var modelStatusPill: some View {
        if chat.settings.externalLocalSelection != nil {
            HStack(spacing: 6) {
                StatusPill("External model", .attention)
                if let openModels {
                    Button("Models…", action: openModels).controlSize(.small)
                }
            }
        } else if WorkspaceAnswer.usesAppleFoundation(chat: chat) {
            let fmStatus = AppleFoundationEngine.currentStatus()
            if fmStatus.isAvailable {
                StatusPill("Apple Intelligence", .ready, symbol: "sparkles")
            } else {
                HStack(spacing: 6) {
                    StatusPill("Apple AI: \(fmStatus.pillLabel)", fmStatus == .modelNotReady ? .working : .attention)
                    Button("Use Cloak Model") {
                        chat.settings.localUseAppleFoundationModels = false
                    }
                    .controlSize(.small)
                }
            }
        } else if let download = chat.answerDownload {
            switch (download.state, chat.llamaBlock) {
            case (.installed, nil):
                StatusPill(download.model.label, .ready, symbol: "cpu")
            case (.downloading, _), (.waitingForNetwork, _), (.retrying, _):
                StatusPill("Downloading", .working)
            default:
                HStack(spacing: 6) {
                    StatusPill("Model needed", .attention)
                    if let openModels {
                        Button("Models…", action: openModels).controlSize(.small)
                    }
                }
            }
        } else {
            StatusPill("No model", .off)
        }
    }

    private nonisolated static func prepareLanguages(
        requested: Bool,
        complete: @escaping @MainActor @Sendable (String, Bool) -> Void
    ) -> @Sendable (TranslationSession) async -> Void {
        { session in
            guard requested else { return }
            do {
                try await session.prepareTranslation()
                let sample = try await session.translate("Thank you.")
                guard sample.targetText.localizedCaseInsensitiveContains("merci") else {
                    throw RecipeError("The sample did not translate as expected. Run the translation check again.")
                }
                await complete("The sample translated. Test offline readiness before disconnecting.", true)
            } catch {
                await complete(error.localizedDescription, false)
            }
        }
    }

    @ViewBuilder
    private var folderPicker: some View {
        if folders.isEmpty {
            HStack(spacing: 10) {
                Text("Approve a folder in Library to run a recipe on your documents.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                if let openLibrary {
                    Button("Open Library", action: openLibrary)
                        .controlSize(.small)
                }
            }
        } else {
            Picker("Collection folder", selection: $folder) {
                ForEach(folders, id: \.self) { path in
                    Text("\(URL(filePath: path).lastPathComponent) — \(abbreviateHomePath(path))").tag(path)
                }
            }
            .disabled(working)
        }
    }

    // MARK: - Run Recipe Page

    private var runPage: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Picker("Recipe", selection: $pickedID) {
                    ForEach(recipes) { Text($0.title).tag($0.id) }
                }
                .disabled(working)

                if recipe.id != RenewalRecipe.builtIn.id {
                    Button("Edit") {
                        editingRecipeID = recipe.id
                        draftTitle = recipe.title
                        draftPhrasesText = recipe.phrases.joined(separator: "\n")
                        showingDraftEditor = true
                        pane = .draft
                    }
                    .controlSize(.small)
                    .disabled(working)

                    Button(role: .destructive) {
                        deletingRecipe = recipe
                    } label: {
                        Label("Delete recipe", systemImage: "trash")
                            .labelStyle(.iconOnly)
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("Delete recipe \(recipe.title)")
                    .disabled(working)
                }
            }

            Text("Search phrases: \(recipe.phrases.joined(separator: " · "))")
                .font(.caption)
                .foregroundStyle(.secondary)
                .textSelection(.enabled)

            folderPicker

            Text("Read the selected folder strictly on this Mac and show matching passages with clickable original sources.")
                .font(.callout)
                .foregroundStyle(.secondary)

            HStack(spacing: 8) {
                Button("Run on this Mac") { runRecipe() }
                    .buttonStyle(.borderedProminent)
                    .disabled(working || !folders.contains(folder))

                if let sources, !sources.isEmpty {
                    Button("Save Report…") { saveReport(sources) }
                        .disabled(working)
                    Button("Compare with Local Model") { compare(sources: sources) }
                        .disabled(working || !isLocalModelReady)
                }
            }

            if !comparisonPartial.isEmpty && working {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Local Model Comparison")
                        .font(.headline)
                    Text(comparisonPartial)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(12)
                .background(Color.accentColor.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
                .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Color.accentColor.opacity(0.2)))
            } else if let groundedComparison {
                comparisonCard(groundedComparison)
            }

            if let sources {
                Divider()
                let matchedDocs = sources.filter { !$0.hits.isEmpty }.count
                HStack(spacing: 8) {
                    Text("\(sources.count) indexed \(sources.count == 1 ? "document" : "documents")")
                        .font(.headline)
                    StatusPill("\(matchedDocs) matched", matchedDocs > 0 ? .ready : .off)
                }
                if sources.isEmpty {
                    Text("No supported documents were indexed in this folder.")
                        .foregroundStyle(.secondary)
                }
                ForEach(sources) { source in
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 8) {
                            Text(source.name)
                                .font(.callout.weight(.semibold))
                                .textSelection(.enabled)
                            if !source.hits.isEmpty {
                                StatusPill("\(source.hits.count) \(source.hits.count == 1 ? "clause" : "clauses")", .ready)
                            }
                        }
                        if source.hits.isEmpty {
                            Text(source.hadText ? "No matching clause found in the indexed text." : "No readable passages. Review the original.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        ForEach(source.hits) { hit in
                            VStack(alignment: .leading, spacing: 3) {
                                Button(hit.citation) { citation = hit }
                                    .buttonStyle(.link)
                                    .font(.caption.weight(.medium))
                                Text(hit.passage)
                                    .font(.callout)
                                    .textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                            .padding(8)
                            .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
                        }
                    }
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(nsColor: .controlBackgroundColor).opacity(0.6), in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                }
            }
        }
    }

    private func comparisonCard(_ result: WorkspaceGroundedResult) -> some View {
        let display = result.displaySources
        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text("Local Comparison")
                    .font(.headline)
                StatusPill(result.modelLabel, .ready, symbol: "cpu")
                Spacer()
                Button {
                    Clipboard.copy(result.formattedWithCitations)
                    copiedComparison = true
                    Task {
                        try? await Task.sleep(for: .seconds(1.5))
                        copiedComparison = false
                    }
                } label: {
                    Label(copiedComparison ? "Copied" : "Copy", systemImage: copiedComparison ? "checkmark" : "doc.on.doc")
                }
                .controlSize(.small)
            }

            Text(result.answer)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)

            if !display.isEmpty {
                Divider()
                Text(result.citedSources.isEmpty ? "Checked sources" : "Cited sources")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(display) { entry in
                        Button {
                            citation = entry.hit
                        } label: {
                            HStack(spacing: 6) {
                                Text("[\(entry.number)]")
                                    .font(.caption.monospacedDigit().weight(.semibold))
                                Text(entry.hit.formattedHeader)
                                    .font(.caption)
                            }
                        }
                        .buttonStyle(.link)
                    }
                }
            }
        }
        .padding(12)
        .background(Color.green.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Color.green.opacity(0.22)))
    }

    // MARK: - Draft Recipe Page

    private var draftPage: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Draft Recipe")
                .font(.headline)
            Text("Describe what clauses you want to find using fictional terms. Cloud drafting sends only your brief and a fictional clause after you review the exact request. None of your folders, files, or memory ever enter this builder.")
                .font(.callout)
                .foregroundStyle(.secondary)

            HStack(spacing: 6) {
                Text("Sample briefs:")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                ForEach(RenewalRecipe.sampleBriefs, id: \.label) { sample in
                    Button(sample.label) {
                        brief = sample.brief
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }
            }

            TextField("For example, find evergreen clauses and notice requirements", text: $brief, axis: .vertical)
                .textFieldStyle(.roundedBorder)
                .lineLimit(2...6)
                .onChange(of: brief) {
                    cloudReview = nil
                }

            if !briefSecretKinds.isEmpty {
                HStack(spacing: 8) {
                    StatusPill("Secret detected", .blocked)
                    Text("Remove \(briefSecretKinds.joined(separator: ", ")) from this brief before sending to a cloud model.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .padding(8)
                .background(Color.red.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
            }

            if let reason = chat.recipeCloudRefusal {
                Text(reason)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            HStack(spacing: 8) {
                Button("Review Request to NEAR…") { reviewDraft() }
                    .buttonStyle(.borderedProminent)
                    .disabled(working || brief.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || chat.recipeCloudRefusal != nil)

                Button("Draft Locally") { draftLocally() }
                    .disabled(working || brief.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !isLocalModelReady)

                Button(showingDraftEditor ? "Hide Editor" : "Write Manually") {
                    if !showingDraftEditor {
                        editingRecipeID = nil
                        if draftTitle.isEmpty { draftTitle = "" }
                        if draftPhrasesText.isEmpty { draftPhrasesText = "" }
                    }
                    showingDraftEditor.toggle()
                }
            }

            if showingDraftEditor {
                Divider()
                VStack(alignment: .leading, spacing: 8) {
                    Text(editingRecipeID == nil ? "Proposed Recipe" : "Edit Saved Recipe")
                        .font(.headline)
                    TextField("Recipe title", text: $draftTitle, prompt: Text("e.g. Lease Notice Check"))
                        .textFieldStyle(.roundedBorder)
                    Text("Search phrases (1–12 phrases, one per line or separated by commas):")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    TextEditor(text: $draftPhrasesText)
                        .font(.system(.callout, design: .monospaced))
                        .frame(minHeight: 90, maxHeight: 150)
                        .padding(4)
                        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
                    HStack(spacing: 8) {
                        Button(editingRecipeID == nil ? "Save Recipe" : "Update Recipe") {
                            saveEditedDraft()
                        }
                        .buttonStyle(.borderedProminent)
                        .disabled(draftTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || parsedDraftPhrases.isEmpty)

                        Button("Clear") {
                            editingRecipeID = nil
                            draftTitle = ""
                            draftPhrasesText = ""
                            showingDraftEditor = false
                        }
                    }
                }
                .padding(12)
                .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
                .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
            }
        }
    }

    private var parsedDraftPhrases: [String] {
        draftPhrasesText
            .split { $0 == "\n" || $0 == "," }
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
    }

    // MARK: - Offline Readiness Page

    private var readinessPage: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Offline Readiness")
                .font(.headline)
            Text("Document checks use your selected collection. Every check runs strictly on this Mac.")
                .font(.callout)
                .foregroundStyle(.secondary)

            ForEach(Job.allCases, id: \.self) { job in
                VStack(alignment: .leading, spacing: 4) {
                    Toggle(job.rawValue, isOn: Binding(
                        get: { selectedJobs.contains(job) },
                        set: { enabled in
                            if enabled { selectedJobs.insert(job) } else { selectedJobs.remove(job) }
                            checks[job] = nil
                        }
                    ))
                    .disabled(working)

                    if let outcome = checks[job] {
                        HStack(spacing: 8) {
                            StatusPill(outcome.label, outcome.tone)
                            Text(outcome.detail)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .textSelection(.enabled)
                        }
                        .padding(.leading, 22)
                    }
                }
            }

            if !selectedJobs.isDisjoint(with: [.library, .renewal, .model]) { folderPicker }
            if selectedJobs.contains(.renewal) {
                Picker("Recipe to check", selection: $pickedID) {
                    ForEach(recipes) { Text($0.title).tag($0.id) }
                }
                .disabled(working)
            }
            HStack(spacing: 8) {
                Button("Test Selected Jobs") { checkOffline() }
                    .buttonStyle(.borderedProminent)
                    .disabled(working || selectedJobs.isEmpty)
                if selectedJobs.contains(.voice) {
                    Button("Prepare English Transcription…") {
                        begin {
                            try await WorkspaceOfflineTasks.prepareTranscription()
                            status = "English transcription prepared. Test the sample before disconnecting."
                            statusTone = .ready
                        }
                    }
                    .disabled(working)
                }
            }
        }
    }

    // MARK: - Translate Page

    private var translatePage: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("English to French")
                .font(.headline)
            TextField("English text", text: $english, axis: .vertical)
                .textFieldStyle(.roundedBorder)
                .lineLimit(3...10)
                .onChange(of: english) {
                    invalidate()
                    french = ""
                }
            HStack(spacing: 8) {
                Button("Translate Offline") {
                    let input = english
                    begin {
                        let text = try await WorkspaceOfflineTasks.translate(input)
                        try Task.checkCancellation()
                        french = text
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(working || english.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)

                Button("Prepare Languages…") {
                    installing = TranslationSession.Configuration(source: WorkspaceOfflineTasks.english, target: WorkspaceOfflineTasks.french)
                }
                .disabled(working || installing != nil)
            }
            if !french.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text("French")
                            .font(.subheadline.weight(.semibold))
                        Spacer()
                        Button {
                            Clipboard.copy(french)
                            copiedFrench = true
                            Task {
                                try? await Task.sleep(for: .seconds(1.5))
                                copiedFrench = false
                            }
                        } label: {
                            Label(copiedFrench ? "Copied" : "Copy", systemImage: copiedFrench ? "checkmark" : "doc.on.doc")
                        }
                        .controlSize(.small)
                    }
                    Text(french)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(10)
                .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
            }
        }
    }

    // MARK: - Actions

    private func reloadRecipes() {
        do {
            recipes = [.builtIn] + (try RenewalRecipeShelf().load())
            if !recipes.contains(where: { $0.id == pickedID }) {
                pickedID = RenewalRecipe.builtIn.id
            }
        } catch {
            status = error.localizedDescription
            statusTone = .blocked
        }
    }

    private func clearScopedContent() {
        invalidate()
        sources = nil
        citation = nil
        groundedComparison = nil
        comparisonPartial = ""
        comparisonStage = nil
        cloudReview = nil
        checks = [:]
    }

    private func cancelOperation() {
        runID = UUID()
        operation?.cancel()
        operation = nil
        comparisonStage = nil
    }

    private func invalidate() {
        cancelOperation()
        status = ""
    }

    private func begin(_ work: @escaping @MainActor () async throws -> Void) {
        invalidate()
        let token = runID
        operation = Task {
            defer {
                if token == runID {
                    operation = nil
                    comparisonStage = nil
                }
            }
            do {
                try await work()
            } catch is CancellationError {
                return
            } catch {
                if token == runID && !Task.isCancelled {
                    status = error.localizedDescription
                    statusTone = .blocked
                }
            }
        }
    }

    private func selectedFolder() throws -> URL {
        let canonicalSelected = LocalFolderRAGIndex.canonicalPath(folder)
        guard !canonicalSelected.isEmpty,
              folders.contains(where: { LocalFolderRAGIndex.canonicalPath($0) == canonicalSelected })
        else {
            throw RecipeError("Choose a currently approved folder.")
        }
        return URL(fileURLWithPath: canonicalSelected, isDirectory: true)
    }

    private func runRecipe() {
        sources = nil
        groundedComparison = nil
        comparisonPartial = ""
        begin {
            let root = try selectedFolder()
            let selectedRecipe = recipe
            let entries = await Task.detached(priority: .userInitiated) { selectedRecipe.run(in: [root.path]) }.value
            try Task.checkCancellation()
            guard try selectedFolder() == root else { throw CancellationError() }
            sources = entries
        }
    }

    private func compare(sources: [RenewalRecipe.Source]) {
        groundedComparison = nil
        comparisonPartial = ""
        begin {
            let root = try selectedFolder()
            let matchedHits = deduplicatedHits(from: sources)
            let question = "Compare the matching clauses for “\(recipe.title)” across these documents. Cite every factual claim with [1], [2], quote exact deadlines or amounts, and flag any missing or conflicting terms."
            if let compareWithAgent {
                let grounded = try await compareWithAgent(
                    root,
                    question,
                    matchedHits,
                    { stage in comparisonStage = stage },
                    { partial in comparisonPartial = partial }
                )
                try Task.checkCancellation()
                guard try selectedFolder() == root else { throw CancellationError() }
                groundedComparison = grounded
            } else {
                let fallback = try await runWithAgent(root, question)
                try Task.checkCancellation()
                guard try selectedFolder() == root else { throw CancellationError() }
                groundedComparison = WorkspaceGroundedResult(
                    answer: fallback,
                    thinking: nil,
                    citedSources: [],
                    checkedSources: matchedHits.enumerated().map { WorkspaceCitedSource(number: $0.offset + 1, hit: $0.element) },
                    modelLabel: chat.answerDownload?.model.label ?? "Local model",
                    usedAgentSelection: false
                )
            }
        }
    }

    private func deduplicatedHits(from sources: [RenewalRecipe.Source]) -> [LocalFolderRAGHit] {
        var seen = Set<String>()
        var out: [LocalFolderRAGHit] = []
        for src in sources {
            for hit in src.hits where seen.insert(hit.id).inserted {
                out.append(hit)
            }
        }
        return out
    }

    private func saveReport(_ entries: [RenewalRecipe.Source]) {
        guard let approved = try? selectedFolder() else { return }
        let scopedRecipe = recipe
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.plainText]
        let safeName = scopedRecipe.title.replacingOccurrences(of: "/", with: "-")
        panel.nameFieldStringValue = "\(safeName).txt"
        guard panel.runModal() == .OK,
              let url = panel.url,
              (try? selectedFolder()) == approved,
              recipe == scopedRecipe,
              sources != nil
        else { return }
        do {
            try RenewalRecipe.reportText(entries, title: recipe.title).write(to: url, atomically: true, encoding: .utf8)
            status = "Saved \(url.lastPathComponent)."
            statusTone = .ready
        } catch {
            status = error.localizedDescription
            statusTone = .blocked
        }
    }

    private func reviewDraft() {
        do {
            cloudReview = try chat.reviewRecipeBrief(brief)
        } catch {
            status = error.localizedDescription
            statusTone = .blocked
        }
    }

    private func sendDraft(_ review: RecipeCloudReview) {
        cloudReview = nil
        begin {
            let proposal = try await chat.sendReviewedRecipe(review, currentBrief: brief)
            try Task.checkCancellation()
            editingRecipeID = nil
            draftTitle = proposal.title
            draftPhrasesText = proposal.phrases.joined(separator: "\n")
            showingDraftEditor = true
            status = "Draft received from NEAR. Review or edit the phrases, then choose Save Recipe."
            statusTone = .ready
        }
    }

    private func draftLocally() {
        let currentBrief = brief
        begin {
            let proposal = try await WorkspaceAnswer.draftRecipeLocally(brief: currentBrief, chat: chat) { stage in
                comparisonStage = stage == .startingModel ? .startingModel : .answering
            }
            try Task.checkCancellation()
            editingRecipeID = nil
            draftTitle = proposal.title
            draftPhrasesText = proposal.phrases.joined(separator: "\n")
            showingDraftEditor = true
            status = "Drafted locally on this Mac. Review or edit the phrases, then choose Save Recipe."
            statusTone = .ready
        }
    }

    private func saveEditedDraft() {
        do {
            let validated = try RenewalRecipe.validate(title: draftTitle, phrases: parsedDraftPhrases)
            let shelf = RenewalRecipeShelf()
            try shelf.save(validated, replacing: editingRecipeID)
            reloadRecipes()
            pickedID = validated.id
            editingRecipeID = nil
            draftTitle = ""
            draftPhrasesText = ""
            showingDraftEditor = false
            pane = .run
            status = "Saved recipe “\(validated.title)”."
            statusTone = .ready
        } catch {
            status = error.localizedDescription
            statusTone = .blocked
        }
    }

    private func deleteRecipe(_ target: RenewalRecipe) {
        do {
            try RenewalRecipeShelf().delete(id: target.id)
            reloadRecipes()
            status = "Deleted recipe “\(target.title)”."
            statusTone = .ready
        } catch {
            status = error.localizedDescription
            statusTone = .blocked
        }
    }

    private func checkOffline() {
        checks = [:]
        begin {
            for job in Job.allCases where selectedJobs.contains(job) {
                try Task.checkCancellation()
                checks[job] = CheckOutcome(tone: .working, label: "Checking", detail: "Running local check…")
                do {
                    let result: String
                    switch job {
                    case .library, .renewal:
                        let root = try selectedFolder()
                        let selectedRecipe = job == .renewal ? recipe : nil
                        result = try await WorkspaceOfflineTasks.checkDocuments(folder: root, recipe: selectedRecipe)
                        guard try selectedFolder() == root, selectedRecipe == nil || recipe == selectedRecipe else {
                            throw CancellationError()
                        }
                    case .translation:
                        result = try await WorkspaceOfflineTasks.checkTranslation()
                    case .voice:
                        result = try await WorkspaceOfflineTasks.checkTranscription(
                            sample: Bundle.main.url(forResource: "ReadinessVoice", withExtension: "m4a")
                        )
                    case .model:
                        let root = try selectedFolder()
                        let passages = await Task.detached {
                            LocalFolderRAGIndex.shared.documents(folders: [root.path]).flatMap(\.passages)
                        }.value
                        guard let sample = passages.first(where: { !$0.passage.isEmpty }) else {
                            throw RecipeError("Add a readable document to this collection, then check again.")
                        }
                        let sampleWords = sample.passage.split(whereSeparator: \.isWhitespace).prefix(16).joined(separator: " ")
                        let answer = try await runWithAgent(root, "Find the source passage containing these words: \(sampleWords)")
                        guard answer.contains(sample.formattedHeader),
                              answer.contains(sample.passage),
                              LocalFolderRAGIndex.isCurrent(hit: sample)
                        else {
                            throw RecipeError("The local model could not identify the sample passage in this collection.")
                        }
                        result = "The local model selected a passage and its original citation."
                    }
                    try Task.checkCancellation()
                    checks[job] = CheckOutcome(tone: .ready, label: "Ready", detail: result)
                } catch is CancellationError {
                    throw CancellationError()
                } catch {
                    try Task.checkCancellation()
                    checks[job] = CheckOutcome(tone: .attention, label: "Attention", detail: error.localizedDescription)
                }
            }
        }
    }
}
