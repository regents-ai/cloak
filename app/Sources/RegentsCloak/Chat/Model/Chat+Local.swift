import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import Foundation
import os
import Synchronization

/// Coalesces rapid local-model token bursts onto the main actor at 120Hz (~8ms).
private final class PartialTokenCoalescer: Sendable {
    private struct State { var latest: String?; var scheduled = false; var cancelled = false }
    private let state = Mutex(State())
    private let deliver: @MainActor @Sendable (String) -> Void

    init(deliver: @escaping @MainActor @Sendable (String) -> Void) { self.deliver = deliver }

    func push(_ text: String) {
        let shouldSchedule = state.withLock { s -> Bool in
            guard !s.cancelled else { return false }
            s.latest = text
            guard !s.scheduled else { return false }
            s.scheduled = true
            return true
        }
        guard shouldSchedule else { return }
        Task { @MainActor [self] in
            try? await Task.sleep(for: .milliseconds(8))
            let next: String? = self.state.withLock { s in
                s.scheduled = false
                guard !s.cancelled else { return nil }
                defer { s.latest = nil }
                return s.latest
            }
            if let next { self.deliver(next) }
        }
    }

    func cancel() { state.withLock { $0.cancelled = true; $0.latest = nil } }
}

/// Local answers from the model on this Mac.
extension Chat {
    func ask(_ turn: UUID, in id: UUID) {
        guard answering[id] == nil, llamaBlock == nil,
              let conversation = conversations.first(where: { $0.id == id }),
              let index = conversation.turns.firstIndex(where: { $0.id == turn }) else { return }
        let external = settings.externalLocalSelection, builtInModel = answerDownload?.model
        guard external != nil || builtInModel != nil else { return }
        let supportsImages = localModelSupportsImages
        let priorMessages = priorLocalMessages(in: conversation, before: index, supportsImages: supportsImages)
        let promptText = conversation.turns[index].original
        let threadUserPrompts = conversation.turns[...index].map(\.original)
        let isolated = conversation.isContextIsolated
        let contextOptions = isolated ? LocalContextOptions() : settings.localContextOptions
        let projectNotesBlock = isolated ? nil : settings.activeProjectProfile?.localContextBlock
        let modelName = activeModelName(for: .llama, conversation: conversation)
        let ctxWindow = localContextWindowTokens()
        let homePath = FileManager.default.homeDirectoryForCurrentUser.path
        let dataDirPath = Launch.layout.support.path
        let approvedFolders = contextOptions.approvedFolders
        let attachments = turnLocalAttachments[turn] ?? []
        let currentImages: [Data] = supportsImages ? attachments.compactMap(\.imageData) : []
        let supportsVideo = external != nil && localModelCapabilities.video
        let currentVideos: [String] = supportsVideo ? attachments.compactMap(\.videoDataURI) : []
        let reasoningEffort = settings.localReasoningEffort
        answerStops[turn] = nil
        let lora = activeUnfilteredLora
        let warm = external != nil || builtInModel.map { supervisor.isLocalModelWarm($0, lora: lora) } == true
        let requestID = UUID()
        let task = Task { [weak self] in
            guard let self else { return }
            let grounding = isolated ? nil : await Task.detached(priority: .userInitiated) {
                try? CloakFFI.resolveLocalGrounding(
                    homeDir: homePath, dataDir: dataDirPath, projectFolders: approvedFolders,
                    threadUserMessages: threadUserPrompts, contextWindowTokens: ctxWindow, includeAgentsMd: true
                )
            }.value
            if let grounding {
                self.loadedGroundingByConversation[id] = grounding
            }
            let builtContext = await LocalContextBuilder.build(
                query: promptText, options: contextOptions, attachments: attachments, visionIncluded: supportsImages)
            guard !Task.isCancelled, self.answering[id]?.requestID == requestID else {
                if self.answering[id]?.requestID == requestID { self.answered(turn, in: id, .failure(.stopped), model: modelName) }
                return
            }
            let silentVideoNote: String? = (!supportsVideo && attachments.contains(where: {
                $0.kind == .video && !$0.hasExtractedText && $0.videoDataURI != nil
            }))
                ? "[System note: The attached MP4 video has no spoken audio transcript, "
                    + "and the active local model does not support inline video. "
                    + "Inform the user to switch to muse-inference or oMLX 0.8.8+ for direct video decoding.]"
                : nil
            let groundingBlock = grounding?.injectedSystemBlock.trimmingCharacters(in: .whitespacesAndNewlines)
            let localParts = [
                groundingBlock?.isEmpty == false ? groundingBlock : nil,
                projectNotesBlock,
                builtContext,
                silentVideoNote,
            ].compactMap { $0 }
            let localContext: String? = localParts.isEmpty ? nil : localParts.joined(separator: "\n\n")
            let userMessage = LocalMessage.user(
                LocalContextBuilder.inject(localContext, into: promptText),
                images: currentImages,
                videos: currentVideos
            )
            let messages = priorMessages + [userMessage]
            let partialCoalescer = self.localPartials(in: id, requestID: requestID)
            defer { partialCoalescer.cancel() }
            let result = await self.runLocalAnswer(
                external: external,
                builtIn: builtInModel,
                lora: lora,
                messages: messages,
                reasoningEffort: reasoningEffort,
                includeRich: true,
                overrideThinking: nil,
                logContext: "external local server failed",
                onStage: { [weak self] stage in
                    Task { @MainActor [weak self] in
                        guard let self, var current = self.answering[id], current.requestID == requestID else { return }
                        current.stage = stage
                        if stage == .startingModel { current.didColdStart = true }
                        self.answering[id] = current
                    }
                },
                onPartial: { partialCoalescer.push($0) }
            )
            guard self.answering[id]?.requestID == requestID else { return }
            self.answered(turn, in: id, Task.isCancelled ? .failure(.stopped) : result, model: modelName)
        }
        answering[id] = Answering(requestID: requestID, turn: turn, started: .now, stage: warm ? .answering : .startingModel, didColdStart: !warm, partial: "", task: task)
    }

