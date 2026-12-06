import AppKit
import CloakChat
import SwiftUI
import Translation
import UniformTypeIdentifiers

struct RecipesWorkspaceView: View {
    let chat: Chat
    let showChat: () -> Void
    let runWithAgent: @MainActor (URL, String) async throws -> String
    var compareWithAgent: (@MainActor (URL, String) async throws -> String)? = nil

    private enum Pane: String, CaseIterable { case run = "Run recipe", draft = "Draft recipe", offline = "Offline readiness", translate = "Translate" }
    private enum Job: String, CaseIterable { case library = "Document search", renewal = "Renewal report", model = "Local model", voice = "English transcription", translation = "English to French" }
    @State private var pane: Pane = .run
    @State private var folder = ""
    @State private var recipes = [RenewalRecipe.builtIn]
    @State private var pickedID = RenewalRecipe.builtIn.id
    @State private var sources: [RenewalRecipe.Source]?
    @State private var citation: LocalFolderRAGHit?
    @State private var commentary = ""
    @State private var brief = ""
    @State private var cloudReview: RecipeCloudReview?
    @State private var draft: RenewalRecipe?
    @State private var selectedJobs: Set<Job> = [.library,.renewal]
    @State private var checks: [Job:String] = [:]
    @State private var english = ""
    @State private var french = ""
    @State private var installing: TranslationSession.Configuration?
    @State private var operation: Task<Void,Never>?
    @State private var runID = UUID()
    @State private var status = ""

