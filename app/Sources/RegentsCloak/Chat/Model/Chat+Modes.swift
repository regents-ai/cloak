import CloakChat
import Foundation

/// Modes, providers and the switches between them.
extension Chat {
    func isModeAllowed(_ mode: Kind) -> Bool {
        let profile = settings.securityProfile
        return switch mode {
        case .llama: true
        case .near: profile.allowsNear
        case .token: profile.allowsTokenInference
        case .v: profile.allowsZkAPI
        }
    }

    func modeRefusal(_ mode: Kind) -> String? {
        isModeAllowed(mode) ? nil : settings.securityProfile.refusalMessage(for: mode.name)
    }

    var rewordsElsewhere: Bool {
        guard !settings.neverReword, let selected, let rewording, rewording.conversation != selected.id else { return false }
        let mode = kind(of: selected)
        return (mode == .v || mode == .token) && !isAgent(selected)
    }

    func kind(of conversation: Conversation) -> Kind {
        guard !conversation.turns.isEmpty else { return firstMode(of: conversation.id) ?? kind }
        if conversation.isNear { return .near }
        if conversation.isLlama { return .llama }
        return conversation.isToken ? .token : .v
    }

    func isAgent(_ conversation: Conversation) -> Bool {
        conversation.turns.isEmpty ? firstMode(of: conversation.id) == nil && agentOn && kind.hasAgent : conversation.isAgent
    }

    private func firstMode(of id: UUID) -> Kind? {
        guard let rewording, rewording.conversation == id, case .new(_, _, let mode, _, _, _) = rewording.asked else { return nil }
        return mode
    }

    func isNear(_ conversation: Conversation) -> Bool { kind(of: conversation) == .near }
    func isLlama(_ conversation: Conversation) -> Bool { kind(of: conversation) == .llama }

    func mark(_ conversation: inout Conversation, as mode: Kind) {
        guard conversation.turns.isEmpty else { return }
        conversation.token = mode == .token ? true : nil
        conversation.near = mode == .near ? true : nil
        conversation.nearModel = mode == .near ? settings.nearModel : nil
        conversation.llama = mode == .llama ? true : nil
    }

    var privateCloudAvailability: PrivateCloudAvailability {
        let profile = settings.securityProfile
        let veniceFunded = settings.venicePays == .key ? veniceMode.isKeyRouteAvailable() : (veniceMode.credit?.canSpend == true)
        return PrivateCloudAvailability(
            nearReady: profile.allowsNear && nearMode.hasKey == true && nearMode.keyVerification != .rejected,
            veniceReady: profile.allowsTokenInference && veniceFunded,
            surplusReady: profile.allowsTokenInference && surplusMode.isReadyForSending,
            boundlessReady: profile.allowsTokenInference && wallet.presence.address != nil && (!wallet.rootKeyRetired || wallet.depositUsable) && !wallet.lacksFunds && wallet.look != nil,
            zkapiReady: profile.allowsZkAPI && (payer.state == .ready || payer.state == .settling) && payer.band(at: .now) != .due)
    }

    func smartPrivateDecision(for preset: SmartPrivatePreset? = nil) -> SmartPrivateDecision {
        SmartPrivateRouter.resolve(
            preset: preset ?? settings.smartPrivatePreset, availability: privateCloudAvailability,
            profile: settings.securityProfile, health: SmartRouterHealthTracker.shared.snapshot())
    }

    func applySmartPrivate(_ preset: SmartPrivatePreset, inPopout: Bool = false) {
        settings.smartPrivatePreset = preset
        agentOn = false
        switch smartPrivateDecision(for: preset).rail {
        case .near: selectMode(.near, inPopout: inPopout)
        case .venice: selectMode(.token, inPopout: inPopout); selectPayProvider(.venice)
        case .surplus: selectMode(.token, inPopout: inPopout); selectPayProvider(.surplus)
        case .boundless: selectMode(.token, inPopout: inPopout); selectPayProvider(.boundless)
        case .zkapi: selectMode(.v, inPopout: inPopout)
        }
    }

    func selectProjectProfile(_ id: UUID?) {
        settings.activateProjectProfile(id)
        guard let profile = settings.activeProjectProfile else { return }
        switch profile.route {
        case .keepCurrent: break
        case .local: selectMode(.llama)
        case .near: selectMode(.near)
        case .venice: selectMode(.token); selectPayProvider(.venice)
        case .surplus: selectMode(.token); selectPayProvider(.surplus)
        case .boundless: selectMode(.token); selectPayProvider(.boundless)
        case .zkapi: selectMode(.v)
        }
    }

