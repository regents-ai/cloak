import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import Observation
import SwiftUI

/// The `Local` sphere inside Cloak's Main Window: Models (with system-spec recommendations),
/// Files & Recipes, Voice & Media, Inbox & Profile, and Offline Packs.
struct LocalWorkspaceView: View {
    @MainActor @Observable
    final class Selection {
        var page: Page? = .models
    }

    let chat: Chat
    let supervisor: Supervisor
    let downloads: [ModelDownload]
    let adapterDownloads: [String: ModelDownload]
    let door: Door
    let showChat: @MainActor () -> Void
    @Bindable var selection: Selection

    /// Five top-level Local pillars rendered in the top segmented bar (zero nested sidebars).
    enum Pillar: String, CaseIterable, Identifiable {
        case models = "Models"
        case files = "Files"
        case voiceMedia = "Voice & Media"
        case inboxProfile = "Inbox & Profile"
        case offlinePacks = "Offline Packs"

        var id: Self { self }
        var symbol: String {
            switch self {
            case .models: "cpu"
            case .files: "books.vertical"
            case .voiceMedia: "waveform"
            case .inboxProfile: "tray.and.arrow.down"
            case .offlinePacks: "externaldrive"
            }
        }
        var defaultPage: Page {
            switch self {
            case .models: .models
            case .files: .library
            case .voiceMedia: .voiceNotes
            case .inboxProfile: .inbox
            case .offlinePacks: .datasets
            }
        }
        var subPages: [Page] {
            switch self {
            case .models: [.models]
            case .files: [.library, .recipes]
            case .voiceMedia: Places.isDev ? [.voiceNotes, .media] : [.voiceNotes]
            case .inboxProfile: [.inbox, .aiProfile, .memoryProjects]
            case .offlinePacks: [.datasets, .archive, .localAccess, .overview]
            }
        }
    }

    enum Page: String, CaseIterable, Identifiable {
        case models = "Models"
        case overview = "Summary"
        case library = "Files & Search"
        case inbox = "Private Inbox"
        case aiProfile = "AI Profile"
        case memoryProjects = "Memory & Projects"
        case recipes = "Recipes"
        case voiceNotes = "Voice Notes"
        case media = "Media"
        case localAccess = "Local Access"
        case datasets = "Offline Packs"
        case archive = "Backup & Restore"

        var id: Self { self }
        var pillar: Pillar {
            switch self {
            case .models: .models
            case .library, .recipes: .files
            case .voiceNotes, .media: .voiceMedia
            case .inbox, .aiProfile, .memoryProjects: .inboxProfile
            case .datasets, .archive, .localAccess, .overview: .offlinePacks
            }
        }
    }

    @State private var profileSummary = PortableAIProfile()
    @State private var snapshotCount = 0
    @State private var inboxPendingCount = 0
    @State private var appleFMStatus: AppleFoundationStatus = .unavailable("Checking availability…")
    @State private var appleFMCheckedAt: Date?
    @Namespace private var subPageNS
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var activePage: Page { selection.page ?? .models }
    private var activePillar: Pillar { activePage.pillar }

    private func openModelsFromCurrentPage() {
        let origin = activePage
        AppDelegate.current?.openLocalModels(returnTo: CloakReturnLink(sphere: .local, localPageRaw: origin.rawValue, label: origin.rawValue))
    }

