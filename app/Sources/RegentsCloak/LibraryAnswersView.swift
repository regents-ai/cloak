import AppKit
import CloakChat
import CloakControl
import PDFKit
import SwiftUI
import UniformTypeIdentifiers

struct LibraryAnswersView: View {
    let chat: Chat
    let openModels: @MainActor () -> Void
    var askAgent: (
        @MainActor (
            String,
            [LocalFolderRAGHit],
            (@MainActor @Sendable (WorkspaceAnswerStage) -> Void)?,
            (@MainActor @Sendable (String) -> Void)?
        ) async throws -> WorkspaceGroundedResult
    )?

    private static let starterPrompts: [String] = [
        "Renewal notice deadlines",
        "Monthly rent and payment terms",
        "Deductible and coverage limits",
    ]

    @State private var query = ""
    @State private var searchedQuery = ""
    @State private var activeQuery = ""
    @State private var hits: [LocalFolderRAGHit] = []
    @State private var result: WorkspaceGroundedResult?
    @State private var partialAnswer = ""
    @State private var answerStage: WorkspaceAnswerStage?
    @State private var showThinking = false
    @State private var copiedAnswer = false
    @State private var message = ""
    @State private var messageTone: Tone = .off
    @State private var needsPrivacyShortcut = false
    @State private var searching = false
    @State private var asking = false
    @State private var indexing = false
    @State private var indexReport: LocalFolderRAGIndexReport?
    @State private var pickingFolder = false
    @State private var dropTargeted = false
    @State private var source: LocalFolderRAGHit?
    @State private var work: Task<Void, Never>?
    @State private var indexTask: Task<Void, Never>?

