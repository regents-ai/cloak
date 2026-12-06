import CloakChat
import Foundation
import os

/// Opening, showing, keeping and deleting conversations.
extension Chat {
    /// Count of active local-only chat requests currently running.
    var activeLocalRequestCount: Int {
        answering.count
    }

    /// Count of active cloud chat requests (sends + agent runs) currently running.
    var activeCloudRequestCount: Int {
        sending.count + agent.runs.count
    }

    var selected: Conversation? {
        conversations.first { $0.id == selection }
    }

    var isOpen: Bool {
        if case .open = access { true } else { false }
    }

    /// Whether the agent of `conversation`, which has earlier tasks, starts
    /// without them: Cloak has started again since it last ran one.
    func startsFresh(_ conversation: Conversation) -> Bool {
        conversation.isAgent && agent.runs[conversation.id] == nil && !agent.ran.contains(conversation.id)
    }

    /// Whether `turn` is its conversation's open message, the one card that
    /// can be edited, reworded again and sent: the one last opened or added
    /// while it is not answered, otherwise the last message while it is not
    /// answered. Every other card is shrunk.
    func isOpen(_ turn: Turn, in conversation: Conversation) -> Bool {
        guard turn.answer == nil else { return false }
        if conversation.turns.contains(where: { $0.id == opened && $0.answer == nil }) { return turn.id == opened }
        return turn.id == conversation.turns.last?.id
    }

    /// Finds the key, or makes the first one, then opens every conversation
    /// file. The keychain may ask first. After a failure it tries again;
    /// while an open is under way, and once they are open or locked, it
    /// does nothing.
    func open() async {
        let again: Bool
        switch access {
        case .unopened: again = false
        case .failed, .missingKey: again = true
        case .opening, .open: return
        }
        access = .opening(again: again)
        let folder = self.folder
        do {
            guard let key = try await ConversationStore.key(
                for: folder,
                alsoSealed: [wallet.folder.appending(path: "deposit"), Launch.layout.agents, folder.appending(path: "phone-handoff.sealed")],
                find: Keychain.find, make: Keychain.make)
            else {
                logger.error("the conversations' key is missing; none is made over their files")
                unreadable = try ConversationStore.ids(in: folder)
                access = .missingKey
                return
            }
            let store = ConversationStore(folder: folder, key: key)
            let entries = try await Task.detached(priority: .userInitiated) {
                try store.load()
            }.value
            var conversations = [Conversation](), unreadable = [UUID]()
            for entry in entries {
                switch entry {
                case .conversation(let conversation): conversations.append(conversation)
                case .unreadable(let id): unreadable.append(id)
                }
            }
            if !unreadable.isEmpty { logger.error("\(unreadable.count) conversation files did not open; they are left as they are") }
            self.conversations = conversations.sorted { $0.created > $1.created }
            self.unreadable = unreadable
            access = .open(store)
            phone.configure(folder: folder, key: key, settings: settings)
            phone.attachCompanion(chat: self)
            let chooseModel = chooseModelWhenOpened
            chooseModelWhenOpened = false
            let shown = showWhenOpened.flatMap { id in self.conversations.first { $0.id == id } }
            showWhenOpened = nil
            newConversation(choosingModel: chooseModel)
            if let shown {
                selection = shown.id
            } else if !chooseModel {
                selection = self.conversations.first?.id
            }
            wallet.deposits = DepositStore(folder: wallet.folder, key: key)
            await wallet.find()
        } catch {
            logger.error("cannot open the conversations: \(String(describing: error), privacy: .public)")
            access = .failed(again: again)
        }
    }

    /// Shows the chat: now, or once the store opens.
    func show(_ id: UUID) {
        guard isOpen else {
            showWhenOpened = id
            return
        }
        guard conversations.contains(where: { $0.id == id }) else { return }
        selection = id
    }

    /// Shows the empty conversation, made if there is none. It is saved with
    /// its first turn. One whose first message is being reworded is not
    /// empty for this.
    func newConversation(choosingModel: Bool = false) {
        guard isOpen else {
            if choosingModel { chooseModelWhenOpened = true }
            return
        }
        if let empty = conversations.first(where: {
            $0.turns.isEmpty && $0.id != rewording?.conversation && $0.id != autoStarting?.conversation
                && $0.id != waitingQuestion?.conversation
        }) {
            selection = empty.id
        } else {
            let conversation = Conversation()
            conversations.insert(conversation, at: 0)
            selection = conversation.id
        }
        if choosingModel { showingModelPicker = true }
    }

