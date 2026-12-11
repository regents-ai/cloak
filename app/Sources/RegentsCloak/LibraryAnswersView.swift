import AppKit
import CloakChat
import CloakControl
import PDFKit
import SwiftUI
import UniformTypeIdentifiers

struct LibraryAnswersView: View {
    let chat: Chat
    let openModels: @MainActor () -> Void
    var askAgent: (@MainActor (String, [LocalFolderRAGHit], (@MainActor @Sendable (WorkspaceAnswerStage) -> Void)?, (@MainActor @Sendable (String) -> Void)?) async throws -> WorkspaceGroundedResult)?

    private static let starterPrompts = ["Renewal notice deadlines", "Monthly rent and payment terms", "Deductible and coverage limits"]

    @State private var query = ""; @State private var searchedQuery = ""; @State private var activeQuery = ""
    @State private var hits: [LocalFolderRAGHit] = []; @State private var result: WorkspaceGroundedResult?
    @State private var partialAnswer = ""; @State private var answerStage: WorkspaceAnswerStage?
    @State private var showThinking = false; @State private var message = ""; @State private var messageTone: Tone = .off
    @State private var needsPrivacyShortcut = false; @State private var searching = false; @State private var asking = false
    @State private var indexing = false; @State private var indexReport: LocalFolderRAGIndexReport?
    @State private var pickingFolder = false; @State private var dropTargeted = false; @State private var source: LocalFolderRAGHit?
    @State private var work: Task<Void, Never>?; @State private var indexTask: Task<Void, Never>?

