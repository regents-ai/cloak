import CloakChat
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
        let priorSlice: ArraySlice<Turn>
        if let throughID = conversation.compactedThroughTurnID,
           let throughIdx = conversation.turns[..<index].firstIndex(where: { $0.id == throughID }) {
            priorSlice = conversation.turns[(throughIdx + 1)..<index]
        } else {
            priorSlice = conversation.turns[..<index]
        }
        let compactedHeader: [LocalMessage] = {
            guard let summary = conversation.compactedSummary?.trimmingCharacters(in: .whitespacesAndNewlines), !summary.isEmpty else { return [] }
            let count = conversation.compactedTurnCount ?? 0
            return [.assistant("[Compacted checkpoint of \(count) earlier turns]\n\(summary)")]
        }()
        let priorMessages: [LocalMessage] = compactedHeader + priorSlice.flatMap { earlier -> [LocalMessage] in
            guard let answer = earlier.answer else { return earlier.handoffReviewedUser == true ? [.user(earlier.original)] : [] }
            if earlier.handoffAssistantOnly == true { return [.assistant(answer)] }
            let earlierAttachments = turnLocalAttachments[earlier.id] ?? []
            let block = LocalContextBuilder.attachmentsBlock(for: earlierAttachments, visionIncluded: supportsImages)
            let userContent = block.map { LocalContextBuilder.inject($0, into: earlier.original) } ?? earlier.original
            let earlierImages: [Data] = supportsImages ? earlierAttachments.compactMap(\.imageData) : []
            return [.user(userContent, images: earlierImages), .assistant(answer, thinking: earlier.thinking)]
        }
        let promptText = conversation.turns[index].original
        let threadUserPrompts = conversation.turns[...index].map(\.original)
        let contextOptions = settings.localContextOptions
        let projectNotesBlock = settings.activeProjectProfile?.localContextBlock
        let modelName = activeModelName(for: .llama, conversation: conversation)
        let ctxWindow = localContextWindowTokens()
        let homePath = FileManager.default.homeDirectoryForCurrentUser.path
        let dataDirPath = Launch.layout.support.path
        let approvedFolders = contextOptions.approvedFolders
        let attachments = turnLocalAttachments[turn] ?? []
        let currentImages: [Data] = supportsImages ? attachments.compactMap(\.imageData) : []
        let reasoningEffort = settings.localReasoningEffort
        answerStops[turn] = nil
        let lora = activeUnfilteredLora
        let warm = external != nil || builtInModel.map { supervisor.isLocalModelWarm($0, lora: lora) } == true
        let task = Task { [weak self] in
            guard let self else { return }
            let grounding = await Task.detached(priority: .userInitiated) {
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
            guard !Task.isCancelled, self.answering[id]?.turn == turn else {
                if self.answering[id]?.turn == turn { self.answering[id] = nil }
                return
            }
            let groundingBlock = grounding?.injectedSystemBlock.trimmingCharacters(in: .whitespacesAndNewlines)
            let localParts = [groundingBlock?.isEmpty == false ? groundingBlock : nil, projectNotesBlock, builtContext].compactMap { $0 }
            let localContext: String? = localParts.isEmpty ? nil : localParts.joined(separator: "\n\n")
            let messages = priorMessages + [.user(LocalContextBuilder.inject(localContext, into: promptText), images: currentImages)]
            let result: Result<LocalAnswer, AnswerStop>
            if let external {
                do {
                    let raw = try await Self.completeExternal(external, messages: messages, reasoningEffort: reasoningEffort, includeRich: true)
                    guard !Task.isCancelled else { self.answered(turn, in: id, .failure(.stopped), model: modelName); return }
                    if let root = try? JSONSerialization.jsonObject(with: raw) as? [String: Any],
                       let choices = root["choices"] as? [[String: Any]],
                       let msg = choices.first?["message"] as? [String: Any],
                       let content = msg["content"] as? String {
                        let thinking = msg["reasoning_content"] as? String
                        result = content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                            ? .failure(choices.first?["finish_reason"] as? String == "length" ? .thinkingLimit : .emptyAnswer)
                            : .success(LocalAnswer(text: content, thinking: thinking))
                    } else { result = .failure(.failed(.workerUnavailable)) }
                } catch is CancellationError {
                    result = .failure(.stopped)
                } catch {
                    self.logger.error("external local server failed: \(String(describing: error), privacy: .public)")
                    result = .failure(.failed(.workerUnavailable))
                }
            } else if let model = builtInModel {
                let partialCoalescer = PartialTokenCoalescer { [weak self] partial in
                    guard let self, var current = self.answering[id], current.turn == turn else { return }
                    current.stage = .answering; current.partial = partial; self.answering[id] = current
                }
                do throws(AnswerStop) {
                    result = .success(try await self.supervisor.answer(
                        messages, with: model, lora: lora, reasoningEffort: reasoningEffort,
                        onStage: { [weak self] stage in
                            Task { @MainActor [weak self] in
                                guard let self, var current = self.answering[id], current.turn == turn else { return }
                                current.stage = stage
                                if stage == .startingModel { current.didColdStart = true }
                                self.answering[id] = current
                            }
                        },
                        onPartial: { partialCoalescer.push($0) }))
                } catch { result = .failure(error) }
                partialCoalescer.cancel()
            } else {
                result = .failure(.failed(.modelMissing))
            }
            self.answered(turn, in: id, result, model: modelName)
        }
        answering[id] = Answering(turn: turn, started: .now, stage: warm ? .answering : .startingModel, didColdStart: !warm, partial: "", task: task)
    }

    func stopAnswer(in id: UUID) { answering[id]?.task.cancel() }

    /// Mid-stream Cut-Thought (#6): closes an open `<think>` block and immediately generates the answer.
    func cutThinkingInLocalAnswer(in id: UUID) {
        guard let active = answering[id], let conv = conversations.first(where: { $0.id == id }),
              let turn = conv.turns.first(where: { $0.id == active.turn }) else { return }
        let continuation = (try? CloakFFI.cutThoughtContinuation(partial: active.partial)) ?? "</think>\n\n"
        active.task.cancel()
        answering[id] = nil
        let external = settings.externalLocalSelection, builtIn = answerDownload?.model, lora = activeUnfilteredLora
        let modelName = activeModelName(for: .llama, conversation: conv)
        let prompt = "\(turn.original)\n\n[Partial thinking already completed — stop thinking and write the concise final answer now:]\n\(continuation)"
        let task = Task { [weak self] in
            guard let self else { return }
            let result: Result<LocalAnswer, AnswerStop>
            if let external {
                do {
                    let raw = try await Self.completeExternal(external, messages: [.user(prompt)], reasoningEffort: .fast, includeRich: false)
                    let txt = ((try? JSONSerialization.jsonObject(with: raw) as? [String: Any])?["choices"] as? [[String: Any]])?.first
                        .flatMap { ($0["message"] as? [String: Any])?["content"] as? String } ?? ""
                    result = txt.isEmpty ? .failure(.emptyAnswer) : .success(LocalAnswer(text: txt, thinking: active.partial))
                } catch { result = .failure(.stopped) }
            } else if let model = builtIn {
                do throws(AnswerStop) {
                    let ans = try await self.supervisor.answer([.user(prompt)], with: model, lora: lora, reasoningEffort: .fast, onStage: { _ in }, onPartial: { [weak self] p in
                        Task { @MainActor [weak self] in if var c = self?.answering[id], c.turn == turn.id { c.partial = p; self?.answering[id] = c } }
                    })
                    result = .success(LocalAnswer(text: ans.text, thinking: active.partial))
                } catch { result = .failure(error) }
            } else { result = .failure(.failed(.modelMissing)) }
            self.answered(turn.id, in: id, result, model: modelName)
        }
        answering[id] = Answering(turn: turn.id, started: .now, stage: .answering, didColdStart: false, partial: "", task: task)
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
                external, messages: messages, reasoningEffort: reasoningEffort, includeRich: false, maxTokens: request.maxTokens)
            guard let root = try? JSONSerialization.jsonObject(with: raw) as? [String: Any],
                  let choices = root["choices"] as? [[String: Any]],
                  let content = (choices.first?["message"] as? [String: Any])?["content"] as? String,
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
        let iso = ISO8601DateFormatter(); iso.formatOptions = [.withInternetDateTime]
        return CloakRemoteChatTurnResponse(
            turnID: request.turnID, threadID: request.threadID, answer: answerText, model: modelName,
            route: "cloak_mac_local", securityProfile: settings.securityProfile,
            groundedFolderNames: authorizedFolders.map(\.name), latencyMs: max(0, latencyMs), completedAt: iso.string(from: .now))
    }

    private static func completeExternal(
        _ external: AppSettings.ExternalLocalSelection, messages: [LocalMessage],
        reasoningEffort: LocalReasoningEffort, includeRich: Bool, maxTokens: Int? = nil
    ) async throws -> Data {
        var payload: [String: Any] = [
            "model": external.modelID, "stream": false, "reasoning_effort": reasoningEffort.rawValue,
            "messages": messages.map { msg -> [String: Any] in
                var dict: [String: Any] = ["role": msg.role]
                if includeRich, msg.role == "user", !msg.images.isEmpty {
                    var parts: [[String: Any]] = [["type": "text", "text": msg.content]]
                    for img in msg.images.prefix(4) {
                        parts.append(["type": "image_url", "image_url": ["url": "data:image/jpeg;base64,\(img.base64EncodedString())"]])
                    }
                    dict["content"] = parts
                } else { dict["content"] = msg.content }
                if includeRich, let thinking = msg.thinking, !thinking.isEmpty { dict["reasoning_content"] = thinking }
                return dict
            },
        ]
        if let maxTokens { payload["max_tokens"] = maxTokens }
        let body = try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
        return try await LocalServerDiscovery.complete(baseURL: external.baseURL, modelID: external.modelID, body: body)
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
        let startIdx: Int = {
            guard let throughID = conversation.compactedThroughTurnID,
                  let idx = conversation.turns.firstIndex(where: { $0.id == throughID }) else { return 0 }
            return min(idx + 1, conversation.turns.count)
        }()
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
        let startIdx: Int = {
            guard let throughID = conv.compactedThroughTurnID,
                  let idx = conv.turns.firstIndex(where: { $0.id == throughID }) else { return 0 }
            return min(idx + 1, conv.turns.count)
        }()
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
                       let root = try? JSONSerialization.jsonObject(with: raw) as? [String: Any],
                       let choices = root["choices"] as? [[String: Any]],
                       let text = (choices.first?["message"] as? [String: Any])?["content"] as? String,
                       !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        summary = text.trimmingCharacters(in: .whitespacesAndNewlines)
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
