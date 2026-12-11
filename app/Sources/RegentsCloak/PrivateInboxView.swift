import AppKit
import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI
import UniformTypeIdentifiers

/// Unified Private Inbox for incoming notes, clipboard clips, dropped PDFs/images/documents, and offline Voice Notes.
struct PrivateInboxView: View {
    let chat: Chat
    let openInChat: @MainActor (String) -> Void
    let openAIProfile: @MainActor () -> Void
    let openModels: @MainActor () -> Void

    private enum Mode: String, CaseIterable, Identifiable { case captures = "Captures", voice = "Voice"; var id: Self { self } }
    private enum Filter: String, CaseIterable, Identifiable { case inbox = "Inbox", triaged = "Triaged", archived = "Archived", all = "All"; var id: Self { self } }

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
    @State private var pendingMemoryUpdates: Set<UUID> = []
    @State private var memoryUpdateError: (id: UUID, message: String)?
    @State private var statusBanner: String?
    @State private var statusOffersProfileLink = false
    @State private var errorBanner: String?
    @State private var errorOffersModelsLink = false
    @State private var deletingItem: PrivateInboxItem?

    private var approvedFolders: [String] { chat.settings.localContextOptions.approvedFolders }
    private var inboxPendingCount: Int { items.count { $0.status == .inbox } }

