import CloakChat
import Foundation

/// Modes, providers and the switches between them.
extension Chat {
    /// Whether `mode` is permitted by the user's active Security Profile.
    func isModeAllowed(_ mode: Kind) -> Bool {
        let profile = settings.securityProfile
        return switch mode {
        case .llama: true
        case .near: profile.allowsNear
        case .token: profile.allowsTokenInference
        case .v: profile.allowsZkAPI
        }
    }

    /// Plain-English refusal reason if `mode` is disabled by the active Security Profile.
    func modeRefusal(_ mode: Kind) -> String? {
        guard !isModeAllowed(mode) else { return nil }
        return settings.securityProfile.refusalMessage(for: mode.name)
    }

    /// Whether the shown chat's messages would be reworded while another
    /// chat's rewording runs, so its box says so, with Cancel: a V or Token
    /// Inference chat that is not the agent's, with Never reword off.
    var rewordsElsewhere: Bool {
        guard !settings.neverReword, let selected, let rewording, rewording.conversation != selected.id else { return false }
        let mode = kind(of: selected)
        return (mode == .v || mode == .token) && !isAgent(selected)
    }

    /// The mode of `conversation`: as its first message made it, or, while
    /// it has none, as the one being reworded was written in, or as chosen.
    /// A saved conversation with no mark is V's.
    func kind(of conversation: Conversation) -> Kind {
        guard !conversation.turns.isEmpty else { return firstMode(of: conversation.id) ?? kind }
        if conversation.isNear { return .near }
        if conversation.isLlama { return .llama }
        return conversation.isToken ? .token : .v
    }

    /// Whether `conversation` is the agent's: as its first turn is, or, while
    /// it has none, as chosen, unless its first message is being reworded.
    func isAgent(_ conversation: Conversation) -> Bool {
        conversation.turns.isEmpty ? firstMode(of: conversation.id) == nil && agentOn && kind.hasAgent : conversation.isAgent
    }

    /// The mode the first message of the conversation, being reworded now,
    /// was written in: chosen at its press, whatever is chosen since for
    /// another new chat.
    private func firstMode(of id: UUID) -> Kind? {
        guard let rewording, rewording.conversation == id, case .new(_, _, let mode, _, _) = rewording.asked else { return nil }
        return mode
    }

    func isNear(_ conversation: Conversation) -> Bool {
        kind(of: conversation) == .near
    }

    func isLlama(_ conversation: Conversation) -> Bool {
        kind(of: conversation) == .llama
    }

    /// Marks `conversation`, while it is empty, with `mode`, as its first
    /// turn goes in; a V conversation has no mark.
    func mark(_ conversation: inout Conversation, as mode: Kind) {
        guard conversation.turns.isEmpty else { return }
        conversation.token = mode == .token ? true : nil
        conversation.near = mode == .near ? true : nil
        conversation.nearModel = mode == .near ? settings.nearModel : nil
        conversation.llama = mode == .llama ? true : nil
    }

    /// Snapshot of which Private Cloud rails are currently funded or configured.
    var privateCloudAvailability: PrivateCloudAvailability {
        let profile = settings.securityProfile
        let nearReady = profile.allowsNear && nearMode.hasKey == true && nearMode.keyVerification != .rejected
        let veniceFunded: Bool = switch settings.venicePays {
        case .key:
            veniceMode.isKeyRouteAvailable()
        case .wallet:
            veniceMode.credit?.canSpend == true
        }
        let veniceReady = profile.allowsTokenInference && veniceFunded
        let surplusReady = profile.allowsTokenInference && surplusMode.isReadyForSending
        let boundlessReady = profile.allowsTokenInference && wallet.presence.address != nil && !wallet.lacksFunds && wallet.look != nil
        let zkapiReady = profile.allowsZkAPI
            && (payer.state == .ready || payer.state == .settling)
            && payer.band(at: .now) != .due
        return PrivateCloudAvailability(
            nearReady: nearReady,
            veniceReady: veniceReady,
            surplusReady: surplusReady,
            boundlessReady: boundlessReady,
            zkapiReady: zkapiReady)
    }