    /// The quick prompt's Return: the empty chat, its box holding `text`
    /// after its own draft, as if typed there; nothing is sent or reworded.
    /// An empty Return changes nothing here. Before the store opens, the
    /// text waits for the empty conversation it opens on.
    func compose(_ text: String) {
        guard !Self.isBlank(text) else { return }
        agentOn = false
        newConversation()
        draft = Self.isBlank(draft) ? text : draft + "\n\n" + text
    }

    /// Deletes whichever non-empty or unreadable thread is currently selected
    /// (bound to Command-Shift-Delete). Empty "New chat" placeholders are left alone.
    func deleteSelected() {
        guard let id = selection else { return }
        if unreadable.contains(id) {
            deleteUnreadable(id)
            return
        }
        guard let selected = conversations.first(where: { $0.id == id }), !selected.turns.isEmpty else { return }
        delete(id)
    }

    func delete(_ id: UUID) {
        guard case .open(let store) = access, let removedIndex = conversations.firstIndex(where: { $0.id == id }) else { return }
        let conversation = conversations[removedIndex]
        if pendingProviderSwitch?.conversation == id { pendingProviderSwitch = nil }
        if autoStarting?.conversation == id { stopAutoStart() }
        if rewording?.conversation == id { rewording?.task.cancel() }
        stops[id] = nil
        answering.removeValue(forKey: id)?.task.cancel()
        veniceMode.stop(in: conversation)
        agent.stop(id)
        identities[id] = nil
        privacyMaps[id] = nil
        do {
            try store.delete(id)
        } catch {
            logger.error("cannot delete a conversation: \(String(describing: error), privacy: .public)")
            problem = .delete
            return
        }
        forget(id)
        if quickBarOffer?.conversation == id { quickBarOffer = nil }
        // Also remove any exported plaintext NEAR trace so deleting a chat
        // truly removes all copies from this Mac.
        if conversation.isNear {
            nearMode.traces.remove(id)
        }
        conversations.remove(at: removedIndex)
        if waitingQuestion?.conversation == id { dropWaitingQuestion() }
        if returnedQuestion?.conversation == id { returnedQuestion = nil }
        for turn in conversation.turns {
            sendTasks.removeValue(forKey: turn.id)?.cancel()
            sending[turn.id] = nil
            sendStops[turn.id] = nil
            answerStops[turn.id] = nil
            turnLocalAttachments[turn.id] = nil
            shieldedCounts[turn.id] = nil
            degradedPrivacyTurns[turn.id] = nil
            sentCloudReceipts[turn.id] = nil
            if inspectingSentReceipt?.turnID == turn.id { inspectingSentReceipt = nil }
            if reviewingCloudRequest?.prepared.turnID == turn.id { reviewingCloudRequest = nil }
        }
        unsaved.remove(id)
        problem = nil
        if selection == id {
            // Select the prior (chronologically older) thread that slides into
            // `removedIndex`, or the nearest remaining non-empty thread above
            // it, so repeated Command-Shift-Delete presses chain cleanly.
            if removedIndex < conversations.count, !conversations[removedIndex].turns.isEmpty {
                selection = conversations[removedIndex].id
            } else if let above = conversations[..<min(removedIndex, conversations.count)].last(where: { !$0.turns.isEmpty }) {
                selection = above.id
            } else if let firstNonEmpty = conversations.first(where: { !$0.turns.isEmpty }) {
                selection = firstNonEmpty.id
            } else {
                selection = nil
                newConversation()
            }
        }
    }

    /// Deletes a conversation file that could not be opened/decrypted so
    /// corrupted entries don't stay stuck in the sidebar permanently.
    func deleteUnreadable(_ id: UUID) {
        guard case .open(let store) = access, let removedIndex = unreadable.firstIndex(of: id) else { return }
        do {
            try store.delete(id)
            unreadable.remove(at: removedIndex)
            forget(id)
            problem = nil
            if selection == id {
                if removedIndex < unreadable.count {
                    selection = unreadable[removedIndex]
                } else if let previous = unreadable.last {
                    selection = previous
                } else if let lastChat = conversations.last(where: { !$0.turns.isEmpty }) {
                    selection = lastChat.id
                } else {
                    selection = nil
                    newConversation()
                }
            }
        } catch {
            logger.error("cannot delete an unreadable conversation: \(String(describing: error), privacy: .public)")
            problem = .delete
        }
    }