    private var filteredItems: [PrivateInboxItem] {
        let byStatus = switch filter {
        case .inbox: items.filter { $0.status == .inbox }
        case .triaged: items.filter { $0.status == .triaged }
        case .archived: items.filter { $0.status == .archived }
        case .all: items
        }
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !query.isEmpty else { return byStatus }
        let terms = query.split(whereSeparator: \.isWhitespace).map(String.init)
        return byStatus.filter {
            let haystack = "\($0.title)\n\($0.body)\n\($0.sourceName ?? "")".lowercased()
            return terms.allSatisfy { haystack.contains($0) }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            headerBar
            Divider()
            switch mode {
            case .captures: capturesContent
            case .voice:
                VoiceNotesView(supervisor: chat.supervisor, downloads: chat.downloads, openInChat: openInChat, openModels: openModels).formStyle(.grouped)
            }
        }
        .onAppear(perform: reloadItems)
        .onReceive(NotificationCenter.default.publisher(for: KnowledgeSnapshotCoordinator.notification)) { _ in reloadItems() }
        .sheet(item: $stagingItem) { item in
            StageInboxToProfileSheet(item: item) { try stageManualProfile(item: item, category: $0, text: $1) }
        }
        .sheet(item: $memoryItem) { item in
            AppendInboxToMemorySheet(item: item, syncHermes: chat.settings.localSyncHermesMemory) { try appendToMemory(item: item, line: $0) }
        }
        .confirmationDialog("Delete “\(deletingItem?.title ?? "item")”?", isPresented: Binding(get: { deletingItem != nil }, set: { if !$0 { deletingItem = nil } }), presenting: deletingItem) { item in
            Button("Delete", role: .destructive) { deleteItem(item) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in Text("Permanently removes this item from Private Inbox.") }
    }

    private var headerBar: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Text("Private Inbox").font(.title.weight(.semibold))
                    if inboxPendingCount > 0 { StatusPill("\(inboxPendingCount) to triage", .attention) }
                }
                Text("Capture notes, clipboard text, screenshots, PDFs, or voice memos on this Mac, then promote useful facts to your Profile, Memory, or Library.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            Picker("Inbox mode", selection: $mode) { ForEach(Mode.allCases) { Text($0.rawValue).tag($0) } }
                .pickerStyle(.segmented).labelsHidden().frame(width: 190)
        }.padding(.horizontal, 18).padding(.vertical, 14)
    }

    private var capturesContent: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                quickCaptureCard
                if let pending = memoryUpdateError {
                    InlineNoticeBanner(text: pending.message, tone: .attention, onDismiss: { memoryUpdateError = nil }) {
                        Button("Retry Inbox Update") { retryMemoryUpdate(pending.id) }.controlSize(.small)
                    }
                }
                if let statusBanner {
                    InlineNoticeBanner(text: statusBanner, tone: .ready, onDismiss: { self.statusBanner = nil; self.statusOffersProfileLink = false }) {
                        if statusOffersProfileLink { Button("Open AI Profile", action: openAIProfile).controlSize(.small) }
                    }
                }
                if let errorBanner {
                    InlineNoticeBanner(text: errorBanner, tone: .attention, onDismiss: { self.errorBanner = nil; self.errorOffersModelsLink = false }) {
                        if errorOffersModelsLink { Button("Open Models…", action: openModels).controlSize(.small) }
                    }
                }
                HStack(spacing: 10) {
                    Picker("Filter", selection: $filter) { ForEach(Filter.allCases) { Text($0.rawValue).tag($0) } }
                        .pickerStyle(.segmented).labelsHidden().frame(width: 280)
                    Spacer()
                    TextField("Search inbox", text: $searchQuery).textFieldStyle(.roundedBorder).frame(maxWidth: 240)
                }
                if filteredItems.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(items.isEmpty ? "Private Inbox is empty." : "No items match this filter.").font(.callout.weight(.medium))
                        Text("Incoming captures stay on this Mac and never enter shared agent context until you promote them.")
                            .font(.caption).foregroundStyle(.secondary)
                    }.padding(14).frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
                        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
                } else {
                    VStack(spacing: 10) { ForEach(filteredItems) { itemCard($0) } }
                }
            }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private var quickCaptureCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Quick Capture").font(.headline)
                Spacer()
                Button(action: pasteFromClipboard) { Label("Paste Clipboard", systemImage: "doc.on.clipboard") }.controlSize(.small)
                Button(action: importLocalFiles) { Label(isImportingFile ? "Extracting…" : "Import File / Image / PDF…", systemImage: "doc.badge.plus") }
                    .controlSize(.small).disabled(isImportingFile)
            }
            TextField("Title (optional)", text: $draftTitle).textFieldStyle(.roundedBorder)
            TextEditor(text: $draftBody).font(.body).frame(minHeight: 74, maxHeight: 130).padding(6)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator)).accessibilityLabel("Inbox note text")
            HStack(spacing: 8) {
                Text("Drop a PDF, screenshot, Markdown note, or text file here for local OCR and extraction.").font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button("Save to Inbox", action: saveDraftNote).buttonStyle(.cloakProminent).controlSize(.small)
                    .disabled(draftBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(12)
        .background(isDropTargeted ? Color.accentColor.opacity(0.08) : Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(isDropTargeted ? Color.accentColor : Color.secondary.opacity(0.25), style: StrokeStyle(lineWidth: isDropTargeted ? 2 : 1, dash: isDropTargeted ? [6, 4] : [])))
        .onDrop(of: [.fileURL], isTargeted: $isDropTargeted) { handleDroppedProviders($0); return true }
    }

    private func itemCard(_ item: PrivateInboxItem) -> some View {
        let isExpanded = expandedIDs.contains(item.id)
        return VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: item.source.symbol).foregroundStyle(.tint).frame(width: 18).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(item.title).font(.callout.weight(.semibold)).lineLimit(2)
                    HStack(spacing: 6) {
                        StatusPill(item.source.label, .off)
                        if let badge = item.detailBadge { Text(badge).font(.caption2).foregroundStyle(.secondary) }
                        if let name = item.sourceName { Text(name).font(.caption2).foregroundStyle(.secondary).lineLimit(1) }
                        Text(item.createdAt.formatted(date: .abbreviated, time: .shortened)).font(.caption2).foregroundStyle(.tertiary)
                    }
                }
                Spacer()
                StatusPill(item.status.label, item.status == .triaged ? .ready : (item.status == .inbox ? .attention : .off))
            }
            Text(item.body).font(.callout).lineLimit(isExpanded ? nil : 4).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            if item.body.count > 240 {
                Button(isExpanded ? "Show less" : "Show full text") {
                    if isExpanded { expandedIDs.remove(item.id) } else { expandedIDs.insert(item.id) }
                }.buttonStyle(.link).font(.caption)
            }
            if !item.promotedTo.isEmpty {
                HStack(spacing: 6) {
                    Text("Promoted:").font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                    ForEach(item.promotedTo, id: \.self) { StatusPill($0, .ready) }
                }
            }
            Divider()
            HStack(spacing: 8) {
                Button { extractProfileCandidates(for: item) } label: {
                    Label(extractingItemID == item.id ? "Extracting…" : "AI Extract to Profile", systemImage: "sparkles")
                }.controlSize(.small).disabled(extractingItemID != nil)
                Button("Stage in Profile…") { stagingItem = item }.controlSize(.small)
                if pendingMemoryUpdates.contains(item.id) {
                    Button("Retry Inbox Update") { retryMemoryUpdate(item.id) }.controlSize(.small)
                } else {
                    Button("Add to Memory…") { memoryItem = item }.controlSize(.small)
                }
                if !approvedFolders.isEmpty {
                    Menu("Save to Library") {
                        ForEach(approvedFolders, id: \.self) { folder in
                            Button(CloakByteFormat.folderLabel(for: folder, among: approvedFolders)) { saveToLibrary(item: item, folderPath: folder) }
                        }
                    }.controlSize(.small)
                }
                Button("Ask in Chat") {
                    openInChat("Here is a note from my Private Inbox (\"\(item.title)\"):\n\n\(item.body)\n\nSummarize the key points and open questions.")
                }.controlSize(.small)
                Spacer()
                Button { toggleArchive(item) } label: {
                    Label(item.status == .archived ? "Restore to Inbox" : "Archive item", systemImage: item.status == .archived ? "tray.and.arrow.up" : "archivebox").labelStyle(.iconOnly)
                }.buttonStyle(.borderless).help(item.status == .archived ? "Restore to Inbox" : "Archive")
                Button(role: .destructive) { deletingItem = item } label: { Label("Delete item", systemImage: "trash").labelStyle(.iconOnly) }
                    .buttonStyle(.borderless).help("Delete")
            }
        }.padding(12).background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
    }

    // MARK: - Actions

    private func reloadItems() { items = PrivateInboxStore.shared.loadAll() }

    private func notifyChange() {
        reloadItems()
        NotificationCenter.default.post(name: KnowledgeSnapshotCoordinator.notification, object: nil)
    }

    private func saveDraftNote() {
        errorBanner = nil
        do { _ = try PrivateInboxStore.shared.capture(title: draftTitle, body: draftBody, source: .note); draftTitle = ""; draftBody = ""; notifyChange() }
        catch { errorBanner = error.localizedDescription }
    }

    private func pasteFromClipboard() {
        errorBanner = nil
        guard let text = NSPasteboard.general.string(forType: .string)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else {
            errorBanner = "Clipboard does not contain plain text."; return
        }
        do { _ = try PrivateInboxStore.shared.capture(body: text, source: .clipboard); notifyChange() }
        catch { errorBanner = error.localizedDescription }
    }

    private func importLocalFiles() {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = true; panel.canChooseFiles = true; panel.canChooseDirectories = false
        panel.message = "Choose text files, Markdown notes, PDFs, screenshots, or recordings to extract on this Mac."
        guard panel.runModal() == .OK, !panel.urls.isEmpty else { return }
        ingestURLs(panel.urls)
    }

    private func handleDroppedProviders(_ providers: [NSItemProvider]) {
        for provider in providers {
            _ = provider.loadObject(ofClass: URL.self) { url, _ in
                guard let url else { return }
                Task { @MainActor in ingestURLs([url]) }
            }
        }
    }

    private func ingestURLs(_ urls: [URL]) {
        isImportingFile = true; errorBanner = nil
        Task {
            defer { isImportingFile = false }
            var failures: [String] = []
            for url in urls {
                do { _ = try await PrivateInboxStore.shared.captureFile(url: url) }
                catch { failures.append("\(url.lastPathComponent): \(error.localizedDescription)") }
            }
            notifyChange()
            if !failures.isEmpty { errorBanner = failures.joined(separator: " ") }
        }
    }

    private func extractProfileCandidates(for item: PrivateInboxItem) {
        errorBanner = nil; errorOffersModelsLink = false; statusBanner = nil; statusOffersProfileLink = false
        guard WorkspaceAnswer.isReady(chat: chat) else {
            errorBanner = "Download a Cloak local model or enable Apple Intelligence first, or use Stage in Profile… directly."
            errorOffersModelsLink = true
            return
        }
        extractingItemID = item.id
        Task {
            defer { extractingItemID = nil }
            do {
                let candidates = try await WorkspaceAnswer.extractProfileCandidates(from: item.asImportedConversation(), chat: chat)
                guard !candidates.isEmpty else { statusOffersProfileLink = false; statusBanner = "No durable personal profile facts found in \"\(item.title)\"."; return }
                KnowledgeSnapshotCoordinator.capture(reason: "Before Private Inbox profile extraction", settings: chat.settings)
                let added = try PortableAIProfileStore.shared.stageCandidates(candidates).addedCount
                try PrivateInboxStore.shared.recordPromotion(id: item.id, destination: "AI Profile (Review Queue)")
                notifyChange()
                statusOffersProfileLink = true
                statusBanner = "Staged \(added) candidate \(added == 1 ? "item" : "items") in your AI Profile Review Queue."
            } catch { errorBanner = error.localizedDescription }
        }
    }

    private func stageManualProfile(item: PrivateInboxItem, category: AIProfileCategory, text: String) throws {
        errorBanner = nil; errorOffersModelsLink = false
        KnowledgeSnapshotCoordinator.capture(reason: "Before Private Inbox profile staging", settings: chat.settings)
        _ = try PrivateInboxStore.shared.stageInProfileReviewQueue(item: item, category: category, text: text)
        notifyChange()
        statusOffersProfileLink = true
        statusBanner = "Staged in AI Profile Review Queue under \(category.title)."
    }

    private func appendToMemory(item: PrivateInboxItem, line: String) throws {
        errorBanner = nil; errorOffersModelsLink = false
        let snapshot = KnowledgeSnapshotCoordinator.capture(reason: "Before adding Private Inbox note to Memory", settings: chat.settings)
        do {
            try PrivateInboxStore.shared.appendToMemory(item: item, noteLine: line, syncHermes: chat.settings.localSyncHermesMemory)
        } catch let failure as PrivateInboxStore.MemoryPromotionError {
            // The sheet must close once the bullet exists. Only the Inbox update is retryable.
            pendingMemoryUpdates.insert(item.id)
            memoryUpdateError = (item.id, failure.localizedDescription)
        }
        notifyChange()
        statusOffersProfileLink = false
        statusBanner = snapshot == nil ? "Added to MEMORY.md." : "Added to MEMORY.md. A Time Machine snapshot is available."
        if snapshot == nil { errorBanner = "Cloak couldn’t save a Time Machine snapshot before this change." }
    }

    private func retryMemoryUpdate(_ id: UUID) {
        do {
            try PrivateInboxStore.shared.recordPromotion(id: id, destination: "Memory")
            clearMemoryUpdate(id)
            notifyChange()
        } catch {
            memoryUpdateError = (id, "Memory saved. Couldn’t update Private Inbox. \(error.localizedDescription)")
        }
    }

    private func clearMemoryUpdate(_ id: UUID) {
        pendingMemoryUpdates.remove(id)
        if memoryUpdateError?.id == id { memoryUpdateError = nil }
    }

    private func saveToLibrary(item: PrivateInboxItem, folderPath: String) {
        errorBanner = nil; errorOffersModelsLink = false
        do {
            let savedURL = try PrivateInboxStore.shared.saveToApprovedLibraryFolder(item: item, folderPath: folderPath, approvedFolders: approvedFolders)
            let foldersToIndex = approvedFolders
            Task.detached(priority: .utility) { _ = LocalFolderRAGIndex.shared.indexReport(folders: foldersToIndex) }
            notifyChange()
            statusOffersProfileLink = false
            statusBanner = "Saved \(savedURL.lastPathComponent) to Library folder \(URL(filePath: folderPath).lastPathComponent)."
        } catch { errorBanner = error.localizedDescription }
    }

    private func toggleArchive(_ item: PrivateInboxItem) {
        do { try PrivateInboxStore.shared.setStatus(id: item.id, status: item.status == .archived ? .inbox : .archived); notifyChange() }
        catch { errorBanner = "Couldn't update item: \(error.localizedDescription)" }
    }

    private func deleteItem(_ item: PrivateInboxItem) {
        do { try PrivateInboxStore.shared.delete(id: item.id); clearMemoryUpdate(item.id); notifyChange() }
        catch { errorBanner = "Couldn't delete item: \(error.localizedDescription)" }
    }
}