    private func priorLocalMessages(in conversation: Conversation, before index: Int, supportsImages: Bool) -> [LocalMessage] {
        let startIdx = min(activeStartIndex(in: conversation), index)
        let priorSlice = conversation.turns[startIdx..<index]
        let compactedHeader: [LocalMessage] = conversation.compactedCheckpointHeader.map { [.assistant($0)] } ?? []
        return compactedHeader + priorSlice.flatMap { earlier -> [LocalMessage] in
            guard let answer = earlier.answer else { return earlier.handoffReviewedUser == true ? [.user(earlier.original)] : [] }
            if earlier.handoffAssistantOnly == true { return [.assistant(answer)] }
            let earlierAttachments = turnLocalAttachments[earlier.id] ?? []
            let block = LocalContextBuilder.attachmentsBlock(for: earlierAttachments, visionIncluded: supportsImages)
            let userContent = block.map { LocalContextBuilder.inject($0, into: earlier.original) } ?? earlier.original
            let earlierImages: [Data] = supportsImages ? earlierAttachments.compactMap(\.imageData) : []
            return [.user(userContent, images: earlierImages), .assistant(answer, thinking: earlier.thinking)]
        }
    }

    func stopAnswer(in id: UUID) { answering[id]?.task.cancel() }

    /// Mid-stream Cut-Thought (#6): closes an open `<think>` block and immediately generates the answer.
    func cutThinkingInLocalAnswer(in id: UUID) {
        guard let active = answering[id], let conv = conversations.first(where: { $0.id == id }),
              let index = conv.turns.firstIndex(where: { $0.id == active.turn }) else { return }
        let turn = conv.turns[index]
        let continuation = (try? CloakFFI.cutThoughtContinuation(partial: active.partial)) ?? "</think>\n\n"
        // SM-20: Cancel the in-flight task and await its completion before dispatching the
        // cut-thought continuation, preserving prior conversation history so workers never collide.
        let previousTask = active.task
        previousTask.cancel()
        answering[id] = nil
        let external = settings.externalLocalSelection, builtIn = answerDownload?.model, lora = activeUnfilteredLora
        let modelName = activeModelName(for: .llama, conversation: conv)
        let supportsImages = localModelSupportsImages
        let priorMessages = priorLocalMessages(in: conv, before: index, supportsImages: supportsImages)
        let currentAttachments = turnLocalAttachments[turn.id] ?? []
        let currentImages: [Data] = supportsImages ? currentAttachments.compactMap(\.imageData) : []
        let prompt = "\(turn.original)\n\n[Partial thinking already completed — stop thinking and write the concise final answer now:]\n\(continuation)"
        let requestID = UUID()
        let task = Task { [weak self] in
            await previousTask.value
            guard let self, !Task.isCancelled, self.answering[id]?.requestID == requestID else { return }
            let partialCoalescer = self.localPartials(in: id, requestID: requestID)
            defer { partialCoalescer.cancel() }
            let result = await self.runLocalAnswer(
                external: external,
                builtIn: builtIn,
                lora: lora,
                messages: priorMessages + [.user(prompt, images: currentImages)],
                reasoningEffort: .fast,
                includeRich: false,
                overrideThinking: active.partial,
                logContext: "external local server failed during cut-thinking",
                onStage: { _ in },
                onPartial: { partialCoalescer.push($0) }
            )
            guard self.answering[id]?.requestID == requestID else { return }
            self.answered(turn.id, in: id, Task.isCancelled ? .failure(.stopped) : result, model: modelName)
        }
        answering[id] = Answering(requestID: requestID, turn: turn.id, started: .now, stage: .answering, didColdStart: false, partial: "", task: task)
    }