    /// Drops what is kept about a deleted chat outside its file: its pin,
    /// and the menu bar's way back to it.
    private func forget(_ id: UUID) {
        settings.pinnedChats.removeAll { $0 == id }
        if settings.lastChat?.id == id { settings.lastChat = nil }
    }

    /// Pins the chat at the top of the sidebar, after those pinned before
    /// it, or unpins it.
    func togglePin(_ id: UUID) {
        if settings.pinnedChats.contains(id) {
            settings.pinnedChats.removeAll { $0 == id }
        } else {
            settings.pinnedChats.append(id)
        }
    }

    /// Keeps the box's text as the shown chat's draft, saved as the rest of
    /// it is (`update`); Cloak's quit calls it.
    func keepDraft() {
        guard let selection else { return }
        keepDraft(in: selection)
    }

    func keepDraft(in id: UUID) {
        guard let index = conversations.firstIndex(where: { $0.id == id }) else { return }
        let text = Self.isBlank(draft) ? nil : draft
        guard conversations[index].draft != text else { return }
        conversations[index].draft = text
        update(conversations[index])
    }

    /// Puts away the Quick Bar card: its Done or close.
    func closeQuickBarOffer() {
        quickBarOffer = nil
    }

    /// An answer was kept with its turn: the menu bar's way back points at
    /// its chat while that chat is saved, the first answer since install
    /// offers the Quick Bar under it, and the app is told.
    func answerArrived(_ turn: UUID, in id: UUID) {
        if !unsaved.contains(id) { settings.lastChat = (id, .now) }
        if !settings.quickBarOffered {
            settings.quickBarOffered = true
            quickBarOffer = (id, turn)
        }
        onAnswerArrived?(id)
    }

    /// Puts the conversation in place of its old self and saves it, unless
    /// Saved chats is off now or was off at one of its changes since Cloak
    /// opened (`unsaved`). Its draft stays the one kept (`keepDraft`), so a
    /// copy taken before a send never brings back the text sent.
    func update(_ conversation: Conversation) {
        guard case .open(let store) = access, let index = conversations.firstIndex(where: { $0.id == conversation.id }) else { return }
        var conversation = conversation
        conversation.draft = conversations[index].draft
        conversations[index] = conversation
        guard settings.savedChats, !unsaved.contains(conversation.id) else {
            unsaved.insert(conversation.id)
            return
        }
        do {
            try store.save(conversation)
            problem = nil
        } catch {
            logger.error("cannot save a conversation: \(String(describing: error), privacy: .public)")
            problem = .save
        }
    }

    /// Incoming snapshots become independent local conversations. Import is idempotent,
    /// including after a crash between saving the conversation and acknowledging it.
    func continueOnMac(_ snapshot: PhoneTranscript, answer: Bool) throws {
        guard case .open(let store) = access, settings.savedChats else {
            throw PhoneHandoff.Failure("Turn on Saved chats before receiving a chat.")
        }
        guard draft.isEmpty, !voice.isListening, localAttachments.isEmpty else {
            throw PhoneHandoff.Failure("Finish the current draft before opening another chat.")
        }
        if answer, let reason = llamaBlock { throw PhoneHandoff.Failure(reason.words) }
        let incoming = try snapshot.localConversation(source: phone.state.name ?? "iPhone")
        if let existing = conversations.first(where: { $0.id == incoming.id }) {
            let stored = PhoneTranscript(reviewing: existing, compareLast: false)
            guard existing.handoffThreadID == incoming.handoffThreadID,
                  stored?.messages.starts(with: snapshot.messages) == true else {
                throw PhoneHandoff.Failure("This chat identifier already belongs to another conversation.")
            }
        } else {
            try store.save(incoming)
            conversations.insert(incoming, at: 0)
        }
        selection = incoming.id
        if answer, let turn = selected?.turns.last, turn.answer == nil, answering[incoming.id] == nil {
            ask(turn.id, in: incoming.id)
        }
    }

    /// Blank as the daemon sees it: nothing but White_Space.
    static func isBlank(_ text: String) -> Bool {
        text.unicodeScalars.allSatisfy(\.properties.isWhitespace)
    }
}
