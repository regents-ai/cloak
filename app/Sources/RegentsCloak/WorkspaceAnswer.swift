import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import Foundation
import Observation
import os

struct WorkspaceStop: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

enum WorkspaceAnswerStage: Sendable, Equatable {
    case verifyingSources, selectingPassages, startingModel, answering
    var label: String {
        switch self {
        case .verifyingSources: "Checking sources"
        case .selectingPassages: "Picking passages"
        case .startingModel: "Starting model"
        case .answering: "Answering"
        }
    }
}

struct WorkspaceCitedSource: Identifiable, Sendable, Equatable {
    let number: Int
    let hit: LocalFolderRAGHit
    var id: String { "\(number)-\(hit.id)" }
}

struct WorkspaceGroundedResult: Sendable, Equatable {
    let answer: String
    let thinking: String?
    let citedSources: [WorkspaceCitedSource]
    let checkedSources: [WorkspaceCitedSource]
    let modelLabel: String
    let usedAgentSelection: Bool

    var citedHits: [LocalFolderRAGHit] { citedSources.map(\.hit) }
    var checkedHits: [LocalFolderRAGHit] { checkedSources.map(\.hit) }
    var displaySources: [WorkspaceCitedSource] { citedSources.isEmpty ? checkedSources : citedSources }
    var formattedWithCitations: String {
        guard !displaySources.isEmpty else { return answer }
        return "\(answer)\n\nSources:\n\(displaySources.map { "[\($0.number)] \($0.hit.formattedHeader)" }.joined(separator: "\n"))"
    }
}

@MainActor
enum WorkspaceAnswer {
    static func usesAppleFoundation(chat: Chat) -> Bool {
        chat.settings.localUseAppleFoundationModels && chat.settings.externalLocalSelection == nil
    }

    static func isReady(chat: Chat) -> Bool {
        usesAppleFoundation(chat: chat)
            ? AppleFoundationEngine.currentStatus().isAvailable
            : (chat.settings.externalLocalSelection == nil && chat.llamaBlock == nil)
    }

    static func helper() -> URL? {
        guard Places.isDev else { return nil }
        let url = Bundle.main.bundleURL.appending(path: "Contents/Helpers/cloak-workspace-agent")
        guard (try? url.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) == false,
              FileManager.default.isExecutableFile(atPath: url.path) else { return nil }
        return url
    }

    static func answer(
        _ question: String, hits: [LocalFolderRAGHit], chat: Chat,
        onStage: (@MainActor @Sendable (WorkspaceAnswerStage) -> Void)? = nil,
        onPartial: (@MainActor @Sendable (String) -> Void)? = nil
    ) async throws -> WorkspaceGroundedResult {
        let trimmed = question.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw WorkspaceStop("Enter a question first.") }
        guard !hits.isEmpty else { throw WorkspaceStop("No matching source passages.") }

        if usesAppleFoundation(chat: chat) {
            onStage?(.verifyingSources)
            let roots = chat.settings.localContextOptions.approvedFolders.map(LocalFolderRAGIndex.canonicalPath)
            try await assertReadable(hits, folders: roots)
            onStage?(.answering)
            let reply = try await AppleFoundationEngine.answerGrounded(question: trimmed, hits: hits, onPartial: mainBridge(onPartial))
            try Task.checkCancellation()
            try await assertReadable(reply.chosenHits, folders: roots)
            return WorkspaceGroundedResult(
                answer: reply.text, thinking: nil,
                citedSources: reply.citedIndices.map { WorkspaceCitedSource(number: $0, hit: reply.chosenHits[$0 - 1]) },
                checkedSources: reply.chosenHits.enumerated().map { WorkspaceCitedSource(number: $0.offset + 1, hit: $0.element) },
                modelLabel: AppleFoundationEngine.displayLabel, usedAgentSelection: false)
        }

        let scope = try ScopeMonitor(chat: chat)
        onStage?(.verifyingSources)
        let verifiedHits = try await verifyAllHits(hits, scope: scope)
        let chosenHits: [LocalFolderRAGHit]; let usedAgentSelection: Bool
        if let helperURL = helper(), scope.model.engine == .vmlx || scope.model.engine == .nano {
            onStage?(.selectingPassages)
            let chosen = try await selectWithConfinedAgent(question: trimmed, hits: verifiedHits, helper: helperURL, scope: scope, chat: chat)
            if chosen.isEmpty {
                return WorkspaceGroundedResult(
                    answer: "The matching passages don’t contain enough evidence to answer this question.", thinking: nil,
                    citedSources: [], checkedSources: verifiedHits.enumerated().map { WorkspaceCitedSource(number: $0.offset + 1, hit: $0.element) },
                    modelLabel: scope.model.label, usedAgentSelection: true)
            }
            chosenHits = chosen; usedAgentSelection = true
        } else {
            chosenHits = LocalLibraryGrounding.boundedPassages(from: verifiedHits); usedAgentSelection = false
        }

