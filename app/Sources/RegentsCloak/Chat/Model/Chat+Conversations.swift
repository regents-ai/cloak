import CloakChat
import CloakControl
import CryptoKit
import Foundation
import os

/// Opening, showing, keeping and deleting conversations.
extension Chat {
    var activeLocalRequestCount: Int { answering.count }
    var activeCloudRequestCount: Int { sending.count + agent.runs.count }
    var selected: Conversation? { conversations.first { $0.id == selection } }
    var isOpen: Bool { if case .open = access { true } else { false } }

    func startsFresh(_ conversation: Conversation) -> Bool {
        conversation.isAgent && agent.runs[conversation.id] == nil && !agent.ran.contains(conversation.id)
    }

    func isOpen(_ turn: Turn, in conversation: Conversation) -> Bool {
        guard turn.answer == nil else { return false }
        if conversation.turns.contains(where: { $0.id == opened && $0.answer == nil }) { return turn.id == opened }
        return turn.id == conversation.turns.last?.id
    }

    func open() async {
        let again: Bool
        switch access {
        case .unopened: again = false
        case .failed, .missingKey: again = true
        case .open where ephemeralSession: again = true
        case .opening, .open: return
        }
        access = .opening(again: again)
        keychainErrorStatus = nil
        let folder = self.folder
        do {
            guard let key = try await ConversationStore.key(
                for: folder,
                    alsoSealed: [
                        wallet.folder.appending(path: "deposit"), Launch.layout.wallet.appending(path: "boundless-payments.sealed"),
                        Launch.layout.agents, folder.appending(path: "phone-handoff.sealed"),
                    ],
                find: Keychain.find, make: Keychain.make)
            else {
                logger.error("the conversations' key is missing; none is made over their files")
                unreadable = try ConversationStore.ids(in: folder)
                access = .missingKey
                let fail = pendingIsolatedDraft?.onFailure
                pendingIsolatedDraft = nil
                fail?()
                return
            }
            let store = ConversationStore(folder: folder, key: key)
            let entries = try await Task.detached(priority: .userInitiated) { try store.load() }.value
            var loaded = [Conversation](), broken = [UUID]()
            for entry in entries {
                switch entry {
                case .conversation(let c): loaded.append(c)
                case .unreadable(let id): broken.append(id)
                }
            }
            if !broken.isEmpty { logger.error("\(broken.count) conversation files did not open; they are left as they are") }
            ephemeralSession = false
            conversations = loaded.sorted { $0.created > $1.created }
            unreadable = broken
            access = .open(store)
            phone.configure(folder: folder, key: key, settings: settings)
            phone.attachCompanion(chat: self)
            let chooseModel = chooseModelWhenOpened; chooseModelWhenOpened = false
            let shown = showWhenOpened.flatMap { id in conversations.first { $0.id == id } }; showWhenOpened = nil
            newConversation(choosingModel: chooseModel)
            if let shown { selection = shown.id } else if !chooseModel { selection = conversations.first?.id }
            if let queued = pendingIsolatedDraft {
                pendingIsolatedDraft = nil
                composeIsolated(queued.text)
            }
            wallet.deposits = DepositStore(folder: wallet.folder, key: key)
            await wallet.find()
            await basePayments?.restoreAndReconcileIfNeeded()
        } catch {
            if let kc = error as? Keychain.Failure {
                keychainErrorStatus = kc.status
                // In isolated dev mode (no login keychain) with zero existing sealed chats on disk,
                // open an ephemeral in-memory session so dev testing is never bricked.
                if Places.isDev, KeychainStore.shouldSkipLegacyKeychain(),
                   ((try? ConversationStore.ids(in: folder).isEmpty) ?? false) {
                    openWithoutKeychain()
                    return
                }
            }
            logger.error("cannot open the conversations: \(String(describing: error), privacy: .public)")
            access = .failed(again: again)
            let fail = pendingIsolatedDraft?.onFailure
            pendingIsolatedDraft = nil
            fail?()
        }
    }

