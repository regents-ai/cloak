import CloakChat
import Foundation
import Observation
import os

/// Submitting, rewording and running a message.
extension Chat {
    /// Cancels an in-flight auto-start-on-send and pauses Cloak.
    func stopAutoStart() {
        autoStarting?.task.cancel()
        autoStarting = nil
        if supervisor.phase.state == .preparing {
            supervisor.send(.pause)
        }
    }

    /// Auto-starts Cloak inline (Decision R3b) and runs `work` once Cloak
    /// reaches `.running`. If startup fails or is cancelled, runs `onAbort`.
    func startThen(in id: UUID, onAbort: @escaping @MainActor () -> Void = {}, work: @escaping @MainActor () -> Void) {
        if supervisor.phase == .running {
            work()
            return
        }
        guard canAutoStart else {
            onAbort()
            return
        }
        let task = Task { [weak self] in
            guard let self else { return }
            if Task.isCancelled {
                onAbort()
                return
            }
            if let refusal = self.supervisor.send(.start) {
                self.logger.notice("auto-start refused: \(String(describing: refusal), privacy: .public)")
                self.autoStarting = nil
                onAbort()
                return
            }
            var sawPreparing = false
            for await phase in Observations({ self.supervisor.phase }) {
                if Task.isCancelled {
                    if self.autoStarting?.conversation == id { self.autoStarting = nil }
                    onAbort()
                    return
                }
                if phase == .running {
                    self.autoStarting = nil
                    work()
                    return
                }
                if phase.state == .preparing {
                    sawPreparing = true
                    continue
                }
                if sawPreparing || phase.state == .needsAttention {
                    self.autoStarting = nil
                    onAbort()
                    return
                }
            }
            // `Observations` terminates its async sequence on cancellation
            // without running another loop iteration — always restore the draft.
            if self.autoStarting?.conversation == id { self.autoStarting = nil }
            onAbort()
        }
        autoStarting = AutoStart(conversation: id, started: .now, task: task)
    }

    /// Rewords the message written, as a new turn of the conversation shown,
    /// sent once reworded when Review is off at the press;
    /// or, with Never reword ticked, adds it as written and sends it, the
    /// model on this Mac not asked; or, in the agent's conversation, runs it
    /// as its next task; or, in a NEAR conversation, adds it as written and
    /// sends it to NEAR; or, in a Local conversation, adds it as written and
    /// asks the model on this Mac. If Cloak is paused and a Tor/V/Pay-Per-Prompt
    /// mode needs it, automatically starts Cloak inline first (Decision R3b).
    func submit() {
        submit(approvedProvider: nil)
    }

