import CloakChat
import CloakControl
import CloakDoor
import SwiftUI

struct LocalWorkspaceView: View {
    let chat: Chat
    let showChat: @MainActor () -> Void

    private enum Page: String, CaseIterable, Identifiable {
        case overview = "Overview"
        case library = "Library"
        case voice = "Voice Inbox"
        case recipes = "Recipes & offline"
        case media = "Media search"
        case datasets = "Offline data"
        case archive = "Export & restore"

        var id: Self { self }

        var symbol: String {
            switch self {
            case .overview: "laptopcomputer"
            case .library: "books.vertical"
            case .voice: "waveform"
            case .recipes: "list.bullet.rectangle"
            case .media: "photo.on.rectangle"
            case .datasets: "externaldrive"
            case .archive: "lock.doc"
            }
        }
    }

    @State private var page: Page? = .overview

    var body: some View {
        NavigationSplitView {
            List(Page.allCases.filter { $0 != .media || Places.isDev }, selection: $page) { item in
                Label(item.rawValue, systemImage: item.symbol)
                    .sidebarHover(selected: page == item)
            }
            .listStyle(.sidebar)
            .navigationSplitViewColumnWidth(min: 160, ideal: 180, max: 220)
        } detail: {
            switch page ?? .overview {
            case .overview:
                overview
            case .library:
                LibraryAnswersView(chat: chat) {
                    AppDelegate.current?.showLocalModelsSettings(.models)
                }
            case .voice:
                VoiceNotesView(
                    supervisor: chat.supervisor,
                    downloads: chat.downloads,
                    openInChat: { draft in
                        AppDelegate.current?.openLocalChatWithDraft(draft)
                    },
                    openModels: {
                        AppDelegate.current?.showLocalModelsSettings(.models)
                    }
                ).formStyle(.grouped)
            case .recipes:
                RecipesWorkspaceView(
                    chat: chat,
                    showChat: showChat,
                    runWithAgent: { folder, question in
                        try await runApprovedRecipe(folder: folder, question: question) { hits in
                            try await WorkspaceAnswer.cited(question, hits: hits, chat: chat)
                        }
                    },
                    compareWithAgent: { folder, question in
                        try await runApprovedRecipe(folder: folder, question: question) { hits in
                            try await WorkspaceAnswer.answer(question, hits: hits, chat: chat).formattedWithCitations
                        }
                    }
                )
            case .media:
                MediaLibraryView()
            case .datasets:
                OfflineDataPane(settings: chat.settings, manager: .shared).formStyle(.grouped)
            case .archive:
                LibraryArchiveView(settings: chat.settings)
            }
        }
        .frame(minWidth: 760, minHeight: 480)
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
                        case .installed: Text("Downloaded")
                        case .downloading: Text("Downloading…")
                        case .waitingForNetwork: Text("Waiting for network")
                        case .retrying: Text("Waiting to retry")
                        case .stopped: Text("Download needed")
                        }
                    }
                } else {
                    LabeledContent("Selected model", value: "None")
                }
                Button("Manage models…") { AppDelegate.current?.showLocalModelsSettings(.models) }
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

            Section("Data access") {
                LabeledContent("Privacy mode", value: chat.settings.securityProfile.title)
                if let project = chat.settings.activeProjectProfile {
                    LabeledContent("Current project", value: project.name)
                }
                LabeledContent("Approved Library folders", value: chat.settings.localContextOptions.approvedFolders.count.formatted())
                HStack {
                    Button("Open Library") { page = .library }
                    Button("Manage local access…") { AppDelegate.current?.showLocalModelsSettings(.localAccess) }
                }
            }
        }
        .formStyle(.grouped)
    }
}
