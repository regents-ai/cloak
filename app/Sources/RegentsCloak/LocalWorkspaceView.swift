import AppKit
import CloakChat
import CloakControl
import CloakDoor
import Observation
import SwiftUI

struct LocalWorkspaceView: View {
    @MainActor
    @Observable
    final class Selection {
        var page: Page? = .overview
    }

    let chat: Chat
    let door: Door
    let showChat: @MainActor () -> Void
    @Bindable var selection: Selection

    enum Page: String, CaseIterable, Identifiable {
        case overview = "Overview"
        case activity = "Activity"
        case library = "Library"
        case inbox = "Private Inbox"
        case aiProfile = "AI Profile"
        case memoryProjects = "Memory & Projects"
        case recipes = "Recipes"
        case media = "Media"
        case permissions = "Permissions"
        case datasets = "Offline Data"
        case archive = "Backup & Restore"

        var id: Self { self }

        var symbol: String {
            switch self {
            case .overview: "laptopcomputer"
            case .activity: "waveform.path.ecg"
            case .library: "books.vertical"
            case .inbox: "tray.and.arrow.down"
            case .aiProfile: "person.text.rectangle"
            case .memoryProjects: "tray.full"
            case .recipes: "list.bullet.rectangle"
            case .media: "photo.on.rectangle"
            case .permissions: "hand.raised"
            case .datasets: "externaldrive"
            case .archive: "lock.doc"
            }
        }
    }

    @State private var profileSummary = PortableAIProfile()
    @State private var snapshotCount = 0
    @State private var inboxPendingCount = 0
    @State private var appleFMStatus: AppleFoundationStatus = .unavailable("Checking availability…")