    func submit(approvedProvider: PayProvider?) {
        if voice.isListening {
            voice.stopDictation()
        }
        let (written, picked) = (draft, picks)
        let original = picked.message(written.trimmingCharacters(in: .whitespacesAndNewlines))
        guard canSubmit, var conversation = selected else { return }
        let mode = kind(of: conversation)
        let willSendNow = isAgent(conversation) || mode != .token || settings.neverReword || !settings.review
        if willSendNow, let mismatch = providerSwitchNeeded(for: conversation, approved: approvedProvider) {
            pendingProviderSwitch = PendingProviderSwitch(
                conversation: conversation.id,
                from: mismatch.from,
                to: mismatch.to,
                priorTurnCount: mismatch.priorTurns,
                action: .submit(draft: written, picks: picked))
            return
        }
        draft = ""
        let id = conversation.id
        keepDraft(in: id)
        let restoreDraft: @MainActor () -> Void = { [weak self] in
            guard let self, self.selection == id, self.conversations.contains(where: { $0.id == id }) else { return }
            if Self.isBlank(self.draft) {
                self.picks = picked
                self.draft = written
            } else {
                self.draft += "\n\n" + picked.message(written)
            }
        }
        if isAgent(conversation) {
            startThen(in: id, onAbort: restoreDraft) { [weak self] in
                self?.run(original, in: id, mode: mode)
            }
        } else if mode == .near {
            let turn = Turn(original: written.trimmingCharacters(in: .whitespacesAndNewlines), reworded: nil)
            mark(&conversation, as: mode)
            conversation.turns.append(turn)
            opened = turn.id
            update(conversation)
            send(turn.id, in: id)
        } else if mode == .llama, let download = downloadToWaitFor {
            waitingQuestion = WaitingQuestion(
                conversation: id, text: written.trimmingCharacters(in: .whitespacesAndNewlines), download: download)
            followWaitingQuestion()
        } else if mode == .llama {
            let attachments = localAttachments
            resetLocalAttachments()
            let trimmed = written.trimmingCharacters(in: .whitespacesAndNewlines)
            let messageText: String
            if trimmed.isEmpty && !attachments.isEmpty {
                if attachments.allSatisfy({ $0.kind == .audio || $0.kind == .video }) {
                    messageText = "Summarize the attached transcript and list key takeaways."
                } else if attachments.allSatisfy({ $0.kind == .image && !$0.hasExtractedText }) {
                    messageText = "Describe what you see in the attached image."
                } else {
                    messageText = "Summarize the attached local files."
                }
            } else {
                messageText = trimmed
            }
            let turn = Turn(
                original: messageText,
                reworded: nil,
                attachments: attachments.isEmpty
                    ? nil
                    : attachments.map {
                        AttachedFile(
                            id: $0.id, name: $0.name, kind: $0.kind.rawValue,
                            truncated: $0.truncated, detail: $0.detailBadge)
                    })
            if !attachments.isEmpty {
                turnLocalAttachments[turn.id] = attachments
            }
            mark(&conversation, as: mode)
            conversation.turns.append(turn)
            update(conversation)
            ask(turn.id, in: id)
        } else if settings.neverReword {
            let turn = Turn(original: original, reworded: nil)
            mark(&conversation, as: mode)
            conversation.turns.append(turn)
            opened = turn.id
            update(conversation)
            send(turn.id, in: id, approvedProvider: approvedProvider)
        } else if mode == .token && !settings.tokenTor {
            // Fail closed: never send the original prompt while rewriting is enabled
            // if the local rewriter model is missing or does not fit on this Mac.
            guard canRewordLocally else {
                restoreDraft()
                return
            }
            let sends = !settings.review
            start(
                id, original,
                .new(
                    draft: written, picks: picked, mode: mode, sends: sends,
                    approvedProvider: sends ? approvedProvider : nil))
        } else {
            let sends = !settings.review
            startThen(in: id, onAbort: restoreDraft) { [weak self] in
                self?.start(
                    id, original,
                    .new(
                        draft: written, picks: picked, mode: mode, sends: sends,
                        approvedProvider: sends ? approvedProvider : nil))
            }
        }
    }

    /// Rewords a turn again, or for the first time if it was to go as
    /// written, from its original, until it is sent. It never sends, Review
    /// on or off.
    func reword(_ turn: Turn, in conversation: UUID) {
        guard canReword, turn.answer == nil, sending[turn.id] == nil else { return }
        if let conv = conversations.first(where: { $0.id == conversation }),
            kind(of: conv) == .token, !settings.tokenTor, canRewordLocally
        {
            start(conversation, turn.original, .again(turn.id))
            return
        }
        startThen(in: conversation) { [weak self] in
            self?.start(conversation, turn.original, .again(turn.id))
        }
    }

    /// Cancels the rewording under way, in whichever chat it is.
    func cancel() {
        rewording?.task.cancel()
    }

    /// Runs a task that ended without an answer again, as a new turn.
    func runAgain(_ turn: Turn, in id: UUID) {
        guard let conversation = conversations.first(where: { $0.id == id }), runBlock(in: kind(of: conversation)) == nil
        else { return }
        startThen(in: id) { [weak self] in
            self?.run(turn.original, in: id)
        }
    }