    private var settings: AppSettings { chat.settings }
    private var folders: [String] { settings.localContextOptions.approvedFolders }
    private var trimmedQuery: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var hasSearchedCurrentQuery: Bool { !trimmedQuery.isEmpty && searchedQuery == trimmedQuery }
    private var canSearch: Bool { !folders.isEmpty && !trimmedQuery.isEmpty && !searching && !asking }
    private var canAsk: Bool { canSearch && (askAgent != nil || WorkspaceAnswer.isReady(chat: chat)) }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                headerRow
                WorkspaceModelNotice(chat: chat, externalMessage: "Select a built-in local model in Models so Cloak can enforce folder policy.", showAppleSettings: true, openModels: openModels)
                foldersSection
                if !folders.isEmpty {
                    searchBar; starterPromptBar; statusBanner
                    if searching {
                        HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Searching approved folders…").font(.callout).foregroundStyle(.secondary) }
                    }
                    if asking { streamingCard }
                    else if let result {
                        WorkspaceGroundedAnswerCard(title: "Answer", result: result, showAgentBadge: true, showThinking: $showThinking, copyAccessibilityLabel: "Copy answer and citations") { source = $0 }
                    }
                    passagesSection
                } else {
                    statusBanner; emptyDropCard
                }
            }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
        }
        .fileImporter(isPresented: $pickingFolder, allowedContentTypes: [.folder], allowsMultipleSelection: true) { handlePickedFolders($0) }
        .sheet(item: $source) { LibrarySourceView(hit: $0) }
        .onAppear { reindex(folders: folders) }
        .onChange(of: folders) { resetQueryResults(); source = nil; reindex(folders: folders) }
        .onChange(of: settings.activeProjectProfileID) { resetQueryResults(); source = nil }
        .onChange(of: settings.securityProfile) { resetQueryResults(); source = nil }
        .onChange(of: query) { if trimmedQuery != searchedQuery && trimmedQuery != activeQuery { resetQueryResults() } }
        .onDisappear { work?.cancel(); indexTask?.cancel() }
    }

    private var headerRow: some View {
        HStack(alignment: .center, spacing: 10) {
            Text("Library").font(.title.weight(.semibold))
            if let project = settings.activeProjectProfile {
                StatusPill(project.name, .ready, symbol: "folder.badge.gearshape").accessibilityLabel("Project \(project.name)")
            }
            Spacer()
            WorkspaceModelStatusPill(chat: chat)
            Button("Add Folder…") { pickingFolder = true }
        }
    }

    private var emptyDropCard: some View {
        VStack(spacing: 12) {
            Image(systemName: dropTargeted ? "folder.fill.badge.plus" : "folder.badge.plus")
                .font(.system(size: 34)).foregroundStyle(dropTargeted ? Color.accentColor : .secondary).accessibilityHidden(true)
            Text("No Folders").font(.title3.weight(.semibold))
            Text("Drop a folder of contracts, notes, or PDFs here, or choose Add Folder. Documents stay on this Mac and hidden files such as .env are never indexed.")
                .font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center).frame(maxWidth: 440)
            Button("Add Folder…") { pickingFolder = true }.buttonStyle(.cloakProminent)
                .arrivalPulse(.libraryAddOrSearch, cornerRadius: 8)
        }
        .padding(28).frame(maxWidth: .infinity, minHeight: 240)
        .background(dropTargeted ? Color.accentColor.opacity(0.08) : Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(dropTargeted ? Color.accentColor : Color.secondary.opacity(0.24), style: StrokeStyle(lineWidth: dropTargeted ? 2 : 1, dash: [6, 4])))
        .onDrop(of: [.fileURL], isTargeted: $dropTargeted) { handleDroppedFolders($0) }
    }

    @ViewBuilder private var foldersSection: some View {
        if !folders.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    Text("Folders").font(.subheadline.weight(.semibold)); Spacer()
                    if indexing { StatusPill("Indexing", .working) }
                    else if let stats = indexReport?.stats {
                        let sizeText = CloakByteFormat.string(stats.databaseBytes)
                        let fileWord = stats.fileCount == 1 ? "file" : "files"
                        let passageWord = stats.chunkCount == 1 ? "passage" : "passages"
                        Text("\(stats.fileCount.formatted()) \(fileWord) · \(stats.chunkCount.formatted()) \(passageWord) · \(sizeText)").font(.caption).foregroundStyle(.secondary).monospacedDigit()
                    }
                    Button("Re-index") { reindex(folders: folders) }.controlSize(.small).disabled(indexing || folders.isEmpty)
                }
                VStack(spacing: 4) { ForEach(folders, id: \.self) { folderRow($0) } }
                    .padding(8)
                    .background(dropTargeted ? Color.accentColor.opacity(0.08) : Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(dropTargeted ? Color.accentColor : Color.secondary.opacity(0.24), lineWidth: dropTargeted ? 2 : 1))
                    .onDrop(of: [.fileURL], isTargeted: $dropTargeted) { handleDroppedFolders($0) }
                if let report = indexReport {
                    if report.hasAccessIssues { accessIssuesBanner(report) }
                    else if !indexing && report.stats.fileCount == 0 {
                        Text("No readable files indexed yet. Hidden files (such as .env) and private keys are skipped.").font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
        }
    }

    private func folderRow(_ folderPath: String) -> some View {
        let canonical = LocalFolderRAGIndex.canonicalPath(folderPath)
        let isMissing = indexReport?.missingFolders.contains(canonical) == true
        let isDenied = indexReport?.unreadableFolders.contains(canonical) == true
        let name = URL(filePath: canonical).lastPathComponent
        return HStack(spacing: 8) {
            Image(systemName: isMissing || isDenied ? "exclamationmark.triangle.fill" : "folder")
                .foregroundStyle(isDenied ? .red : (isMissing ? .orange : .secondary)).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(name).font(.callout.weight(.medium))
                Text(abbreviateHomePath(folderPath)).font(.caption2).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
            }
            Spacer(minLength: 8)
            if isDenied {
                StatusPill("No access", .blocked)
                Button("Privacy Settings…", action: openFilesPrivacySettings).controlSize(.small)
            } else if isMissing { StatusPill("Missing", .attention) }
            Button(role: .destructive) { removeFolder(folderPath) } label: { Label("Remove", systemImage: "minus.circle").labelStyle(.iconOnly) }
                .buttonStyle(.borderless).accessibilityLabel("Remove folder \(name)").tip("Remove \(name) from Library")
        }.padding(.vertical, 2)
    }

    @ViewBuilder private func accessIssuesBanner(_ report: LocalFolderRAGIndexReport) -> some View {
        if !report.unreadableFolders.isEmpty {
            let names = report.unreadableFolders.map { URL(filePath: $0).lastPathComponent }.joined(separator: ", ")
            InlineNoticeBanner(text: "Folder permission denied for \(names). Grant access in macOS Privacy & Security or remove the folder.", tone: .blocked) {
                Button("Privacy Settings…", action: openFilesPrivacySettings).controlSize(.small)
            }
        } else if !report.missingFolders.isEmpty {
            InlineNoticeBanner("Folder missing: \(report.missingFolders.map { URL(filePath: $0).lastPathComponent }.joined(separator: ", ")).", tone: .blocked)
        } else if !report.unreadableFiles.isEmpty {
            let n = report.unreadableFiles.count
            InlineNoticeBanner("\(n.formatted()) \(n == 1 ? "file" : "files") could not be read.", tone: .blocked)
        }
    }

    private var searchBar: some View {
        HStack(spacing: 8) {
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary).accessibilityHidden(true)
                TextField("Search or ask about your documents", text: $query).textFieldStyle(.plain).onSubmit(search)
                if !query.isEmpty {
                    Button { query = ""; resetQueryResults() } label: {
                        Label("Clear search", systemImage: "xmark.circle.fill").labelStyle(.iconOnly).foregroundStyle(.secondary)
                    }.buttonStyle(.plain).tip("Clear search")
                }
            }
            .padding(.horizontal, 8).padding(.vertical, 6)
            .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
            .arrivalPulse(.libraryAddOrSearch, cornerRadius: 8)
            Button("Find Passages", action: search).disabled(!canSearch)
                .tip(trimmedQuery.isEmpty ? "Enter a search phrase first." : "Search indexed passages in approved folders.")
            Button("Ask Local Model", action: ask).buttonStyle(.cloakProminent).disabled(!canAsk)
                .tip(trimmedQuery.isEmpty ? "Enter a question first." : (!canAsk ? "Download or enable a built-in Local model (or Apple Intelligence) to answer with citations." : "Answer using citations from your approved folders on this Mac."))
            if searching || asking { Button("Stop", action: cancelWork).keyboardShortcut(.cancelAction) }
        }
    }

    @ViewBuilder private var starterPromptBar: some View {
        if trimmedQuery.isEmpty, (indexReport?.stats.fileCount ?? 0) > 0, !searching, !asking {
            HStack(spacing: 6) {
                Text("Try:").font(.caption).foregroundStyle(.secondary)
                ForEach(Self.starterPrompts, id: \.self) { prompt in
                    Button(prompt) { activeQuery = prompt; query = prompt; search() }.buttonStyle(.cloakPush).controlSize(.small)
                }
                Spacer()
            }
        }
    }

    @ViewBuilder private var statusBanner: some View {
        if !message.isEmpty {
            InlineNoticeBanner(text: message, tone: messageTone) {
                if needsPrivacyShortcut { Button("Privacy Settings…", action: openFilesPrivacySettings).controlSize(.small) }
            }
        }
    }

    private var streamingCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) { Text("Answer").font(.headline); StatusPill(answerStage?.label ?? "Answering", .working); ProgressView().controlSize(.small); Spacer() }
            if !partialAnswer.isEmpty { Text(partialAnswer).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
        }
        .padding(12)
        .background(Color.accentColor.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Color.accentColor.opacity(0.2)))
    }

    @ViewBuilder private var passagesSection: some View {
        if !hits.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text("Passages (\(hits.count))").font(.headline)
                ForEach(hits) { hit in
                    VStack(alignment: .leading, spacing: 5) {
                        Button(hit.formattedHeader) { source = hit }.buttonStyle(.link).font(.callout.weight(.medium))
                        Text(hit.snippet).font(.callout).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .padding(10)
                    .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                }
            }
        } else if hasSearchedCurrentQuery && !searching && !asking && message.isEmpty {
            ContentUnavailableView {
                Label("No Matches", systemImage: "doc.text.magnifyingglass")
            } description: {
                Text("Nothing in approved folders matched “\(searchedQuery)”. Hidden files such as .env and private keys are always excluded.")
            }.frame(maxWidth: .infinity, minHeight: 160)
        }
    }

    // MARK: - Actions

    private func resetQueryResults() {
        work?.cancel(); work = nil; searchedQuery = ""; activeQuery = ""; hits = []; result = nil
        partialAnswer = ""; answerStage = nil; message = ""; needsPrivacyShortcut = false; searching = false; asking = false
    }

    private func cancelWork() { work?.cancel(); work = nil; searching = false; asking = false; answerStage = nil }

    private func handleDroppedFolders(_ providers: [NSItemProvider]) -> Bool {
        let matching = providers.filter { $0.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) }
        guard !matching.isEmpty else { return false }
        for provider in matching {
            provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, _ in
                guard let url = (item as? Data).flatMap({ URL(dataRepresentation: $0, relativeTo: nil) }) ?? (item as? URL) else { return }
                Task { @MainActor in addFolderURLs([url]) }
            }
        }
        return true
    }

    private func handlePickedFolders(_ picked: Result<[URL], Error>) {
        do { addFolderURLs(try picked.get()) } catch { message = error.localizedDescription; messageTone = .blocked }
    }

    private func addFolderURLs(_ urls: [URL]) {
        message = ""; needsPrivacyShortcut = false
        var validPaths: [String] = [], deniedNames: [String] = [], notFolderNames: [String] = []
        for url in urls {
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            let canonical = LocalFolderRAGIndex.canonicalPath(url.path)
            guard !canonical.isEmpty else { continue }
            switch LocalFolderRAGIndex.probeFolderAccess(canonical) {
            case .readable: validPaths.append(canonical)
            case .permissionDenied: deniedNames.append(url.lastPathComponent)
            case .missing, .notDirectory: notFolderNames.append(url.lastPathComponent)
            }
        }
        if !validPaths.isEmpty { saveFolders { ProjectProfile.deduplicatedPaths($0.map(LocalFolderRAGIndex.canonicalPath) + validPaths) } }
        if !deniedNames.isEmpty {
            message = "macOS blocked folder access for \(deniedNames.joined(separator: ", ")). Grant permission in Privacy & Security."
            messageTone = .blocked; needsPrivacyShortcut = true
        } else if !notFolderNames.isEmpty {
            message = "Drop a folder to add it to Library. “\(notFolderNames.joined(separator: ", "))” is not a readable folder."; messageTone = .attention
        }
    }

    private func removeFolder(_ folderPath: String) {
        let target = LocalFolderRAGIndex.canonicalPath(folderPath)
        saveFolders { $0.filter { $0 != folderPath && LocalFolderRAGIndex.canonicalPath($0) != target } }
    }

    private func saveFolders(_ transform: ([String]) -> [String]) {
        if var project = settings.activeProjectProfile { project.approvedFolders = transform(project.approvedFolders); settings.saveProjectProfile(project) }
        else { settings.localApprovedFolders = transform(settings.localApprovedFolders) }
    }

    private func reindex(folders roots: [String]) {
        indexTask?.cancel()
        let canonicalRoots = roots.map(LocalFolderRAGIndex.canonicalPath).filter { !$0.isEmpty }
        indexing = true
        indexTask = Task {
            let report: LocalFolderRAGIndexReport = await Task.detached(priority: .utility) {
                canonicalRoots.isEmpty ? { LocalFolderRAGIndex.shared.clear(); return .empty }() : LocalFolderRAGIndex.shared.indexReport(folders: canonicalRoots)
            }.value
            guard !Task.isCancelled else { return }
            indexReport = report; indexing = false
        }
    }

    private func fetchSearch(query text: String, roots: [String]) async -> (LocalFolderRAGIndexReport, [LocalFolderRAGHit]) {
        await Task.detached(priority: .userInitiated) {
            (LocalFolderRAGIndex.shared.indexReport(folders: roots),
             LocalFolderRAGIndex.shared.search(query: text, folders: roots, refreshIndex: false, includeWikilinkNeighbors: false))
        }.value
    }

    private func search() {
        let text = trimmedQuery
        guard !folders.isEmpty, !text.isEmpty, !searching, !asking else { return }
        resetQueryResults(); activeQuery = text; searching = true; let roots = folders
        work = Task {
            let outcome = await fetchSearch(query: text, roots: roots)
            guard !Task.isCancelled, trimmedQuery == text, folders == roots else { return }
            indexReport = outcome.0; searchedQuery = text; hits = outcome.1; searching = false
            if outcome.1.isEmpty && outcome.0.hasAccessIssues { message = "Check folder access above, then search again."; messageTone = .attention }
        }
    }

    private func ask() {
        let text = trimmedQuery
        guard !folders.isEmpty, !text.isEmpty, !searching, !asking else { return }
        work?.cancel(); message = ""; needsPrivacyShortcut = false; result = nil; partialAnswer = ""; showThinking = false
        let roots = folders, existingHits = hasSearchedCurrentQuery ? hits : nil
        activeQuery = text; asking = true; answerStage = .verifyingSources
        work = Task {
            defer { if !Task.isCancelled { asking = false; searching = false; answerStage = nil } }
            do {
                let reuseValid = if let existingHits {
                    await Task.detached(priority: .userInitiated) { existingHits.allSatisfy { LocalLibraryOriginal.read($0, folders: roots) != nil } }.value
                } else { false }
                guard !Task.isCancelled, trimmedQuery == text, folders == roots else { return }
                let sources: [LocalFolderRAGHit]
                if reuseValid, let existingHits { sources = existingHits }
                else {
                    let refreshed = await fetchSearch(query: text, roots: roots)
                    guard !Task.isCancelled, trimmedQuery == text, folders == roots else { return }
                    indexReport = refreshed.0; searchedQuery = text; hits = refreshed.1; sources = refreshed.1
                }
                guard !sources.isEmpty else { message = "No matching passages found to answer from."; messageTone = .off; return }
                let valid = await Task.detached(priority: .userInitiated) { sources.allSatisfy { LocalLibraryOriginal.read($0, folders: roots) != nil } }.value
                guard !Task.isCancelled, roots == folders else { return }
                guard valid else { hits = []; searchedQuery = ""; message = "A source changed or became unreadable. Re-index and search again."; messageTone = .attention; return }
                let runner = askAgent ?? { q, h, onStage, onPartial in try await WorkspaceAnswer.answer(q, hits: h, chat: chat, onStage: onStage, onPartial: onPartial) }
                let grounded = try await runner(text, sources, { answerStage = $0 }, { partialAnswer = $0 })
                guard !Task.isCancelled, roots == folders else { return }
                result = grounded
            } catch is CancellationError { return }
            catch { guard !Task.isCancelled else { return }; message = error.localizedDescription; messageTone = .blocked }
        }
    }

    private func openFilesPrivacySettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders") { NSWorkspace.shared.open(url) }
    }
}

