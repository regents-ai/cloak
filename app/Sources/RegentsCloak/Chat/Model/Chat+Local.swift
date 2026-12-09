import CloakChat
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
        let priorMessages: [LocalMessage] = conversation.turns[..<index].flatMap { earlier -> [LocalMessage] in
            guard let answer = earlier.answer else { return earlier.handoffReviewedUser == true ? [.user(earlier.original)] : [] }
            if earlier.handoffAssistantOnly == true { return [.assistant(answer)] }
            let earlierAttachments = turnLocalAttachments[earlier.id] ?? []
            let block = LocalContextBuilder.attachmentsBlock(for: earlierAttachments, visionIncluded: supportsImages)
            let userContent = block.map { LocalContextBuilder.inject($0, into: earlier.original) } ?? earlier.original
            let earlierImages: [Data] = supportsImages ? earlierAttachments.compactMap(\.imageData) : []
            return [.user(userContent, images: earlierImages), .assistant(answer, thinking: earlier.thinking)]
        }
        let promptText = conversation.turns[index].original
        let contextOptions = settings.localContextOptions
        let projectNotesBlock = settings.activeProjectProfile?.localContextBlock
        let modelName = activeModelName(for: .llama, conversation: conversation)
        let attachments = turnLocalAttachments[turn] ?? []
        let currentImages: [Data] = supportsImages ? attachments.compactMap(\.imageData) : []
        let reasoningEffort = settings.localReasoningEffort
        answerStops[turn] = nil
        let lora = activeUnfilteredLora
        let warm = external != nil || builtInModel.map { supervisor.isLocalModelWarm($0, lora: lora) } == true
        let task = Task { [weak self] in
            guard let self else { return }
            let builtContext = await LocalContextBuilder.build(
                query: promptText, options: contextOptions, attachments: attachments, visionIncluded: supportsImages)
            guard !Task.isCancelled, self.answering[id]?.turn == turn else {
                if self.answering[id]?.turn == turn { self.answering[id] = nil }
                return
            }
            let localContext: String? = switch (projectNotesBlock, builtContext) {
            case (let notes?, let ctx?): "\(notes)\n\n\(ctx)"
            case (let notes?, nil): notes
            case (nil, let ctx?): ctx
            case (nil, nil): nil
            }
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
            conversation.turns[index].answer = reply.text
            conversation.turns[index].handoffSourceDevice = nil
            conversation.turns[index].handoffAnswerID = UUID()
            conversation.turns[index].handoffModel = model
            conversation.turns[index].thinking = reply.thinking
            update(conversation)
            answerArrived(turn, in: id)
            if settings.localVoiceAutoSpeak, selection == id, !Self.isBlank(reply.text) { voice.speak(reply.text, turnID: turn) }
        case .failure(let stop):
            answerStops[turn] = stop
        }
    }
}
