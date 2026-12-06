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
    case verifyingSources
    case selectingPassages
    case startingModel
    case answering

    var label: String {
        switch self {
        case .verifyingSources: "Checking sources"
        case .selectingPassages: "Picking passages"
        case .startingModel: "Starting model"
        case .answering: "Answering"
        }
    }
}

/// One source passage paired with the exact 1-based bracket number `[N]` used inside the answer text.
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

    var displaySources: [WorkspaceCitedSource] {
        citedSources.isEmpty ? checkedSources : citedSources
    }

    var formattedWithCitations: String {
        let sources = displaySources
        guard !sources.isEmpty else { return answer }
        let list = sources.map { "[\($0.number)] \($0.hit.formattedHeader)" }.joined(separator: "\n")
        return "\(answer)\n\nSources:\n\(list)"
    }
}

@MainActor
enum WorkspaceAnswer {
    /// True when the user enabled macOS 26 Apple Foundation Models and no external server overrides local inference.
    static func usesAppleFoundation(chat: Chat) -> Bool {
        chat.settings.localUseAppleFoundationModels && chat.settings.externalLocalSelection == nil
    }

    /// True when the currently selected workspace local engine (Apple Intelligence or built-in Cloak model) is ready.
    static func isReady(chat: Chat) -> Bool {
        if usesAppleFoundation(chat: chat) {
            return AppleFoundationEngine.currentStatus().isAvailable
        }
        return chat.settings.externalLocalSelection == nil && chat.llamaBlock == nil
    }

    static func helper() -> URL? {
        guard Places.isDev else { return nil }
        let url = Bundle.main.bundleURL.appending(path: "Contents/Helpers/cloak-workspace-agent")
        guard (try? url.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) == false,
              FileManager.default.isExecutableFile(atPath: url.path) else { return nil }
        return url
    }