// MARK: - Shared Workspace Model & Grounded-Answer Components

struct WorkspaceModelStatusPill: View {
    let chat: Chat; var openModels: (() -> Void)? = nil; var inlineActions = false
    var body: some View {
        if chat.settings.externalLocalSelection != nil {
            HStack(spacing: 6) {
                StatusPill("External model", .attention)
                if inlineActions, let openModels { Button("Models…", action: openModels).controlSize(.small) }
            }
        } else if WorkspaceAnswer.usesAppleFoundation(chat: chat) {
            let fm = AppleFoundationEngine.currentStatus()
            if fm.isAvailable { StatusPill("Apple Intelligence", .ready, symbol: "sparkles") }
            else {
                HStack(spacing: 6) {
                    StatusPill("Apple AI: \(fm.pillLabel)", fm == .modelNotReady ? .working : .attention)
                    if inlineActions { Button("Use Cloak Model") { chat.settings.localUseAppleFoundationModels = false }.controlSize(.small) }
                }
            }
        } else if let download = chat.answerDownload {
            switch (download.state, chat.llamaBlock) {
            case (.installed, nil): StatusPill(download.model.label, .ready, symbol: "cpu")
            case (.downloading, _), (.waitingForNetwork, _), (.retrying, _): StatusPill("Downloading", .working)
            case (_, .mac) where !inlineActions: StatusPill("Too large", .attention)
            default:
                HStack(spacing: 6) {
                    StatusPill("Model needed", .attention)
                    if inlineActions, let openModels { Button("Models…", action: openModels).controlSize(.small) }
                }
            }
        } else { StatusPill("No model", .off) }
    }
}

