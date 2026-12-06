import CloakChat
import CloakSupervisor
import Foundation
import os
import Synchronization

/// Coalesces rapid local-model token bursts onto the main actor at 120Hz (~8ms)
/// so streaming never queues redundant full-view re-renders faster than display refresh.
private final class PartialTokenCoalescer: Sendable {
    private struct State {
        var latest: String?
        var scheduled = false
        var cancelled = false
    }

    private let state = Mutex(State())
    private let deliver: @MainActor @Sendable (String) -> Void

    init(deliver: @escaping @MainActor @Sendable (String) -> Void) {
        self.deliver = deliver
    }

    func push(_ text: String) {
        let shouldSchedule = state.withLock { s -> Bool in
            guard !s.cancelled else { return false }
            s.latest = text
            if s.scheduled { return false }
            s.scheduled = true
            return true
        }
        guard shouldSchedule else { return }
        Task { @MainActor [self] in
            try? await Task.sleep(for: .milliseconds(8))
            let next: String? = self.state.withLock { s in
                s.scheduled = false
                guard !s.cancelled else { return nil }
                let value = s.latest
                s.latest = nil
                return value
            }
            if let next {
                self.deliver(next)
            }
        }
    }

    func cancel() {
        state.withLock { s in
            s.cancelled = true
            s.latest = nil
        }
    }
}