    var body: some View {
        VStack(spacing: 0) {
            SettingsSubTabBar(
                tabs: Pillar.allCases,
                selection: Binding(
                    get: { activePillar },
                    set: { picked in if picked != activePillar { selection.page = picked.defaultPage } }
                ),
                title: { pillar in
                    if pillar == .inboxProfile, inboxPendingCount + profileSummary.pendingCount > 0 {
                        return "\(pillar.rawValue) (\(inboxPendingCount + profileSummary.pendingCount))"
                    }
                    return pillar.rawValue
                }
            )

            let tabs = activePillar.subPages
            if tabs.count > 1 {
                HStack(spacing: 6) {
                    ForEach(tabs) { tab in
                        let selected = activePage == tab
                        Button { withAnimation(reduceMotion ? nil : Motion.quick) { selection.page = tab } } label: {
                            Text(tab.rawValue)
                                .font(.caption.weight(selected ? .semibold : .medium))
                                .padding(.horizontal, 10).padding(.vertical, 4)
                                .background {
                                    if selected {
                                        Capsule().fill(Color.accentColor.opacity(0.16))
                                            .overlay(Capsule().strokeBorder(Color.accentColor.opacity(0.35), lineWidth: 0.75))
                                            .matchedGeometryEffect(id: "localSubPageActive", in: subPageNS)
                                    } else {
                                        Capsule().fill(Color.primary.opacity(0.045))
                                    }
                                }
                                .foregroundStyle(selected ? Color.accentColor : .secondary)
                        }
                        .buttonStyle(.tactile(Capsule(), pressScale: 0.97, hoverOpacity: 0.08, suppressHover: selected))
                        .accessibilityAddTraits(selected ? .isSelected : [])
                    }
                    Spacer()
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 7)
                Divider()
            }

            AppKitPaneDeck(selection: activePage) { AnyView(pageContent(for: $0)) }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .onAppear { refreshCounts() }
        .onReceive(NotificationCenter.default.publisher(for: KnowledgeSnapshotCoordinator.notification)) { _ in refreshCounts() }
    }

    @ViewBuilder
    private func pageContent(for active: Page) -> some View {
        switch active {
        case .models:
            LlamaPane(settings: chat.settings, downloads: downloads, adapterDownloads: adapterDownloads, rewording: supervisor.manifest.rewordingModel)
                .formStyle(.grouped)
                .scrollContentBackground(.hidden)
                .contentMargins(.top, 8, for: .scrollContent)
                .textSelection(.enabled)
        case .overview:
            overview
        case .library:
            LibraryAnswersView(chat: chat) { openModelsFromCurrentPage() }
        case .inbox:
            PrivateInboxView(chat: chat, openInChat: { AppDelegate.current?.openLocalChatWithDraft($0) }, openAIProfile: { selection.page = .aiProfile }, openModels: { openModelsFromCurrentPage() })
        case .aiProfile:
            AIProfileView(chat: chat) { openModelsFromCurrentPage() }
        case .memoryProjects:
            MemoryProjectsView(settings: chat.settings)
        case .recipes:
            RecipesWorkspaceView(
                chat: chat, showChat: showChat, openLibrary: { selection.page = .library },
                openModels: { openModelsFromCurrentPage() },
                runWithAgent: { folder, question in
                    try await runApprovedRecipe(folder: folder, question: question) { try await WorkspaceAnswer.cited(question, hits: $0, chat: chat) }
                },
                compareWithAgent: { folder, question, existingHits, onStage, onPartial in
                    try await runApprovedRecipeComparison(folder: folder, question: question, existingHits: existingHits, onStage: onStage, onPartial: onPartial)
                })
        case .voiceNotes:
            VoiceNotesView(supervisor: supervisor, downloads: downloads, openInChat: { AppDelegate.current?.openLocalChatWithDraft($0) }, openModels: { openModelsFromCurrentPage() })
                .formStyle(.grouped)
        case .media:
            MediaLibraryView()
        case .localAccess:
            LocalAccessPane(settings: chat.settings).formStyle(.grouped)
        case .datasets:
            OfflineDataPane(settings: chat.settings, manager: .shared).formStyle(.grouped)
        case .archive:
            LibraryArchiveView(settings: chat.settings)
        }
    }

    private func refreshCounts() {
        Task {
            let (summary, count, pendingInbox, fmStatus) = await Task.detached(priority: .userInitiated) {
                (PortableAIProfileStore.shared.load(), LocalKnowledgeHistoryStore.shared.list().count, PrivateInboxStore.shared.pendingCount(), AppleFoundationEngine.currentStatus())
            }.value
            profileSummary = summary; snapshotCount = count; inboxPendingCount = pendingInbox; appleFMStatus = fmStatus
        }
    }

    private func approvedSearchHits(folder: URL, question: String, existingHits: [LocalFolderRAGHit] = []) async throws -> [LocalFolderRAGHit] {
        let approved = Set(chat.settings.localContextOptions.approvedFolders.map(LocalFolderRAGIndex.canonicalPath))
        let target = LocalFolderRAGIndex.canonicalPath(folder.path)
        guard approved.contains(target) else { throw WorkspaceStop("Choose an approved folder.") }
        if !existingHits.isEmpty { return existingHits }
        return await Task.detached { LocalFolderRAGIndex.shared.search(query: question, folders: [target]) }.value
    }

    private func runApprovedRecipe(folder: URL, question: String, body: @MainActor ([LocalFolderRAGHit]) async throws -> String) async throws -> String {
        try await body(try await approvedSearchHits(folder: folder, question: question))
    }

    private func runApprovedRecipeComparison(
        folder: URL, question: String, existingHits: [LocalFolderRAGHit],
        onStage: (@MainActor @Sendable (WorkspaceAnswerStage) -> Void)?, onPartial: (@MainActor @Sendable (String) -> Void)?
    ) async throws -> WorkspaceGroundedResult {
        let hits = try await approvedSearchHits(folder: folder, question: question, existingHits: existingHits)
        return try await WorkspaceAnswer.answer(question, hits: hits, chat: chat, onStage: onStage, onPartial: onPartial)
    }

    private var appleFMTone: Tone {
        switch appleFMStatus {
        case .available: .ready; case .modelNotReady: .working
        case .appleIntelligenceNotEnabled: .attention; case .deviceNotEligible, .unavailable: .off
        }
    }

    private var overview: some View {
        Form {
            Section("Local chat model") {
                if let server = chat.settings.externalLocalSelection {
                    LabeledContent("Selected model", value: server.displayName)
                    LabeledContent("Local server", value: server.serverName)
                    Text("Cloak connects to this server on your Mac. It can’t verify whether the server forwards requests elsewhere.").font(.callout).foregroundStyle(.secondary)
                } else if let download = chat.answerDownload {
                    LabeledContent("Selected model", value: download.model.label)
                    LabeledContent("Model files") {
                        switch download.state {
                        case .installed: StatusPill("Downloaded", .ready)
                        case .downloading: StatusPill("Downloading", .working)
                        case .waitingForNetwork: StatusPill("Waiting", .attention)
                        case .retrying: StatusPill("Retrying", .working)
                        case .stopped: StatusPill("Download needed", .attention)
                        }
                    }
                } else { LabeledContent("Selected model", value: "None") }
                Button("Manage models…") { selection.page = .models }
            }
            Section("Apple Intelligence") {
                LabeledContent("On-device Foundation Models") { StatusPill(appleFMStatus.pillLabel, appleFMTone) }
                Toggle("Use Apple Foundation Models for Local Files, Profile & Recipes", isOn: Binding(get: { chat.settings.localUseAppleFoundationModels }, set: { chat.settings.localUseAppleFoundationModels = $0 }))
                Text(appleFMStatus.explanation).font(.caption).foregroundStyle(.secondary)
                HStack(spacing: 8) {
                    Button("Refresh Status") {
                        appleFMStatus = AppleFoundationEngine.currentStatus()
                        appleFMCheckedAt = .now
                    }.controlSize(.small).tip("Re-check macOS Apple Intelligence availability on this Mac.")
                    if let checked = appleFMCheckedAt {
                        Text("Checked \(checked.formatted(date: .omitted, time: .standard))").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                    }
                    if appleFMStatus.canOpenSystemSettings {
                        Button("Apple Intelligence Settings…") {
                            if let url = URL(string: "x-apple.systempreferences:com.apple.Siri-Settings.extension") { NSWorkspace.shared.open(url) }
                        }.controlSize(.small)
                    }
                }
            }
            Section("Personal intelligence") {
                LabeledContent("Portable AI Profile") {
                    HStack(spacing: 6) {
                        Text("\(profileSummary.approvedCount) approved").monospacedDigit()
                        if profileSummary.pendingCount > 0 { StatusPill("\(profileSummary.pendingCount) to review", .attention) }
                    }
                }
                LabeledContent("Saved projects", value: chat.settings.projectProfiles.count.formatted())
                if let project = chat.settings.activeProjectProfile { LabeledContent("Active project", value: project.name) }
                LabeledContent("Version snapshots", value: snapshotCount.formatted())
                LabeledContent("Private Inbox") { StatusPill(inboxPendingCount == 0 ? "Clear" : "\(inboxPendingCount) to triage", inboxPendingCount == 0 ? .ready : .attention) }
                LabeledContent("Agent permissions") {
                    let count = chat.settings.doorPaused ? 0 : door.liveActiveGrants.count
                    StatusPill(count == 0 ? "None active" : "\(count) active", count == 0 ? .off : .ready)
                }
                HStack(spacing: 8) {
                    Button("Private Inbox") { selection.page = .inbox }
                    Button("AI Profile") { selection.page = .aiProfile }
                    Button("Permissions") { AppDelegate.current?.showPermissions() }
                    Button("Activity") { AppDelegate.current?.showActivityDashboard() }
                }
            }
            Section("Documents & recipes") {
                LabeledContent("Privacy mode", value: chat.settings.securityProfile.title)
                LabeledContent("Approved folders", value: chat.settings.localContextOptions.approvedFolders.count.formatted())
                HStack(spacing: 8) {
                    Button("Open Files") { selection.page = .library }
                    Button("Recipes & offline") { selection.page = .recipes }
                    Button("Manage local access…") { selection.page = .localAccess }
                }
            }
            Section("Local chat activity") {
                LabeledContent("Requests in progress", value: chat.activeLocalRequestCount.formatted())
                if chat.isOpen {
                    LabeledContent("Local conversations in Chat", value: chat.conversations.filter { $0.isLlama && !$0.turns.isEmpty }.count.formatted())
                } else {
                    LabeledContent("Local conversations in Chat") { Button("Open Chat to load history…", action: showChat) }
                }
            }
        }
        .formStyle(.grouped)
        .scrollContentBackground(.hidden)
    }
}
