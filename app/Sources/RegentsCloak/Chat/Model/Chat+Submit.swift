import CloakChat
import Foundation
import Observation
import os

/// Submitting, rewording and running a message.
extension Chat {
    func stopAutoStart() {
        autoStarting?.task.cancel()
        autoStarting = nil
        if supervisor.phase.state == .preparing { supervisor.send(.pause) }
    }

    func startThen(in id: UUID, onAbort: @escaping @MainActor () -> Void = {}, work: @escaping @MainActor () -> Void) {
        if supervisor.phase == .running { work(); return }
        guard canAutoStart else { onAbort(); return }
        autoStarting?.task.cancel()
        let token = UUID()
        let task = Task { [weak self] in
            guard let self else { return }
            if Task.isCancelled {
                if self.autoStarting?.id == token { self.autoStarting = nil }
                onAbort(); return
            }
            if let refusal = self.supervisor.send(.start) {
                self.logger.notice("auto-start refused: \(String(describing: refusal), privacy: .public)")
                guard self.autoStarting?.id == token else { return }
                self.autoStarting = nil; onAbort(); return
            }
            var sawPreparing = false
            for await phase in Observations({ self.supervisor.phase }) {
                guard self.autoStarting?.id == token else { return }
                if Task.isCancelled { self.autoStarting = nil; onAbort(); return }
                if phase == .running { self.autoStarting = nil; work(); return }
                if phase.state == .preparing { sawPreparing = true; continue }
                if sawPreparing || phase.state == .needsAttention { self.autoStarting = nil; onAbort(); return }
            }
            guard self.autoStarting?.id == token else { return }
            self.autoStarting = nil
            onAbort()
        }
        autoStarting = AutoStart(id: token, conversation: id, started: .now, task: task)
    }

    func submit() { submit(approvedProvider: nil) }

    func submit(approvedProvider: PayProvider?) {
        if voice.isListening { voice.stopDictation() }
        let (written, picked) = (draft, picks)
        let trimmed = written.trimmingCharacters(in: .whitespacesAndNewlines)
        let original = picked.message(trimmed)
        guard canSubmit, var conversation = selected else { return }
        let mode = kind(of: conversation)
        if mode == .token, !isAgent(conversation), usesBoundlessBase(conversation) {
            openDraftCloudReview()
            return
        }
        let willSendNow = isAgent(conversation) || mode != .token || settings.neverReword || !settings.review
        if willSendNow, let mismatch = providerSwitchNeeded(for: conversation, approved: approvedProvider) {
            pendingProviderSwitch = PendingProviderSwitch(
                conversation: conversation.id, from: mismatch.from, to: mismatch.to,
                priorTurnCount: mismatch.priorTurns, action: .submit(draft: written, picks: picked))
            return
        }
        draft = ""
        let id = conversation.id
        keepDraft(in: id)
        let restoreDraft: @MainActor () -> Void = { [weak self] in
            guard let self, self.selection == id, self.conversations.contains(where: { $0.id == id }) else { return }
            if Self.isBlank(self.draft) { self.picks = picked; self.draft = written }
            else { self.draft += "\n\n" + picked.message(written) }
        }

        if isAgent(conversation) {
            let target = mode == .token ? boundlessTarget(in: conversation) : nil
            startThen(in: id, onAbort: restoreDraft) { [weak self] in
                self?.run(original, in: id, mode: mode, target: target, onAbort: restoreDraft)
            }
        } else if mode == .near {
            let turn = Turn(original: trimmed, reworded: nil)
            mark(&conversation, as: mode); conversation.turns.append(turn); opened = turn.id; update(conversation)
            send(turn.id, in: id)
        } else if mode == .llama, let download = downloadToWaitFor {
            waitingQuestion = WaitingQuestion(conversation: id, text: trimmed, download: download)
            followWaitingQuestion()
        } else if mode == .llama {
            let attachments = localAttachments
            resetLocalAttachments()
            let messageText: String = if trimmed.isEmpty && !attachments.isEmpty {
                if attachments.allSatisfy({ $0.kind == .video && !$0.hasExtractedText }) {
                    "Describe what happens in the attached video."
                } else if attachments.allSatisfy({ $0.kind == .audio || $0.kind == .video }) {
                    "Summarize the attached transcript and list key takeaways."
                } else if attachments.allSatisfy({ $0.kind == .image && !$0.hasExtractedText }) {
                    "Describe what you see in the attached image."
                } else { "Summarize the attached local files." }
            } else { trimmed }
            let turn = Turn(
                original: messageText, reworded: nil,
                attachments: attachments.isEmpty ? nil : attachments.map {
                    AttachedFile(id: $0.id, name: $0.name, kind: $0.kind.rawValue, truncated: $0.truncated, detail: $0.detailBadge)
                })
            if !attachments.isEmpty { turnLocalAttachments[turn.id] = attachments }
            mark(&conversation, as: mode); conversation.turns.append(turn); update(conversation)
            ask(turn.id, in: id)
        } else if settings.neverReword {
            let turn = Turn(original: original, reworded: nil)
            mark(&conversation, as: mode); conversation.turns.append(turn); opened = turn.id; update(conversation)
            send(turn.id, in: id, approvedProvider: approvedProvider)
        } else if mode == .token && !tokenUsesTor(for: conversation) {
            guard canRewordLocally else {
                cloudComposerNotice = "Install the local prompt rewriter (or turn on Skip rewording) before sending without Tor."
                restoreDraft(); return
            }
            let sends = !settings.review
            start(id, original, .new(draft: written, picks: picked, mode: mode, sends: sends, approvedProvider: sends ? approvedProvider : nil))
        } else {
            let sends = !settings.review
            startThen(in: id, onAbort: restoreDraft) { [weak self] in
                self?.start(id, original, .new(draft: written, picks: picked, mode: mode, sends: sends, approvedProvider: sends ? approvedProvider : nil))
            }
        }
    }