    private var settings: AppSettings { chat.settings }
    private var folders: [String] { settings.localContextOptions.approvedFolders }
    private var trimmedQuery: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var hasSearchedCurrentQuery: Bool { !trimmedQuery.isEmpty && searchedQuery == trimmedQuery }
    private var isModelReady: Bool { WorkspaceAnswer.isReady(chat: chat) }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                headerRow
                modelNotice
                foldersSection
                if !folders.isEmpty {
                    searchBar
                    starterPromptBar
                    statusBanner
                    if searching {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small)
                            Text("Searching approved folders…")
                                .font(.callout)
                                .foregroundStyle(.secondary)
                        }
                    }
                    if asking {
                        streamingCard
                    } else if let result {
                        answerCard(result)
                    }
                    passagesSection
                } else {
                    statusBanner
                    emptyDropCard
                }
            }
            .padding(18)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .fileImporter(isPresented: $pickingFolder, allowedContentTypes: [.folder], allowsMultipleSelection: true) { picked in
            handlePickedFolders(picked)
        }
        .sheet(item: $source) { LibrarySourceView(hit: $0) }
        .onAppear { reindex(folders: folders) }
        .onChange(of: folders) {
            resetQueryResults()
            source = nil
            reindex(folders: folders)
        }
        .onChange(of: settings.activeProjectProfileID) {
            resetQueryResults()
            source = nil
        }
        .onChange(of: settings.securityProfile) {
            resetQueryResults()
            source = nil
        }
        .onChange(of: query) {
            if trimmedQuery != searchedQuery && trimmedQuery != activeQuery {
                resetQueryResults()
            }
        }
        .onDisappear {
            work?.cancel()
            indexTask?.cancel()
        }
    }

    // MARK: - Sections

    private var headerRow: some View {
        HStack(alignment: .center, spacing: 10) {
            Text("Library")
                .font(.title.weight(.semibold))
            if let project = settings.activeProjectProfile {
                StatusPill(project.name, .ready, symbol: "folder.badge.gearshape")
                    .accessibilityLabel("Project \(project.name)")
            }
            Spacer()
            modelStatusPill
            Button("Add Folder…") { pickingFolder = true }
        }
    }

    private var emptyDropCard: some View {
        VStack(spacing: 12) {
            Image(systemName: dropTargeted ? "folder.fill.badge.plus" : "folder.badge.plus")
                .font(.system(size: 34))
                .foregroundStyle(dropTargeted ? Color.accentColor : .secondary)
                .accessibilityHidden(true)
            Text("No Folders")
                .font(.title3.weight(.semibold))
            Text("Drop a folder of contracts, notes, or PDFs here, or choose Add Folder. Documents stay on this Mac and hidden files such as .env are never indexed.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 440)
            Button("Add Folder…") { pickingFolder = true }
                .buttonStyle(.borderedProminent)
        }
        .padding(28)
        .frame(maxWidth: .infinity, minHeight: 240)
        .background(
            dropTargeted ? Color.accentColor.opacity(0.08) : Color(nsColor: .controlBackgroundColor),
            in: RoundedRectangle(cornerRadius: 12)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12)
                .strokeBorder(
                    dropTargeted ? Color.accentColor : Color.secondary.opacity(0.24),
                    style: StrokeStyle(lineWidth: dropTargeted ? 2 : 1, dash: [6, 4])
                )
        )
        .onDrop(of: [.fileURL], isTargeted: $dropTargeted) { providers in
            handleDroppedFolders(providers)
        }
    }

    @ViewBuilder
    private var modelStatusPill: some View {
        if settings.externalLocalSelection != nil {
            StatusPill("External model", .attention)
        } else if WorkspaceAnswer.usesAppleFoundation(chat: chat) {
            let fmStatus = AppleFoundationEngine.currentStatus()
            if fmStatus.isAvailable {
                StatusPill("Apple Intelligence", .ready, symbol: "sparkles")
            } else {
                StatusPill("Apple AI: \(fmStatus.pillLabel)", fmStatus == .modelNotReady ? .working : .attention)
            }
        } else if let download = chat.answerDownload {
            switch (download.state, chat.llamaBlock) {
            case (.installed, nil):
                StatusPill(download.model.label, .ready, symbol: "cpu")
            case (.downloading, _), (.waitingForNetwork, _), (.retrying, _):
                StatusPill("Downloading", .working)
            case (_, .mac):
                StatusPill("Too large", .attention)
            default:
                StatusPill("Model needed", .attention)
            }
        } else {
            StatusPill("No model", .off)
        }
    }

    @ViewBuilder
    private var modelNotice: some View {
        if settings.externalLocalSelection != nil {
            HStack(spacing: 10) {
                Text("Select a built-in local model in Models so Cloak can enforce folder policy.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Button("Models…", action: openModels)
                    .controlSize(.small)
            }
            .padding(10)
            .background(Color.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
        } else if WorkspaceAnswer.usesAppleFoundation(chat: chat) {
            let fmStatus = AppleFoundationEngine.currentStatus()
            if !fmStatus.isAvailable {
                HStack(spacing: 10) {
                    Text(fmStatus.explanation)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Spacer()
                    if fmStatus.canOpenSystemSettings {
                        Button("Apple Settings…") {
                            if let url = URL(string: "x-apple.systempreferences:com.apple.Siri-Settings.extension") {
                                NSWorkspace.shared.open(url)
                            }
                        }
                        .controlSize(.small)
                    }
                    Button("Use Cloak Model") {
                        settings.localUseAppleFoundationModels = false
                    }
                    .controlSize(.small)
                }
                .padding(10)
                .background(Color.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
            }
        } else if let block = chat.llamaBlock {
            HStack(spacing: 10) {
                Text(block.words)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                if let download = chat.answerDownload, download.fits, download.state != .installed, !download.isUnderWay {
                    Button("Download") {
                        chat.settings.answerModel = download.model.name
                        download.start()
                    }
                    .controlSize(.small)
                    .buttonStyle(.borderedProminent)
                }
                Button("Models…", action: openModels)
                    .controlSize(.small)
            }
            .padding(10)
            .background(Color.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
        }
    }

    @ViewBuilder
    private var foldersSection: some View {
        if !folders.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    Text("Folders")
                        .font(.subheadline.weight(.semibold))
                    Spacer()
                    if indexing {
                        StatusPill("Indexing", .working)
                    } else if let stats = indexReport?.stats {
                        let sizeText = ByteCountFormatter.string(fromByteCount: stats.databaseBytes, countStyle: .file)
                        Text("\(stats.fileCount) files · \(stats.chunkCount) passages · \(sizeText)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                    }
                    Button("Re-index") { reindex(folders: folders) }
                        .controlSize(.small)
                        .disabled(indexing || folders.isEmpty)
                }

                VStack(spacing: 4) {
                    ForEach(folders, id: \.self) { folderPath in
                        folderRow(folderPath)
                    }
                }
                .padding(8)
                .background(
                    dropTargeted ? Color.accentColor.opacity(0.08) : Color(nsColor: .controlBackgroundColor),
                    in: RoundedRectangle(cornerRadius: 8)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 8)
                        .strokeBorder(dropTargeted ? Color.accentColor : Color.secondary.opacity(0.24), lineWidth: dropTargeted ? 2 : 1)
                )
                .onDrop(of: [.fileURL], isTargeted: $dropTargeted) { providers in
                    handleDroppedFolders(providers)
                }

                if let report = indexReport {
                    if report.hasAccessIssues {
                        accessIssuesBanner(report)
                    } else if !indexing && report.stats.fileCount == 0 {
                        Text("No readable files indexed yet. Hidden files (such as .env) and private keys are skipped.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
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
                .foregroundStyle(isDenied ? .red : (isMissing ? .orange : .secondary))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(name)
                    .font(.callout.weight(.medium))
                Text(abbreviateHomePath(folderPath))
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            Spacer(minLength: 8)
            if isDenied {
                StatusPill("No access", .blocked)
                Button("Privacy Settings…", action: openFilesPrivacySettings)
                    .controlSize(.small)
            } else if isMissing {
                StatusPill("Missing", .attention)
            }
            Button(role: .destructive) {
                removeFolder(folderPath)
            } label: {
                Label("Remove", systemImage: "minus.circle")
                    .labelStyle(.iconOnly)
            }
            .buttonStyle(.borderless)
            .accessibilityLabel("Remove folder \(name)")
            .tip("Remove \(name) from Library")
        }
        .padding(.vertical, 2)
    }

    private func accessIssuesBanner(_ report: LocalFolderRAGIndexReport) -> some View {
        HStack(alignment: .center, spacing: 8) {
            if !report.unreadableFolders.isEmpty {
                let names = report.unreadableFolders.map { URL(filePath: $0).lastPathComponent }.joined(separator: ", ")
                Text("Folder permission denied for \(names). Grant access in macOS Privacy & Security or remove the folder.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Button("Privacy Settings…", action: openFilesPrivacySettings)
                    .controlSize(.small)
            } else if !report.missingFolders.isEmpty {
                let names = report.missingFolders.map { URL(filePath: $0).lastPathComponent }.joined(separator: ", ")
                Text("Folder missing: \(names).")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } else if !report.unreadableFiles.isEmpty {
                Text("\(report.unreadableFiles.count) file(s) could not be read.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.red.opacity(0.07), in: RoundedRectangle(cornerRadius: 8))
    }

    private var searchBar: some View {
        HStack(spacing: 8) {
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass")
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                TextField("Search or ask about your documents", text: $query)
                    .textFieldStyle(.plain)
                    .onSubmit(search)
                if !query.isEmpty {
                    Button {
                        query = ""
                        resetQueryResults()
                    } label: {
                        Label("Clear search", systemImage: "xmark.circle.fill")
                            .labelStyle(.iconOnly)
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                    .tip("Clear search")
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 6)
            .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))

            Button("Find Passages", action: search)
                .disabled(!canSearch)

            Button("Ask Local Model", action: ask)
                .buttonStyle(.borderedProminent)
                .disabled(!canAsk)

            if searching || asking {
                Button("Stop", action: cancelWork)
                    .keyboardShortcut(.cancelAction)
            }
        }
    }

    @ViewBuilder
    private var starterPromptBar: some View {
        if trimmedQuery.isEmpty, (indexReport?.stats.fileCount ?? 0) > 0, !searching, !asking {
            HStack(spacing: 6) {
                Text("Try:")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                ForEach(Self.starterPrompts, id: \.self) { prompt in
                    Button(prompt) {
                        activeQuery = prompt
                        query = prompt
                        search()
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }
                Spacer()
            }
        }
    }

    @ViewBuilder
    private var statusBanner: some View {
        if !message.isEmpty {
            HStack(spacing: 8) {
                StatusPill(
                    messageTone == .blocked ? "Error" : (messageTone == .attention ? "Notice" : "Info"),
                    messageTone
                )
                Text(message)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
                Spacer()
                if needsPrivacyShortcut {
                    Button("Privacy Settings…", action: openFilesPrivacySettings)
                        .controlSize(.small)
                }
            }
            .padding(10)
            .background(messageTone.color.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
        }
    }

    private var streamingCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text("Answer")
                    .font(.headline)
                StatusPill(answerStage?.label ?? "Answering", .working)
                ProgressView()
                    .controlSize(.small)
                Spacer()
            }
            if !partialAnswer.isEmpty {
                Text(partialAnswer)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(12)
        .background(Color.accentColor.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Color.accentColor.opacity(0.2)))
    }

    private func answerCard(_ result: WorkspaceGroundedResult) -> some View {
        let sourcesToShow = result.displaySources
        let sourceHeading = result.citedSources.isEmpty ? "Checked sources" : "Cited sources"
        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text("Answer")
                    .font(.headline)
                StatusPill(result.modelLabel, .ready, symbol: "cpu")
                if result.usedAgentSelection {
                    StatusPill("Agent checked", .ready, symbol: "checkmark.shield")
                }
                Spacer()
                Button {
                    Clipboard.copy(result.formattedWithCitations)
                    copiedAnswer = true
                    Task {
                        try? await Task.sleep(for: .seconds(1.5))
                        copiedAnswer = false
                    }
                } label: {
                    Label(copiedAnswer ? "Copied" : "Copy", systemImage: copiedAnswer ? "checkmark" : "doc.on.doc")
                }
                .controlSize(.small)
                .accessibilityLabel("Copy answer and citations")
            }

            Text(result.answer)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)

            if let thinking = result.thinking, !thinking.isEmpty {
                DisclosureGroup("Reasoning", isExpanded: $showThinking) {
                    Text(thinking)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.top, 4)
                }
                .font(.caption.weight(.medium))
            }

            if !sourcesToShow.isEmpty {
                Divider()
                Text(sourceHeading)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(sourcesToShow) { entry in
                        Button {
                            source = entry.hit
                        } label: {
                            HStack(spacing: 6) {
                                Text("[\(entry.number)]")
                                    .font(.caption.monospacedDigit().weight(.semibold))
                                Text(entry.hit.formattedHeader)
                                    .font(.caption)
                            }
                        }
                        .buttonStyle(.link)
                        .accessibilityLabel("Open citation \(entry.number): \(entry.hit.formattedHeader)")
                    }
                }
            }
        }
        .padding(12)
        .background(Color.green.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Color.green.opacity(0.22)))
    }

    @ViewBuilder
    private var passagesSection: some View {
        if !hits.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text("Passages (\(hits.count))")
                    .font(.headline)
                ForEach(hits) { hit in
                    VStack(alignment: .leading, spacing: 5) {
                        Button(hit.formattedHeader) { source = hit }
                            .buttonStyle(.link)
                            .font(.callout.weight(.medium))
                        Text(hit.snippet)
                            .font(.callout)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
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
            }
            .frame(maxWidth: .infinity, minHeight: 160)
        }
    }

    // MARK: - Actions

    private var canSearch: Bool {
        !folders.isEmpty && !trimmedQuery.isEmpty && !searching && !asking
    }

    private var canAsk: Bool {
        !folders.isEmpty && !trimmedQuery.isEmpty && !searching && !asking && (askAgent != nil || isModelReady)
    }

    private func resetQueryResults() {
        work?.cancel()
        work = nil
        searchedQuery = ""
        activeQuery = ""
        hits = []
        result = nil
        partialAnswer = ""
        answerStage = nil
        copiedAnswer = false
        message = ""
        needsPrivacyShortcut = false
        searching = false
        asking = false
    }

    private func cancelWork() {
        work?.cancel()
        work = nil
        searching = false
        asking = false
        answerStage = nil
    }

    private func handleDroppedFolders(_ providers: [NSItemProvider]) -> Bool {
        let matching = providers.filter { $0.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) }
        guard !matching.isEmpty else { return false }
        for provider in matching {
            provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, _ in
                let url: URL?
                if let data = item as? Data {
                    url = URL(dataRepresentation: data, relativeTo: nil)
                } else if let direct = item as? URL {
                    url = direct
                } else {
                    url = nil
                }
                guard let url else { return }
                Task { @MainActor in
                    addFolderURLs([url])
                }
            }
        }
        return true
    }

    private func handlePickedFolders(_ picked: Result<[URL], Error>) {
        do {
            addFolderURLs(try picked.get())
        } catch {
            message = error.localizedDescription
            messageTone = .blocked
        }
    }

    private func addFolderURLs(_ urls: [URL]) {
        message = ""
        needsPrivacyShortcut = false
        var validPaths: [String] = []
        var deniedNames: [String] = []
        var notFolderNames: [String] = []

        for url in urls {
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            let canonical = LocalFolderRAGIndex.canonicalPath(url.path)
            guard !canonical.isEmpty else { continue }
            switch LocalFolderRAGIndex.probeFolderAccess(canonical) {
            case .readable:
                validPaths.append(canonical)
            case .permissionDenied:
                deniedNames.append(url.lastPathComponent)
            case .missing, .notDirectory:
                notFolderNames.append(url.lastPathComponent)
            }
        }
        if !validPaths.isEmpty {
            saveFolders { current in
                ProjectProfile.deduplicatedPaths(current.map(LocalFolderRAGIndex.canonicalPath) + validPaths)
            }
        }
        if !deniedNames.isEmpty {
            let joined = deniedNames.joined(separator: ", ")
            message = "macOS blocked folder access for \(joined). Grant permission in Privacy & Security."
            messageTone = .blocked
            needsPrivacyShortcut = true
        } else if !notFolderNames.isEmpty {
            let joined = notFolderNames.joined(separator: ", ")
            message = "Drop a folder to add it to Library. “\(joined)” is not a readable folder."
            messageTone = .attention
        }
    }

    private func removeFolder(_ folderPath: String) {
        let targetCanonical = LocalFolderRAGIndex.canonicalPath(folderPath)
        saveFolders { current in
            current.filter {
                $0 != folderPath && LocalFolderRAGIndex.canonicalPath($0) != targetCanonical
            }
        }
    }

    private func saveFolders(_ transform: ([String]) -> [String]) {
        if var project = settings.activeProjectProfile {
            project.approvedFolders = transform(project.approvedFolders)
            settings.saveProjectProfile(project)
        } else {
            settings.localApprovedFolders = transform(settings.localApprovedFolders)
        }
    }

    private func reindex(folders roots: [String]) {
        indexTask?.cancel()
        let canonicalRoots = roots.map(LocalFolderRAGIndex.canonicalPath).filter { !$0.isEmpty }
        guard !canonicalRoots.isEmpty else {
            indexing = true
            indexTask = Task {
                await Task.detached(priority: .utility) { LocalFolderRAGIndex.shared.clear() }.value
                guard !Task.isCancelled else { return }
                indexReport = .empty
                indexing = false
            }
            return
        }
        indexing = true
        indexTask = Task {
            let report = await Task.detached(priority: .utility) {
                LocalFolderRAGIndex.shared.indexReport(folders: canonicalRoots)
            }.value
            guard !Task.isCancelled else { return }
            indexReport = report
            indexing = false
        }
    }

    private func search() {
        let text = trimmedQuery
        guard !folders.isEmpty, !text.isEmpty, !searching, !asking else { return }
        resetQueryResults()
        activeQuery = text
        searching = true
        let roots = folders
        work = Task {
            let outcome = await Task.detached(priority: .userInitiated) {
                let report = LocalFolderRAGIndex.shared.indexReport(folders: roots)
                let found = LocalFolderRAGIndex.shared.search(
                    query: text,
                    folders: roots,
                    refreshIndex: false,
                    includeWikilinkNeighbors: false
                )
                return (report, found)
            }.value
            guard !Task.isCancelled, trimmedQuery == text, folders == roots else { return }
            indexReport = outcome.0
            searchedQuery = text
            hits = outcome.1
            searching = false
            if outcome.1.isEmpty && outcome.0.hasAccessIssues {
                message = "Check folder access above, then search again."
                messageTone = .attention
            }
        }
    }

    private func ask() {
        let text = trimmedQuery
        guard !folders.isEmpty, !text.isEmpty, !searching, !asking else { return }
        work?.cancel()
        message = ""
        needsPrivacyShortcut = false
        result = nil
        partialAnswer = ""
        showThinking = false
        let roots = folders
        let existingHits = hasSearchedCurrentQuery ? hits : nil
        activeQuery = text
        asking = true
        answerStage = .verifyingSources
        work = Task {
            defer {
                if !Task.isCancelled {
                    asking = false
                    searching = false
                    answerStage = nil
                }
            }
            do {
                var sources: [LocalFolderRAGHit]
                if let existingHits {
                    let stillValid = await Task.detached(priority: .userInitiated) {
                        existingHits.allSatisfy { LocalLibraryOriginal.read($0, folders: roots) != nil }
                    }.value
                    guard !Task.isCancelled, trimmedQuery == text, folders == roots else { return }
                    if stillValid {
                        sources = existingHits
                    } else {
                        // A document changed on disk since the last search; refresh approved roots once.
                        let refreshed = await Task.detached(priority: .userInitiated) {
                            let report = LocalFolderRAGIndex.shared.indexReport(folders: roots)
                            let found = LocalFolderRAGIndex.shared.search(
                                query: text,
                                folders: roots,
                                refreshIndex: false,
                                includeWikilinkNeighbors: false
                            )
                            return (report, found)
                        }.value
                        guard !Task.isCancelled, trimmedQuery == text, folders == roots else { return }
                        indexReport = refreshed.0
                        searchedQuery = text
                        hits = refreshed.1
                        sources = refreshed.1
                    }
                } else {
                    let refreshed = await Task.detached(priority: .userInitiated) {
                        let report = LocalFolderRAGIndex.shared.indexReport(folders: roots)
                        let found = LocalFolderRAGIndex.shared.search(
                            query: text,
                            folders: roots,
                            refreshIndex: false,
                            includeWikilinkNeighbors: false
                        )
                        return (report, found)
                    }.value
                    guard !Task.isCancelled, trimmedQuery == text, folders == roots else { return }
                    indexReport = refreshed.0
                    searchedQuery = text
                    hits = refreshed.1
                    sources = refreshed.1
                }

                guard !sources.isEmpty else {
                    message = "No matching passages found to answer from."
                    messageTone = .off
                    return
                }

                let valid = await Task.detached(priority: .userInitiated) {
                    sources.allSatisfy { LocalLibraryOriginal.read($0, folders: roots) != nil }
                }.value
                guard !Task.isCancelled, roots == folders else { return }
                guard valid else {
                    hits = []
                    searchedQuery = ""
                    message = "A source changed or became unreadable. Re-index and search again."
                    messageTone = .attention
                    return
                }

                let runner = askAgent ?? { question, passedHits, onStage, onPartial in
                    try await WorkspaceAnswer.answer(
                        question,
                        hits: passedHits,
                        chat: chat,
                        onStage: onStage,
                        onPartial: onPartial
                    )
                }
                let grounded = try await runner(
                    text,
                    sources,
                    { stage in answerStage = stage },
                    { partial in partialAnswer = partial }
                )
                guard !Task.isCancelled, roots == folders else { return }
                result = grounded
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled else { return }
                message = error.localizedDescription
                messageTone = .blocked
            }
        }
    }

    private func openFilesPrivacySettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders") {
            NSWorkspace.shared.open(url)
        }
    }
}

