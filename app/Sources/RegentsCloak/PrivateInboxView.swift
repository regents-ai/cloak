import AppKit
import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI
import UniformTypeIdentifiers

/// Unified Private Inbox for incoming notes, clipboard clips, dropped PDFs/images/documents
/// (with local Vision OCR and text extraction), and offline Voice Notes. Everything stays
/// strictly on this Mac and enters Portable AI Profile, Memory, or Library only when reviewed.
struct PrivateInboxView: View {
    let chat: Chat
    let openInChat: @MainActor (String) -> Void
    let openAIProfile: @MainActor () -> Void
    let openModels: @MainActor () -> Void

    private enum Mode: String, CaseIterable, Identifiable {
        case captures = "Captures"
        case voice = "Voice"
        var id: Self { self }
    }

    private enum Filter: String, CaseIterable, Identifiable {
        case inbox = "Inbox"
        case triaged = "Triaged"
        case archived = "Archived"
        case all = "All"
        var id: Self { self }
    }

    @State private var mode: Mode = .captures
    @State private var filter: Filter = .inbox
    @State private var items: [PrivateInboxItem] = []
    @State private var searchQuery = ""
    @State private var draftTitle = ""
    @State private var draftBody = ""
    @State private var isDropTargeted = false
    @State private var isImportingFile = false
    @State private var extractingItemID: UUID?
    @State private var expandedIDs: Set<UUID> = []
    @State private var stagingItem: PrivateInboxItem?
    @State private var memoryItem: PrivateInboxItem?
    @State private var statusBanner: String?
    @State private var errorBanner: String?

    private var approvedFolders: [String] {
        chat.settings.localContextOptions.approvedFolders
    }

    private var filteredItems: [PrivateInboxItem] {
        let byStatus: [PrivateInboxItem] = switch filter {
        case .inbox: items.filter { $0.status == .inbox }
        case .triaged: items.filter { $0.status == .triaged }
        case .archived: items.filter { $0.status == .archived }
        case .all: items
        }
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !query.isEmpty else { return byStatus }
        let terms = query.split(whereSeparator: \.isWhitespace).map(String.init)
        return byStatus.filter { item in
            let haystack = "\(item.title)\n\(item.body)\n\(item.sourceName ?? "")".lowercased()
            return terms.allSatisfy { haystack.contains($0) }
        }
    }