    /// Opens Chat strictly in memory without reading or writing any sealed conversation files on disk.
    func openWithoutKeychain() {
        let ephemeralKey = SymmetricKey(size: .bits256)
        ephemeralSession = true
        access = .open(ConversationStore(folder: folder, key: ephemeralKey))
        if conversations.isEmpty {
            let fresh = Conversation()
            conversations = [fresh]
            unsaved.insert(fresh.id)
            selection = fresh.id
        } else if selection == nil {
            selection = conversations.first?.id
        }
        if let queued = pendingIsolatedDraft {
            pendingIsolatedDraft = nil
            composeIsolated(queued.text)
        }
        let chooseModel = chooseModelWhenOpened; chooseModelWhenOpened = false
        if chooseModel { showingModelPicker = true }
    }

    func show(_ id: UUID) {
        guard isOpen else { showWhenOpened = id; return }
        guard conversations.contains(where: { $0.id == id }) else { return }
        selection = id
    }

    func hasUnsentDraft(_ conversation: Conversation) -> Bool {
        conversation.hasUnsentDraft(
            selectedID: selection,
            selectedDraft: draft,
            selectedAttachmentCount: localAttachments.count,
            hasSuspendedDraft: suspendedDrafts[conversation.id] != nil
        )
    }

    func isReusable(_ conversation: Conversation) -> Bool {
        let hasActiveWork = conversation.id == rewording?.conversation
            || conversation.id == autoStarting?.conversation
            || conversation.id == waitingQuestion?.conversation
        return conversation.isReusableAsBlankChat(
            selectedID: selection,
            selectedDraft: draft,
            selectedAttachmentCount: localAttachments.count,
            hasSuspendedDraft: suspendedDrafts[conversation.id] != nil,
            hasActiveWork: hasActiveWork
        )
    }

    func newConversation(choosingModel: Bool = false) {
        guard isOpen else { if choosingModel { chooseModelWhenOpened = true }; return }
        if let empty = conversations.first(where: { isReusable($0) }) {
            selection = empty.id
        } else {
            let conversation = Conversation()
            conversations.insert(conversation, at: 0)
            selection = conversation.id
        }
        if choosingModel { showingModelPicker = true }
    }

    func compose(_ text: String) {
        guard !Self.isBlank(text) else { return }
        agentOn = false
        newConversation()
        draft = Self.isBlank(draft) ? text : draft + "\n\n" + text
    }

    /// Opens a fresh isolated conversation prefilled with an editable unsent draft,
    /// preserving any existing unsent draft without appending or overwriting it.
    func composeIsolated(_ text: String, visa: VisaDraftLink? = nil) {
        guard !Self.isBlank(text) else { return }
        if selection == nil && (!Self.isBlank(draft) || !localAttachments.isEmpty) {
            var kept = Conversation()
            kept.draft = Self.isBlank(draft) ? nil : draft
            suspendedDrafts[kept.id] = (kind, agentOn, localAttachments)
            conversations.insert(kept, at: 0)
            draft = ""
            localAttachments = []
        }
        var conv = Conversation()
        conv.omitLocalContext = true
        conv.visaWorkKey = visa?.key
        conv.visaBriefVersion = visa?.version
        conv.visaBoundlessModel = visa?.model
        if visa?.model == nil { conv.llama = true } else { conv.token = true }
        conversations.insert(conv, at: 0)
        selection = conv.id
        agentOn = false
        draft = text
        localAttachments = []
    }

    func requestDeleteSelected(conversationID: UUID? = nil, inPopout: Bool = false) {
        guard let id = conversationID ?? selection else { return }
        if unreadable.contains(id) { pendingDelete = PendingDelete(id: id, unreadable: true, inPopout: inPopout); return }
        guard let target = conversations.first(where: { $0.id == id }),
              !target.turns.isEmpty || target.taskmarketTitle != nil || hasUnsentDraft(target) else { return }
        pendingDelete = PendingDelete(id: id, unreadable: false, inPopout: inPopout)
    }
    func confirmPendingDelete() { guard let t = pendingDelete else { return }; pendingDelete = nil; if t.unreadable { deleteUnreadable(t.id) } else { delete(t.id) } }

