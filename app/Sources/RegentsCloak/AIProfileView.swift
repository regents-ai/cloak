import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI
import UniformTypeIdentifiers

/// Portable AI Profile home inside Library: five reviewable personal-context categories,
/// local ChatGPT/Claude conversation import with mandatory Review Queue, selective subset sharing,
/// multi-format export, and Personal Data Time Machine history.
struct AIProfileView: View {
    let chat: Chat
    let openModels: @MainActor () -> Void

    @State private var profile = PortableAIProfile()
    @State private var selectedCategory: AIProfileCategory? = .aboutMe
    @State private var newItemText = ""
    @State private var newItemCategory: AIProfileCategory = .aboutMe
    @State private var editingItemID: UUID?
    @State private var editingDraft = ""
    @State private var editingCategory: AIProfileCategory = .aboutMe
    @State private var showingImporter = false
    @State private var showingExport = false
    @State private var showingHistory = false
    @State private var copiedSubset = false
    @State private var bannerText = ""
    @State private var bannerTone: Tone = .off

    private var settings: AppSettings { chat.settings }
    private var pendingItems: [AIProfileItem] { profile.pendingItems() }
    private var visibleApprovedItems: [AIProfileItem] { profile.approvedItems(in: selectedCategory) }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                headerRow
                bannerView
                if !pendingItems.isEmpty {
                    reviewQueueSection
                }
                categoryGrid
                approvedItemsSection
                sharingSection
            }
            .padding(18)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .onAppear { reload() }
        .onReceive(NotificationCenter.default.publisher(for: KnowledgeSnapshotCoordinator.notification)) { _ in
            reload()
        }
        .sheet(isPresented: $showingImporter) {
            ConversationImportSheet(chat: chat, openModels: openModels) { addedCount, skippedCount in
                reload()
                if addedCount > 0 {
                    let itemWord = addedCount == 1 ? "candidate" : "candidates"
                    let skipText = skippedCount > 0 ? " (\(skippedCount) duplicates skipped)" : ""
                    bannerText = "Staged \(addedCount) \(itemWord) in Review Queue\(skipText). Approve items before sharing."
                    bannerTone = .ready
                } else if skippedCount > 0 {
                    bannerText = "All extracted items were already in your profile or review queue."
                    bannerTone = .off
                } else {
                    bannerText = "No durable profile items were found in the selected conversations."
                    bannerTone = .off
                }
            }
        }
        .sheet(isPresented: $showingExport) {
            ExportIntelligenceSheet(settings: settings, profile: profile) { message in
                bannerText = message
                bannerTone = .ready
            }
        }
        .sheet(isPresented: $showingHistory) {
            KnowledgeHistorySheet(settings: settings) { restored in
                reload()
                bannerText = "Restored snapshot “\(restored.reason)”."
                bannerTone = .ready
            }
        }
    }

    // MARK: - Header & Banner

    private var headerRow: some View {
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Text("AI Profile")
                        .font(.title.weight(.semibold))
                    StatusPill("Stored locally", .ready, symbol: "lock.fill")
                    if !pendingItems.isEmpty {
                        StatusPill("\(pendingItems.count) to review", .attention)
                    }
                }
                Text("Own your personal context once and grant selected subsets to any AI model.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Button("History…") { showingHistory = true }
            Button("Import AI conversations…") { showingImporter = true }
            Button("Export my intelligence…") { showingExport = true }
                .buttonStyle(.borderedProminent)
        }
    }

    @ViewBuilder
    private var bannerView: some View {
        if !bannerText.isEmpty {
            HStack(spacing: 8) {
                StatusPill(bannerTone == .blocked ? "Error" : (bannerTone == .ready ? "Updated" : "Info"), bannerTone)
                Text(bannerText)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
                Spacer()
                Button {
                    bannerText = ""
                } label: {
                    Label("Dismiss notice", systemImage: "xmark")
                        .labelStyle(.iconOnly)
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
            }
            .padding(10)
            .background(bannerTone.color.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
        }
    }

    // MARK: - Review Queue (Imported Candidates)

    private var reviewQueueSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text("Review Queue")
                    .font(.headline)
                StatusPill("\(pendingItems.count) pending", .attention)
                Spacer()
                Text("Imported candidates stay inactive until you approve them.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            ForEach(pendingItems) { item in
                AIProfileCandidateRow(
                    item: item,
                    onApprove: { category, text in
                        reviewCandidate(item, category: category, text: text, state: .approved)
                    },
                    onDismiss: {
                        reviewCandidate(item, category: item.category, text: item.text, state: .dismissed)
                    }
                )
            }
        }
        .padding(12)
        .background(Color.orange.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Color.orange.opacity(0.24)))
    }

    // MARK: - Five Category Cards

    private var categoryGrid: some View {
        let columns = [GridItem(.adaptive(minimum: 220), spacing: 10)]
        return LazyVGrid(columns: columns, alignment: .leading, spacing: 10) {
            ForEach(AIProfileCategory.allCases) { category in
                let count = profile.count(for: category)
                let isSelected = selectedCategory == category
                Button {
                    selectedCategory = (selectedCategory == category) ? nil : category
                    newItemCategory = category
                } label: {
                    HStack(alignment: .top, spacing: 10) {
                        Image(systemName: category.symbol)
                            .font(.title3)
                            .foregroundStyle(isSelected ? Color.accentColor : .secondary)
                            .frame(width: 24)
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 3) {
                            Text(category.title)
                                .font(.callout.weight(.semibold))
                                .foregroundStyle(.primary)
                            Text(category.subtitle)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(2)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 6)
                        Text("\(count)")
                            .font(.title3.weight(.semibold).monospacedDigit())
                            .foregroundStyle(count > 0 ? .primary : .secondary)
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        isSelected
                            ? Color.accentColor.opacity(0.10)
                            : Color(nsColor: .controlBackgroundColor),
                        in: RoundedRectangle(cornerRadius: 10)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 10)
                            .strokeBorder(isSelected ? Color.accentColor.opacity(0.6) : Color.secondary.opacity(0.22))
                    )
                }
                .buttonStyle(.plain)
                .accessibilityLabel("\(category.title), \(count) items")
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
    }

    // MARK: - Approved Items & Add Composer

    private var approvedItemsSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text(selectedCategory?.title ?? "All Items")
                    .font(.headline)
                Text("(\(visibleApprovedItems.count))")
                    .font(.subheadline.monospacedDigit())
                    .foregroundStyle(.secondary)
                Spacer()
                if selectedCategory != nil {
                    Button("Show All") { selectedCategory = nil }
                        .controlSize(.small)
                }
            }

            HStack(spacing: 8) {
                if selectedCategory == nil {
                    Picker("Category", selection: $newItemCategory) {
                        ForEach(AIProfileCategory.allCases) { cat in
                            Text(cat.title).tag(cat)
                        }
                    }
                    .labelsHidden()
                    .frame(width: 145)
                }
                TextField(
                    "Add a durable fact, preference, or instruction",
                    text: $newItemText
                )
                .textFieldStyle(.roundedBorder)
                .onSubmit { addManualItem() }
                Button("Add Item") { addManualItem() }
                    .disabled(newItemText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }

            if visibleApprovedItems.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Text("No approved items here yet.")
                        .font(.callout.weight(.medium))
                    Text("Add one above or import a ChatGPT or Claude export to propose items for review.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
            } else {
                VStack(spacing: 6) {
                    ForEach(visibleApprovedItems) { item in
                        approvedItemRow(item)
                    }
                }
            }
        }
    }

    private func approvedItemRow(_ item: AIProfileItem) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if editingItemID == item.id {
                HStack(spacing: 8) {
                    Picker("Category", selection: $editingCategory) {
                        ForEach(AIProfileCategory.allCases) { cat in
                            Text(cat.title).tag(cat)
                        }
                    }
                    .labelsHidden()
                    .frame(width: 150)
                    TextField("Profile item", text: $editingDraft, axis: .vertical)
                        .textFieldStyle(.roundedBorder)
                        .lineLimit(1...4)
                }
                HStack(spacing: 8) {
                    Spacer()
                    Button("Cancel") { editingItemID = nil }
                        .controlSize(.small)
                    Button("Save") { saveItemEdit(item) }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                        .disabled(editingDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            } else {
                HStack(alignment: .top, spacing: 8) {
                    Toggle(isOn: Binding(
                        get: { item.isEnabled },
                        set: { enabled in toggleItem(item, enabled: enabled) }
                    )) {
                        EmptyView()
                    }
                    .labelsHidden()
                    .toggleStyle(.checkbox)
                    .accessibilityLabel("Include in shared profile")

                    VStack(alignment: .leading, spacing: 4) {
                        Text(item.text)
                            .font(.callout)
                            .foregroundStyle(item.isEnabled ? .primary : .secondary)
                            .textSelection(.enabled)
                        HStack(spacing: 8) {
                            if selectedCategory == nil {
                                Text(item.category.title)
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(.secondary)
                            }
                            Text(sourceCaption(for: item))
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                        if let quote = item.provenance.quote, !quote.isEmpty {
                            Text("“\(quote)”")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .italic()
                                .textSelection(.enabled)
                        }
                    }

                    Spacer(minLength: 8)

                    Button("Edit") {
                        editingItemID = item.id
                        editingDraft = item.text
                        editingCategory = item.category
                    }
                    .controlSize(.small)

                    Button(role: .destructive) {
                        deleteItem(item)
                    } label: {
                        Label("Delete item", systemImage: "trash")
                            .labelStyle(.iconOnly)
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("Delete profile item")
                    .tip("Delete item")
                }
            }
        }
        .padding(10)
        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
    }

    // MARK: - Context Sharing (Selective Subset)

    private var sharingSection: some View {
        let selectedCats = settings.localSharedProfileCategories
        let activeCount = profile.activeItems(categories: selectedCats).count
        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                Text("Context Sharing")
                    .font(.headline)
                StatusPill(settings.localUseAIProfile ? "Shared with Local" : "Not shared", settings.localUseAIProfile ? .ready : .off)
                Spacer()
                Toggle("Share with Local Chat", isOn: Binding(
                    get: { settings.localUseAIProfile },
                    set: { settings.localUseAIProfile = $0 }
                ))
                .toggleStyle(.switch)
                .controlSize(.small)
            }

            Text("Choose which categories Local Chat receives and which subset to copy for external AI apps. Cloud modes inside Cloak never read your AI profile automatically.")
                .font(.caption)
                .foregroundStyle(.secondary)

            HStack(spacing: 12) {
                ForEach(AIProfileCategory.allCases) { category in
                    Toggle(category.title, isOn: Binding(
                        get: { selectedCats.contains(category) },
                        set: { enabled in
                            var updated = settings.localSharedProfileCategories
                            if enabled { updated.insert(category) } else { updated.remove(category) }
                            settings.localSharedProfileCategories = updated
                        }
                    ))
                    .toggleStyle(.checkbox)
                    .controlSize(.small)
                }
            }

            HStack(spacing: 10) {
                Button {
                    let markdown = profile.exportMarkdown(categories: selectedCats)
                    Clipboard.copy(markdown)
                    copiedSubset = true
                    Task {
                        try? await Task.sleep(for: .seconds(1.5))
                        copiedSubset = false
                    }
                } label: {
                    Label(
                        copiedSubset ? "Copied Subset" : "Copy Selected Subset (\(activeCount))",
                        systemImage: copiedSubset ? "checkmark" : "doc.on.doc"
                    )
                }
                .disabled(activeCount == 0)

                Text("\(activeCount) approved \(activeCount == 1 ? "item" : "items") ready for this subset.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(12)
        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
    }

    // MARK: - Actions

    private func reload() {
        Task {
            let loaded = await Task.detached(priority: .userInitiated) {
                PortableAIProfileStore.shared.load()
            }.value
            profile = loaded
        }
    }

    private func sourceCaption(for item: AIProfileItem) -> String {
        var parts = [item.provenance.kind.label]
        if let title = item.provenance.sourceTitle {
            parts.append("“\(title)”")
        }
        if let date = item.provenance.sourceDate {
            parts.append(date.formatted(date: .abbreviated, time: .omitted))
        }
        return parts.joined(separator: " · ")
    }

    private func addManualItem() {
        let targetCategory = selectedCategory ?? newItemCategory
        let text = newItemText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        do {
            KnowledgeSnapshotCoordinator.capture(reason: "Before adding profile item", settings: settings)
            profile = try PortableAIProfileStore.shared.addManualItem(category: targetCategory, text: text)
            newItemText = ""
            KnowledgeSnapshotCoordinator.capture(reason: "Added \(targetCategory.title) item", settings: settings)
        } catch {
            bannerText = error.localizedDescription
            bannerTone = .blocked
        }
    }

    private func reviewCandidate(_ item: AIProfileItem, category: AIProfileCategory, text: String, state: AIProfileItem.ReviewState) {
        do {
            KnowledgeSnapshotCoordinator.capture(reason: "Before reviewing imported candidate", settings: settings)
            profile = try PortableAIProfileStore.shared.reviewCandidate(id: item.id, category: category, text: text, state: state)
            let verb = state == .approved ? "Approved" : "Dismissed"
            KnowledgeSnapshotCoordinator.capture(reason: "\(verb) profile candidate", settings: settings)
            if state == .approved {
                selectedCategory = category
                bannerText = "Approved into \(category.title)."
                bannerTone = .ready
            }
        } catch {
            bannerText = error.localizedDescription
            bannerTone = .blocked
        }
    }

    private func toggleItem(_ item: AIProfileItem, enabled: Bool) {
        do {
            profile = try PortableAIProfileStore.shared.updateItem(id: item.id, isEnabled: enabled)
        } catch {
            bannerText = error.localizedDescription
            bannerTone = .blocked
        }
    }

    private func saveItemEdit(_ item: AIProfileItem) {
        do {
            KnowledgeSnapshotCoordinator.capture(reason: "Before editing profile item", settings: settings)
            profile = try PortableAIProfileStore.shared.updateItem(id: item.id, category: editingCategory, text: editingDraft)
            editingItemID = nil
            KnowledgeSnapshotCoordinator.capture(reason: "Edited \(editingCategory.title) item", settings: settings)
        } catch {
            bannerText = error.localizedDescription
            bannerTone = .blocked
        }
    }

    private func deleteItem(_ item: AIProfileItem) {
        do {
            KnowledgeSnapshotCoordinator.capture(reason: "Before deleting profile item", settings: settings)
            profile = try PortableAIProfileStore.shared.deleteItem(id: item.id)
            KnowledgeSnapshotCoordinator.capture(reason: "Deleted \(item.category.title) item", settings: settings)
        } catch {
            bannerText = error.localizedDescription
            bannerTone = .blocked
        }
    }
}

private struct AIProfileCandidateRow: View {
    let item: AIProfileItem
    let onApprove: (AIProfileCategory, String) -> Void
    let onDismiss: () -> Void

    @State private var editing = false
    @State private var draftText: String
    @State private var draftCategory: AIProfileCategory

    init(
        item: AIProfileItem,
        onApprove: @escaping (AIProfileCategory, String) -> Void,
        onDismiss: @escaping () -> Void
    ) {
        self.item = item
        self.onApprove = onApprove
        self.onDismiss = onDismiss
        _draftText = State(initialValue: item.text)
        _draftCategory = State(initialValue: item.category)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if editing {
                HStack(spacing: 8) {
                    Picker("Category", selection: $draftCategory) {
                        ForEach(AIProfileCategory.allCases) { cat in
                            Text(cat.title).tag(cat)
                        }
                    }
                    .labelsHidden()
                    .frame(width: 150)
                    TextField("Candidate text", text: $draftText, axis: .vertical)
                        .textFieldStyle(.roundedBorder)
                        .lineLimit(1...4)
                }
            } else {
                HStack(alignment: .top, spacing: 8) {
                    StatusPill(draftCategory.title, .off)
                    Text(draftText)
                        .font(.callout.weight(.medium))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }

            HStack(spacing: 8) {
                Text(provenanceLine)
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                ForEach(item.provenance.flags, id: \.self) { flag in
                    StatusPill(flag, .attention)
                }
            }

            if let quote = item.provenance.quote, !quote.isEmpty {
                Text("Source quote: “\(quote)”")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .italic()
                    .textSelection(.enabled)
            }

            HStack(spacing: 8) {
                Spacer()
                Button(editing ? "Done Editing" : "Edit") {
                    editing.toggle()
                }
                .controlSize(.small)
                Button("Dismiss", action: onDismiss)
                    .controlSize(.small)
                Button("Approve") {
                    onApprove(draftCategory, draftText)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .disabled(draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(10)
        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
    }

    private var provenanceLine: String {
        var parts = [item.provenance.kind.label]
        if let title = item.provenance.sourceTitle { parts.append("“\(title)”") }
        if let date = item.provenance.sourceDate { parts.append(date.formatted(date: .abbreviated, time: .omitted)) }
        return parts.joined(separator: " · ")
    }
}

// MARK: - ChatGPT & Claude Local Conversation Import Sheet

struct ConversationImportSheet: View {
    let chat: Chat
    let openModels: @MainActor () -> Void
    let onImported: (Int, Int) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var pickingFile = false
    @State private var dropTargeted = false
    @State private var loaded: ConversationExportLoadResult?
    @State private var sourceFileName = ""
    @State private var searchQuery = ""
    @State private var selectedIDs: Set<String> = []
    @State private var loadingFile = false
    @State private var analyzing = false
    @State private var progressText = ""
    @State private var errorMessage = ""
    @State private var work: Task<Void, Never>?

    private var settings: AppSettings { chat.settings }
    private var isModelReady: Bool { WorkspaceAnswer.isReady(chat: chat) }

    private var filteredConversations: [ImportedConversation] {
        guard let loaded else { return [] }
        let q = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return loaded.conversations }
        return loaded.conversations.filter { conv in
            conv.title.lowercased().contains(q)
                || conv.messages.contains { $0.text.lowercased().contains(q) }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                Text("Import Conversations")
                    .font(.headline)
                StatusPill("100% local", .ready, symbol: "lock.shield")
                Spacer()
                Button("Close") {
                    work?.cancel()
                    dismiss()
                }
                .keyboardShortcut(.cancelAction)
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 14)

            Divider()

            VStack(alignment: .leading, spacing: 12) {
                modelBanner

                if let loaded {
                    loadedExportView(loaded)
                } else {
                    dropZone
                }

                if !errorMessage.isEmpty {
                    HStack(spacing: 8) {
                        StatusPill("Error", .blocked)
                        Text(errorMessage)
                            .font(.callout)
                            .foregroundStyle(.secondary)
                    }
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color.red.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
                }
            }
            .padding(18)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)

            Divider()

            HStack(spacing: 10) {
                if analyzing {
                    ProgressView().controlSize(.small)
                    Text(progressText)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button("Stop") {
                        work?.cancel()
                        analyzing = false
                        progressText = ""
                    }
                } else {
                    if loaded != nil {
                        Button("Choose Another File…") { pickingFile = true }
                    }
                    Spacer()
                    if let loaded {
                        let count = selectedIDs.count
                        Button("Analyze \(count) Selected Locally") {
                            analyzeSelected(in: loaded)
                        }
                        .buttonStyle(.borderedProminent)
                        .disabled(count == 0 || !isModelReady || loadingFile)
                    }
                }
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 12)
        }
        .frame(width: 680, height: 540)
        .fileImporter(
            isPresented: $pickingFile,
            allowedContentTypes: [.json, .zip],
            allowsMultipleSelection: false
        ) { result in
            switch result {
            case .success(let urls):
                if let url = urls.first { loadExport(from: url) }
            case .failure(let error):
                errorMessage = error.localizedDescription
            }
        }
        .onDisappear { work?.cancel() }
    }

    @ViewBuilder
    private var modelBanner: some View {
        if settings.externalLocalSelection != nil {
            HStack(spacing: 10) {
                Text("Select a built-in local model in Models so imported chats stay inside Cloak.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Button("Models…") {
                    dismiss()
                    openModels()
                }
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
                Button("Models…") {
                    dismiss()
                    openModels()
                }
                .controlSize(.small)
            }
            .padding(10)
            .background(Color.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
        }
    }

    private var dropZone: some View {
        VStack(spacing: 12) {
            if loadingFile {
                ProgressView("Reading export on this Mac…")
            } else {
                Image(systemName: "tray.and.arrow.down")
                    .font(.system(size: 32))
                    .foregroundStyle(dropTargeted ? Color.accentColor : .secondary)
                    .accessibilityHidden(true)
                Text("ChatGPT or Claude Export")
                    .font(.headline)
                Text("Drop a ChatGPT or Claude conversations.json or export .zip here. Cloak parses it offline, scrubs detected API keys, and stages candidate items in Review Queue before anything is saved.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 460)
                Button("Choose Export File…") { pickingFile = true }
                    .buttonStyle(.borderedProminent)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(24)
        .background(
            dropTargeted ? Color.accentColor.opacity(0.08) : Color(nsColor: .controlBackgroundColor),
            in: RoundedRectangle(cornerRadius: 12)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12)
                .strokeBorder(
                    dropTargeted ? Color.accentColor : Color.secondary.opacity(0.25),
                    style: StrokeStyle(lineWidth: dropTargeted ? 2 : 1, dash: [6, 4])
                )
        )
        .onDrop(of: [.fileURL], isTargeted: $dropTargeted) { providers in
            handleDroppedExport(providers)
        }
    }

    private func loadedExportView(_ result: ConversationExportLoadResult) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                StatusPill(result.provider.label, .ready)
                Text("\(sourceFileName) · \(result.conversations.count) conversations")
                    .font(.callout.weight(.medium))
                if result.totalSecretWarnings > 0 {
                    StatusPill("\(result.totalSecretWarnings) with secrets", .attention)
                }
                Spacer()
            }

            HStack(spacing: 8) {
                TextField("Filter conversations", text: $searchQuery)
                    .textFieldStyle(.roundedBorder)
                Button("Top 5") {
                    selectedIDs = Set(filteredConversations.prefix(5).map(\.id))
                }
                .controlSize(.small)
                Button("Select All") {
                    selectedIDs = Set(filteredConversations.map(\.id))
                }
                .controlSize(.small)
                Button("Clear") {
                    selectedIDs.removeAll()
                }
                .controlSize(.small)
            }
            .disabled(analyzing)

            List(filteredConversations) { conv in
                HStack(alignment: .top, spacing: 8) {
                    Toggle(isOn: Binding(
                        get: { selectedIDs.contains(conv.id) },
                        set: { on in
                            if on { selectedIDs.insert(conv.id) } else { selectedIDs.remove(conv.id) }
                        }
                    )) {
                        EmptyView()
                    }
                    .labelsHidden()
                    .toggleStyle(.checkbox)
                    .disabled(analyzing)

                    VStack(alignment: .leading, spacing: 2) {
                        Text(conv.title)
                            .font(.callout.weight(.medium))
                            .lineLimit(1)
                        HStack(spacing: 8) {
                            Text("\(conv.userMessageCount) user \(conv.userMessageCount == 1 ? "message" : "messages")")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                            if let date = conv.effectiveDate {
                                Text(date.formatted(date: .abbreviated, time: .omitted))
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                            }
                            if conv.hasSecretWarnings {
                                StatusPill("Redacts \(conv.secretKinds.first ?? "secret")", .attention)
                            }
                        }
                    }
                    Spacer()
                }
                .padding(.vertical, 2)
            }
            .listStyle(.bordered)
        }
    }

    private func handleDroppedExport(_ providers: [NSItemProvider]) -> Bool {
        guard let provider = providers.first(where: { $0.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) }) else {
            return false
        }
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
                loadExport(from: url)
            }
        }
        return true
    }

    private func loadExport(from url: URL) {
        errorMessage = ""
        loadingFile = true
        sourceFileName = url.lastPathComponent
        work?.cancel()
        work = Task {
            let outcome = await Task.detached(priority: .userInitiated) { () -> Result<ConversationExportLoadResult, Error> in
                Result {
                    try ConversationExportImporter.load(from: url) { text in
                        PrivacyShield.detectSecrets(in: text).map(\.kind)
                    }
                }
            }.value
            guard !Task.isCancelled else { return }
            loadingFile = false
            switch outcome {
            case .success(let parsed):
                loaded = parsed
                selectedIDs = Set(parsed.conversations.prefix(5).map(\.id))
            case .failure(let error):
                loaded = nil
                errorMessage = error.localizedDescription
            }
        }
    }

    private func analyzeSelected(in result: ConversationExportLoadResult) {
        let targets = result.conversations.filter { selectedIDs.contains($0.id) }
        guard !targets.isEmpty else { return }
        errorMessage = ""
        analyzing = true
        progressText = "Starting local model…"
        work?.cancel()
        work = Task {
            defer {
                if !Task.isCancelled {
                    analyzing = false
                    progressText = ""
                }
            }
            var staged: [AIProfileItem] = []
            do {
                for (index, conv) in targets.enumerated() {
                    try Task.checkCancellation()
                    progressText = "Analyzing \(index + 1) of \(targets.count): \(conv.title)"
                    let candidates = try await WorkspaceAnswer.extractProfileCandidates(
                        from: conv,
                        chat: chat
                    ) { stage in
                        if stage == .startingModel {
                            progressText = "Starting local model (\(index + 1) of \(targets.count))…"
                        } else {
                            progressText = "Analyzing \(index + 1) of \(targets.count): \(conv.title)"
                        }
                    }
                    staged.append(contentsOf: candidates)
                }
                try Task.checkCancellation()
                KnowledgeSnapshotCoordinator.capture(
                    reason: "Before importing \(result.provider.label) candidates",
                    settings: settings
                )
                let outcome = try PortableAIProfileStore.shared.stageCandidates(staged)
                if outcome.addedCount > 0 {
                    KnowledgeSnapshotCoordinator.capture(
                        reason: "Staged \(outcome.addedCount) \(result.provider.label) candidates",
                        settings: settings
                    )
                }
                onImported(outcome.addedCount, outcome.skippedDuplicates)
                dismiss()
            } catch is CancellationError {
                return
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }
}

// MARK: - Export My Intelligence Sheet

private struct ExportIntelligenceSheet: View {
    enum Format: String, CaseIterable, Identifiable {
        case markdown = "Portable Markdown (.md)"
        case json = "Portable JSON (.json)"
        case encrypted = "Encrypted Backup (.cloaklibrary)"
        var id: Self { self }
    }

    let settings: AppSettings
    let profile: PortableAIProfile
    let onExported: (String) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var format: Format = .markdown
    @State private var selectedCategories: Set<AIProfileCategory> = Set(AIProfileCategory.allCases)
    @State private var includeProvenance = false
    @State private var includeFolder = ""
    @State private var passphrase = ""
    @State private var confirmation = ""
    @State private var working = false
    @State private var errorMessage = ""

    private var approvedFolders: [String] { settings.localContextOptions.approvedFolders }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text("Export Intelligence")
                    .font(.headline)
                Spacer()
                Button("Close") { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 14)

            Divider()

            Form {
                Section("Format") {
                    Picker("Export format", selection: $format) {
                        ForEach(Format.allCases) { option in
                            Text(option.rawValue).tag(option)
                        }
                    }
                    .pickerStyle(.radioGroup)
                }

                if format == .markdown || format == .json {
                    Section("Categories") {
                        ForEach(AIProfileCategory.allCases) { category in
                            let count = profile.approvedItems(in: category).filter(\.isEnabled).count
                            Toggle("\(category.title) (\(count))", isOn: Binding(
                                get: { selectedCategories.contains(category) },
                                set: { on in
                                    if on { selectedCategories.insert(category) } else { selectedCategories.remove(category) }
                                }
                            ))
                        }
                        if format == .json {
                            Toggle("Include source titles and quotes", isOn: $includeProvenance)
                        }
                    }
                } else {
                    Section("Encrypted Backup") {
                        Text("Bundles your Portable AI Profile, Memory (USER.md & MEMORY.md), Projects, and saved Recipes into one password-encrypted .cloaklibrary archive.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        if !approvedFolders.isEmpty {
                            Picker("Optional document folder", selection: $includeFolder) {
                                Text("Intelligence only (no documents)").tag("")
                                ForEach(approvedFolders, id: \.self) { path in
                                    Text(URL(filePath: path).lastPathComponent).tag(path)
                                }
                            }
                        }
                        SecureField("Archive passphrase (12+ characters)", text: $passphrase)
                        SecureField("Confirm passphrase", text: $confirmation)
                    }
                }

                if !errorMessage.isEmpty {
                    Text(errorMessage)
                        .font(.caption)
                        .foregroundStyle(.red)
                }
            }
            .formStyle(.grouped)

            Divider()

            HStack {
                if working { ProgressView().controlSize(.small) }
                Spacer()
                Button("Cancel") { dismiss() }
                Button("Export…") { runExport() }
                    .buttonStyle(.borderedProminent)
                    .disabled(working || !canExport)
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 12)
        }
        .frame(width: 520, height: 470)
    }

    private var canExport: Bool {
        switch format {
        case .markdown, .json:
            return !selectedCategories.isEmpty
        case .encrypted:
            return passphrase.count >= 12 && passphrase == confirmation
        }
    }

    private func runExport() {
        errorMessage = ""
        let panel = NSSavePanel()
        switch format {
        case .markdown:
            panel.allowedContentTypes = [.plainText]
            panel.nameFieldStringValue = "Cloak AI Profile.md"
        case .json:
            panel.allowedContentTypes = [.json]
            panel.nameFieldStringValue = "Cloak AI Profile.json"
        case .encrypted:
            panel.allowedContentTypes = [UTType(filenameExtension: "cloaklibrary") ?? .data]
            panel.nameFieldStringValue = "Cloak Intelligence.cloaklibrary"
        }
        guard panel.runModal() == .OK, let destination = panel.url else { return }

        switch format {
        case .markdown:
            do {
                let text = profile.exportMarkdown(categories: selectedCategories)
                try text.write(to: destination, atomically: true, encoding: .utf8)
                onExported("Exported \(destination.lastPathComponent).")
                dismiss()
            } catch {
                errorMessage = error.localizedDescription
            }
        case .json:
            do {
                let data = try profile.exportJSON(categories: selectedCategories, includeProvenance: includeProvenance)
                try data.write(to: destination, options: .atomic)
                onExported("Exported \(destination.lastPathComponent).")
                dismiss()
            } catch {
                errorMessage = error.localizedDescription
            }
        case .encrypted:
            let pass = passphrase
            let folderPath = includeFolder
            let memory = LocalMemoryStore().load(syncHermes: false)
            let projects = settings.projectProfiles
            let recipes = (try? RenewalRecipeShelf().load()) ?? []
            let bundle = LibraryArchive.IntelligenceBundle(
                profile: profile,
                userMemory: memory.user,
                notesMemory: memory.memory,
                projects: projects,
                recipes: recipes
            )
            working = true
            Task {
                defer { working = false }
                do {
                    let data = try await Task.detached(priority: .userInitiated) {
                        let files: [LibraryArchive.File]
                        if !folderPath.isEmpty {
                            files = try LibraryArchive.contents(folder: URL(filePath: folderPath))
                        } else {
                            files = []
                        }
                        return try LibraryArchive.sealIntelligence(bundle, files: files, password: pass)
                    }.value
                    try data.write(to: destination, options: .atomic)
                    onExported("Exported encrypted backup \(destination.lastPathComponent).")
                    dismiss()
                } catch {
                    errorMessage = error.localizedDescription
                }
            }
        }
    }
}