    /// Produces a grounded local AI answer with inline `[1]`/`[2]` citations across
    /// both `vmlx-swift` (`vmlx`/`nano`, using `cloak-workspace-agent` when bundled)
    /// and `llama.cpp` (`llama`) built-in models.
    static func answer(
        _ question: String,
        hits: [LocalFolderRAGHit],
        chat: Chat,
        onStage: (@MainActor @Sendable (WorkspaceAnswerStage) -> Void)? = nil,
        onPartial: (@MainActor @Sendable (String) -> Void)? = nil
    ) async throws -> WorkspaceGroundedResult {
        let trimmedQuestion = question.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedQuestion.isEmpty else {
            throw WorkspaceStop("Enter a question first.")
        }
        guard !hits.isEmpty else {
            throw WorkspaceStop("No matching source passages.")
        }

        if usesAppleFoundation(chat: chat) {
            onStage?(.verifyingSources)
            let roots = chat.settings.localContextOptions.approvedFolders.map(LocalFolderRAGIndex.canonicalPath)
            let valid = await Task.detached(priority: .userInitiated) {
                hits.allSatisfy { LocalLibraryOriginal.read($0, folders: roots) != nil }
            }.value
            guard valid else {
                throw WorkspaceStop("A source changed or is no longer approved. Search again.")
            }
            onStage?(.answering)
            let partialBridge: (@Sendable (String) -> Void)?
            if let onPartial {
                partialBridge = { text in
                    Task { @MainActor in onPartial(text) }
                }
            } else {
                partialBridge = nil
            }
            let reply = try await AppleFoundationEngine.answerGrounded(
                question: trimmedQuestion,
                hits: hits,
                onPartial: partialBridge
            )
            try Task.checkCancellation()
            let stillValid = await Task.detached(priority: .userInitiated) {
                reply.chosenHits.allSatisfy { LocalLibraryOriginal.read($0, folders: roots) != nil }
            }.value
            guard stillValid else {
                throw WorkspaceStop("A source changed or is no longer approved. Search again.")
            }
            let citedSources = reply.citedIndices.map { idx in
                WorkspaceCitedSource(number: idx, hit: reply.chosenHits[idx - 1])
            }
            let checkedSources = reply.chosenHits.enumerated().map { idx, hit in
                WorkspaceCitedSource(number: idx + 1, hit: hit)
            }
            return WorkspaceGroundedResult(
                answer: reply.text,
                thinking: nil,
                citedSources: citedSources,
                checkedSources: checkedSources,
                modelLabel: AppleFoundationEngine.displayLabel,
                usedAgentSelection: false
            )
        }

        let scope = try ScopeMonitor(chat: chat)
        onStage?(.verifyingSources)
        let verifiedHits = try await verifyAllHits(hits, scope: scope)

        let chosenHits: [LocalFolderRAGHit]
        let usedAgentSelection: Bool
        if let helperURL = helper(), scope.model.engine == .vmlx || scope.model.engine == .nano {
            onStage?(.selectingPassages)
            let chosen = try await selectWithConfinedAgent(
                question: trimmedQuestion,
                hits: verifiedHits,
                helper: helperURL,
                scope: scope,
                chat: chat
            )
            if chosen.isEmpty {
                let checked = verifiedHits.enumerated().map { WorkspaceCitedSource(number: $0.offset + 1, hit: $0.element) }
                return WorkspaceGroundedResult(
                    answer: "The matching passages don’t contain enough evidence to answer this question.",
                    thinking: nil,
                    citedSources: [],
                    checkedSources: checked,
                    modelLabel: scope.model.label,
                    usedAgentSelection: true
                )
            }
            chosenHits = chosen
            usedAgentSelection = true
        } else {
            chosenHits = LocalLibraryGrounding.boundedPassages(from: verifiedHits)
            usedAgentSelection = false
        }

        try scope.check()
        onStage?(scope.isWarm ? .answering : .startingModel)

        let prompt = LocalLibraryGrounding.synthesisPrompt(question: trimmedQuestion, hits: chosenHits)
        let reply = try await runSupervisor(
            [.user(prompt)],
            model: scope.model,
            lora: scope.lora,
            effort: chat.settings.localReasoningEffort,
            chat: chat,
            onStage: { stage in
                switch stage {
                case .startingModel: onStage?(.startingModel)
                case .answering: onStage?(.answering)
                }
            },
            onPartial: onPartial
        )
        try Task.checkCancellation()
        try scope.check()
        _ = try await verifyAllHits(chosenHits, scope: scope)

        let citedIndices = LocalLibraryGrounding.extractCitationIndices(from: reply.text, upperBound: chosenHits.count)
        let citedSources = citedIndices.map { idx in
            WorkspaceCitedSource(number: idx, hit: chosenHits[idx - 1])
        }
        let checkedSources = chosenHits.enumerated().map { idx, hit in
            WorkspaceCitedSource(number: idx + 1, hit: hit)
        }
        let finalText = reply.text.trimmingCharacters(in: .whitespacesAndNewlines)
        return WorkspaceGroundedResult(
            answer: finalText.isEmpty ? "No answer returned." : finalText,
            thinking: reply.thinking,
            citedSources: citedSources,
            checkedSources: checkedSources,
            modelLabel: scope.model.label,
            usedAgentSelection: usedAgentSelection
        )
    }

    /// Selects the verified passages that answer `question` and returns their exact formatted
    /// source headers and passages (used by `RecipesWorkspaceView` offline model readiness checks).
    static func cited(_ question: String, hits: [LocalFolderRAGHit], chat: Chat) async throws -> String {
        let trimmedQuestion = question.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !hits.isEmpty else { return "No matching source passages." }

        if usesAppleFoundation(chat: chat) {
            let roots = chat.settings.localContextOptions.approvedFolders.map(LocalFolderRAGIndex.canonicalPath)
            let valid = await Task.detached(priority: .userInitiated) {
                hits.allSatisfy { LocalLibraryOriginal.read($0, folders: roots) != nil }
            }.value
            guard valid else {
                throw WorkspaceStop("A source changed or is no longer approved. Search again.")
            }
            let selected = try await AppleFoundationEngine.selectPassages(question: trimmedQuestion, hits: hits)
            guard !selected.isEmpty else {
                return "The model could not identify a passage that answers this question."
            }
            return selected.map { "\($0.formattedHeader)\n\($0.passage)" }.joined(separator: "\n\n")
        }

        let scope = try ScopeMonitor(chat: chat)
        let verifiedHits = try await verifyAllHits(hits, scope: scope)

        let selectedHits: [LocalFolderRAGHit]
        if let helperURL = helper(), scope.model.engine == .vmlx || scope.model.engine == .nano {
            selectedHits = try await selectWithConfinedAgent(
                question: trimmedQuestion,
                hits: verifiedHits,
                helper: helperURL,
                scope: scope,
                chat: chat
            )
        } else {
            let candidates = LocalLibraryGrounding.boundedPassages(from: verifiedHits)
            let prompt = LocalLibraryGrounding.selectionPrompt(question: trimmedQuestion, hits: candidates)
            let reply = try await runSupervisor(
                [.user(prompt)],
                model: scope.model,
                lora: scope.lora,
                effort: .fast,
                chat: chat,
                onStage: nil,
                onPartial: nil
            )
            try scope.check()
            let indices = LocalLibraryGrounding.parseSelectionIndices(from: reply.text, upperBound: candidates.count)
            selectedHits = indices.map { candidates[$0 - 1] }
        }

        _ = try await verifyAllHits(selectedHits.isEmpty ? verifiedHits : selectedHits, scope: scope)
        guard !selectedHits.isEmpty else {
            return "The model could not identify a passage that answers this question."
        }
        return selectedHits.map { "\($0.formattedHeader)\n\($0.passage)" }.joined(separator: "\n\n")
    }