struct WorkspaceModelNotice: View {
    let chat: Chat; let externalMessage: String; var showAppleSettings = false; let openModels: () -> Void
    var body: some View {
        if chat.settings.externalLocalSelection != nil {
            InlineNoticeBanner(text: externalMessage, tone: .attention) { Button("Models…", action: openModels).controlSize(.small) }
        } else if WorkspaceAnswer.usesAppleFoundation(chat: chat) {
            let fm = AppleFoundationEngine.currentStatus()
            if !fm.isAvailable {
                InlineNoticeBanner(text: fm.explanation, tone: .attention) {
                    HStack(spacing: 6) {
                        if showAppleSettings, fm.canOpenSystemSettings {
                            Button("Apple Settings…") {
                                if let url = URL(string: "x-apple.systempreferences:com.apple.Siri-Settings.extension") { NSWorkspace.shared.open(url) }
                            }.controlSize(.small)
                        }
                        Button("Use Cloak Model") { chat.settings.localUseAppleFoundationModels = false }.controlSize(.small)
                    }
                }
            }
        } else if let block = chat.llamaBlock {
            InlineNoticeBanner(text: block.words, tone: .attention) {
                HStack(spacing: 6) {
                    if let download = chat.answerDownload, download.fits, download.state != .installed, !download.isUnderWay {
                        Button("Download") { chat.settings.answerModel = download.model.name; download.start() }
                            .controlSize(.small).buttonStyle(.cloakProminent)
                    }
                    Button("Models…", action: openModels).controlSize(.small)
                }
            }
        }
    }
}