private struct StageInboxToProfileSheet: View {
    let item: PrivateInboxItem; let onStage: (AIProfileCategory, String) throws -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var category: AIProfileCategory = .whatIveLearned
    @State private var text: String
    @State private var errorMessage: String?
    private let initialText: String

    init(item: PrivateInboxItem, onStage: @escaping (AIProfileCategory, String) throws -> Void) {
        self.item = item; self.onStage = onStage
        let clean = item.body
            .replacingOccurrences(of: "\r\n", with: " ")
            .replacingOccurrences(of: "\r", with: " ")
            .replacingOccurrences(of: "\n", with: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let seed = String(clean.prefix(240))
        self.initialText = seed
        _text = State(initialValue: seed)
    }

    private var trimmedCount: Int { text.trimmingCharacters(in: .whitespacesAndNewlines).count }
    private var overLimit: Bool { trimmedCount > AIProfileItem.maxTextLength }

    var body: some View {
        ActionSheetChrome(title: "Stage in AI Profile Review Queue", subtitle: "Items enter your Review Queue as pending until you approve them.", width: 460, minHeight: 280, height: 340, maxHeight: 520) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Picker("Category", selection: $category) { ForEach(AIProfileCategory.allCases) { Text($0.title).tag($0) } }
                    TextEditor(text: $text).font(.body).frame(minHeight: 110, maxHeight: 220).padding(6)
                        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                        .accessibilityLabel("Profile item text")
                    HStack(alignment: .top, spacing: 8) {
                        if overLimit {
                            let excess = trimmedCount - AIProfileItem.maxTextLength
                            Text("Over the \(AIProfileItem.maxTextLength)-character limit by \(excess.formatted()) \(excess == 1 ? "character" : "characters").")
                                .font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 4)
                        Text("\(trimmedCount.formatted()) / \(AIProfileItem.maxTextLength)")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(overLimit ? .red : .secondary)
                            .fixedSize()
                    }
                    if let errorMessage { InlineNoticeBanner(errorMessage, tone: .blocked) }
                }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            Spacer(minLength: 0)
            Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).fixedSize()
            let disabledReason: String? = trimmedCount == 0 ? "Enter profile text first."
                : (overLimit ? "Shorten to \(AIProfileItem.maxTextLength) characters or fewer." : nil)
            Button("Stage for Review") {
                errorMessage = nil
                do { try onStage(category, text); dismiss() }
                catch { errorMessage = error.localizedDescription }
            }.buttonStyle(.cloakProminent).disabled(disabledReason != nil).tip(disabledReason ?? "Stage this note in your AI Profile Review Queue.").fixedSize()
        }
        .modalEditingGuard(text != initialText || category != .whatIveLearned)
    }
}