    /// Runs a task, running from the press, its model requests paid as its
    /// chat's are: a V chat's through the payer, with V's model, read first;
    /// a Private Cloud chat's through Venice (DIEM/account credits or Base USDC
    /// x402) when Venice is active, or through Boundless from the Tempo wallet.
    /// The first task marks its conversation with its mode, saved with its turn.
    private func run(_ task: String, in id: UUID, mode fixedMode: Kind? = nil) {
        guard let index = conversations.firstIndex(where: { $0.id == id }) else { return }
        let mode = fixedMode ?? kind(of: conversations[index])
        guard mode == .v || mode == .token else { return }
        mark(&conversations[index], as: mode)
        let runOnVenice = mode == .token && usesVeniceForAgent(in: conversations[index])
        if runOnVenice {
            if conversations[index].venice == nil, let stamp = veniceMode.newChat {
                conversations[index].venice = stamp
            }
            conversations[index].tokenProvider = "venice"
            update(conversations[index])
        }
        let kept: (Turn) -> Void = { [weak self] turn in
            guard let self else { return }
            keep(turn, in: id)
            // A task that ended may have paid for its model requests.
            guard agent.runs[id] == nil else { return }
            if runOnVenice {
                if settings.venicePays == .key {
                    Task { await veniceMode.refreshKeyAccount() }
                } else {
                    Task { await veniceMode.refreshBalances() }
                }
            } else if mode == .token {
                Task { await wallet.refresh() }
            } else {
                payer.follow()
            }
        }
        guard mode == .v else {
            if runOnVenice {
                let pinned = conversations[index].venice?.model
                agent.run(task, in: id, paying: .venice, model: { [veniceMode] () async throws(Agent.End) -> String in
                    if let pinned, !pinned.isEmpty {
                        return pinned
                    }
                    if let choice = veniceMode.effectiveChoice {
                        return choice.id
                    }
                    await veniceMode.refreshModels()
                    if let choice = veniceMode.effectiveChoice {
                        return choice.id
                    }
                    throw .failed("Cloak couldn't load a Venice model. Check Funds → Venice and try again.")
                }, keep: kept)
                return
            }
            let model = wallet.model
            agent.run(task, in: id, paying: .tempo, model: { model }, keep: kept)
            return
        }
        agent.run(task, in: id, paying: .zkapi, model: { [payer, logger] () async throws(Agent.End) -> String in
            do throws(PayStop) {
                return try await payer.modelForSend()
            } catch {
                logger.error("V's models did not read: \(error.code.rawValue, privacy: .public) \(error.detail, privacy: .public)")
                throw .failed(error.code == .modelUnavailable
                    ? "The service lists no model now. Try again later." : "Cloak couldn't read V's models. Try again.")
            }
        }, keep: kept)
    }

    /// Puts a task's turn in its conversation, in place of its old self or at
    /// the end, and saves it. A conversation deleted meanwhile takes it with
    /// it.
    private func keep(_ turn: Turn, in id: UUID) {
        guard var conversation = conversations.first(where: { $0.id == id }) else { return }
        let hadAnswer: Bool
        if let index = conversation.turns.firstIndex(where: { $0.id == turn.id }) {
            hadAnswer = conversation.turns[index].answer != nil
            conversation.turns[index] = turn
        } else {
            hadAnswer = false
            conversation.turns.append(turn)
        }
        update(conversation)
        if !hadAnswer, let answer = turn.answer, !Self.isBlank(answer) {
            answerArrived(turn.id, in: id)
            if settings.localVoiceAutoSpeak, selection == id {
                voice.speak(answer, turnID: turn.id)
            }
        }
    }

    /// The reworded text as edited, until it is sent; saved as it changes.
    func edit(_ turn: UUID, in id: UUID, to text: String) {
        guard sending[turn] == nil, var conversation = conversations.first(where: { $0.id == id }),
            let index = conversation.turns.firstIndex(where: { $0.id == turn }), conversation.turns[index].answer == nil,
            conversation.turns[index].reworded != text
        else { return }
        conversation.turns[index].reworded = text
        update(conversation)
    }

    /// Sends the turn as written, in place of its reworded text, which is
    /// dropped: from then on it is a turn that goes as written, shown with
    /// its Original alone, and sent so again after it is answered (decision
    /// 11). Each press is sent, as for Send.
    func sendOriginal(_ turn: UUID, in id: UUID, approvedProvider: PayProvider? = nil) {
        guard sending[turn] == nil, var conversation = conversations.first(where: { $0.id == id }),
            originalBlock(in: kind(of: conversation)) == nil,
            let index = conversation.turns.firstIndex(where: { $0.id == turn }), conversation.turns[index].answer == nil
        else { return }
        if let mismatch = providerSwitchNeeded(for: conversation, excluding: turn, approved: approvedProvider) {
            pendingProviderSwitch = PendingProviderSwitch(
                conversation: id,
                from: mismatch.from,
                to: mismatch.to,
                priorTurnCount: mismatch.priorTurns,
                action: .sendOriginal(turn: turn))
            return
        }
        conversation.turns[index].reworded = nil
        update(conversation)
        send(turn, in: id, approvedProvider: approvedProvider)
    }
}