struct WorkspaceGroundedAnswerCard: View {
    let title: String; let result: WorkspaceGroundedResult
    var showAgentBadge = false; var showThinking: Binding<Bool>? = nil
    var copyAccessibilityLabel: String? = nil; let onOpenCitation: (LocalFolderRAGHit) -> Void
    var body: some View {
        let sources = result.displaySources
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text(title).font(.headline)
                StatusPill(result.modelLabel, .ready, symbol: "cpu")
                if showAgentBadge && result.usedAgentSelection { StatusPill("Agent checked", .ready, symbol: "checkmark.shield") }
                Spacer()
                if let copyAccessibilityLabel {
                    CopyActionButton("Copy", text: result.formattedWithCitations).controlSize(.small).accessibilityLabel(copyAccessibilityLabel)
                } else { CopyActionButton("Copy", text: result.formattedWithCitations).controlSize(.small) }
            }
            Text(result.answer).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            if let showThinking, let thinking = result.thinking, !thinking.isEmpty {
                DisclosureGroup("Reasoning", isExpanded: showThinking) {
                    Text(thinking).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading).padding(.top, 4)
                }.font(.caption.weight(.medium))
            }
            if !sources.isEmpty {
                Divider()
                Text(result.citedSources.isEmpty ? "Checked sources" : "Cited sources").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(sources) { entry in
                        Button { onOpenCitation(entry.hit) } label: {
                            HStack(spacing: 6) {
                                Text("[\(entry.number)]").font(.caption.monospacedDigit().weight(.semibold))
                                Text(entry.hit.formattedHeader).font(.caption)
                            }
                        }.buttonStyle(.link).accessibilityLabel("Open citation \(entry.number): \(entry.hit.formattedHeader)")
                    }
                }
            }
        }
        .padding(12)
        .background(Color.green.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Color.green.opacity(0.22)))
    }
}