private struct AppendInboxToMemorySheet: View {
    let item: PrivateInboxItem; let syncHermes: Bool; let onAppend: (String) throws -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var line: String
    @State private var existingMemoryLength = 0
    @State private var errorMessage: String?
    private let initialLine: String

    init(item: PrivateInboxItem, syncHermes: Bool, onAppend: @escaping (String) throws -> Void) {
        self.item = item; self.syncHermes = syncHermes; self.onAppend = onAppend
        let raw = item.title.isEmpty ? String(item.body.prefix(160)) : item.title
        let clean = raw
            .replacingOccurrences(of: "\r\n", with: " ")
            .replacingOccurrences(of: "\r", with: " ")
            .replacingOccurrences(of: "\n", with: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        self.initialLine = clean
        _line = State(initialValue: clean)
    }

    private var cleanLine: String {
        line.replacingOccurrences(of: "\r\n", with: " ").replacingOccurrences(of: "\r", with: " ").replacingOccurrences(of: "\n", with: " ").trimmingCharacters(in: .whitespacesAndNewlines)
    }
    private var bulletOverhead: Int { existingMemoryLength == 0 ? 2 : 3 }
    private var projectedTotal: Int { cleanLine.isEmpty ? existingMemoryLength : existingMemoryLength + bulletOverhead + cleanLine.count }
    private var remainingBudget: Int { LocalMemoryStore.memoryLimit - projectedTotal }

    var body: some View {
        ActionSheetChrome(title: "Add to Local Memory", subtitle: "Adds one bullet to MEMORY.md. Cloak tries to save a Time Machine snapshot first.", width: 440, minHeight: 240, height: 280, maxHeight: 460) {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    TextField("Memory bullet", text: $line, prompt: Text("Memory bullet"), axis: .vertical)
                        .labelsHidden().textFieldStyle(.roundedBorder).lineLimit(2...5)
                        .accessibilityLabel("Memory bullet")
                    if remainingBudget >= 0 {
                        Text("\(remainingBudget.formatted()) of \(LocalMemoryStore.memoryLimit.formatted()) chars left in MEMORY.md")
                            .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    } else {
                        let excess = -remainingBudget
                        Text("Over MEMORY.md limit by \(excess.formatted()) \(excess == 1 ? "char" : "chars") — shorten this bullet or trim older lines in Memory & Projects.")
                            .font(.caption.monospacedDigit()).foregroundStyle(.red)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if let errorMessage { InlineNoticeBanner(errorMessage, tone: .blocked) }
                }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            Spacer(minLength: 0)
            Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).fixedSize()
            let disabledReason: String? = cleanLine.isEmpty ? "Enter a concise memory bullet first."
                : (remainingBudget < 0 ? "Exceeds the \(LocalMemoryStore.memoryLimit.formatted())-character MEMORY.md limit." : nil)
            Button("Add Bullet") {
                errorMessage = nil
                do { try onAppend(line); dismiss() }
                catch { errorMessage = error.localizedDescription }
            }.buttonStyle(.cloakProminent).disabled(disabledReason != nil).tip(disabledReason ?? "Append this bullet to MEMORY.md.").fixedSize()
        }
        .modalEditingGuard(line != initialLine)
        .onAppear {
            existingMemoryLength = LocalMemoryStore().load(syncHermes: syncHermes).memory.trimmingCharacters(in: .whitespacesAndNewlines).count
        }
    }
}