/// Local answers from the model on this Mac.
extension Chat {
    /// Asks the chosen model on this Mac to answer a Local
    /// conversation's turn, after its earlier turns as written and answered,
    /// and keeps the answer with it, or why none came. One at a time in a
    /// conversation.
    func ask(_ turn: UUID, in id: UUID) {
        guard answering[id] == nil, llamaBlock == nil,
            let conversation = conversations.first(where: { $0.id == id }),
            let index = conversation.turns.firstIndex(where: { $0.id == turn })
        else { return }
        let external = settings.externalLocalSelection
        let builtInModel = answerDownload?.model
        guard external != nil || builtInModel != nil else { return }
        let supportsImages = localModelSupportsImages
        let priorMessages: [LocalMessage] = conversation.turns[..<index].flatMap { earlier -> [LocalMessage] in
            guard let answer = earlier.answer else {
                return earlier.handoffReviewedUser == true ? [.user(earlier.original)] : []
            }
            if earlier.handoffAssistantOnly == true { return [.assistant(answer)] }
            let earlierAttachments = turnLocalAttachments[earlier.id] ?? []
            let userContent: String
            if let block = LocalContextBuilder.attachmentsBlock(for: earlierAttachments, visionIncluded: supportsImages) {
                userContent = LocalContextBuilder.inject(block, into: earlier.original)
            } else {
                userContent = earlier.original
            }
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
        let initialStage: LocalAnswerStage = warm ? .answering : .startingModel
        let task = Task { [weak self] in
            guard let self else { return }
            let builtContext = await LocalContextBuilder.build(
                query: promptText,
                options: contextOptions,
                attachments: attachments,
                visionIncluded: supportsImages)
            let localContext: String? = switch (projectNotesBlock, builtContext) {
            case (let notes?, let ctx?): "\(notes)\n\n\(ctx)"
            case (let notes?, nil): notes
            case (nil, let ctx?): ctx
            case (nil, nil): nil
            }
            let finalPrompt = LocalContextBuilder.inject(localContext, into: promptText)
            let messages = priorMessages + [.user(finalPrompt, images: currentImages)]
            let result: Result<LocalAnswer, AnswerStop>
            if let external {
                do {
                    let payload: [String: Any] = [
                        "model": external.modelID,
                        "stream": false,
                        "reasoning_effort": reasoningEffort.rawValue,
                        "messages": messages.map { msg -> [String: Any] in
                            var dict: [String: Any] = ["role": msg.role]
                            if msg.role == "user", !msg.images.isEmpty {
                                var parts: [[String: Any]] = [["type": "text", "text": msg.content]]
                                for imgData in msg.images.prefix(4) {
                                    parts.append([
                                        "type": "image_url",
                                        "image_url": ["url": "data:image/jpeg;base64,\(imgData.base64EncodedString())"],
                                    ])
                                }
                                dict["content"] = parts
                            } else {
                                dict["content"] = msg.content
                            }
                            if let thinking = msg.thinking, !thinking.isEmpty {
                                dict["reasoning_content"] = thinking
                            }
                            return dict
                        },
                    ]
                    let body = try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
                    let raw = try await LocalServerDiscovery.complete(
                        baseURL: external.baseURL, modelID: external.modelID, body: body)
                    guard !Task.isCancelled else {
                        self.answered(turn, in: id, .failure(.stopped), model: modelName)
                        return
                    }
                    if let root = try? JSONSerialization.jsonObject(with: raw) as? [String: Any],
                        let choices = root["choices"] as? [[String: Any]],
                        let msg = choices.first?["message"] as? [String: Any],
                        let content = msg["content"] as? String
                    {
                        let thinking = msg["reasoning_content"] as? String
                        if content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                            result = .failure(choices.first?["finish_reason"] as? String == "length" ? .thinkingLimit : .emptyAnswer)
                        } else {
                            result = .success(LocalAnswer(text: content, thinking: thinking))
                        }
                    } else {
                        result = .failure(.failed(.workerUnavailable))
                    }
                } catch is CancellationError {
                    result = .failure(.stopped)
                } catch {
                    self.logger.error("external local server failed: \(String(describing: error), privacy: .public)")
                    result = .failure(.failed(.workerUnavailable))
                }
            } else if let model = builtInModel {
                let partialCoalescer = PartialTokenCoalescer { [weak self] partial in
                    guard let self, var current = self.answering[id], current.turn == turn else { return }
                    current.stage = .answering
                    current.partial = partial
                    self.answering[id] = current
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
                        onPartial: { partial in
                            partialCoalescer.push(partial)
                        }))
                } catch {
                    result = .failure(error)
                }
                partialCoalescer.cancel()
            } else {
                result = .failure(.failed(.modelMissing))
            }
            self.answered(turn, in: id, result, model: modelName)
        }
        answering[id] = Answering(
            turn: turn, started: .now, stage: initialStage, didColdStart: !warm, partial: "", task: task)
    }

    /// Stops the Local answer under way in the conversation.
    func stopAnswer(in id: UUID) {
        answering[id]?.task.cancel()
    }

    /// Answers a remote `POST /v1/chat/turn` request from the paired iPhone
    /// strictly on Cloak Mac's local model, respecting `SecurityProfile` and
    /// grounding only against explicitly shared & approved folders.
    func answerRemotePhoneTurn(
        _ request: CloakRemoteChatTurnRequest,
        authorizedFolders: [PhoneScreenshotFolder]
    ) async throws -> CloakRemoteChatTurnResponse {
        if let reason = llamaBlock {
            throw PhoneHandoff.Failure(reason.words)
        }
        let external = settings.externalLocalSelection
        let builtInModel = answerDownload?.model
        guard external != nil || builtInModel != nil else {
            throw PhoneHandoff.Failure("Install or select a local model on this Mac first.")
        }

        let started = ContinuousClock.now
        let scopedOptions = LocalContextOptions(approvedFolders: authorizedFolders.map(\.url.path))
        let localContext = await LocalContextBuilder.build(
            query: request.prompt,
            options: scopedOptions,
            attachments: [],
            visionIncluded: false
        )
        let finalPrompt = LocalContextBuilder.inject(localContext, into: request.prompt)

        var messages: [LocalMessage] = (request.history ?? []).map { msg in
            msg.role == "assistant" ? .assistant(msg.text) : .user(msg.text)
        }
        messages.append(.user(finalPrompt))

        let reasoningEffort = settings.localReasoningEffort
        let modelName = activeModelName(for: .llama)
        let answerText: String

        if let external {
            var payload: [String: Any] = [
                "model": external.modelID,
                "stream": false,
                "reasoning_effort": reasoningEffort.rawValue,
                "messages": messages.map { ["role": $0.role, "content": $0.content] },
            ]
            if let maxTokens = request.maxTokens {
                payload["max_tokens"] = maxTokens
            }
            let body = try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
            let raw = try await LocalServerDiscovery.complete(
                baseURL: external.baseURL,
                modelID: external.modelID,
                body: body
            )
            guard let root = try? JSONSerialization.jsonObject(with: raw) as? [String: Any],
                  let choices = root["choices"] as? [[String: Any]],
                  let msg = choices.first?["message"] as? [String: Any],
                  let content = msg["content"] as? String,
                  !content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            else {
                throw PhoneHandoff.Failure("Local model server returned an empty response.")
            }
            answerText = content
        } else if let model = builtInModel {
            let reply = try await supervisor.answer(
                messages,
                with: model,
                lora: activeUnfilteredLora,
                reasoningEffort: reasoningEffort,
                onStage: { _ in },
                onPartial: { _ in }
            )
            answerText = reply.text
        } else {
            throw PhoneHandoff.Failure("No local model is available on this Mac.")
        }

        let elapsed = started.duration(to: .now)
        let latencyMs = Int64(elapsed.components.seconds * 1000 + elapsed.components.attoseconds / 1_000_000_000_000_000)
        let iso = ISO8601DateFormatter()
        iso.formatOptions = [.withInternetDateTime]

        return CloakRemoteChatTurnResponse(
            turnID: request.turnID,
            threadID: request.threadID,
            answer: answerText,
            model: modelName,
            route: "cloak_mac_local",
            securityProfile: settings.securityProfile,
            groundedFolderNames: authorizedFolders.map(\.name),
            latencyMs: max(0, latencyMs),
            completedAt: iso.string(from: .now)
        )
    }

    /// A Local answer ended: kept with its turn, or why it has none.
    /// A conversation deleted meanwhile takes it with it.
    private func answered(_ turn: UUID, in id: UUID, _ result: Result<LocalAnswer, AnswerStop>, model: String) {
        answering[id] = nil
        guard var conversation = conversations.first(where: { $0.id == id }),
            let index = conversation.turns.firstIndex(where: { $0.id == turn })
        else { return }
        switch result {
        case .success(let reply):
            conversation.turns[index].answer = reply.text
            conversation.turns[index].handoffSourceDevice = nil
            conversation.turns[index].handoffAnswerID = UUID()
            conversation.turns[index].handoffModel = model
            conversation.turns[index].thinking = reply.thinking
            update(conversation)
            answerArrived(turn, in: id)
            if settings.localVoiceAutoSpeak, selection == id, !Self.isBlank(reply.text) {
                voice.speak(reply.text, turnID: turn)
            }
        case .failure(let stop):
            answerStops[turn] = stop
        }
    }
}