        try scope.check()
        onStage?(scope.isWarm ? .answering : .startingModel)
        let prompt = LocalLibraryGrounding.synthesisPrompt(question: trimmed, hits: chosenHits)
        let reply = try await runSupervisor(
            [.user(prompt)], model: scope.model, lora: scope.lora, effort: chat.settings.localReasoningEffort, chat: chat,
            onStage: { onStage?($0 == .startingModel ? .startingModel : .answering) }, onPartial: onPartial)
        try Task.checkCancellation(); try scope.check()
        _ = try await verifyAllHits(chosenHits, scope: scope)

        let citedIndices = LocalLibraryGrounding.extractCitationIndices(from: reply.text, upperBound: chosenHits.count)
        let finalText = reply.text.trimmingCharacters(in: .whitespacesAndNewlines)
        return WorkspaceGroundedResult(
            answer: finalText.isEmpty ? "No answer returned." : finalText, thinking: reply.thinking,
            citedSources: citedIndices.map { WorkspaceCitedSource(number: $0, hit: chosenHits[$0 - 1]) },
            checkedSources: chosenHits.enumerated().map { WorkspaceCitedSource(number: $0.offset + 1, hit: $0.element) },
            modelLabel: scope.model.label, usedAgentSelection: usedAgentSelection)
    }

    static func cited(_ question: String, hits: [LocalFolderRAGHit], chat: Chat) async throws -> String {
        let trimmed = question.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !hits.isEmpty else { return "No matching source passages." }
        if usesAppleFoundation(chat: chat) {
            let roots = chat.settings.localContextOptions.approvedFolders.map(LocalFolderRAGIndex.canonicalPath)
            try await assertReadable(hits, folders: roots)
            let selected = try await AppleFoundationEngine.selectPassages(question: trimmed, hits: hits)
            guard !selected.isEmpty else { return "The model could not identify a passage that answers this question." }
            return selected.map { "\($0.formattedHeader)\n\($0.passage)" }.joined(separator: "\n\n")
        }

        let scope = try ScopeMonitor(chat: chat)
        let verifiedHits = try await verifyAllHits(hits, scope: scope)
        let selectedHits: [LocalFolderRAGHit]
        if let helperURL = helper(), scope.model.engine == .vmlx || scope.model.engine == .nano {
            selectedHits = try await selectWithConfinedAgent(question: trimmed, hits: verifiedHits, helper: helperURL, scope: scope, chat: chat)
        } else {
            let candidates = LocalLibraryGrounding.boundedPassages(from: verifiedHits)
            let reply = try await runSupervisor([.user(LocalLibraryGrounding.selectionPrompt(question: trimmed, hits: candidates))], model: scope.model, lora: scope.lora, effort: .fast, chat: chat, onStage: nil, onPartial: nil)
            try scope.check()
            selectedHits = LocalLibraryGrounding.parseSelectionIndices(from: reply.text, upperBound: candidates.count).map { candidates[$0 - 1] }
        }
        _ = try await verifyAllHits(selectedHits.isEmpty ? verifiedHits : selectedHits, scope: scope)
        guard !selectedHits.isEmpty else { return "The model could not identify a passage that answers this question." }
        return selectedHits.map { "\($0.formattedHeader)\n\($0.passage)" }.joined(separator: "\n\n")
    }

    static func extractProfileCandidates(from conversation: ImportedConversation, chat: Chat, onStage: (@MainActor @Sendable (LocalAnswerStage) -> Void)? = nil) async throws -> [AIProfileItem] {
        if usesAppleFoundation(chat: chat) {
            onStage?(.answering)
            return try await AppleFoundationEngine.extractProfileCandidates(
                from: conversation, scrub: { PrivacyShield.scrubSecrets(in: $0) }, detectSecrets: { PrivacyShield.detectSecrets(in: $0).map(\.kind) })
        }
        let ready = try readyBuiltInModel(chat: chat, externalMessage: "Select a built-in local model in Models so data stays inside Cloak.")
        let extraction = conversation.extractionTranscript { PrivacyShield.scrubSecrets(in: $0) }
        guard !extraction.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return [] }
        let reply = try await runSupervisor([.user(AIProfileExtractor.extractionPrompt(for: conversation, transcript: extraction.text))], model: ready.download.model, lora: ready.lora, effort: .fast, chat: chat, onStage: onStage, onPartial: nil)
        try Task.checkCancellation()
        return AIProfileExtractor.parseCandidates(
            response: reply.text, conversation: conversation, scrubbedTranscript: extraction.text,
            admittedUserMessages: extraction.admittedUserMessages, secretsRedacted: extraction.secretsRedacted,
            detectSecrets: { PrivacyShield.detectSecrets(in: $0).map(\.kind) })
    }

    static func draftRecipeLocally(brief: String, chat: Chat, onStage: (@MainActor @Sendable (LocalAnswerStage) -> Void)? = nil) async throws -> RenewalRecipe {
        let clean = brief.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty, clean.count <= 2_000 else { throw RecipeError("Describe the recipe in 1–2,000 characters.") }
        if usesAppleFoundation(chat: chat) { onStage?(.answering); return try await AppleFoundationEngine.draftRecipe(brief: clean) }
        let ready = try readyBuiltInModel(chat: chat, externalMessage: "Select a built-in local model in Models so data stays inside Cloak.")
        let reply = try await runSupervisor([.user(RenewalRecipe.draftingPrompt(brief: clean))], model: ready.download.model, lora: ready.lora, effort: .fast, chat: chat, onStage: onStage, onPartial: nil)
        try Task.checkCancellation()
        return try RenewalRecipe.parseDraft(reply.text)
    }

    // MARK: - Private Helpers

    private static func mainBridge<T: Sendable>(_ handler: (@MainActor @Sendable (T) -> Void)?) -> (@Sendable (T) -> Void)? {
        guard let handler else { return nil }
        return { val in Task { @MainActor in handler(val) } }
    }

    private static func assertReadable(_ hits: [LocalFolderRAGHit], folders: [String]) async throws {
        let valid = await Task.detached(priority: .userInitiated) { hits.allSatisfy { LocalLibraryOriginal.read($0, folders: folders) != nil } }.value
        guard valid else { throw WorkspaceStop("A source changed or is no longer approved. Search again.") }
    }

    private static func readyBuiltInModel(chat: Chat, externalMessage: String) throws -> (download: ModelDownload, lora: Manifest.Model.Adapter?, adapterDownload: ModelDownload?) {
        guard chat.settings.externalLocalSelection == nil else { throw WorkspaceStop(externalMessage) }
        guard let download = chat.answerDownload else { throw WorkspaceStop("Choose a local model in Settings → Local Models.") }
        guard download.fits else { throw WorkspaceStop("This Mac can’t run \(download.model.label). Choose a smaller model in Settings → Local Models.") }
        guard download.state == .installed else { throw WorkspaceStop("\(download.model.label) is not downloaded yet. Open Models to install it.") }
        let lora = chat.activeUnfilteredLora
        let adapterDownload = lora.flatMap { chat.adapterDownloads[$0.name] }
        if let adapterDownload, adapterDownload.state != .installed {
            throw WorkspaceStop("Download the Unfiltered adapter in Settings → Local Models, or switch Unfiltered off.")
        }
        return (download, lora, adapterDownload)
    }

    @MainActor
    private final class ScopeMonitor {
        private final class SignalBox: @unchecked Sendable {
            let invalid = OSAllocatedUnfairLock(initialState: false)
            var onInvalidate: (@MainActor () -> Void)?
        }

        let model: Manifest.Model; let lora: Manifest.Model.Adapter?; let isWarm: Bool; let folders: [String]
        private let settings: AppSettings; private weak var chat: Chat?
        private let download: ModelDownload; private let adapterDownload: ModelDownload?
        private let initialSecurityProfile: SecurityProfile; private let initialProjectID: UUID?
        private let initialAnswerModel: String?; private let initialMode: Chat.Kind
        private let signal = SignalBox()

        init(chat: Chat) throws {
            let ready = try readyBuiltInModel(chat: chat, externalMessage: "Select a built-in local model. Cloak cannot enforce folder policy on an external server.")
            self.model = ready.download.model; self.lora = ready.lora
            self.isWarm = chat.supervisor.isLocalModelWarm(ready.download.model, lora: ready.lora)
            self.settings = chat.settings; self.chat = chat
            self.download = ready.download; self.adapterDownload = ready.adapterDownload
            let box = self.signal
            let tracked = withObservationTracking {
                (chat.settings.securityProfile, chat.settings.activeProjectProfileID, Self.canonicalRoots(chat.settings),
                 chat.settings.answerModel, chat.settings.externalLocalSelection?.modelID,
                 chat.selected.map(chat.kind(of:)) ?? chat.kind, ready.download.state, ready.adapterDownload?.state)
            } onChange: { [weak box] in
                guard let box else { return }
                box.invalid.withLock { $0 = true }
                Task { @MainActor [weak box] in box?.onInvalidate?() }
            }
            self.initialSecurityProfile = tracked.0; self.initialProjectID = tracked.1
            self.folders = tracked.2; self.initialAnswerModel = tracked.3; self.initialMode = tracked.5
        }

        private static func canonicalRoots(_ settings: AppSettings) -> [String] {
            ProjectProfileResolver.effectiveApprovedFolders(active: settings.activeProjectProfile, globalFolders: settings.localApprovedFolders)
                .map(LocalFolderRAGIndex.canonicalPath)
        }

        func attach(agent: LocalWorkspaceAgent) {
            signal.onInvalidate = { [weak agent] in agent?.cancel() }
            if signal.invalid.withLock({ $0 }) { agent.cancel() }
        }

        func check() throws {
            guard let chat else { throw CancellationError() }
            guard !signal.invalid.withLock({ $0 }),
                  settings.securityProfile == initialSecurityProfile,
                  settings.activeProjectProfileID == initialProjectID,
                  Self.canonicalRoots(settings) == folders,
                  settings.answerModel == initialAnswerModel,
                  settings.externalLocalSelection == nil,
                  (chat.selected.map(chat.kind(of:)) ?? chat.kind) == initialMode,
                  download.state == .installed,
                  adapterDownload?.state ?? .installed == .installed
            else { throw WorkspaceStop("The mode, model, or approved folders changed. Run the question again.") }
        }
    }

    private static func verifyAllHits(_ hits: [LocalFolderRAGHit], scope: ScopeMonitor) async throws -> [LocalFolderRAGHit] {
        try scope.check(); try await assertReadable(hits, folders: scope.folders); try scope.check(); return hits
    }

    private static func selectWithConfinedAgent(question: String, hits: [LocalFolderRAGHit], helper: URL, scope: ScopeMonitor, chat: Chat) async throws -> [LocalFolderRAGHit] {
        let agent = LocalWorkspaceAgent()
        scope.attach(agent: agent)
        let chosen = try await agent.select(
            question: question, model: scope.model.name, count: hits.count, helper: helper, valid: { try scope.check() },
            passages: {
                _ = try await verifyAllHits(hits, scope: scope)
                return try JSONSerialization.data(withJSONObject: hits.enumerated().map { ["source": $0.offset + 1, "passage": $0.element.passage] as [String: Any] })
            }
        ) { body in
            try scope.check()
            let (_, messages, tools) = LocalOpenAIRequest.parse(from: body, supportsVision: false, supportsTools: true)
            let reply = try await runSupervisor(messages, model: scope.model, lora: nil, effort: .fast, chat: chat, toolsJSON: tools, onStage: nil, onPartial: nil)
            try scope.check()
            var msg: [String: Any] = ["role": "assistant", "content": reply.text]
            if let thinking = reply.thinking { msg["reasoning_content"] = thinking }
            if !reply.toolCalls.isEmpty {
                msg["tool_calls"] = reply.toolCalls.map { ["id": $0.id, "type": "function", "function": ["name": $0.name, "arguments": $0.argumentsJSON]] as [String: Any] }
            }
            return try JSONSerialization.data(withJSONObject: ["model": scope.model.name, "id": "local", "choices": [["index": 0, "message": msg, "finish_reason": reply.finishReason]]])
        }
        return chosen.compactMap { ($0 >= 1 && $0 <= hits.count) ? hits[$0 - 1] : nil }
    }

    private static func runSupervisor(
        _ messages: [LocalMessage], model: Manifest.Model, lora: Manifest.Model.Adapter?, effort: LocalReasoningEffort,
        chat: Chat, toolsJSON: String? = nil,
        onStage: (@MainActor @Sendable (LocalAnswerStage) -> Void)?, onPartial: (@MainActor @Sendable (String) -> Void)?
    ) async throws -> LocalAnswer {
        do throws(AnswerStop) {
            return try await chat.supervisor.answer(messages, with: model, lora: lora, reasoningEffort: effort, toolsJSON: toolsJSON, onStage: mainBridge(onStage), onPartial: mainBridge(onPartial))
        } catch {
            if case .stopped = error { throw CancellationError() }
            throw WorkspaceStop(error.words ?? error.title)
        }
    }
}