    private var folders: [String] { chat.settings.localContextOptions.approvedFolders }
    private var recipe: RenewalRecipe { recipes.first { $0.id == pickedID } ?? .builtIn }
    private var working: Bool { operation != nil }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Picker("Workspace", selection: $pane) {
                ForEach(Pane.allCases, id: \.self) { Text($0.rawValue).tag($0) }
            }.pickerStyle(.segmented)
            ScrollView {
                VStack(alignment: .leading, spacing: 15) {
                    switch pane {
                    case .run: runPage
                    case .draft: draftPage
                    case .offline: readinessPage
                    case .translate: translatePage
                    }
                    if !status.isEmpty { Text(status).font(.callout).textSelection(.enabled) }
                    if working {
                        HStack { ProgressView().controlSize(.small); Button("Cancel") { invalidate() } }
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(18)
        .onAppear {
            if !folders.contains(folder) { folder = folders.first ?? "" }
            do { recipes = [.builtIn] + (try RenewalRecipeShelf().load()) }
            catch { status = error.localizedDescription }
        }
        .onChange(of: pane) { invalidate() }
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
            CloudRequestReviewSheet(prepared: review.prepared, staleNotice: nil,
                                    onRefresh: { reviewDraft() },
                                    onSend: { sendDraft(review) },
                                    onCancel: { cloudReview = nil })
        }
        .translationTask(installing, action: Self.prepareLanguages(requested: installing != nil) { result in
            installing = nil
            status = result
        })
    }

    private nonisolated static func prepareLanguages(requested: Bool, complete: @escaping @MainActor @Sendable (String) -> Void) -> @Sendable (TranslationSession) async -> Void {
        { session in
            guard requested else { return }
            do {
                try await session.prepareTranslation()
                let sample = try await session.translate("Thank you.")
                guard sample.targetText.localizedCaseInsensitiveContains("merci") else { throw RecipeError("The sample did not translate as expected. Run the translation check again.") }
                await complete("The sample translated. Test offline readiness before disconnecting.")
            } catch { await complete(error.localizedDescription) }
        }
    }

    @ViewBuilder private var folderPicker: some View {
        if folders.isEmpty {
            Text("Approve a folder in Library to run a recipe on your documents.").foregroundStyle(.secondary)
        } else {
            Picker("Collection folder", selection: $folder) {
                ForEach(folders, id: \.self) { path in Text(path).tag(path) }
            }.disabled(working)
        }
    }

    private var runPage: some View {
        VStack(alignment: .leading, spacing: 12) {
            Picker("Recipe", selection: $pickedID) {
                ForEach(recipes) { Text($0.title).tag($0.id) }
            }.disabled(working)
            folderPicker
            Text("Read the selected folder and show matching passages with their sources.").foregroundStyle(.secondary)
            Button("Run on this Mac") { runRecipe() }
                .disabled(working || !folders.contains(folder))
            if let sources {
                Divider()
                Text("\(sources.count) indexed document\(sources.count == 1 ? "" : "s")").font(.headline)
                if sources.isEmpty { Text("No supported documents were indexed in this folder.") }
                ForEach(sources) { source in
                    VStack(alignment: .leading, spacing: 6) {
                        Text(source.name).font(.headline).textSelection(.enabled)
                        if source.hits.isEmpty {
                            Text(source.hadText ? "No matching clause found in the indexed text." : "No readable passages. Review the original.")
                                .foregroundStyle(.secondary)
                        }
                        ForEach(source.hits) { hit in
                            Button(hit.citation) { citation = hit }.buttonStyle(.link)
                            Text(hit.passage).font(.callout).textSelection(.enabled)
                        }
                    }
                    Divider()
                }
                if !sources.isEmpty {
                    HStack {
                        Button("Save report…") { saveReport(sources) }
                        Button("Find passages with local model") { compare() }
                    }.disabled(working)
                }
                if !commentary.isEmpty {
                    Text("Model-selected passages").font(.headline)
                    Text(commentary).textSelection(.enabled)
                }
            }
        }
    }

    private var draftPage: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Describe a renewal report").font(.headline)
            Text("The cloud receives your brief and a fictional clause. You can inspect the exact request before sending.").foregroundStyle(.secondary)
            TextField("For example, find evergreen clauses and notice requirements", text: $brief, axis: .vertical)
                .textFieldStyle(.roundedBorder).lineLimit(2...6)
                .onChange(of: brief) { draft = nil; cloudReview = nil; invalidate() }
            if let reason = chat.recipeCloudRefusal { Text(reason).foregroundStyle(.secondary) }
            Button("Review request to NEAR…") { reviewDraft() }
                .disabled(working || brief.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || chat.recipeCloudRefusal != nil)
            if let draft {
                Divider()
                Text(draft.title).font(.headline)
                Text("Find passages containing any of these phrases.")
                Text(draft.phrases.joined(separator: " · ")).textSelection(.enabled)
                Button("Save recipe") {
                    do {
                        let shelf = RenewalRecipeShelf()
                        try shelf.save(draft)
                        recipes = [.builtIn] + (try shelf.load())
                        pickedID = draft.id
                        self.draft = nil
                        pane = .run
                    } catch { status = error.localizedDescription }
                }
            }
        }
    }

    private var readinessPage: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Choose what you need offline").font(.headline)
            Text("Document checks use your selected collection. Every job runs on this Mac.").foregroundStyle(.secondary)
            ForEach(Job.allCases, id: \.self) { job in
                Toggle(job.rawValue, isOn: Binding(get: { selectedJobs.contains(job) }, set: { enabled in
                    if enabled { selectedJobs.insert(job) } else { selectedJobs.remove(job) }
                    checks[job] = nil
                })).disabled(working)
                if let result = checks[job] { Text(result).font(.callout).padding(.leading, 22) }
            }
            if !selectedJobs.isDisjoint(with: [.library, .renewal, .model]) { folderPicker }
            if selectedJobs.contains(.renewal) {
                Picker("Recipe to check", selection: $pickedID) {
                    ForEach(recipes) { Text($0.title).tag($0.id) }
                }.disabled(working)
            }
            HStack {
                Button("Test selected jobs") { checkOffline() }.disabled(working || selectedJobs.isEmpty)
                if selectedJobs.contains(.voice) {
                    Button("Prepare English transcription…") {
                        begin {
                            try await WorkspaceOfflineTasks.prepareTranscription()
                            status = "English transcription prepared. Test the sample before disconnecting."
                        }
                    }.disabled(working)
                }
            }
        }
    }

    private var translatePage: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("English to French").font(.headline)
            TextField("English text", text: $english, axis: .vertical)
                .textFieldStyle(.roundedBorder).lineLimit(3...10)
                .onChange(of: english) { invalidate(); french = "" }
            HStack {
                Button("Translate offline") {
                    let input = english
                    begin {
                        let text = try await WorkspaceOfflineTasks.translate(input)
                        try Task.checkCancellation()
                        french = text
                    }
                }.disabled(working || english.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                Button("Prepare languages…") {
                    installing = TranslationSession.Configuration(source: WorkspaceOfflineTasks.english, target: WorkspaceOfflineTasks.french)
                }.disabled(working || installing != nil)
            }
            if !french.isEmpty { Text(french).textSelection(.enabled) }
        }
    }

    private func clearScopedContent() {
        invalidate()
        sources = nil; citation = nil; commentary = ""; cloudReview = nil; draft = nil; checks = [:]
    }

    private func invalidate() {
        runID = UUID()
        operation?.cancel()
        operation = nil
        status = ""
    }

    private func begin(_ work: @escaping @MainActor () async throws -> Void) {
        invalidate()
        let token = runID
        operation = Task {
            defer { if token == runID { operation = nil } }
            do { try await work() }
            catch { if token == runID && !Task.isCancelled { status = error.localizedDescription } }
        }
    }

    private func selectedFolder() throws -> URL {
        let canonicalSelected = LocalFolderRAGIndex.canonicalPath(folder)
        guard !canonicalSelected.isEmpty,
              folders.contains(where: { LocalFolderRAGIndex.canonicalPath($0) == canonicalSelected }) else {
            throw RecipeError("Choose a currently approved folder.")
        }
        return URL(fileURLWithPath: canonicalSelected, isDirectory: true)
    }

    private func runRecipe() {
        sources = nil; commentary = ""
        begin {
            let root = try selectedFolder()
            let selectedRecipe = recipe
            let entries = await Task.detached(priority: .userInitiated) { selectedRecipe.run(in: [root.path]) }.value
            try Task.checkCancellation()
            guard try selectedFolder() == root else { throw CancellationError() }
            sources = entries
        }
    }

    private func compare() {
        begin {
            let root = try selectedFolder()
            let question = "Compare the renewal notice requirements in this collection using Cloak's approved search tool. Give source filenames, quote the relevant clauses, and flag missing or conflicting terms. Search for these phrases: " + recipe.phrases.joined(separator: ", ")
            let answer: String
            if let compareWithAgent {
                answer = try await compareWithAgent(root, question)
            } else {
                answer = try await runWithAgent(root, question)
            }
            try Task.checkCancellation()
            guard try selectedFolder() == root else { throw CancellationError() }
            commentary = answer
        }
    }

    private func saveReport(_ entries: [RenewalRecipe.Source]) {
        guard let approved = try? selectedFolder() else { return }
        let scopedRecipe = recipe
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.plainText]
        panel.nameFieldStringValue = "Renewal review.txt"
        guard panel.runModal() == .OK, let url = panel.url, (try? selectedFolder()) == approved, recipe == scopedRecipe, sources != nil else { return }
        do { try RenewalRecipe.reportText(entries, title: recipe.title).write(to: url, atomically: true, encoding: .utf8) }
        catch { status = error.localizedDescription }
    }

    private func reviewDraft() {
        do { cloudReview = try chat.reviewRecipeBrief(brief) }
        catch { status = error.localizedDescription }
    }

    private func sendDraft(_ review: RecipeCloudReview) {
        cloudReview = nil
        begin {
            let proposal = try await chat.sendReviewedRecipe(review, currentBrief: brief)
            try Task.checkCancellation()
            draft = proposal
        }
    }

    private func checkOffline() {
        checks = [:]
        begin {
            for job in Job.allCases where selectedJobs.contains(job) {
                try Task.checkCancellation()
                checks[job] = "Checking…"
                do {
                    let result: String
                    switch job {
                    case .library, .renewal:
                        let root = try selectedFolder()
                        let selectedRecipe = job == .renewal ? recipe : nil
                        result = try await WorkspaceOfflineTasks.checkDocuments(folder: root, recipe: selectedRecipe)
                        guard try selectedFolder() == root, selectedRecipe == nil || recipe == selectedRecipe else { throw CancellationError() }
                    case .translation: result = try await WorkspaceOfflineTasks.checkTranslation()
                    case .voice: result = try await WorkspaceOfflineTasks.checkTranscription(sample: Bundle.main.url(forResource: "ReadinessVoice", withExtension: "m4a"))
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
                        guard answer.contains(sample.formattedHeader), answer.contains(sample.passage),
                              LocalFolderRAGIndex.isCurrent(hit: sample) else {
                            throw RecipeError("The local model could not identify the sample passage in this collection.")
                        }
                        result = "The local model selected a passage and its original citation."
                    }
                    try Task.checkCancellation()
                    checks[job] = "Ready · \(result)"
                } catch {
                    try Task.checkCancellation()
                    checks[job] = "Needs attention · \(error.localizedDescription)"
                }
            }
        }
    }
}