    func reword(_ turn: Turn, in conversation: UUID, openReview: Bool = false) {
        guard canReword, turn.answer == nil, sending[turn.id] == nil else { return }
        if let conv = conversations.first(where: { $0.id == conversation }),
           kind(of: conv) == .token, !tokenUsesTor(for: conv), canRewordLocally {
            start(conversation, turn.original, .again(turn.id, openReview: openReview))
            return
        }
        startThen(in: conversation) { [weak self] in self?.start(conversation, turn.original, .again(turn.id, openReview: openReview)) }
    }

    func cancel() { rewording?.task.cancel(); rewording = nil }

    func runAgain(_ turn: Turn, in id: UUID) {
        guard let conversation = conversations.first(where: { $0.id == id }),
              runBlock(in: kind(of: conversation), for: conversation) == nil else { return }
        let target = kind(of: conversation) == .token ? boundlessTarget(in: conversation) : nil
        startThen(in: id) { [weak self] in self?.run(turn.original, in: id, target: target) }
    }

    private func run(_ task: String, in id: UUID, mode fixedMode: Kind? = nil,
                     target: BoundlessTarget?, onAbort: () -> Void = {}) {
        guard let index = conversations.firstIndex(where: { $0.id == id }) else { return }
        let mode = fixedMode ?? kind(of: conversations[index])
        guard mode == .v || mode == .token else { return }
        mark(&conversations[index], as: mode)
        let runOnVenice = mode == .token && usesVeniceForAgent(in: conversations[index])
        if mode == .token, (runOnVenice && target != nil || !runOnVenice && target == nil) {
            cloudComposerNotice = "The provider changed. Review the task."
            onAbort()
            return
        }
        if runOnVenice {
            if conversations[index].venice == nil, let stamp = veniceMode.newChat { conversations[index].venice = stamp }
            conversations[index].tokenProvider = "venice"
            update(conversations[index])
        }
        let kept: (Turn) -> Void = { [weak self] turn in
            guard let self else { return }
            keep(turn, in: id)
            guard agent.runs[id] == nil else { return }
            if runOnVenice {
                if settings.venicePays == .key { Task { await veniceMode.refreshKeyAccount() } }
                else { Task { await veniceMode.refreshBalances() } }
            } else if let target {
                if target.rail == .tempo { Task { await wallet.refresh() } }
                if target.rail.isBase { Task { await basePayments?.refresh() } }
            }
            else { payer.follow() }
        }
        if mode == .v {
            agent.run(task, in: id, paying: .zkapi, model: { [payer, logger] () async throws(Agent.End) -> String in
                do throws(PayStop) { return try await payer.modelForSend() }
                catch {
                    logger.error("V's models did not read: \(error.code.rawValue, privacy: .public) \(error.detail, privacy: .public)")
                    throw .failed(error.code == .modelUnavailable
                        ? "The service lists no model now. Try again later." : "Cloak couldn't load Anon Inference models. Try again.")
                }
            }, keep: kept)
        } else if runOnVenice {
            let pinned = conversations[index].venice?.model
            agent.run(task, in: id, paying: .venice, model: { [veniceMode] () async throws(Agent.End) -> String in
                if let pinned, !pinned.isEmpty { return pinned }
                if let choice = veniceMode.effectiveChoice { return choice.id }
                await veniceMode.refreshModels()
                if let choice = veniceMode.effectiveChoice { return choice.id }
                throw .failed("Cloak couldn't load a Venice model. Check Funds → Venice and try again.")
            }, keep: kept)
        } else {
            guard let target, boundlessTarget(in: conversations[index]) == target,
                  let door = AppDelegate.current?.door, let pass = beginBoundlessAgent(target, project: false, door: door) else {
                cloudComposerNotice = "Check Boundless and resume Connected Apps."
                onAbort()
                return
            }
            let payer = target.rail.isBase ? basePayments?.payer : nil
            conversations[index].tokenProvider = target.rail.provider.rawValue
            agent.run(task, in: id, pass: { pass.token }, revoke: { door.endBoundlessAgent(pass.id) },
                      model: { target.model }) { turn in
                var stamped = turn
                stamped.cloudProviderID = target.rail.provider.rawValue
                stamped.cloudModelID = target.model
                stamped.boundlessNetwork = target.rail.rawValue
                stamped.boundlessPayer = payer
                kept(stamped)
            }
        }
    }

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
            if settings.localVoiceAutoSpeak, selection == id { voice.speak(answer, turnID: turn.id) }
        }
    }

    func edit(_ turn: UUID, in id: UUID, to text: String) {
        guard sending[turn] == nil, var conversation = conversations.first(where: { $0.id == id }),
              let index = conversation.turns.firstIndex(where: { $0.id == turn }),
              conversation.turns[index].answer == nil, conversation.turns[index].reworded != text else { return }
        conversation.turns[index].reworded = text
        update(conversation)
    }

    func sendOriginal(_ turn: UUID, in id: UUID, approvedProvider: PayProvider? = nil) {
        guard sending[turn] == nil, var conversation = conversations.first(where: { $0.id == id }),
              originalBlock(in: kind(of: conversation), for: conversation) == nil,
              let index = conversation.turns.firstIndex(where: { $0.id == turn }),
              conversation.turns[index].answer == nil else { return }
        if let mismatch = providerSwitchNeeded(for: conversation, excluding: turn, approved: approvedProvider) {
            pendingProviderSwitch = PendingProviderSwitch(
                conversation: id, from: mismatch.from, to: mismatch.to,
                priorTurnCount: mismatch.priorTurns, action: .sendOriginal(turn: turn))
            return
        }
        conversation.turns[index].reworded = nil
        update(conversation)
        send(turn, in: id, approvedProvider: approvedProvider)
    }
}
