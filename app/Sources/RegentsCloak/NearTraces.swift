import AppKit
import CloakChat
import CloakControl
import Foundation
import Observation

/// Observable controller for Cloak's local `Traces` folder (Letta Trajectory v1 exports).
@MainActor
@Observable
final class NearTraces {
    static let gatewayWebsiteURL = URL(string: "https://gateway.near.ai")!
    static let traceCommonsGitHubURL = URL(string: "https://github.com/TraceCommons/trace-commons")!

    let folder: URL
    let settings: AppSettings
    private(set) var exported: [UUID: NearTraceExporter.ExportedFile] = [:]
    var errorMessage: String?

    init(folder: URL = Places.support.appending(path: "Traces"), settings: AppSettings = .standard) {
        self.folder = folder; self.settings = settings
        refreshAsync()
    }

    func refreshAsync() {
        let folder = self.folder
        Task { [weak self] in
            self?.exported = await Task.detached(priority: .utility) { NearTraceExporter.scan(in: folder) }.value
        }
    }

    func refresh() { exported = NearTraceExporter.scan(in: folder) }
    var exportedCount: Int { exported.count }
    var exportedBytes: Int { exported.values.reduce(0) { $0 + $1.bytes } }
    func file(for conversationID: UUID) -> NearTraceExporter.ExportedFile? { exported[conversationID] }
    func isExported(_ conversationID: UUID) -> Bool { exported[conversationID] != nil }

    func hasNewTurns(for conversation: Conversation) -> Bool {
        guard let file = exported[conversation.id] else { return false }
        let answered = NearTraceExporter.eligibleTurns(in: conversation).count
        guard answered > 0 else { return false }
        return answered != file.turnCount || NearTraceExporter.estimatedBytes(for: conversation) != file.bytes
    }

    func setEnabled(_ enabled: Bool, deleteFiles: Bool = false) {
        errorMessage = nil
        if enabled {
            do { try NearTraceExporter.prepareFolder(folder); settings.nearShareTraces = true; refresh() }
            catch { errorMessage = "Couldn't create the Traces folder. Check free space and try again." }
        } else {
            if deleteFiles {
                do { try NearTraceExporter.removeAll(in: folder) }
                catch { errorMessage = "Couldn't remove some exported traces."; refresh(); return }
            }
            settings.nearShareTraces = false; refresh()
        }
    }

    @discardableResult
    func export(_ conversation: Conversation) -> Bool {
        errorMessage = nil
        do {
            let file = try NearTraceExporter.export(conversation, to: folder)
            if !settings.nearShareTraces { settings.nearShareTraces = true }
            exported[conversation.id] = file
            return true
        } catch {
            errorMessage = switch error {
            case .notNearChat: "Only NEAR AI chats can be exported as traces."
            case .noAnsweredTurns: "Wait for at least one reply before exporting this chat."
            case .io: "Couldn't save the trace. Check free space and try again."
            }
            return false
        }
    }

    func remove(_ conversationID: UUID) {
        errorMessage = nil
        do { try NearTraceExporter.remove(conversationID: conversationID, from: folder); exported.removeValue(forKey: conversationID) }
        catch { errorMessage = "Couldn't remove the exported trace." }
    }

    func revealInFinder() {
        errorMessage = nil
        do { try NearTraceExporter.prepareFolder(folder); NSWorkspace.shared.activateFileViewerSelecting([folder]) }
        catch { errorMessage = "Couldn't open the Traces folder." }
    }

    func copyFolderPath() {
        _ = try? NearTraceExporter.prepareFolder(folder)
        Clipboard.copy(folder.path)
    }

    var installedGatewayAppURL: URL? {
        for bundleID in ["ai.tracecommons.shell", "ai.near.gateway"] {
            if let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID) { return url }
        }
        let candidates = ["/Applications/NEAR AI Gateway.app", "/Applications/Near AI Gateway.app",
                          "\(NSHomeDirectory())/Applications/NEAR AI Gateway.app", "\(NSHomeDirectory())/Applications/Near AI Gateway.app"]
        return candidates.first(where: { FileManager.default.fileExists(atPath: $0) }).map { URL(fileURLWithPath: $0) }
    }

    func openGatewayAppOrWebsite() {
        if let appURL = installedGatewayAppURL { NSWorkspace.shared.openApplication(at: appURL, configuration: .init()) }
        else { NSWorkspace.shared.open(Self.gatewayWebsiteURL) }
    }
}