    /// Deterministic routing decision for a plain-English Private Cloud intent preset,
    /// honoring Security Profile and runtime provider cooldowns.
    func smartPrivateDecision(for preset: SmartPrivatePreset? = nil) -> SmartPrivateDecision {
        SmartPrivateRouter.resolve(
            preset: preset ?? settings.smartPrivatePreset,
            availability: privateCloudAvailability,
            profile: settings.securityProfile,
            health: SmartRouterHealthTracker.shared.snapshot())
    }

    /// Applies a plain-English Private Cloud intent (`Fast`, `Coding`, `Reasoning`),
    /// switching transparently to the resolved rail without silent fallback.
    func applySmartPrivate(_ preset: SmartPrivatePreset) {
        settings.smartPrivatePreset = preset
        let decision = smartPrivateDecision(for: preset)
        agentOn = false
        switch decision.rail {
        case .near:
            selectMode(.near)
        case .venice:
            selectMode(.token)
            selectPayProvider(.venice)
        case .surplus:
            selectMode(.token)
            selectPayProvider(.surplus)
        case .boundless:
            selectMode(.token)
            selectPayProvider(.boundless)
        case .zkapi:
            selectMode(.v)
        }
    }

    /// Switches the active Saved Project Profile across Chat and Connected Apps,
    /// applying its preferred route cleanly when set.
    func selectProjectProfile(_ id: UUID?) {
        settings.activateProjectProfile(id)
        guard let profile = settings.activeProjectProfile else { return }
        switch profile.route {
        case .keepCurrent:
            break
        case .local:
            selectMode(.llama)
        case .near:
            selectMode(.near)
        case .venice:
            selectMode(.token)
            selectPayProvider(.venice)
        case .surplus:
            selectMode(.token)
            selectPayProvider(.surplus)
        case .boundless:
            selectMode(.token)
            selectPayProvider(.boundless)
        case .zkapi:
            selectMode(.v)
        }
    }

    /// Why Send is off for `turn`, in a chat of `mode`, now, or nil when it
    /// is on. Off only where sending is certain to stop: a reworded text
    /// left blank; Cloak not running, so nothing is routed through Tor; in
    /// Private Cloud, no wallet, or, as the network last showed the
    /// wallet, no funds; in V, the chain at the latest block read showing
    /// the deposit closed. A V send with no deposit goes, and the payer
    /// answers it. The card hides this action while a request is under way.
    /// Whether Private Cloud currently routes to Venice (`settings.payProvider == .venice`).
    func usesVenice(for conversation: Conversation?) -> Bool {
        settings.payProvider == .venice
    }

    /// Whether Private Cloud currently routes to Surplus Intelligence (`settings.payProvider == .surplus`).
    func usesSurplus(for conversation: Conversation?) -> Bool {
        settings.payProvider == .surplus
    }

    /// Switches the active Private Cloud provider (Venice / Surplus / Boundless) and
    /// warms the newly selected provider's state when Cloak is running.
    func selectPayProvider(_ provider: PayProvider) {
        guard settings.payProvider != provider else { return }
        settings.payProvider = provider
        pendingProviderSwitch = nil
        guard settings.securityProfile.allowsTokenInference && settings.walletTermsAccepted else { return }
        guard supervisor.phase == .running || !settings.tokenTor else { return }
        Task {
            switch provider {
            case .boundless:
                await wallet.refresh()
            case .venice:
                if veniceMode.models == nil {
                    await veniceMode.refresh()
                }
            case .surplus:
                if surplusMode.models == nil {
                    await surplusMode.refresh()
                }
            }
        }
    }