struct LibrarySourceView: View {
    let hit: LocalFolderRAGHit
    @State private var settings = AppSettings.standard
    @State private var copiedExcerpt = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let verified = LocalLibraryOriginal.read(hit, folders: settings.localContextOptions.approvedFolders)
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Text(hit.formattedHeader)
                    .font(.headline)
                    .textSelection(.enabled)
                Spacer()
                if verified != nil {
                    Button {
                        Clipboard.copy("\(hit.formattedHeader)\n\(hit.passage)")
                        copiedExcerpt = true
                        Task {
                            try? await Task.sleep(for: .seconds(1.5))
                            copiedExcerpt = false
                        }
                    } label: {
                        Label(copiedExcerpt ? "Copied" : "Copy Excerpt", systemImage: copiedExcerpt ? "checkmark" : "doc.on.doc")
                    }
                    .controlSize(.small)
                }
                if let url = hit.sourceURL, verified != nil {
                    Button("Reveal in Finder") {
                        NSWorkspace.shared.activateFileViewerSelecting([url])
                    }
                    .controlSize(.small)
                }
                Button("Done") { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }
            switch verified {
            case .pdf(let doc, let selection):
                LibraryPDFReader(document: doc, selection: selection)
            case .text(let text, let range):
                LibraryTextReader(text: text, range: range)
            case nil:
                ContentUnavailableView(
                    "Source Unavailable",
                    systemImage: "doc",
                    description: Text("This file changed or its folder is no longer approved. Search again to refresh the citation.")
                )
            }
        }
        .padding()
        .frame(minWidth: 560, minHeight: 420)
    }
}

