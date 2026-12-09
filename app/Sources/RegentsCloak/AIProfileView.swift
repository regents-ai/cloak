import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI
import UniformTypeIdentifiers

/// Portable AI Profile home inside Library.
struct AIProfileView: View {
    let chat: Chat
    let openModels: @MainActor () -> Void

    @State private var profile = PortableAIProfile()
    @State private var selectedCategory: AIProfileCategory? = nil
    @State private var newItemText = ""; @State private var newItemCategory: AIProfileCategory = .aboutMe
    @State private var editingItemID: UUID?; @State private var editingDraft = ""; @State private var editingCategory: AIProfileCategory = .aboutMe
    @State private var showingImporter = false; @State private var showingExport = false; @State private var showingHistory = false
    @State private var bannerText = ""; @State private var bannerTone: Tone = .off

    private var settings: AppSettings { chat.settings }
    private var pendingItems: [AIProfileItem] { profile.pendingItems() }
    private var visibleApprovedItems: [AIProfileItem] { profile.approvedItems(in: selectedCategory) }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                headerRow
                if !bannerText.isEmpty { InlineNoticeBanner(bannerText, tone: bannerTone) { bannerText = "" } }
                if !pendingItems.isEmpty { reviewQueueSection }
                categoryFilterStrip
                approvedItemsSection
                Divider()
                sharingSection
            }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
        }
        .onAppear { reload() }
        .onReceive(NotificationCenter.default.publisher(for: KnowledgeSnapshotCoordinator.notification)) { _ in reload() }
        .sheet(isPresented: $showingImporter) {
            ConversationImportSheet(chat: chat, openModels: openModels) { addedCount, skippedCount in
                reload()
                if addedCount > 0 {
                    let skipText = skippedCount > 0 ? " (\(skippedCount) duplicates skipped)" : ""
                    bannerText = "Staged \(addedCount) \(addedCount == 1 ? "candidate" : "candidates") in Review Queue\(skipText). Approve items before sharing."
                    bannerTone = .ready
                } else {
                    bannerText = skippedCount > 0 ? "All extracted items were already in your profile or review queue." : "No durable profile items were found in the selected conversations."
                    bannerTone = .off
                }
            }
        }
        .sheet(isPresented: $showingExport) {
            ExportIntelligenceSheet(settings: settings, profile: profile) { bannerText = $0; bannerTone = .ready }
        }
        .sheet(isPresented: $showingHistory) {
            KnowledgeHistorySheet(settings: settings) { reload(); bannerText = "Restored snapshot “\($0.reason)”."; bannerTone = .ready }
        }
    }

    private var headerRow: some View {
        HStack(alignment: .center, spacing: 10) {
            HStack(spacing: 8) {
                Text("AI Profile").font(.title.weight(.semibold))
                if !pendingItems.isEmpty { StatusPill("\(pendingItems.count) to review", .attention) }
            }
            Spacer()
            Button("History…") { showingHistory = true }
            Button("Import AI conversations…") { showingImporter = true }
            Button("Export…") { showingExport = true }.buttonStyle(.cloakProminent)
        }
    }

    private var reviewQueueSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) { Text("Review Queue").font(.headline); StatusPill("\(pendingItems.count) pending", .attention) }
            VStack(spacing: 0) {
                ForEach(Array(pendingItems.enumerated()), id: \.element.id) { idx, item in
                    if idx > 0 { Divider() }
                    AIProfileCandidateRow(
                        item: item,
                        onApprove: { reviewCandidate(item, category: $0, text: $1, state: .approved) },
                        onDismiss: { reviewCandidate(item, category: item.category, text: item.text, state: .dismissed) }
                    )
                }
            }
        }.padding(12).background(Color.orange.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
    }

    private var categoryFilterStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 4) {
                filterTab(title: "All", count: profile.approvedCount, selected: selectedCategory == nil) { withAnimation(Motion.quick) { selectedCategory = nil } }
                ForEach(AIProfileCategory.allCases) { category in
                    filterTab(title: category.title, count: profile.count(for: category), selected: selectedCategory == category) {
                        withAnimation(Motion.quick) { selectedCategory = category; newItemCategory = category }
                    }
                }
            }.padding(3).background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        }
    }

    private func filterTab(title: String, count: Int, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 5) {
                Text(title).font(.callout.weight(selected ? .semibold : .regular))
                Text("\(count)").font(.caption.monospacedDigit()).foregroundStyle(selected ? .primary : .secondary)
            }
            .padding(.horizontal, 10).padding(.vertical, 5)
            .background(selected ? Color(nsColor: .controlBackgroundColor) : Color.clear, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            .shadow(color: selected ? .black.opacity(0.08) : .clear, radius: 1.5, y: 0.5)
        }
        .buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.97, hoverOpacity: 0.08, suppressHover: selected))
        .accessibilityLabel("\(title), \(count) items").accessibilityAddTraits(selected ? .isSelected : [])
    }

    private var approvedItemsSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                if selectedCategory == nil {
                    Picker("Category", selection: $newItemCategory) {
                        ForEach(AIProfileCategory.allCases) { Text($0.title).tag($0) }
                    }.labelsHidden().frame(width: 145)
                }
                TextField("Add a durable fact, preference, or instruction", text: $newItemText)
                    .textFieldStyle(.roundedBorder).onSubmit { addManualItem() }
                Button("Add Item") { addManualItem() }.disabled(newItemText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            if visibleApprovedItems.isEmpty {
                Text("No approved items here yet. Add one above or import a ChatGPT or Claude export.")
                    .font(.caption).foregroundStyle(.secondary).padding(.vertical, 8)
            } else {
                VStack(spacing: 0) {
                    ForEach(Array(visibleApprovedItems.enumerated()), id: \.element.id) { idx, item in
                        if idx > 0 { Divider() }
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
                    Picker("Category", selection: $editingCategory) { ForEach(AIProfileCategory.allCases) { Text($0.title).tag($0) } }
                        .labelsHidden().frame(width: 150)
                    TextField("Profile item", text: $editingDraft, axis: .vertical).textFieldStyle(.roundedBorder).lineLimit(1...4)
                }
                HStack(spacing: 8) {
                    Spacer()
                    Button("Cancel") { editingItemID = nil }.controlSize(.small)
                    Button("Save") { saveItemEdit(item) }.buttonStyle(.cloakProminent).controlSize(.small)
                        .disabled(editingDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            } else {
                HStack(alignment: .top, spacing: 8) {
                    Toggle("", isOn: Binding(get: { item.isEnabled }, set: { toggleItem(item, enabled: $0) }))
                        .labelsHidden().toggleStyle(.checkbox).accessibilityLabel("Include in shared profile")
                    VStack(alignment: .leading, spacing: 3) {
                        Text(item.text).font(.callout).foregroundStyle(item.isEnabled ? .primary : .secondary).textSelection(.enabled)
                        HStack(spacing: 8) {
                            if selectedCategory == nil { Text(item.category.title).font(.caption2.weight(.semibold)).foregroundStyle(.secondary) }
                            Text(Self.provenanceLine(for: item)).font(.caption2).foregroundStyle(.secondary)
                        }
                        if let quote = item.provenance.quote, !quote.isEmpty {
                            Text("“\(quote)”").font(.caption).foregroundStyle(.secondary).italic().textSelection(.enabled)
                        }
                    }
                    Spacer(minLength: 8)
                    Button("Edit") { editingItemID = item.id; editingDraft = item.text; editingCategory = item.category }.controlSize(.small)
                    Button(role: .destructive) { deleteItem(item) } label: { Label("Delete item", systemImage: "trash").labelStyle(.iconOnly).frame(width: 24, height: 24) }
                        .buttonStyle(.tactile(Circle(), pressScale: 0.92)).accessibilityLabel("Delete profile item").tip("Delete item")
                }
            }
        }.padding(.vertical, 8)
    }

    private var sharingSection: some View {
        let selectedCats = settings.localSharedProfileCategories
        let activeCount = profile.activeItems(categories: selectedCats).count
        return SectionGroup(title: "Context Sharing") {
            Toggle("Share with Local Chat", isOn: Binding(get: { settings.localUseAIProfile }, set: { settings.localUseAIProfile = $0 }))
                .toggleStyle(.switch).controlSize(.small)
        } content: {
            Text("Choose which categories Local Chat receives and which subset to copy for external AI apps. Cloud modes never read your AI profile automatically.")
                .font(.caption).foregroundStyle(.secondary)
            HStack(spacing: 12) {
                ForEach(AIProfileCategory.allCases) { category in
                    Toggle(category.title, isOn: Binding(
                        get: { selectedCats.contains(category) },
                        set: { on in
                            var next = settings.localSharedProfileCategories
                            if on { next.insert(category) } else { next.remove(category) }
                            settings.localSharedProfileCategories = next
                        }))
                        .toggleStyle(.checkbox).controlSize(.small)
                }
            }
            HStack(spacing: 10) {
                CopyActionButton("Copy Selected Subset (\(activeCount))", copiedTitle: "Copied Subset") {
                    Clipboard.copy(profile.exportMarkdown(categories: selectedCats))
                }.disabled(activeCount == 0)
                Text("\(activeCount) approved \(activeCount == 1 ? "item" : "items") ready for this subset.").font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    private func reload() {
        Task { profile = await Task.detached(priority: .userInitiated) { PortableAIProfileStore.shared.load() }.value }
    }

    static func provenanceLine(for item: AIProfileItem) -> String {
        var parts = [item.provenance.kind.label]
        if let title = item.provenance.sourceTitle { parts.append("“\(title)”") }
        if let date = item.provenance.sourceDate { parts.append(date.formatted(date: .abbreviated, time: .omitted)) }
        return parts.joined(separator: " · ")
    }

    private func runStoreMutation(before: String? = nil, after: String? = nil, _ work: () throws -> PortableAIProfile) {
        do {
            if let before { KnowledgeSnapshotCoordinator.capture(reason: before, settings: settings) }
            profile = try work()
            if let after { KnowledgeSnapshotCoordinator.capture(reason: after, settings: settings) }
        } catch { bannerText = error.localizedDescription; bannerTone = .blocked }
    }

    private func addManualItem() {
        let target = selectedCategory ?? newItemCategory, text = newItemText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        runStoreMutation(before: "Before adding profile item", after: "Added \(target.title) item") {
            let updated = try PortableAIProfileStore.shared.addManualItem(category: target, text: text); newItemText = ""; return updated
        }
    }

    private func reviewCandidate(_ item: AIProfileItem, category: AIProfileCategory, text: String, state: AIProfileItem.ReviewState) {
        runStoreMutation(before: "Before reviewing imported candidate", after: "\(state == .approved ? "Approved" : "Dismissed") profile candidate") {
            let updated = try PortableAIProfileStore.shared.reviewCandidate(id: item.id, category: category, text: text, state: state)
            if state == .approved { selectedCategory = category; bannerText = "Approved into \(category.title)."; bannerTone = .ready }
            return updated
        }
    }

    private func toggleItem(_ item: AIProfileItem, enabled: Bool) {
        runStoreMutation { try PortableAIProfileStore.shared.updateItem(id: item.id, isEnabled: enabled) }
    }

    private func saveItemEdit(_ item: AIProfileItem) {
        runStoreMutation(before: "Before editing profile item", after: "Edited \(editingCategory.title) item") {
            let updated = try PortableAIProfileStore.shared.updateItem(id: item.id, category: editingCategory, text: editingDraft); editingItemID = nil; return updated
        }
    }

    private func deleteItem(_ item: AIProfileItem) {
        runStoreMutation(before: "Before deleting profile item", after: "Deleted \(item.category.title) item") {
            try PortableAIProfileStore.shared.deleteItem(id: item.id)
        }
    }
}

private struct AIProfileCandidateRow: View {
    let item: AIProfileItem; let onApprove: (AIProfileCategory, String) -> Void; let onDismiss: () -> Void
    @State private var editing = false; @State private var draftText: String; @State private var draftCategory: AIProfileCategory

    init(item: AIProfileItem, onApprove: @escaping (AIProfileCategory, String) -> Void, onDismiss: @escaping () -> Void) {
        self.item = item; self.onApprove = onApprove; self.onDismiss = onDismiss
        _draftText = State(initialValue: item.text); _draftCategory = State(initialValue: item.category)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if editing {
                HStack(spacing: 8) {
                    Picker("Category", selection: $draftCategory) { ForEach(AIProfileCategory.allCases) { Text($0.title).tag($0) } }
                        .labelsHidden().frame(width: 150)
                    TextField("Candidate text", text: $draftText, axis: .vertical).textFieldStyle(.roundedBorder).lineLimit(1...4)
                }
            } else {
                HStack(alignment: .top, spacing: 8) {
                    StatusPill(draftCategory.title, .off)
                    Text(draftText).font(.callout.weight(.medium)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            HStack(spacing: 8) {
                Text(AIProfileView.provenanceLine(for: item)).font(.caption2).foregroundStyle(.secondary)
                ForEach(item.provenance.flags, id: \.self) { StatusPill($0, .attention) }
            }
            if let quote = item.provenance.quote, !quote.isEmpty {
                Text("Source quote: “\(quote)”").font(.caption).foregroundStyle(.secondary).italic().textSelection(.enabled)
            }
            HStack(spacing: 8) {
                Spacer()
                Button(editing ? "Done Editing" : "Edit") { editing.toggle() }.controlSize(.small)
                Button("Dismiss", action: onDismiss).controlSize(.small)
                Button("Approve") { onApprove(draftCategory, draftText) }.buttonStyle(.cloakProminent).controlSize(.small)
                    .disabled(draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }.padding(.vertical, 8)
    }
}

struct ConversationImportSheet: View {
    let chat: Chat; let openModels: @MainActor () -> Void; let onImported: (Int, Int) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var pickingFile = false; @State private var dropTargeted = false
    @State private var loaded: ConversationExportLoadResult?; @State private var sourceFileName = ""
    @State private var searchQuery = ""; @State private var selectedIDs: Set<String> = []
    @State private var loadingFile = false; @State private var analyzing = false
    @State private var progressText = ""; @State private var errorMessage = ""; @State private var work: Task<Void, Never>?

    private var settings: AppSettings { chat.settings }
    private var filteredConversations: [ImportedConversation] {
        guard let loaded else { return [] }
        let q = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return loaded.conversations }
        return loaded.conversations.filter { $0.title.lowercased().contains(q) || $0.messages.contains { $0.text.lowercased().contains(q) } }
    }

    var body: some View {
        ActionSheetChrome(title: "Import Conversations", width: 680, height: 540) {
            Button("Close") { work?.cancel(); dismiss() }.keyboardShortcut(.cancelAction)
        } content: {
            VStack(alignment: .leading, spacing: 12) {
                WorkspaceModelNotice(chat: chat, externalMessage: "Select a built-in local model in Models so imported chats stay inside Cloak.") {
                    dismiss(); openModels()
                }
                if let loaded { loadedExportView(loaded) } else { dropZone }
                if !errorMessage.isEmpty { InlineNoticeBanner(errorMessage, tone: .blocked) }
            }.padding(18).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        } footer: {
            if analyzing {
                ProgressView().controlSize(.small); Text(progressText).font(.caption).foregroundStyle(.secondary); Spacer()
                Button("Stop") { work?.cancel(); analyzing = false; progressText = "" }
            } else {
                if loaded != nil { Button("Choose Another File…") { pickingFile = true } }
                Spacer()
                if let loaded {
                    Button("Analyze \(selectedIDs.count) Selected") { analyzeSelected(in: loaded) }
                        .buttonStyle(.cloakProminent).disabled(selectedIDs.isEmpty || !WorkspaceAnswer.isReady(chat: chat) || loadingFile)
                }
            }
        }
        .fileImporter(isPresented: $pickingFile, allowedContentTypes: [.json, .zip], allowsMultipleSelection: false) { result in
            switch result {
            case .success(let urls): if let url = urls.first { loadExport(from: url) }
            case .failure(let error): errorMessage = error.localizedDescription
            }
        }
        .onDisappear { work?.cancel() }
    }

    private var dropZone: some View {
        VStack(spacing: 12) {
            if loadingFile { ProgressView("Reading export on this Mac…") }
            else {
                Image(systemName: "tray.and.arrow.down").font(.system(size: 32)).foregroundStyle(dropTargeted ? Color.accentColor : .secondary).accessibilityHidden(true)
                Text("ChatGPT or Claude Export").font(.headline)
                Text("Drop a ChatGPT or Claude conversations.json or export .zip here. Cloak parses it on this Mac, scrubs detected API keys, and stages candidate items for review.")
                    .font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center).frame(maxWidth: 460)
                Button("Choose Export File…") { pickingFile = true }.buttonStyle(.cloakProminent)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity).padding(24)
        .background(dropTargeted ? Color.accentColor.opacity(0.08) : Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(dropTargeted ? Color.accentColor : Color.secondary.opacity(0.25), style: StrokeStyle(lineWidth: dropTargeted ? 2 : 1, dash: [6, 4])))
        .onDrop(of: [.fileURL], isTargeted: $dropTargeted) { handleDroppedExport($0) }
    }

    private func loadedExportView(_ result: ConversationExportLoadResult) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text("\(result.provider.label) · \(sourceFileName) · \(result.conversations.count) conversations").font(.callout.weight(.medium))
                if result.totalSecretWarnings > 0 { StatusPill("\(result.totalSecretWarnings) with secrets", .attention) }
                Spacer()
            }
            HStack(spacing: 8) {
                TextField("Filter conversations", text: $searchQuery).textFieldStyle(.roundedBorder)
                Button("Top 5") { selectedIDs = Set(filteredConversations.prefix(5).map(\.id)) }.controlSize(.small)
                Button("Select All") { selectedIDs = Set(filteredConversations.map(\.id)) }.controlSize(.small)
                Button("Clear") { selectedIDs.removeAll() }.controlSize(.small)
            }.disabled(analyzing)
            List(filteredConversations) { conv in
                HStack(alignment: .top, spacing: 8) {
                    Toggle("", isOn: Binding(get: { selectedIDs.contains(conv.id) }, set: { if $0 { selectedIDs.insert(conv.id) } else { selectedIDs.remove(conv.id) } }))
                        .labelsHidden().toggleStyle(.checkbox).disabled(analyzing)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(conv.title).font(.callout.weight(.medium)).lineLimit(1)
                        HStack(spacing: 8) {
                            Text("\(conv.userMessageCount) user \(conv.userMessageCount == 1 ? "message" : "messages")").font(.caption2).foregroundStyle(.secondary)
                            if let date = conv.effectiveDate { Text(date.formatted(date: .abbreviated, time: .omitted)).font(.caption2).foregroundStyle(.secondary) }
                            if conv.hasSecretWarnings { StatusPill("Redacts \(conv.secretKinds.first ?? "secret")", .attention) }
                        }
                    }
                    Spacer()
                }.padding(.vertical, 2)
            }.listStyle(.bordered)
        }
    }

    private func handleDroppedExport(_ providers: [NSItemProvider]) -> Bool {
        guard let provider = providers.first(where: { $0.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) }) else { return false }
        provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, _ in
            guard let url = (item as? Data).flatMap({ URL(dataRepresentation: $0, relativeTo: nil) }) ?? (item as? URL) else { return }
            Task { @MainActor in loadExport(from: url) }
        }
        return true
    }

    private func loadExport(from url: URL) {
        errorMessage = ""; loadingFile = true; sourceFileName = url.lastPathComponent; work?.cancel()
        work = Task {
            let outcome = await Task.detached(priority: .userInitiated) {
                Result { try ConversationExportImporter.load(from: url) { PrivacyShield.detectSecrets(in: $0).map(\.kind) } }
            }.value
            guard !Task.isCancelled else { return }
            loadingFile = false
            switch outcome {
            case .success(let parsed): loaded = parsed; selectedIDs = Set(parsed.conversations.prefix(5).map(\.id))
            case .failure(let error): loaded = nil; errorMessage = error.localizedDescription
            }
        }
    }

    private func analyzeSelected(in result: ConversationExportLoadResult) {
        let targets = result.conversations.filter { selectedIDs.contains($0.id) }
        guard !targets.isEmpty else { return }
        errorMessage = ""; analyzing = true; progressText = "Starting local model…"; work?.cancel()
        work = Task {
            defer { if !Task.isCancelled { analyzing = false; progressText = "" } }
            var staged: [AIProfileItem] = []
            do {
                for (index, conv) in targets.enumerated() {
                    try Task.checkCancellation()
                    progressText = "Analyzing \(index + 1) of \(targets.count): \(conv.title)"
                    let candidates = try await WorkspaceAnswer.extractProfileCandidates(from: conv, chat: chat) { stage in
                        progressText = stage == .startingModel ? "Starting local model (\(index + 1) of \(targets.count))…" : "Analyzing \(index + 1) of \(targets.count): \(conv.title)"
                    }
                    staged.append(contentsOf: candidates)
                }
                try Task.checkCancellation()
                KnowledgeSnapshotCoordinator.capture(reason: "Before importing \(result.provider.label) candidates", settings: settings)
                let outcome = try PortableAIProfileStore.shared.stageCandidates(staged)
                if outcome.addedCount > 0 { KnowledgeSnapshotCoordinator.capture(reason: "Staged \(outcome.addedCount) \(result.provider.label) candidates", settings: settings) }
                onImported(outcome.addedCount, outcome.skippedDuplicates); dismiss()
            } catch is CancellationError { return } catch { errorMessage = error.localizedDescription }
        }
    }
}

private struct ExportIntelligenceSheet: View {
    enum Format: String, CaseIterable, Identifiable {
        case markdown = "Portable Markdown (.md)", json = "Portable JSON (.json)", encrypted = "Encrypted Backup (.cloaklibrary)"
        var id: Self { self }
    }
    let settings: AppSettings; let profile: PortableAIProfile; let onExported: (String) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var format: Format = .markdown; @State private var selectedCategories = Set(AIProfileCategory.allCases)
    @State private var includeProvenance = false; @State private var includeFolder = ""
    @State private var passphrase = ""; @State private var confirmation = ""; @State private var working = false; @State private var errorMessage = ""

    private var canExport: Bool { format == .encrypted ? (passphrase.count >= 12 && passphrase == confirmation) : !selectedCategories.isEmpty }

    var body: some View {
        FundActionSheet(title: "Export Profile", primaryTitle: "Export…", primaryDisabled: !canExport, busy: working, width: 520, onCancel: { dismiss() }, onPrimary: runExport) {
            Section("Format") {
                Picker("Export format", selection: $format) { ForEach(Format.allCases) { Text($0.rawValue).tag($0) } }.pickerStyle(.radioGroup)
            }
            if format != .encrypted {
                Section("Categories") {
                    ForEach(AIProfileCategory.allCases) { cat in
                        let count = profile.approvedItems(in: cat).filter(\.isEnabled).count
                        Toggle("\(cat.title) (\(count))", isOn: Binding(get: { selectedCategories.contains(cat) }, set: { if $0 { selectedCategories.insert(cat) } else { selectedCategories.remove(cat) } }))
                    }
                    if format == .json { Toggle("Include source titles and quotes", isOn: $includeProvenance) }
                }
            } else {
                Section("Encrypted Backup") {
                    Text("Bundles your AI Profile, Memory (USER.md & MEMORY.md), Projects, and Recipes into one password-encrypted .cloaklibrary archive.").font(.caption).foregroundStyle(.secondary)
                    let folders = settings.localContextOptions.approvedFolders
                    if !folders.isEmpty {
                        Picker("Optional document folder", selection: $includeFolder) {
                            Text("Profile only (no documents)").tag("")
                            ForEach(folders, id: \.self) { Text(URL(filePath: $0).lastPathComponent).tag($0) }
                        }
                    }
                    SecureField("Archive passphrase (12+ characters)", text: $passphrase)
                    SecureField("Confirm passphrase", text: $confirmation)
                }
            }
            if !errorMessage.isEmpty { Text(errorMessage).font(.caption).foregroundStyle(.red) }
        }.frame(height: 470)
    }

    private func runExport() {
        errorMessage = ""
        let panel = NSSavePanel()
        switch format {
        case .markdown: panel.allowedContentTypes = [.plainText]; panel.nameFieldStringValue = "Cloak AI Profile.md"
        case .json: panel.allowedContentTypes = [.json]; panel.nameFieldStringValue = "Cloak AI Profile.json"
        case .encrypted: panel.allowedContentTypes = [UTType(filenameExtension: "cloaklibrary") ?? .data]; panel.nameFieldStringValue = "Cloak Intelligence.cloaklibrary"
        }
        guard panel.runModal() == .OK, let destination = panel.url else { return }
        switch format {
        case .markdown:
            do { try profile.exportMarkdown(categories: selectedCategories).write(to: destination, atomically: true, encoding: .utf8); onExported("Exported \(destination.lastPathComponent)."); dismiss() }
            catch { errorMessage = error.localizedDescription }
        case .json:
            do { try profile.exportJSON(categories: selectedCategories, includeProvenance: includeProvenance).write(to: destination, options: .atomic); onExported("Exported \(destination.lastPathComponent)."); dismiss() }
            catch { errorMessage = error.localizedDescription }
        case .encrypted:
            let pass = passphrase, folderPath = includeFolder, memory = LocalMemoryStore().load(syncHermes: false)
            let bundle = LibraryArchive.IntelligenceBundle(profile: profile, userMemory: memory.user, notesMemory: memory.memory, projects: settings.projectProfiles, recipes: (try? RenewalRecipeShelf().load()) ?? [])
            working = true
            Task {
                defer { working = false }
                do {
                    let data = try await Task.detached(priority: .userInitiated) {
                        try LibraryArchive.sealIntelligence(bundle, files: folderPath.isEmpty ? [] : try LibraryArchive.contents(folder: URL(filePath: folderPath)), password: pass)
                    }.value
                    try data.write(to: destination, options: .atomic)
                    onExported("Exported encrypted backup \(destination.lastPathComponent)."); dismiss()
                } catch { errorMessage = error.localizedDescription }
            }
        }
    }
}