    private func runLocalAnswer(
        external: AppSettings.ExternalLocalSelection?,
        builtIn: Manifest.Model?,
        lora: Manifest.Model.Adapter?,
        messages: [LocalMessage],
        reasoningEffort: LocalReasoningEffort,
        includeRich: Bool,
        overrideThinking: String?,
        logContext: String,
        onStage: @escaping @Sendable (LocalAnswerStage) -> Void,
        onPartial: @escaping @Sendable (String) -> Void
    ) async -> Result<LocalAnswer, AnswerStop> {
        if let external {
            do {
                let raw = try await Self.completeExternal(
                    external, messages: messages, reasoningEffort: reasoningEffort,
                    includeRich: includeRich, onPartial: onPartial
                )
                try Task.checkCancellation()
                guard let parsed = Self.parseExternalCompletion(raw) else {
                    return .failure(overrideThinking != nil ? .emptyAnswer : .failed(.workerUnavailable))
                }
                if parsed.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    return .failure(overrideThinking == nil && parsed.finishReason == "length" ? .thinkingLimit : .emptyAnswer)
                }
                return .success(LocalAnswer(text: parsed.content, thinking: overrideThinking ?? parsed.thinking))
            } catch is CancellationError {
                return .failure(.stopped)
            } catch let ffi as CloakFFIError where ffi.code == "local_thinking_limit" {
                return .failure(.thinkingLimit)
            } catch let ffi as CloakFFIError where ffi.code == "local_empty_reply" {
                return .failure(.emptyAnswer)
            } catch {
                self.logger.error("\(logContext, privacy: .public): \(String(describing: error), privacy: .public)")
                return .failure(.failed(.workerUnavailable))
            }
        }
        guard let model = builtIn else { return .failure(.failed(.modelMissing)) }
        do throws(AnswerStop) {
            let ans = try await self.supervisor.answer(
                messages, with: model, lora: lora, reasoningEffort: reasoningEffort,
                onStage: onStage, onPartial: onPartial
            )
            return .success(LocalAnswer(text: ans.text, thinking: overrideThinking ?? ans.thinking))
        } catch {
            return .failure(error)
        }
    }

    private static func parseExternalCompletion(_ raw: Data) -> (content: String, thinking: String?, finishReason: String?)? {
        guard let root = try? JSONSerialization.jsonObject(with: raw) as? [String: Any],
              let first = (root["choices"] as? [[String: Any]])?.first,
              let msg = first["message"] as? [String: Any],
              let content = msg["content"] as? String else { return nil }
        return (content, msg["reasoning_content"] as? String, first["finish_reason"] as? String)
    }

    private func activeStartIndex(in conversation: Conversation) -> Int {
        conversation.activeTurnStartIndex
    }

    func answerRemotePhoneTurn(
        _ request: CloakRemoteChatTurnRequest, authorizedFolders: [PhoneScreenshotFolder],
        onPartial: (@Sendable (String) -> Void)? = nil
    ) async throws -> CloakRemoteChatTurnResponse {
        if let reason = llamaBlock { throw PhoneHandoff.Failure(reason.words) }
        let external = settings.externalLocalSelection, builtInModel = answerDownload?.model
        guard external != nil || builtInModel != nil else {
            throw PhoneHandoff.Failure("Install or select a local model on this Mac first.")
        }
        let started = ContinuousClock.now
        let localContext = await LocalContextBuilder.build(
            query: request.prompt, options: LocalContextOptions(approvedFolders: authorizedFolders.map(\.url.path)),
            attachments: [], visionIncluded: false)
        try Task.checkCancellation()
        var messages: [LocalMessage] = (request.history ?? []).map { $0.role == "assistant" ? .assistant($0.text) : .user($0.text) }
        messages.append(.user(LocalContextBuilder.inject(localContext, into: request.prompt)))
        let reasoningEffort = settings.localReasoningEffort, modelName = activeModelName(for: .llama)
        let answerText: String
        if let external {
            let raw = try await Self.completeExternal(
                external, messages: messages, reasoningEffort: reasoningEffort, includeRich: false, maxTokens: request.maxTokens, onPartial: onPartial)
            guard let content = Self.parseExternalCompletion(raw)?.content,
                  !content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw PhoneHandoff.Failure("Local model server returned an empty response.")
            }
            answerText = content
        } else if let model = builtInModel {
            answerText = try await supervisor.answer(
                messages, with: model, lora: activeUnfilteredLora, reasoningEffort: reasoningEffort,
                onStage: { _ in }, onPartial: onPartial ?? { _ in }).text
        } else {
            throw PhoneHandoff.Failure("No local model is available on this Mac.")
        }
        let elapsed = started.duration(to: .now)
        let latencyMs = Int64(elapsed.components.seconds * 1000 + elapsed.components.attoseconds / 1_000_000_000_000_000)
        return CloakRemoteChatTurnResponse(
            turnID: request.turnID, threadID: request.threadID, answer: answerText, model: modelName,
            route: "cloak_mac_local", securityProfile: settings.securityProfile,
            groundedFolderNames: authorizedFolders.map(\.name), latencyMs: max(0, latencyMs), completedAt: CloakISO8601.string())
    }

    private func localPartials(in id: UUID, requestID: UUID) -> PartialTokenCoalescer {
        PartialTokenCoalescer { [weak self] partial in
            guard let self, var current = self.answering[id], current.requestID == requestID, !current.task.isCancelled else { return }
            current.stage = .answering
            current.partial = partial
            self.answering[id] = current
        }
    }

    private static func completeExternal(
        _ external: AppSettings.ExternalLocalSelection, messages: [LocalMessage],
        reasoningEffort: LocalReasoningEffort, includeRich: Bool, maxTokens: Int? = nil,
        onPartial: (@Sendable (String) -> Void)? = nil
    ) async throws -> Data {
        var payload: [String: Any] = [
            "model": external.modelID, "stream": false, "reasoning_effort": reasoningEffort.rawValue,
            "messages": messages.map { msg -> [String: Any] in
                var dict: [String: Any] = ["role": msg.role]
                if includeRich, msg.role == "user", (!msg.images.isEmpty || !msg.videos.isEmpty) {
                    var parts: [[String: Any]] = [["type": "text", "text": msg.content]]
                    for img in msg.images.prefix(4) {
                        parts.append(["type": "image_url", "image_url": ["url": "data:image/jpeg;base64,\(img.base64EncodedString())"]])
                    }
                    for vid in msg.videos.prefix(2) {
                        parts.append(["type": "video_url", "video_url": ["url": vid]])
                    }
                    dict["content"] = parts
                } else { dict["content"] = msg.content }
                if includeRich, let thinking = msg.thinking, !thinking.isEmpty { dict["reasoning_content"] = thinking }
                return dict
            },
        ]
        if let maxTokens { payload["max_tokens"] = maxTokens }
        let body = try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
        let kind = DiscoveredLocalModel.ServerKind(rawValue: external.serverName)
        let bearerToken = await AppDelegate.resolveExternalBearerToken(
            for: kind,
            baseURL: external.baseURL
        )
        return try await LocalServerDiscovery.complete(
            baseURL: external.baseURL,
            modelID: external.modelID,
            body: body,
            bearerToken: bearerToken,
            serverKind: kind,
            onPartial: onPartial
        )
    }

    private func answered(_ turn: UUID, in id: UUID, _ result: Result<LocalAnswer, AnswerStop>, model: String) {
        answering[id] = nil
        guard var conversation = conversations.first(where: { $0.id == id }),
              let index = conversation.turns.firstIndex(where: { $0.id == turn }) else { return }
        switch result {
        case .success(let reply):
            let stripped = (try? CloakFFI.stripLeakedToolMarkup(reply.text).cleaned) ?? reply.text
            let cleanedText = (try? CloakFFI.guardRepetitionLoop(stripped)).map { $0.loopDetected ? $0.cleanedText : stripped } ?? stripped
            conversation.turns[index].answer = cleanedText
            if conversation.visaWorkKey != nil { conversation.turns[index].answeredAt = .now }
            conversation.turns[index].handoffSourceDevice = nil
            conversation.turns[index].handoffAnswerID = UUID()
            conversation.turns[index].handoffModel = model
            conversation.turns[index].thinking = reply.thinking
            update(conversation)
            answerArrived(turn, in: id)
            if settings.localVoiceAutoSpeak, selection == id, !Self.isBlank(cleanedText) { voice.speak(cleanedText, turnID: turn) }
            if let budget = localContextBudget(for: conversation), budget.shouldAutoCompact, compactingConversationID == nil {
                compactLocalConversation(id)
            }
        case .failure(let stop):
            answerStops[turn] = stop
        }
    }

    func refreshLocalSkillCatalog() {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        let dataDir = Launch.layout.support.path
        Task.detached(priority: .utility) {
            let skills = (try? CloakFFI.listLocalSkills(homeDir: home, dataDir: dataDir)) ?? []
            await MainActor.run { [weak self] in self?.localSkillCatalog = skills }
        }
    }

    func localContextWindowTokens() -> UInt32 {
        if let rec = LocalModelCatalog.builtInRecord(for: answerDownload?.model.name), rec.testedContextTokens > 0 {
            return UInt32(rec.testedContextTokens)
        }
        return 32_768
    }

    func localContextBudget(for conversation: Conversation) -> ContextBudgetReportDTO? {
        guard conversation.isLlama else { return nil }
        let startIdx = activeStartIndex(in: conversation)
        let activeTurns = conversation.turns[startIdx...].map { CompactionTurnInputDTO(user: $0.original, assistant: $0.answer) }
        let sysText = loadedGroundingByConversation[conversation.id]?.injectedSystemBlock ?? ""
        return try? CloakFFI.estimateLocalContextBudget(
            systemText: sysText, compactedSummary: conversation.compactedSummary,
            recentTurns: activeTurns, draftPrompt: selection == conversation.id ? draft : nil,
            contextWindow: localContextWindowTokens()
        )
    }

    func compactLocalConversation(_ id: UUID, keepRecent: Int = 2) {
        guard compactingConversationID == nil,
              let conv = conversations.first(where: { $0.id == id && $0.isLlama }) else { return }
        let startIdx = activeStartIndex(in: conv)
        let answeredCount = conv.turns[startIdx...].filter { $0.answer != nil }.count
        guard answeredCount > keepRecent else { return }
        let compactCount = answeredCount - keepRecent
        let slice = Array(conv.turns[startIdx..<(startIdx + compactCount)])
        guard let lastCompacted = slice.last else { return }
        let inputs = slice.map { CompactionTurnInputDTO(user: $0.original, assistant: $0.answer) }
        let prior = conv.compactedSummary
        let totalCompacted = (conv.compactedTurnCount ?? 0) + slice.count
        let external = settings.externalLocalSelection, builtIn = answerDownload?.model, lora = activeUnfilteredLora
        compactingConversationID = id
        Task { [weak self] in
            guard let self else { return }
            defer { if self.compactingConversationID == id { self.compactingConversationID = nil } }
            var summary: String?
            if let prompt = try? CloakFFI.buildCompactionPrompt(turns: inputs, priorSummary: prior) {
                if let external {
                    if let raw = try? await Self.completeExternal(external, messages: [.user(prompt)], reasoningEffort: .fast, includeRich: false, maxTokens: 450),
                       let text = Self.parseExternalCompletion(raw)?.content.trimmingCharacters(in: .whitespacesAndNewlines),
                       !text.isEmpty {
                        summary = text
                    }
                } else if let model = builtIn, self.supervisor.isLocalModelWarm(model, lora: lora) {
                    if let ans = try? await self.supervisor.answer([.user(prompt)], with: model, lora: lora, reasoningEffort: .fast, onStage: { _ in }, onPartial: { _ in }),
                       !ans.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        summary = ans.text.trimmingCharacters(in: .whitespacesAndNewlines)
                    }
                }
            }
            let finalSummary = summary ?? (try? CloakFFI.fallbackExtractiveCompaction(turns: inputs, priorSummary: prior)) ?? ""
            guard !finalSummary.isEmpty, var latest = self.conversations.first(where: { $0.id == id }) else { return }
            latest.compactedSummary = finalSummary
            latest.compactedThroughTurnID = lastCompacted.id
            latest.compactedTurnCount = totalCompacted
            self.update(latest)
        }
    }

    func clearLocalCompaction(_ id: UUID) {
        guard var conv = conversations.first(where: { $0.id == id }) else { return }
        conv.compactedSummary = nil; conv.compactedThroughTurnID = nil; conv.compactedTurnCount = nil
        update(conv)
    }
}