    private var inboxPendingCount: Int {
        items.count { $0.status == .inbox }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            headerBar
            Divider()
            switch mode {
            case .captures:
                capturesContent
            case .voice:
                VoiceNotesView(
                    supervisor: chat.supervisor,
                    downloads: chat.downloads,
                    openInChat: openInChat,
                    openModels: openModels
                )
                .formStyle(.grouped)
            }
        }
        .onAppear { reloadItems() }
        .onReceive(NotificationCenter.default.publisher(for: KnowledgeSnapshotCoordinator.notification)) { _ in
            reloadItems()
        }
        .sheet(item: $stagingItem) { item in
            StageInboxToProfileSheet(item: item) { category, text in
                stageManualProfile(item: item, category: category, text: text)
            }
        }
        .sheet(item: $memoryItem) { item in
            AppendInboxToMemorySheet(item: item) { line in
                appendToMemory(item: item, line: line)
            }
        }
    }

    // MARK: - Header

    private var headerBar: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Text("Private Inbox")
                        .font(.title.weight(.semibold))
                    StatusPill("Local only", .ready, symbol: "lock.fill")
                    if inboxPendingCount > 0 {
                        StatusPill("\(inboxPendingCount) to triage", .attention)
                    }
                }
                Text("Capture notes, clipboard text, screenshots, PDFs, or voice memos locally, then promote useful facts to your Profile, Memory, or Library.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Picker("Inbox mode", selection: $mode) {
                ForEach(Mode.allCases) { tab in
                    Text(tab.rawValue).tag(tab)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .frame(width: 190)
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 14)
    }

    // MARK: - Captures Body

    private var capturesContent: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                quickCaptureCard

                if let statusBanner {
                    HStack(spacing: 8) {
                        Image(systemName: "checkmark.circle.fill")
                            .foregroundStyle(.green)
                            .accessibilityHidden(true)
                        Text(statusBanner)
                            .font(.caption)
                        Spacer()
                        Button("Open AI Profile", action: openAIProfile)
                            .controlSize(.small)
                        Button {
                            self.statusBanner = nil
                        } label: {
                            Label("Dismiss notice", systemImage: "xmark")
                                .labelStyle(.iconOnly)
                        }
                        .buttonStyle(.borderless)
                    }
                    .padding(10)
                    .background(Color.green.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
                }

                if let errorBanner {
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.orange)
                            .accessibilityHidden(true)
                        Text(errorBanner)
                            .font(.caption)
                        Spacer()
                        Button {
                            self.errorBanner = nil
                        } label: {
                            Label("Dismiss error", systemImage: "xmark")
                                .labelStyle(.iconOnly)
                        }
                        .buttonStyle(.borderless)
                    }
                    .padding(10)
                    .background(Color.orange.opacity(0.10), in: RoundedRectangle(cornerRadius: 8))
                }

                filterRow

                if filteredItems.isEmpty {
                    emptyState
                } else {
                    VStack(spacing: 10) {
                        ForEach(filteredItems) { item in
                            itemCard(item)
                        }
                    }
                }
            }
            .padding(18)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private var quickCaptureCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Quick Capture")
                    .font(.headline)
                Spacer()
                Button {
                    pasteFromClipboard()
                } label: {
                    Label("Paste Clipboard", systemImage: "doc.on.clipboard")
                }
                .controlSize(.small)

                Button {
                    importLocalFiles()
                } label: {
                    Label(isImportingFile ? "Extracting…" : "Import File / Image / PDF…", systemImage: "doc.badge.plus")
                }
                .controlSize(.small)
                .disabled(isImportingFile)
            }

            TextField("Title (optional)", text: $draftTitle)
                .textFieldStyle(.roundedBorder)

            TextEditor(text: $draftBody)
                .font(.body)
                .frame(minHeight: 74, maxHeight: 130)
                .padding(6)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                .accessibilityLabel("Inbox note text")

            HStack(spacing: 8) {
                Text("Drop a PDF, screenshot, Markdown note, or text file here for local OCR and extraction.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Button("Save to Inbox") {
                    saveDraftNote()
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .disabled(draftBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(12)
        .background(
            isDropTargeted ? Color.accentColor.opacity(0.08) : Color(nsColor: .controlBackgroundColor),
            in: RoundedRectangle(cornerRadius: 10)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 10)
                .strokeBorder(
                    isDropTargeted ? Color.accentColor : Color.secondary.opacity(0.25),
                    style: StrokeStyle(lineWidth: isDropTargeted ? 2 : 1, dash: isDropTargeted ? [6, 4] : [])
                )
        )
        .onDrop(of: [.fileURL], isTargeted: $isDropTargeted) { providers in
            handleDroppedProviders(providers)
            return true
        }
    }

    private var filterRow: some View {
        HStack(spacing: 10) {
            Picker("Filter", selection: $filter) {
                ForEach(Filter.allCases) { f in
                    Text(f.rawValue).tag(f)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .frame(width: 280)

            Spacer()

            TextField("Search inbox", text: $searchQuery)
                .textFieldStyle(.roundedBorder)
                .frame(maxWidth: 240)
        }
    }

    private var emptyState: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(items.isEmpty ? "Private Inbox is empty." : "No items match this filter.")
                .font(.callout.weight(.medium))
            Text("Incoming captures stay private on this Mac and never enter shared agent context until you promote them.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
    }

    private func itemCard(_ item: PrivateInboxItem) -> some View {
        let isExpanded = expandedIDs.contains(item.id)
        let isExtracting = extractingItemID == item.id
        return VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: item.source.symbol)
                    .foregroundStyle(.tint)
                    .frame(width: 18)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(item.title)
                        .font(.callout.weight(.semibold))
                        .lineLimit(2)
                    HStack(spacing: 6) {
                        StatusPill(item.source.label, .off)
                        if let badge = item.detailBadge {
                            Text(badge)
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                        if let name = item.sourceName {
                            Text(name)
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                        Text(item.createdAt.formatted(date: .abbreviated, time: .shortened))
                            .font(.caption2)
                            .foregroundStyle(.tertiary)
                    }
                }
                Spacer()
                StatusPill(
                    item.status.label,
                    item.status == .triaged ? .ready : (item.status == .inbox ? .attention : .off)
                )
            }

            Text(item.body)
                .font(.callout)
                .foregroundStyle(.primary)
                .lineLimit(isExpanded ? nil : 4)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)

            if item.body.count > 240 {
                Button(isExpanded ? "Show less" : "Show full text") {
                    if isExpanded { expandedIDs.remove(item.id) } else { expandedIDs.insert(item.id) }
                }
                .buttonStyle(.link)
                .font(.caption)
            }

            if !item.promotedTo.isEmpty {
                HStack(spacing: 6) {
                    Text("Promoted:")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.secondary)
                    ForEach(item.promotedTo, id: \.self) { dest in
                        StatusPill(dest, .ready)
                    }
                }
            }

            Divider()

            HStack(spacing: 8) {
                Button {
                    extractProfileCandidates(for: item)
                } label: {
                    if isExtracting {
                        Label("Extracting…", systemImage: "sparkles")
                    } else {
                        Label("AI Extract to Profile", systemImage: "sparkles")
                    }
                }
                .controlSize(.small)
                .disabled(extractingItemID != nil)

                Button("Stage in Profile…") {
                    stagingItem = item
                }
                .controlSize(.small)

                Button("Add to Memory…") {
                    memoryItem = item
                }
                .controlSize(.small)

                if !approvedFolders.isEmpty {
                    Menu("Save to Library") {
                        ForEach(approvedFolders, id: \.self) { folder in
                            Button(URL(filePath: folder).lastPathComponent) {
                                saveToLibrary(item: item, folderPath: folder)
                            }
                        }
                    }
                    .controlSize(.small)
                }

                Button("Ask in Chat") {
                    openInChat("Here is a note from my Private Inbox (\"\(item.title)\"):\n\n\(item.body)\n\nSummarize the key points and open questions.")
                }
                .controlSize(.small)

                Spacer()

                Button {
                    toggleArchive(item)
                } label: {
                    Label(
                        item.status == .archived ? "Restore to Inbox" : "Archive item",
                        systemImage: item.status == .archived ? "tray.and.arrow.up" : "archivebox"
                    )
                    .labelStyle(.iconOnly)
                }
                .buttonStyle(.borderless)
                .help(item.status == .archived ? "Restore to Inbox" : "Archive")

                Button(role: .destructive) {
                    deleteItem(item)
                } label: {
                    Label("Delete item", systemImage: "trash")
                        .labelStyle(.iconOnly)
                }
                .buttonStyle(.borderless)
                .help("Delete")
            }
        }
        .padding(12)
        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
    }

    // MARK: - Actions

    private func reloadItems() {
        items = PrivateInboxStore.shared.loadAll()
    }

    private func saveDraftNote() {
        errorBanner = nil
        do {
            _ = try PrivateInboxStore.shared.capture(title: draftTitle, body: draftBody, source: .note)
            draftTitle = ""
            draftBody = ""
            reloadItems()
            NotificationCenter.default.post(name: KnowledgeSnapshotCoordinator.notification, object: nil)
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    private func pasteFromClipboard() {
        errorBanner = nil
        guard let text = NSPasteboard.general.string(forType: .string)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !text.isEmpty
        else {
            errorBanner = "Clipboard does not contain plain text."
            return
        }
        do {
            _ = try PrivateInboxStore.shared.capture(body: text, source: .clipboard)
            reloadItems()
            NotificationCenter.default.post(name: KnowledgeSnapshotCoordinator.notification, object: nil)
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    private func importLocalFiles() {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = true
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.message = "Choose text files, Markdown notes, PDFs, screenshots, or recordings to extract locally."
        guard panel.runModal() == .OK, !panel.urls.isEmpty else { return }
        ingestURLs(panel.urls)
    }

    private func handleDroppedProviders(_ providers: [NSItemProvider]) {
        for provider in providers {
            _ = provider.loadObject(ofClass: URL.self) { url, _ in
                guard let url else { return }
                Task { @MainActor in
                    ingestURLs([url])
                }
            }
        }
    }

    private func ingestURLs(_ urls: [URL]) {
        isImportingFile = true
        errorBanner = nil
        Task {
            defer { isImportingFile = false }
            var failures: [String] = []
            for url in urls {
                do {
                    _ = try await PrivateInboxStore.shared.captureFile(url: url)
                } catch {
                    failures.append("\(url.lastPathComponent): \(error.localizedDescription)")
                }
            }
            reloadItems()
            NotificationCenter.default.post(name: KnowledgeSnapshotCoordinator.notification, object: nil)
            if !failures.isEmpty {
                errorBanner = failures.joined(separator: " ")
            }
        }
    }

    private func extractProfileCandidates(for item: PrivateInboxItem) {
        errorBanner = nil
        statusBanner = nil
        guard WorkspaceAnswer.isReady(chat: chat) else {
            errorBanner = "Download a Cloak local model or enable Apple Intelligence first, or use Stage in Profile… directly."
            openModels()
            return
        }
        extractingItemID = item.id
        Task {
            defer { extractingItemID = nil }
            do {
                let candidates = try await WorkspaceAnswer.extractProfileCandidates(
                    from: item.asImportedConversation(),
                    chat: chat
                )
                guard !candidates.isEmpty else {
                    statusBanner = "No durable personal profile facts found in \"\(item.title)\"."
                    return
                }
                KnowledgeSnapshotCoordinator.capture(
                    reason: "Before Private Inbox profile extraction",
                    settings: chat.settings
                )
                let staged = try PortableAIProfileStore.shared.stageCandidates(candidates)
                let added = staged.addedCount
                try PrivateInboxStore.shared.recordPromotion(id: item.id, destination: "AI Profile (Review Queue)")
                reloadItems()
                NotificationCenter.default.post(name: KnowledgeSnapshotCoordinator.notification, object: nil)
                statusBanner = "Staged \(added) candidate \(added == 1 ? "item" : "items") in your AI Profile Review Queue."
            } catch {
                errorBanner = error.localizedDescription
            }
        }
    }

    private func stageManualProfile(item: PrivateInboxItem, category: AIProfileCategory, text: String) {
        errorBanner = nil
        do {
            KnowledgeSnapshotCoordinator.capture(
                reason: "Before Private Inbox profile staging",
                settings: chat.settings
            )
            _ = try PrivateInboxStore.shared.stageInProfileReviewQueue(item: item, category: category, text: text)
            reloadItems()
            NotificationCenter.default.post(name: KnowledgeSnapshotCoordinator.notification, object: nil)
            statusBanner = "Staged in AI Profile Review Queue under \(category.title)."
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    private func appendToMemory(item: PrivateInboxItem, line: String) {
        errorBanner = nil
        do {
            KnowledgeSnapshotCoordinator.capture(
                reason: "Before adding Private Inbox note to Memory",
                settings: chat.settings
            )
            try PrivateInboxStore.shared.appendToMemory(
                item: item,
                noteLine: line,
                syncHermes: chat.settings.localSyncHermesMemory
            )
            reloadItems()
            NotificationCenter.default.post(name: KnowledgeSnapshotCoordinator.notification, object: nil)
            statusBanner = "Added to MEMORY.md with a Time Machine snapshot saved."
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    private func saveToLibrary(item: PrivateInboxItem, folderPath: String) {
        errorBanner = nil
        do {
            let savedURL = try PrivateInboxStore.shared.saveToApprovedLibraryFolder(
                item: item,
                folderPath: folderPath,
                approvedFolders: approvedFolders
            )
            Task.detached(priority: .utility) {
                _ = LocalFolderRAGIndex.shared.indexReport(folders: [folderPath])
            }
            reloadItems()
            NotificationCenter.default.post(name: KnowledgeSnapshotCoordinator.notification, object: nil)
            statusBanner = "Saved \(savedURL.lastPathComponent) to Library folder \(URL(filePath: folderPath).lastPathComponent)."
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    private func toggleArchive(_ item: PrivateInboxItem) {
        try? PrivateInboxStore.shared.setStatus(id: item.id, status: item.status == .archived ? .inbox : .archived)
        reloadItems()
        NotificationCenter.default.post(name: KnowledgeSnapshotCoordinator.notification, object: nil)
    }

    private func deleteItem(_ item: PrivateInboxItem) {
        try? PrivateInboxStore.shared.delete(id: item.id)
        reloadItems()
        NotificationCenter.default.post(name: KnowledgeSnapshotCoordinator.notification, object: nil)
    }
}

private struct StageInboxToProfileSheet: View {
    let item: PrivateInboxItem
    let onStage: (AIProfileCategory, String) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var category: AIProfileCategory = .whatIveLearned
    @State private var text: String

    init(item: PrivateInboxItem, onStage: @escaping (AIProfileCategory, String) -> Void) {
        self.item = item
        self.onStage = onStage
        let defaultText = String(item.body.prefix(240))
            .replacingOccurrences(of: "\n", with: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        _text = State(initialValue: defaultText)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Stage in AI Profile Review Queue")
                .font(.headline)
            Text("Items enter your Review Queue as pending until you approve them.")
                .font(.caption)
                .foregroundStyle(.secondary)

            Picker("Category", selection: $category) {
                ForEach(AIProfileCategory.allCases) { cat in
                    Text(cat.title).tag(cat)
                }
            }

            TextEditor(text: $text)
                .font(.body)
                .frame(height: 110)
                .padding(6)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))

            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Stage for Review") {
                    onStage(category, text)
                    dismiss()
                }
                .buttonStyle(.borderedProminent)
                .disabled(text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(18)
        .frame(width: 460)
    }
}

private struct AppendInboxToMemorySheet: View {
    let item: PrivateInboxItem
    let onAppend: (String) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var line: String

    init(item: PrivateInboxItem, onAppend: @escaping (String) -> Void) {
        self.item = item
        self.onAppend = onAppend
        let seed = item.title.isEmpty ? String(item.body.prefix(160)) : item.title
        _line = State(initialValue: seed)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Add to Local Memory")
                .font(.headline)
            Text("Appends one bullet to MEMORY.md after saving a Time Machine snapshot.")
                .font(.caption)
                .foregroundStyle(.secondary)

            TextField("Memory bullet", text: $line)
                .textFieldStyle(.roundedBorder)

            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Add Bullet") {
                    onAppend(line)
                    dismiss()
                }
                .buttonStyle(.borderedProminent)
                .disabled(line.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(18)
        .frame(width: 440)
    }
}