private struct LoadedLibrarySource: @unchecked Sendable {
    let value: LocalLibraryOriginal?
}

struct LibrarySourceView: View {
    let hit: LocalFolderRAGHit
    @State private var settings = AppSettings.standard
    @State private var loaded: LoadedLibrarySource?
    @Environment(\.dismiss) private var dismiss

    private var verified: LocalLibraryOriginal? { loaded?.value }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    headerPath.frame(minWidth: 140, alignment: .leading)
                    Spacer(minLength: 8)
                    headerActions
                }
                VStack(alignment: .leading, spacing: 8) {
                    headerPath
                    HStack(spacing: 8) {
                        Spacer(minLength: 0)
                        headerActions
                    }
                }
            }
            if loaded == nil {
                ProgressView("Loading source…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                switch verified {
                case .pdf(let doc, let selection): LibraryPDFReader(document: doc, selection: selection)
                case .text(let text, let range): LibraryTextReader(text: text, range: range)
                case nil: ContentUnavailableView("Source Unavailable", systemImage: "doc", description: Text("This file changed or its folder is no longer approved. Search again to refresh the citation."))
                }
            }
        }
        .padding()
        .frame(minWidth: 420, idealWidth: 640, minHeight: 360, idealHeight: 520)
        .dismissOnSheetRequest()
        .task(id: hit.id) {
            loaded = nil
            let target = hit
            let folders = settings.localContextOptions.approvedFolders
            let result = await Task.detached(priority: .userInitiated) {
                LoadedLibrarySource(value: LocalLibraryOriginal.read(target, folders: folders))
            }.value
            guard !Task.isCancelled else { return }
            loaded = result
        }
    }

    private var headerPath: some View {
        Text(hit.formattedHeader)
            .font(.headline)
            .lineLimit(1)
            .truncationMode(.middle)
            .help(hit.formattedHeader)
            .textSelection(.enabled)
    }

    @ViewBuilder private var headerActions: some View {
        if verified != nil {
            CopyActionButton("Copy Excerpt", text: "\(hit.formattedHeader)\n\(hit.passage)").controlSize(.small).fixedSize().layoutPriority(1)
        }
        if let url = hit.sourceURL, verified != nil {
            Button("Reveal in Finder") { NSWorkspace.shared.activateFileViewerSelecting([url]) }.controlSize(.small).fixedSize().layoutPriority(1)
        }
        Button("Done") { dismiss() }.keyboardShortcut(.cancelAction).fixedSize().layoutPriority(1)
    }
}