    func delete(_ id: UUID) {
        guard case .open(let store) = access, let removedIndex = conversations.firstIndex(where: { $0.id == id }) else { return }
        let conversation = conversations[removedIndex]
        if pendingProviderSwitch?.conversation == id { pendingProviderSwitch = nil }
        if pendingDelete?.id == id { pendingDelete = nil }
        if autoStarting?.conversation == id { stopAutoStart() }
        if rewording?.conversation == id { rewording?.task.cancel(); rewording = nil }
        stops[id] = nil
        answering.removeValue(forKey: id)?.task.cancel()
        veniceMode.stop(in: conversation)
        for turn in conversation.turns { nearMode.stop(turn.id) }
        agent.stop(id)
        identities[id] = nil
        privacyMaps[id] = nil
        deletedConversationIDs.withLock { _ = $0.insert(id) }
        if !ephemeralSession {
            do { try store.delete(id) } catch {
                deletedConversationIDs.withLock { _ = $0.remove(id) }
                logger.error("cannot delete a conversation: \(String(describing: error), privacy: .public)")
                problem = .delete; return
            }
            // Fence behind any in-flight async draft write so a deleted conversation can never be resurrected on disk.
            draftPersistenceQueue.async { try? store.delete(id) }
        }
        forget(id)
        if quickBarOffer?.conversation == id { quickBarOffer = nil }
        if conversation.isNear { nearMode.traces.remove(id) }
        conversations.remove(at: removedIndex)
        suspendedDrafts[id] = nil
        if waitingQuestion?.conversation == id { dropWaitingQuestion() }
        if returnedQuestion?.conversation == id { returnedQuestion = nil }
        for turn in conversation.turns {
            sendTasks.removeValue(forKey: turn.id)?.cancel()
            sending[turn.id] = nil; sendStops[turn.id] = nil; answerStops[turn.id] = nil
            turnLocalAttachments[turn.id] = nil; shieldedCounts[turn.id] = nil
            degradedPrivacyTurns[turn.id] = nil; sentCloudReceipts[turn.id] = nil
            if inspectingSentReceipt?.turnID == turn.id { inspectingSentReceipt = nil }
            if reviewingCloudRequest?.prepared.turnID == turn.id { reviewingCloudRequest = nil }
        }
        unsaved.remove(id)
        problem = nil
        AppDelegate.current?.handleConversationDeleted(id)
        if selection == id {
            draft = ""; localAttachments = []
            if removedIndex < conversations.count, !conversations[removedIndex].turns.isEmpty {
                selection = conversations[removedIndex].id
            } else if let above = conversations[..<min(removedIndex, conversations.count)].last(where: { !$0.turns.isEmpty }) {
                selection = above.id
            } else if let firstNonEmpty = conversations.first(where: { !$0.turns.isEmpty }) {
                selection = firstNonEmpty.id
            } else {
                selection = nil; newConversation()
            }
        }
    }

    func deleteUnreadable(_ id: UUID) {
        guard case .open(let store) = access, let removedIndex = unreadable.firstIndex(of: id) else { return }
        do {
            try store.delete(id)
            unreadable.remove(at: removedIndex)
            if pendingDelete?.id == id { pendingDelete = nil }
            forget(id)
            nearMode.traces.remove(id)
            problem = nil
            if selection == id {
                if removedIndex < unreadable.count { selection = unreadable[removedIndex] }
                else if let previous = unreadable.last { selection = previous }
                else if let lastChat = conversations.last(where: { !$0.turns.isEmpty }) { selection = lastChat.id }
                else { selection = nil; newConversation() }
            }
        } catch {
            logger.error("cannot delete an unreadable conversation: \(String(describing: error), privacy: .public)")
            problem = .delete
        }
    }

    private func forget(_ id: UUID) {
        settings.pinnedChats.removeAll { $0 == id }
        if settings.lastChat?.id == id { settings.lastChat = nil }
    }