    func usesVenice(for conversation: Conversation?) -> Bool {
        if let raw = conversation?.lastTokenProvider, let p = PayProvider(rawValue: raw) { return p == .venice }
        return settings.payProvider == .venice
    }
    func usesSurplus(for conversation: Conversation?) -> Bool {
        if let raw = conversation?.lastTokenProvider, let p = PayProvider(rawValue: raw) { return p == .surplus }
        return settings.payProvider == .surplus
    }

    func selectPayProvider(_ provider: PayProvider) {
        guard settings.payProvider != provider else { return }
        settings.payProvider = provider
        pendingProviderSwitch = nil
        guard settings.securityProfile.allowsTokenInference && settings.walletTermsAccepted,
              supervisor.phase == .running || !settings.tokenTor else { return }
        Task {
            switch provider {
            case .boundless: await wallet.refresh()
            case .venice: if veniceMode.models == nil { await veniceMode.refresh() }
            case .surplus: if surplusMode.models == nil { await surplusMode.refresh() }
            }
        }
    }

    func providerSwitchNeeded(
        for conversation: Conversation, excluding turn: UUID? = nil, approved: PayProvider? = nil
    ) -> (from: PayProvider, to: PayProvider, priorTurns: Int)? {
        guard kind(of: conversation) == .token, !isAgent(conversation) else { return nil }
        let target = settings.payProvider
        guard approved != target, let raw = conversation.lastTokenProvider,
              let prior = PayProvider(rawValue: raw), prior != target else { return nil }
        let priorTurns = conversation.turns.filter { $0.id != turn && $0.answer != nil }.count
        return priorTurns > 0 ? (prior, target, priorTurns) : nil
    }

    func cancelProviderSwitch() { pendingProviderSwitch = nil }

    func confirmProviderSwitchSendContext() {
        guard let pending = pendingProviderSwitch else { return }
        pendingProviderSwitch = nil
        switch pending.action {
        case .submit: submit(approvedProvider: pending.to)
        case .send(let turn): send(turn, in: pending.conversation, approvedProvider: pending.to)
        case .sendOriginal(let turn): sendOriginal(turn, in: pending.conversation, approvedProvider: pending.to)
        }
    }

    func confirmProviderSwitchNewThread() {
        guard let pending = pendingProviderSwitch else { return }
        pendingProviderSwitch = nil
        switch pending.action {
        case .submit(let written, let picked):
            agentOn = false; kind = .token; draft = ""
            newConversation()
            picks = picked; draft = written; submit()
        case .send(let turn), .sendOriginal(let turn):
            let asOriginal = { if case .sendOriginal = pending.action { return true }; return false }()
            guard var oldConversation = conversations.first(where: { $0.id == pending.conversation }),
                  let oldIndex = oldConversation.turns.firstIndex(where: { $0.id == turn }) else { return }
            let oldTurn = oldConversation.turns[oldIndex]
            let newTurn = Turn(original: oldTurn.original, reworded: asOriginal ? nil : oldTurn.reworded)
            if oldTurn.answer == nil {
                oldConversation.turns.remove(at: oldIndex); sendStops[turn] = nil; update(oldConversation)
            }
            agentOn = false; kind = .token; newConversation()
            guard var fresh = selected else { return }
            mark(&fresh, as: .token); fresh.turns.append(newTurn); opened = newTurn.id; update(fresh)
            send(newTurn.id, in: fresh.id)
        }
    }

    func selectMode(_ mode: Kind, inPopout: Bool = false) {
        guard isOpen, isModeAllowed(mode) else { return }
        Speed.untilDrawn("mode switch")
        let app = AppDelegate.current, popped = app?.mainSelection.poppedOutConversationID
        let followPopout = inPopout || (popped != nil && app?.popoutChat.isVisible == true && app?.mainWindow.isVisibleAndKey != true && (selection == popped || app?.popoutChat.isVisibleAndKey == true))
        if followPopout, let popped, selection != popped { selection = popped }
        if selected?.turns.isEmpty != true {
            let typed = draft; draft = ""
            newConversation()
            if !Self.isBlank(typed) { draft = Self.isBlank(draft) ? typed : draft + "\n\n" + typed }
        }
        kind = mode
        if followPopout, let id = selection { app?.mainSelection.poppedOutConversationID = id }
    }

    func startChatForModelChange(in mode: Kind) {
        let usesAgent = selected.map(isAgent) ?? agentOn
        selectMode(mode)
        agentOn = usesAgent
    }
}