    /// Extracts candidate Portable AI Profile items from one locally exported ChatGPT or Claude
    /// conversation using Cloak's built-in local model. Secrets are scrubbed before analysis and
    /// every returned item starts in `.pending` for explicit user review.
    static func extractProfileCandidates(
        from conversation: ImportedConversation,
        chat: Chat,
        onStage: (@MainActor @Sendable (LocalAnswerStage) -> Void)? = nil
    ) async throws -> [AIProfileItem] {
        if usesAppleFoundation(chat: chat) {
            onStage?(.answering)
            return try await AppleFoundationEngine.extractProfileCandidates(
                from: conversation,
                scrub: { PrivacyShield.scrubSecrets(in: $0) },
                detectSecrets: { PrivacyShield.detectSecrets(in: $0).map(\.kind) }
            )
        }
        let model = try readyBuiltInModel(chat: chat)
        let extraction = conversation.extractionTranscript { text in
            PrivacyShield.scrubSecrets(in: text)
        }
        let transcript = extraction.text
        guard !transcript.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return []
        }

        let prompt = AIProfileExtractor.extractionPrompt(for: conversation, transcript: transcript)
        let reply = try await runSupervisor(
            [.user(prompt)],
            model: model.model,
            lora: model.lora,
            effort: .fast,
            chat: chat,
            onStage: onStage,
            onPartial: nil
        )
        try Task.checkCancellation()
        return AIProfileExtractor.parseCandidates(
            response: reply.text,
            conversation: conversation,
            scrubbedTranscript: transcript,
            admittedUserMessages: extraction.admittedUserMessages,
            secretsRedacted: extraction.secretsRedacted,
            detectSecrets: { PrivacyShield.detectSecrets(in: $0).map(\.kind) }
        )
    }

    /// Drafts a local `RenewalRecipe` strictly on this Mac using Cloak's built-in local model.
    static func draftRecipeLocally(
        brief: String,
        chat: Chat,
        onStage: (@MainActor @Sendable (LocalAnswerStage) -> Void)? = nil
    ) async throws -> RenewalRecipe {
        let clean = brief.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty, clean.count <= 2_000 else {
            throw RecipeError("Describe the recipe in 1–2,000 characters.")
        }
        if usesAppleFoundation(chat: chat) {
            onStage?(.answering)
            return try await AppleFoundationEngine.draftRecipe(brief: clean)
        }
        let model = try readyBuiltInModel(chat: chat)
        let prompt = RenewalRecipe.draftingPrompt(brief: clean)
        let reply = try await runSupervisor(
            [.user(prompt)],
            model: model.model,
            lora: model.lora,
            effort: .fast,
            chat: chat,
            onStage: onStage,
            onPartial: nil
        )
        try Task.checkCancellation()
        return try RenewalRecipe.parseDraft(reply.text)
    }

    // MARK: - Private Helpers

    private static func readyBuiltInModel(chat: Chat) throws -> (model: Manifest.Model, lora: Manifest.Model.Adapter?) {
        let settings = chat.settings
        guard settings.externalLocalSelection == nil else {
            throw WorkspaceStop("Select a built-in local model in Models so data stays inside Cloak.")
        }
        guard let download = chat.answerDownload else {
            throw WorkspaceStop("Choose a local model in Settings → Local Models.")
        }
        guard download.fits else {
            throw WorkspaceStop("This Mac can’t run \(download.model.label). Choose a smaller model in Settings → Local Models.")
        }
        guard download.state == .installed else {
            throw WorkspaceStop("\(download.model.label) is not downloaded yet. Open Models to install it.")
        }
        let lora = chat.activeUnfilteredLora
        if let lora, let adapterDownload = chat.adapterDownloads[lora.name], adapterDownload.state != .installed {
            throw WorkspaceStop("Download the Unfiltered adapter in Settings → Local Models, or switch Unfiltered off.")
        }
        return (download.model, lora)
    }

    @MainActor
    private final class ScopeMonitor {
        private final class SignalBox: @unchecked Sendable {
            let invalid = OSAllocatedUnfairLock(initialState: false)
            var onInvalidate: (@MainActor () -> Void)?
        }

        let model: Manifest.Model
        let lora: Manifest.Model.Adapter?
        let isWarm: Bool
        let folders: [String]
        private let settings: AppSettings
        private weak var chat: Chat?
        private let download: ModelDownload
        private let adapterDownload: ModelDownload?
        private let initialSecurityProfile: SecurityProfile
        private let initialProjectID: UUID?
        private let initialAnswerModel: String?
        private let initialMode: Chat.Kind
        private let signal = SignalBox()

        init(chat: Chat) throws {
            let settings = chat.settings
            guard settings.externalLocalSelection == nil else {
                throw WorkspaceStop("Select a built-in local model. Cloak cannot enforce folder policy on an external server.")
            }
            guard let download = chat.answerDownload else {
                throw WorkspaceStop("Choose a local model in Settings → Local Models.")
            }
            guard download.fits else {
                throw WorkspaceStop("This Mac can’t run \(download.model.label). Choose a smaller model in Settings → Local Models.")
            }
            guard download.state == .installed else {
                throw WorkspaceStop("\(download.model.label) is not downloaded yet. Open Models to install it.")
            }
            let lora = chat.activeUnfilteredLora
            let adapterDownload = lora.flatMap { chat.adapterDownloads[$0.name] }
            if let adapterDownload, adapterDownload.state != .installed {
                throw WorkspaceStop("Download the Unfiltered adapter in Settings → Local Models, or switch Unfiltered off.")
            }

            self.model = download.model
            self.lora = lora
            self.isWarm = chat.supervisor.isLocalModelWarm(download.model, lora: lora)
            self.settings = settings
            self.chat = chat
            self.download = download
            self.adapterDownload = adapterDownload

            func currentRoots() -> [String] {
                ProjectProfileResolver.effectiveApprovedFolders(
                    active: settings.activeProjectProfile,
                    globalFolders: settings.localApprovedFolders
                ).map { LocalFolderRAGIndex.canonicalPath($0) }
            }

            let box = self.signal
            let tracked = withObservationTracking {
                (
                    settings.securityProfile,
                    settings.activeProjectProfileID,
                    currentRoots(),
                    settings.answerModel,
                    settings.externalLocalSelection?.modelID,
                    chat.selected.map(chat.kind(of:)) ?? chat.kind,
                    download.state,
                    adapterDownload?.state
                )
            } onChange: { [weak box] in
                guard let box else { return }
                box.invalid.withLock { $0 = true }
                Task { @MainActor [weak box] in
                    box?.onInvalidate?()
                }
            }

            self.initialSecurityProfile = tracked.0
            self.initialProjectID = tracked.1
            self.folders = tracked.2
            self.initialAnswerModel = tracked.3
            self.initialMode = tracked.5
        }

        func attach(agent: LocalWorkspaceAgent) {
            signal.onInvalidate = { [weak agent] in
                agent?.cancel()
            }
            if signal.invalid.withLock({ $0 }) {
                agent.cancel()
            }
        }

        func check() throws {
            guard let chat else { throw CancellationError() }
            let currentRoots = ProjectProfileResolver.effectiveApprovedFolders(
                active: settings.activeProjectProfile,
                globalFolders: settings.localApprovedFolders
            ).map { LocalFolderRAGIndex.canonicalPath($0) }
            guard !signal.invalid.withLock({ $0 }),
                  settings.securityProfile == initialSecurityProfile,
                  settings.activeProjectProfileID == initialProjectID,
                  currentRoots == folders,
                  settings.answerModel == initialAnswerModel,
                  settings.externalLocalSelection == nil,
                  (chat.selected.map(chat.kind(of:)) ?? chat.kind) == initialMode,
                  download.state == .installed,
                  adapterDownload?.state ?? .installed == .installed
            else {
                throw WorkspaceStop("The mode, model, or approved folders changed. Run the question again.")
            }
        }
    }

    private static func verifyAllHits(
        _ hits: [LocalFolderRAGHit],
        scope: ScopeMonitor
    ) async throws -> [LocalFolderRAGHit] {
        try scope.check()
        let folders = scope.folders
        let valid = await Task.detached(priority: .userInitiated) {
            hits.allSatisfy { LocalLibraryOriginal.read($0, folders: folders) != nil }
        }.value
        try scope.check()
        guard valid else {
            throw WorkspaceStop("A source changed or is no longer approved. Search again.")
        }
        return hits
    }

    private static func selectWithConfinedAgent(
        question: String,
        hits: [LocalFolderRAGHit],
        helper: URL,
        scope: ScopeMonitor,
        chat: Chat
    ) async throws -> [LocalFolderRAGHit] {
        let agent = LocalWorkspaceAgent()
        scope.attach(agent: agent)

        func encodedPassages() async throws -> Data {
            _ = try await verifyAllHits(hits, scope: scope)
            return try JSONSerialization.data(withJSONObject: hits.enumerated().map {
                ["source": $0.offset + 1, "passage": $0.element.passage] as [String: Any]
            })
        }

        let chosen = try await agent.select(
            question: question,
            model: scope.model.name,
            count: hits.count,
            helper: helper,
            valid: { try scope.check() },
            passages: encodedPassages
        ) { body in
            try scope.check()
            let (_, messages, tools) = LocalOpenAIRequest.parse(from: body, supportsVision: false, supportsTools: true)
            let reply = try await runSupervisor(
                messages,
                model: scope.model,
                lora: nil,
                effort: .fast,
                chat: chat,
                toolsJSON: tools,
                onStage: nil,
                onPartial: nil
            )
            try scope.check()
            var msg: [String: Any] = ["role": "assistant", "content": reply.text]
            if let thinking = reply.thinking { msg["reasoning_content"] = thinking }
            if !reply.toolCalls.isEmpty {
                msg["tool_calls"] = reply.toolCalls.map {
                    ["id": $0.id, "type": "function", "function": ["name": $0.name, "arguments": $0.argumentsJSON]] as [String: Any]
                }
            }
            return try JSONSerialization.data(withJSONObject: [
                "model": scope.model.name,
                "id": "local",
                "choices": [["index": 0, "message": msg, "finish_reason": reply.finishReason]],
            ])
        }
        return chosen.compactMap { index in
            guard index >= 1, index <= hits.count else { return nil }
            return hits[index - 1]
        }
    }

    private static func runSupervisor(
        _ messages: [LocalMessage],
        model: Manifest.Model,
        lora: Manifest.Model.Adapter?,
        effort: LocalReasoningEffort,
        chat: Chat,
        toolsJSON: String? = nil,
        onStage: (@MainActor @Sendable (LocalAnswerStage) -> Void)?,
        onPartial: (@MainActor @Sendable (String) -> Void)?
    ) async throws -> LocalAnswer {
        let supervisor = chat.supervisor
        let stageHandler: (@Sendable (LocalAnswerStage) -> Void)?
        if let onStage {
            stageHandler = { stage in
                Task { @MainActor in onStage(stage) }
            }
        } else {
            stageHandler = nil
        }
        let partialHandler: (@Sendable (String) -> Void)?
        if let onPartial {
            partialHandler = { partial in
                Task { @MainActor in onPartial(partial) }
            }
        } else {
            partialHandler = nil
        }
        do throws(AnswerStop) {
            return try await supervisor.answer(
                messages,
                with: model,
                lora: lora,
                reasoningEffort: effort,
                toolsJSON: toolsJSON,
                onStage: stageHandler,
                onPartial: partialHandler
            )
        } catch {
            if case .stopped = error { throw CancellationError() }
            throw WorkspaceStop(error.words ?? error.title)
        }
    }
}