    func togglePin(_ id: UUID) {
        if settings.pinnedChats.contains(id) { settings.pinnedChats.removeAll { $0 == id } }
        else { settings.pinnedChats.append(id) }
    }

    /// Creates a new local branch from an existing local conversation through `turnID`,
    /// preserving the original conversation untouched so a candidate model or alternate prompt can be tested safely.
    func branchLocalConversation(from conversationID: UUID, through turnID: UUID) {
        guard case .open(let store) = access,
              let source = conversations.first(where: { $0.id == conversationID }),
              kind(of: source) == .llama,
              let cutIndex = source.turns.firstIndex(where: { $0.id == turnID }) else { return }
        let copiedTurns = source.turns[...cutIndex].map { t in
            Turn(
                original: t.original, reworded: t.reworded, answer: t.answer, thinking: t.thinking,
                steps: t.steps, nearSignature: t.nearSignature, nearProof: t.nearProof, surplusReceipt: t.surplusReceipt,
                attachments: t.attachments, cloudUsage: t.cloudUsage, answeredAt: t.answeredAt
            )
        }
        var branched = Conversation(turns: copiedTurns)
        branched.llama = true
        branched.handoffTitle = "Branch · \(source.title)"
        if source.taskmarketTitle != nil { branched.taskmarketTitle = branched.handoffTitle }
        if source.omitLocalContext == true { branched.omitLocalContext = true }
        conversations.insert(branched, at: 0)
        if !ephemeralSession && settings.savedChats && !unsaved.contains(source.id) {
            try? store.save(branched)
        } else {
            unsaved.insert(branched.id)
        }
        selection = branched.id
    }

    func keepDraft() { guard let selection else { return }; keepDraft(in: selection, async: false) }

    func keepDraft(in id: UUID, async: Bool = false) {
        guard let index = conversations.firstIndex(where: { $0.id == id }) else { return }
        let text = Self.isBlank(draft) ? nil : draft
        guard conversations[index].draft != text else { return }
        conversations[index].draft = text
        if async { saveConversationAsync(conversations[index]) } else { update(conversations[index]) }
    }

    func saveConversationAsync(_ conversation: Conversation) {
        guard case .open(let store) = access else { return }
        guard !ephemeralSession, settings.savedChats, !unsaved.contains(conversation.id) else { unsaved.insert(conversation.id); return }
        let deletedIDs = deletedConversationIDs
        let convID = conversation.id
        draftPersistenceQueue.async { [weak self] in
            guard !deletedIDs.withLock({ $0.contains(convID) }) else { return }
            do { try store.save(conversation) }
            catch {
                Task { @MainActor [weak self] in
                    guard let self, !deletedIDs.withLock({ $0.contains(convID) }) else { return }
                    self.logger.error("cannot save a conversation: \(String(describing: error), privacy: .public)")
                    self.problem = .save
                }
            }
        }
    }

    func closeQuickBarOffer() { quickBarOffer = nil }

    func answerArrived(_ turn: UUID, in id: UUID) {
        if !unsaved.contains(id) { settings.lastChat = (id, .now) }
        if !settings.quickBarOffered { settings.quickBarOffered = true; quickBarOffer = (id, turn) }
        onAnswerArrived?(id)
    }

    @discardableResult
    func update(_ conversation: Conversation) -> Bool {
        guard case .open(let store) = access, let index = conversations.firstIndex(where: { $0.id == conversation.id }) else {
            return false
        }
        var conversation = conversation
        conversation.draft = conversations[index].draft
        conversations[index] = conversation
        guard !ephemeralSession, settings.savedChats, !unsaved.contains(conversation.id) else {
            unsaved.insert(conversation.id)
            return true
        }
        do {
            // An older queued draft must not overwrite a send, a receipt or a provider change.
            try draftPersistenceQueue.sync { try store.save(conversation) }
            problem = nil
            return true
        }
        catch {
            logger.error("cannot save a conversation: \(String(describing: error), privacy: .public)")
            problem = .save
            return false
        }
    }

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

    static func isBlank(_ text: String) -> Bool {
        Conversation.isBlankText(text)
    }
}
