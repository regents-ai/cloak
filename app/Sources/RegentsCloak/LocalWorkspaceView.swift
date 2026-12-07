import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import Observation
import SwiftUI

struct LocalWorkspaceView: View {
    @MainActor @Observable
    final class Selection {
        var page: Page? = .library
    }

    let chat: Chat; let supervisor: Supervisor; let downloads: [ModelDownload]
    let door: Door; let showChat: @MainActor () -> Void
    @Bindable var selection: Selection

    /// Five calm top-level Library pillars grouping all local-only features cleanly.
    enum Pillar: String, CaseIterable, Identifiable {
        case files = "Files"
        case voiceMedia = "Voice & Media"
        case inboxProfile = "Inbox & Profile"
        case offlinePacks = "Offline Packs"
        case activityAccess = "Activity & Access"

        var id: Self { self }
        var symbol: String {
            switch self {
            case .files: "books.vertical"; case .voiceMedia: "waveform"; case .inboxProfile: "tray.and.arrow.down"
            case .offlinePacks: "externaldrive"; case .activityAccess: "waveform.path.ecg"
            }
        }
        var defaultPage: Page {
            switch self {
            case .files: .library; case .voiceMedia: .voiceNotes; case .inboxProfile: .inbox
            case .offlinePacks: .datasets; case .activityAccess: .activity
            }
        }
        var subPages: [Page] {
            switch self {
            case .files: [.library, .recipes]
            case .voiceMedia: Places.isDev ? [.voiceNotes, .media] : [.voiceNotes]
            case .inboxProfile: [.inbox, .aiProfile, .memoryProjects]
            case .offlinePacks: [.datasets, .archive]
            case .activityAccess: [.activity, .permissions, .localAccess, .overview]
            }
        }
    }

    enum Page: String, CaseIterable, Identifiable {
        case overview = "Summary"
        case activity = "Activity"
        case library = "Files & Search"
        case inbox = "Private Inbox"
        case aiProfile = "AI Profile"
        case memoryProjects = "Memory & Projects"
        case recipes = "Recipes"
        case voiceNotes = "Voice Notes"
        case media = "Media"
        case permissions = "Permissions"
        case localAccess = "Local Access"
        case datasets = "Offline Packs"
        case archive = "Backup & Restore"

        var id: Self { self }
        var pillar: Pillar {
            switch self {
            case .library, .recipes: .files
            case .voiceNotes, .media: .voiceMedia
            case .inbox, .aiProfile, .memoryProjects: .inboxProfile
            case .datasets, .archive: .offlinePacks
            case .overview, .activity, .permissions, .localAccess: .activityAccess
            }
        }
        var symbol: String {
            switch self {
            case .overview: "laptopcomputer"; case .activity: "waveform.path.ecg"; case .library: "books.vertical"
            case .inbox: "tray.and.arrow.down"; case .aiProfile: "person.text.rectangle"; case .memoryProjects: "tray.full"
            case .recipes: "list.bullet.rectangle"; case .voiceNotes: "waveform"; case .media: "photo.on.rectangle"
            case .permissions: "hand.raised"; case .localAccess: "calendar.badge.clock"; case .datasets: "externaldrive"; case .archive: "lock.doc"
            }
        }
    }

    @State private var profileSummary = PortableAIProfile()
    @State private var snapshotCount = 0
    @State private var inboxPendingCount = 0
    @State private var appleFMStatus: AppleFoundationStatus = .unavailable("Checking availability…")
    @State private var appleFMCheckedAt: Date?

    private var activePage: Page { selection.page ?? .library }
    private var activePillar: Pillar { activePage.pillar }