private struct LibraryPDFReader: NSViewRepresentable {
    let document: PDFDocument; let selection: PDFSelection
    func makeCoordinator() -> Coordinator { Coordinator() }
    final class Coordinator {
        weak var appliedDocument: PDFDocument?
        weak var appliedSelection: PDFSelection?
    }
    func makeNSView(context: Context) -> PDFView {
        let view = PDFView()
        view.autoScales = true
        return view
    }
    func updateNSView(_ view: PDFView, context: Context) {
        guard context.coordinator.appliedDocument !== document || context.coordinator.appliedSelection !== selection else { return }
        context.coordinator.appliedDocument = document
        context.coordinator.appliedSelection = selection
        view.autoScales = true
        view.document = document
        view.setCurrentSelection(selection, animate: false)
        view.go(to: selection)
    }
}

private struct LibraryTextReader: NSViewRepresentable {
    let text: String; let range: NSRange
    @ScaledMetric(relativeTo: .footnote) private var fontSize: CGFloat = NSFont.smallSystemFontSize

    func makeCoordinator() -> Coordinator { Coordinator() }
    final class Coordinator {
        var appliedText: String?
        var appliedRange: NSRange?
        var appliedFontSize: CGFloat?
    }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        if let view = scroll.documentView as? NSTextView {
            view.isEditable = false; view.isRichText = false; view.textContainerInset = NSSize(width: 10, height: 10)
            view.font = .monospacedSystemFont(ofSize: fontSize, weight: .regular)
        }
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? NSTextView else { return }
        let contentChanged = context.coordinator.appliedText != text || context.coordinator.appliedRange != range
        let fontChanged = context.coordinator.appliedFontSize != fontSize
        guard contentChanged || fontChanged else { return }
        context.coordinator.appliedText = text
        context.coordinator.appliedRange = range
        context.coordinator.appliedFontSize = fontSize
        let font = NSFont.monospacedSystemFont(ofSize: fontSize, weight: .regular)
        if !contentChanged, let storage = view.textStorage, storage.length > 0 {
            storage.addAttribute(.font, value: font, range: NSRange(location: 0, length: storage.length))
            view.font = font
            return
        }
        view.isEditable = false
        let attributed = NSMutableAttributedString(string: text, attributes: [
            .font: font,
            .foregroundColor: NSColor.textColor,
        ])
        let loc = min(max(0, range.location), attributed.length)
        let safeRange = NSRange(location: loc, length: min(max(0, range.length), attributed.length - loc))
        if safeRange.length > 0 { attributed.addAttribute(.backgroundColor, value: NSColor.systemYellow.withAlphaComponent(0.28), range: safeRange) }
        view.textStorage?.setAttributedString(attributed); view.setSelectedRange(safeRange); view.scrollRangeToVisible(safeRange)
    }
}