    var body: some View {
        NavigationSplitView {
            List(selection: $selection.page) {
                Section("Home") {
                    sidebarRow(.overview)
                    sidebarRow(.activity)
                }
                Section("Knowledge") {
                    sidebarRow(.library)
                    sidebarRow(.inbox)
                    sidebarRow(.aiProfile)
                    sidebarRow(.memoryProjects)
                }
                Section("Work") {
                    sidebarRow(.recipes)
                    if Places.isDev {
                        sidebarRow(.media)
                    }
                }
                Section("Control & Backup") {
                    sidebarRow(.permissions)
                    sidebarRow(.datasets)
                    sidebarRow(.archive)
                }
            }
            .listStyle(.sidebar)
            .navigationSplitViewColumnWidth(min: 185, ideal: 205, max: 245)
        } detail: {
            AppKitPaneDeck(selection: selection.page ?? .overview) { active in
                AnyView(pageContent(for: active))
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(minWidth: 840, minHeight: 540)
        .onAppear { refreshCounts() }
        .onReceive(NotificationCenter.default.publisher(for: KnowledgeSnapshotCoordinator.notification)) { _ in
            refreshCounts()
        }
    }

    private func sidebarRow(_ item: Page) -> some View {
        HStack(spacing: 6) {
            Label(item.rawValue, systemImage: item.symbol)
            if item == .aiProfile, profileSummary.pendingCount > 0 {
                Spacer()
                sidebarBadge("\(profileSummary.pendingCount)", tint: .orange)
            } else if item == .inbox, inboxPendingCount > 0 {
                Spacer()
                sidebarBadge("\(inboxPendingCount)", tint: .blue)
            } else if item == .permissions {
                let active = door.permissionCenter.activeGrants.count
                if active > 0 {
                    Spacer()
                    sidebarBadge("\(active)", tint: .green)
                }
            }
        }
        .tag(item)
        .sidebarHover(selected: selection.page == item)
    }

    private func sidebarBadge(_ text: String, tint: Color) -> some View {
        Text(text)
            .font(.caption2.weight(.semibold).monospacedDigit())
            .padding(.horizontal, 6)
            .padding(.vertical, 1)
            .background(tint.opacity(0.22), in: Capsule())
    }

    @ViewBuilder
    private func pageContent(for active: Page) -> some View {
        switch active {
        case .overview:
            overview
        case .activity:
            ActivityDashboardView(
                door: door,
                settings: chat.settings,
                openPermissions: { selection.page = .permissions },
                openConnectedApps: { AppDelegate.current?.showAgents() }
            )
        case .library:
            LibraryAnswersView(chat: chat) {
                AppDelegate.current?.showLocalModelsSettings(.models)
            }
        case .inbox:
            PrivateInboxView(
                chat: chat,
                openInChat: { draft in
                    AppDelegate.current?.openLocalChatWithDraft(draft)
                },
                openAIProfile: { selection.page = .aiProfile },
                openModels: {
                    AppDelegate.current?.showLocalModelsSettings(.models)
                }
            )
        case .aiProfile:
            AIProfileView(chat: chat) {
                AppDelegate.current?.showLocalModelsSettings(.models)
            }
        case .memoryProjects:
            MemoryProjectsView(settings: chat.settings)
        case .permissions:
            PermissionsView(door: door, settings: chat.settings) {
                AppDelegate.current?.showAgents()
            }
        case .recipes:
            RecipesWorkspaceView(
                chat: chat,
                showChat: showChat,
                openLibrary: { selection.page = .library },
                openModels: { AppDelegate.current?.showLocalModelsSettings(.models) },
                runWithAgent: { folder, question in
                    try await runApprovedRecipe(folder: folder, question: question) { hits in
                        try await WorkspaceAnswer.cited(question, hits: hits, chat: chat)
                    }
                },
                compareWithAgent: { folder, question, existingHits, onStage, onPartial in
                    try await runApprovedRecipeComparison(
                        folder: folder,
                        question: question,
                        existingHits: existingHits,
                        onStage: onStage,
                        onPartial: onPartial
                    )
                }
            )
        case .media:
            MediaLibraryView()
        case .datasets:
            OfflineDataPane(settings: chat.settings, manager: .shared)
                .formStyle(.grouped)
        case .archive:
            LibraryArchiveView(settings: chat.settings)
        }
    }

    private func refreshCounts() {
        Task {
            let (summary, count, pendingInbox, fmStatus) = await Task.detached(priority: .userInitiated) {
                (
                    PortableAIProfileStore.shared.load(),
                    LocalKnowledgeHistoryStore.shared.list().count,
                    PrivateInboxStore.shared.pendingCount(),
                    AppleFoundationEngine.currentStatus()
                )
            }.value
            profileSummary = summary
            snapshotCount = count
            inboxPendingCount = pendingInbox
            appleFMStatus = fmStatus
        }
    }

    private func runApprovedRecipe(
        folder: URL,
        question: String,
        body: @MainActor ([LocalFolderRAGHit]) async throws -> String
    ) async throws -> String {
        let approved = Set(chat.settings.localContextOptions.approvedFolders.map(LocalFolderRAGIndex.canonicalPath))
        let targetFolder = LocalFolderRAGIndex.canonicalPath(folder.path)
        guard approved.contains(targetFolder) else { throw WorkspaceStop("Choose an approved folder.") }
        let hits = await Task.detached {
            LocalFolderRAGIndex.shared.search(query: question, folders: [targetFolder])
        }.value
        return try await body(hits)
    }

    private func runApprovedRecipeComparison(
        folder: URL,
        question: String,
        existingHits: [LocalFolderRAGHit],
        onStage: (@MainActor @Sendable (WorkspaceAnswerStage) -> Void)?,
        onPartial: (@MainActor @Sendable (String) -> Void)?
    ) async throws -> WorkspaceGroundedResult {
        let approved = Set(chat.settings.localContextOptions.approvedFolders.map(LocalFolderRAGIndex.canonicalPath))
        let targetFolder = LocalFolderRAGIndex.canonicalPath(folder.path)
        guard approved.contains(targetFolder) else { throw WorkspaceStop("Choose an approved folder.") }

        let hits: [LocalFolderRAGHit]
        if !existingHits.isEmpty {
            hits = existingHits
        } else {
            hits = await Task.detached {
                LocalFolderRAGIndex.shared.search(query: question, folders: [targetFolder])
            }.value
        }
        return try await WorkspaceAnswer.answer(
            question,
            hits: hits,
            chat: chat,
            onStage: onStage,
            onPartial: onPartial
        )
    }

    private var appleFMTone: Tone {
        switch appleFMStatus {
        case .available: .ready
        case .modelNotReady: .working
        case .appleIntelligenceNotEnabled: .attention
        case .deviceNotEligible, .unavailable: .off
        }
    }

    private var overview: some View {
        Form {
            Section("Local chat model") {
                if let server = chat.settings.externalLocalSelection {
                    LabeledContent("Selected model", value: server.displayName)
                    LabeledContent("Local server", value: server.serverName)
                    Text("Cloak connects to this server on your Mac. It can’t verify whether the server forwards requests elsewhere.")
                        .font(.callout).foregroundStyle(.secondary)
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
                } else {
                    LabeledContent("Selected model", value: "None")
                }
                Button("Manage models…") { AppDelegate.current?.showLocalModelsSettings(.models) }
            }

            Section("Apple Intelligence") {
                LabeledContent("On-device Foundation Models") {
                    StatusPill(appleFMStatus.pillLabel, appleFMTone)
                }
                Toggle("Use Apple Foundation Models for Library, Profile & Recipes", isOn: Binding(
                    get: { chat.settings.localUseAppleFoundationModels },
                    set: { chat.settings.localUseAppleFoundationModels = $0 }
                ))
                Text(appleFMStatus.explanation)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                HStack(spacing: 8) {
                    Button("Refresh Status") {
                        appleFMStatus = AppleFoundationEngine.currentStatus()
                    }
                    .controlSize(.small)
                    if appleFMStatus.canOpenSystemSettings {
                        Button("Apple Intelligence Settings…") {
                            if let url = URL(string: "x-apple.systempreferences:com.apple.Siri-Settings.extension") {
                                NSWorkspace.shared.open(url)
                            }
                        }
                        .controlSize(.small)
                    }
                }
            }

            Section("Personal intelligence") {
                LabeledContent("Portable AI Profile") {
                    HStack(spacing: 6) {
                        Text("\(profileSummary.approvedCount) approved")
                            .monospacedDigit()
                        if profileSummary.pendingCount > 0 {
                            StatusPill("\(profileSummary.pendingCount) to review", .attention)
                        }
                    }
                }
                LabeledContent("Saved projects", value: chat.settings.projectProfiles.count.formatted())
                if let project = chat.settings.activeProjectProfile {
                    LabeledContent("Active project", value: project.name)
                }
                LabeledContent("Version snapshots", value: snapshotCount.formatted())
                LabeledContent("Private Inbox") {
                    StatusPill(
                        inboxPendingCount == 0 ? "Clear" : "\(inboxPendingCount) to triage",
                        inboxPendingCount == 0 ? .ready : .attention
                    )
                }
                LabeledContent("Agent permissions") {
                    let count = door.permissionCenter.activeGrants.count
                    StatusPill(count == 0 ? "None active" : "\(count) active", count == 0 ? .off : .ready)
                }
                HStack(spacing: 8) {
                    Button("Private Inbox") { selection.page = .inbox }
                    Button("AI Profile") { selection.page = .aiProfile }
                    Button("Permissions") { selection.page = .permissions }
                    Button("Activity") { selection.page = .activity }
                }
            }

            Section("Documents & recipes") {
                LabeledContent("Privacy mode", value: chat.settings.securityProfile.title)
                LabeledContent("Approved Library folders", value: chat.settings.localContextOptions.approvedFolders.count.formatted())
                HStack(spacing: 8) {
                    Button("Open Library") { selection.page = .library }
                    Button("Recipes & offline") { selection.page = .recipes }
                    Button("Manage local access…") { AppDelegate.current?.showLocalModelsSettings(.localAccess) }
                }
            }

            Section("Local chat activity") {
                LabeledContent("Requests in progress", value: chat.activeLocalRequestCount.formatted())
                if chat.isOpen {
                    let localChats = chat.conversations.filter { $0.isLlama && !$0.turns.isEmpty }
                    LabeledContent("Local conversations in Chat", value: localChats.count.formatted())
                } else {
                    LabeledContent("Local conversations in Chat") {
                        Button("Open Chat to load history…", action: showChat)
                    }
                }
            }
        }
        .formStyle(.grouped)
    }
}
