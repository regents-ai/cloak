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

    struct Estimate: Equatable, Sendable {
        let eligibleTurns: Int
        let bytes: Int
    }

    private struct EstimateKey: Hashable, Sendable {
        let id: UUID
        let turnCount: Int
        let answeredCount: Int
        let charCount: Int
        let nearModel: String?

        init(_ conversation: Conversation) {
            self.id = conversation.id
            self.turnCount = conversation.turns.count
            var answered = 0, chars = 0
            for t in conversation.turns {
                if let a = t.answer {
                    answered += 1
                    chars += t.sent.utf8.count + a.utf8.count
                }
            }
            self.answeredCount = answered
            self.charCount = chars
            self.nearModel = conversation.nearModel
        }
    }

    let folder: URL
    let settings: AppSettings
    private(set) var exported: [UUID: NearTraceExporter.ExportedFile] = [:]
    private(set) var estimates: [UUID: Estimate] = [:]
    private(set) var isExportingAll = false
    private(set) var exportProgress: (done: Int, total: Int)? = nil
    var errorMessage: String?

    @ObservationIgnored private var estimateKeys: [UUID: EstimateKey] = [:]
    @ObservationIgnored private var estimateTask: Task<Void, Never>?
    @ObservationIgnored private var exportAllTask: Task<Void, Never>?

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
    func estimatedBytes(for conversationID: UUID) -> Int? { estimates[conversationID]?.bytes }
    func eligibleTurnCount(for conversation: Conversation) -> Int {
        estimates[conversation.id]?.eligibleTurns ?? conversation.turns.count { $0.answer != nil }
    }

    func hasNewTurns(for conversation: Conversation) -> Bool {
        guard let file = exported[conversation.id] else { return false }
        if let est = estimates[conversation.id] {
            guard est.eligibleTurns > 0 else { return false }
            return est.eligibleTurns != file.turnCount || est.bytes != file.bytes
        }
        let answered = conversation.turns.count { $0.answer != nil }
        return answered > 0 && answered != file.turnCount
    }

    func refreshEstimates(for conversations: [Conversation]) {
        let liveIDs = Set(conversations.map(\.id))
        for staleID in estimateKeys.keys where !liveIDs.contains(staleID) {
            estimateKeys.removeValue(forKey: staleID)
            estimates.removeValue(forKey: staleID)
        }
        var stale: [(Conversation, EstimateKey)] = []
        for conv in conversations {
            let key = EstimateKey(conv)
            if estimateKeys[conv.id] != key || estimates[conv.id] == nil {
                stale.append((conv, key))
            }
        }
        guard !stale.isEmpty else { return }
        let pending = stale
        estimateTask?.cancel()
        estimateTask = Task { [weak self] in
            let computed: [(UUID, EstimateKey, Estimate)] = await Task.detached(priority: .utility) {
                var out: [(UUID, EstimateKey, Estimate)] = []
                out.reserveCapacity(pending.count)
                for (conv, key) in pending {
                    if Task.isCancelled { return [] }
                    let eligible = NearTraceExporter.eligibleTurns(in: conv).count
                    let bytes = eligible > 0 ? NearTraceExporter.estimatedBytes(for: conv) : 0
                    out.append((conv.id, key, Estimate(eligibleTurns: eligible, bytes: bytes)))
                }
                return out
            }.value
            guard !Task.isCancelled, let self else { return }
            for (id, key, est) in computed {
                self.estimateKeys[id] = key
                self.estimates[id] = est
            }
        }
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
            estimateKeys[conversation.id] = EstimateKey(conversation)
            estimates[conversation.id] = Estimate(eligibleTurns: file.turnCount, bytes: file.bytes)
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

    func exportAll(_ conversations: [Conversation]) {
        guard !isExportingAll, !conversations.isEmpty else { return }
        errorMessage = nil
        isExportingAll = true
        exportProgress = (0, conversations.count)
        let targetFolder = self.folder
        exportAllTask?.cancel()
        exportAllTask = Task { [weak self] in
            defer {
                if let self {
                    self.isExportingAll = false
                    self.exportProgress = nil
                }
            }
            var failed = 0
            var exportedAny = false
            for (idx, conv) in conversations.enumerated() {
                guard !Task.isCancelled else { return }
                let result: Result<NearTraceExporter.ExportedFile, any Error> = await Task.detached(priority: .userInitiated) {
                    do { return .success(try NearTraceExporter.export(conv, to: targetFolder)) }
                    catch { return .failure(error) }
                }.value
                guard !Task.isCancelled, let self else { return }
                switch result {
                case .success(let file):
                    self.exported[conv.id] = file
                    self.estimateKeys[conv.id] = EstimateKey(conv)
                    self.estimates[conv.id] = Estimate(eligibleTurns: file.turnCount, bytes: file.bytes)
                    exportedAny = true
                case .failure:
                    failed += 1
                }
                self.exportProgress = (idx + 1, conversations.count)
            }
            guard let self else { return }
            if exportedAny && !self.settings.nearShareTraces { self.settings.nearShareTraces = true }
            if failed > 0 {
                self.errorMessage = failed == 1
                    ? "Couldn't export 1 trace. Check free space and try again."
                    : "Couldn't export \(failed.formatted()) traces. Check free space and try again."
            }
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