    var body: some View {
        NavigationSplitView {
            List(Pillar.allCases, selection: Binding<Pillar?>(
                get: { activePillar },
                set: { picked in if let picked, picked != activePillar { selection.page = picked.defaultPage } }
            )) { pillarRow($0) }
            .listStyle(.sidebar)
            .navigationSplitViewColumnWidth(min: 185, ideal: 205, max: 245)
        } detail: {
            VStack(spacing: 0) {
                let tabs = activePillar.subPages
                if tabs.count > 1 {
                    Picker("Section", selection: Binding<Page>(get: { activePage }, set: { selection.page = $0 })) {
                        ForEach(tabs) { Text($0.rawValue).tag($0) }
                    }
                    .pickerStyle(.segmented).labelsHidden().fixedSize(horizontal: true, vertical: false).padding(.horizontal, 20).padding(.vertical, 10)
                    Divider()
                }
                AppKitPaneDeck(selection: activePage) { AnyView(pageContent(for: $0)) }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .navigationTitle(activePillar.rawValue)
        }
        .frame(minWidth: 840, minHeight: 540)
        .bugReportCornerButton()
        .onAppear { refreshCounts() }
        .onReceive(NotificationCenter.default.publisher(for: KnowledgeSnapshotCoordinator.notification)) { _ in refreshCounts() }
    }

    private func pillarRow(_ pillar: Pillar) -> some View {
        HStack(spacing: 6) {
            Label(pillar.rawValue, systemImage: pillar.symbol)
            if pillar == .inboxProfile, inboxPendingCount + profileSummary.pendingCount > 0 {
                Spacer(); sidebarBadge("\(inboxPendingCount + profileSummary.pendingCount)", tint: .blue)
            } else if pillar == .activityAccess, door.permissionCenter.activeGrants.count > 0 {
                Spacer(); sidebarBadge("\(door.permissionCenter.activeGrants.count)", tint: .green)
            }
        }
        .tag(pillar)
        .sidebarHover(selected: activePillar == pillar)
    }

    private func sidebarBadge(_ text: String, tint: Color) -> some View {
        Text(text).font(.caption2.weight(.semibold).monospacedDigit())
            .padding(.horizontal, 6).padding(.vertical, 1).background(tint.opacity(0.22), in: Capsule())
    }

    @ViewBuilder
    private func pageContent(for active: Page) -> some View {
        switch active {
        case .overview: overview
        case .activity:
            ActivityDashboardView(door: door, settings: chat.settings, openPermissions: { selection.page = .permissions }, openConnectedApps: { AppDelegate.current?.showAgents() })
        case .library:
            LibraryAnswersView(chat: chat) { AppDelegate.current?.showLocalModelsSettings(.models) }
        case .inbox:
            PrivateInboxView(chat: chat, openInChat: { AppDelegate.current?.openLocalChatWithDraft($0) }, openAIProfile: { selection.page = .aiProfile }, openModels: { AppDelegate.current?.showLocalModelsSettings(.models) })
        case .aiProfile:
            AIProfileView(chat: chat) { AppDelegate.current?.showLocalModelsSettings(.models) }
        case .memoryProjects: MemoryProjectsView(settings: chat.settings)
        case .permissions:
            PermissionsView(door: door, settings: chat.settings) { AppDelegate.current?.showAgents() }
        case .recipes:
            RecipesWorkspaceView(
                chat: chat, showChat: showChat, openLibrary: { selection.page = .library },
                openModels: { AppDelegate.current?.showLocalModelsSettings(.models) },
                runWithAgent: { folder, question in
                    try await runApprovedRecipe(folder: folder, question: question) { try await WorkspaceAnswer.cited(question, hits: $0, chat: chat) }
                },
                compareWithAgent: { folder, question, existingHits, onStage, onPartial in
                    try await runApprovedRecipeComparison(folder: folder, question: question, existingHits: existingHits, onStage: onStage, onPartial: onPartial)
                })
        case .voiceNotes:
            VoiceNotesView(supervisor: supervisor, downloads: downloads, openInChat: { AppDelegate.current?.openLocalChatWithDraft($0) }, openModels: { AppDelegate.current?.showLocalModelsSettings(.models) })
                .formStyle(.grouped)
        case .media: MediaLibraryView()
        case .localAccess: LocalAccessPane(settings: chat.settings).formStyle(.grouped)
        case .datasets: OfflineDataPane(settings: chat.settings, manager: .shared).formStyle(.grouped)
        case .archive: LibraryArchiveView(settings: chat.settings)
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
                Button("Manage models…") { AppDelegate.current?.showLocalModelsSettings(.models) }
            }
            Section("Apple Intelligence") {
                LabeledContent("On-device Foundation Models") { StatusPill(appleFMStatus.pillLabel, appleFMTone) }
                Toggle("Use Apple Foundation Models for Library, Profile & Recipes", isOn: Binding(get: { chat.settings.localUseAppleFoundationModels }, set: { chat.settings.localUseAppleFoundationModels = $0 }))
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
                    LabeledContent("Local conversations in Chat", value: chat.conversations.filter { $0.isLlama && !$0.turns.isEmpty }.count.formatted())
                } else {
                    LabeledContent("Local conversations in Chat") { Button("Open Chat to load history…", action: showChat) }
                }
            }
        }
        .formStyle(.grouped)
    }
}
