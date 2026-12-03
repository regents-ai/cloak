import CloakChat
import CloakControl
import CloakDoor
import SwiftUI

struct LocalWorkspaceView: View {
    let chat: Chat
    let showChat: @MainActor () -> Void

    private var libraryAgent: (@MainActor (String, [LocalFolderRAGHit]) async throws -> String)? {
        guard WorkspaceAnswer.helper() != nil else { return nil }
        return { question, hits in try await WorkspaceAnswer.cited(question, hits: hits, chat: chat) }
    }

    var body: some View {
        TabView {
            Tab("Library", systemImage: "books.vertical") {
                LibraryAnswersView(askAgent: libraryAgent)
            }
            Tab("Recipes & offline", systemImage: "list.bullet.rectangle") {
                RecipesWorkspaceView(chat: chat, showChat: showChat, runWithAgent: { folder, question in
                    let approved = chat.settings.localContextOptions.approvedFolders.map { URL(filePath: $0).standardizedFileURL }
                    guard approved.contains(folder.standardizedFileURL) else { throw WorkspaceStop("Choose an approved folder.") }
                    let hits = await Task.detached { LocalFolderRAGIndex.shared.search(query: question, folders: [folder.path]) }.value
                    return try await WorkspaceAnswer.cited(question, hits: hits, chat: chat)
                })
            }
            Tab("Voice Inbox", systemImage: "waveform") {
                VoiceNotesView(supervisor: chat.supervisor, downloads: chat.downloads) { draft in
                    AppDelegate.current?.openLocalChatWithDraft(draft)
                }.formStyle(.grouped)
            }
            if Places.isDev {
                Tab("Media search", systemImage: "photo.on.rectangle") { MediaLibraryView() }
            }
            Tab("Export & restore", systemImage: "lock.doc") {
                LibraryArchiveView(settings: chat.settings)
            }
        }
        .padding(12)
        .frame(minWidth: 640, minHeight: 450)
    }
}