    /// Returns the prior provider and answered-turn count when sending in
    /// `conversation` would share existing Private Cloud history with a
    /// different provider than the one that last answered it. `approved` is
    /// scoped to the single in-flight send that the user explicitly confirmed
    /// and is never persisted across cancelled or abandoned sends.
    func providerSwitchNeeded(
        for conversation: Conversation, excluding turn: UUID? = nil, approved: PayProvider? = nil
    ) -> (from: PayProvider, to: PayProvider, priorTurns: Int)? {
        guard kind(of: conversation) == .token, !isAgent(conversation) else { return nil }
        let target = settings.payProvider
        if approved == target { return nil }
        guard let raw = conversation.lastTokenProvider, let prior = PayProvider(rawValue: raw), prior != target else {
            return nil
        }
        let priorTurns = conversation.turns.filter { $0.id != turn && $0.answer != nil }.count
        guard priorTurns > 0 else { return nil }
        return (prior, target, priorTurns)
    }

    func cancelProviderSwitch() {
        pendingProviderSwitch = nil
    }

    /// User confirmed sending the existing thread's full history to the newly
    /// selected Private Cloud provider for this single send. Approval is
    /// bound to this send only and discarded automatically if it cancels or stops.
    func confirmProviderSwitchSendContext() {
        guard let pending = pendingProviderSwitch else { return }
        pendingProviderSwitch = nil
        switch pending.action {
        case .submit:
            submit(approvedProvider: pending.to)
        case .send(let turn):
            send(turn, in: pending.conversation, approvedProvider: pending.to)
        case .sendOriginal(let turn):
            sendOriginal(turn, in: pending.conversation, approvedProvider: pending.to)
        }
    }

    /// User chose to start a fresh Private Cloud thread on the newly selected
    /// provider with only the new message (no prior thread context shared).
    func confirmProviderSwitchNewThread() {
        guard let pending = pendingProviderSwitch else { return }
        pendingProviderSwitch = nil
        switch pending.action {
        case .submit(let written, let picked):
            agentOn = false
            kind = .token
            // The message goes in the new thread, so its old chat keeps no draft of it.
            draft = ""
            newConversation()
            picks = picked
            draft = written
            submit()
        case .send(let turn), .sendOriginal(let turn):
            let asOriginal: Bool
            if case .sendOriginal = pending.action { asOriginal = true } else { asOriginal = false }
            guard var oldConversation = conversations.first(where: { $0.id == pending.conversation }),
                let oldIndex = oldConversation.turns.firstIndex(where: { $0.id == turn })
            else { return }
            let oldTurn = oldConversation.turns[oldIndex]
            let newTurn = Turn(original: oldTurn.original, reworded: asOriginal ? nil : oldTurn.reworded)
            if oldTurn.answer == nil {
                oldConversation.turns.remove(at: oldIndex)
                sendStops[turn] = nil
                update(oldConversation)
            }
            agentOn = false
            kind = .token
            newConversation()
            guard var fresh = selected else { return }
            mark(&fresh, as: .token)
            fresh.turns.append(newTurn)
            opened = newTurn.id
            update(fresh)
            send(newTurn.id, in: fresh.id)
        }
    }

    /// Switches the active mode (bound to Command-1 through Command-4).
    /// If viewing a non-empty thread, opens a fresh empty chat in `mode` first.
    /// Modes disallowed by the active Security Profile are refused.
    func selectMode(_ mode: Kind) {
        guard isOpen, isModeAllowed(mode) else { return }
        Speed.untilDrawn("mode switch")
        if selected?.turns.isEmpty != true {
            // What is being typed goes to the new chat with the person,
            // not left behind as the old chat's draft.
            let typed = draft
            draft = ""
            newConversation()
            if !Self.isBlank(typed) { draft = Self.isBlank(draft) ? typed : draft + "\n\n" + typed }
        }
        kind = mode
    }

    /// Keep earlier turns in their original chat when changing a cloud model.
    /// An existing Boundless agent stays an agent even if plain chats use Venice.
    func startChatForModelChange(in mode: Kind) {
        let usesAgent = selected.map(isAgent) ?? agentOn
        selectMode(mode)
        agentOn = usesAgent
    }
}