private struct LibraryPDFReader: NSViewRepresentable {
    let document: PDFDocument
    let selection: PDFSelection
    func makeNSView(context: Context) -> PDFView { PDFView() }
    func updateNSView(_ view: PDFView, context: Context) {
        view.autoScales = true
        view.document = document
        view.setCurrentSelection(selection, animate: false)
        view.go(to: selection)
    }
}

private struct LibraryTextReader: NSViewRepresentable {
    let text: String
    let range: NSRange
    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        if let view = scroll.documentView as? NSTextView {
            view.isEditable = false
            view.isRichText = false
            view.textContainerInset = NSSize(width: 10, height: 10)
            view.font = NSFont.monospacedSystemFont(ofSize: NSFont.smallSystemFontSize, weight: .regular)
        }
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? NSTextView else { return }
        view.isEditable = false
        let attributed = NSMutableAttributedString(
            string: text,
            attributes: [
                .font: NSFont.monospacedSystemFont(ofSize: NSFont.smallSystemFontSize, weight: .regular),
                .foregroundColor: NSColor.textColor,
            ]
        )
        let clampedLocation = min(max(0, range.location), attributed.length)
        let clampedLength = min(max(0, range.length), attributed.length - clampedLocation)
        let safeRange = NSRange(location: clampedLocation, length: clampedLength)
        if safeRange.length > 0 {
            attributed.addAttribute(
                .backgroundColor,
                value: NSColor.systemYellow.withAlphaComponent(0.28),
                range: safeRange
            )
        }
        view.textStorage?.setAttributedString(attributed)
        view.setSelectedRange(safeRange)
        view.scrollRangeToVisible(safeRange)
    }
}
