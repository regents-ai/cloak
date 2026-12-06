import CloakChat
import CloakSupervisor
import Foundation

/// Whether a message can be reworded, sent or run now, and what stops it.
extension Chat {
    /// Whether pressing Send/Run while paused can automatically start Cloak
    /// inline (Decision R3b): paused, ready, or recovered from `.modelMissing`
    /// once the rewording model is on disk, with no auto-start already in flight.
    var canAutoStart: Bool {
        let startable =
            supervisor.phase == .paused
            || supervisor.phase == .ready
            || supervisor.phase == .needsAttention(.modelMissing)
        return startable
            && settings.securityProfile.allowsAnyCloud
            && rewordingDownload.state == .installed
            && autoStarting == nil
    }

    /// Whether Cloak is either running now or ready to auto-start on Send.
    private var runningOrCanAutoStart: Bool {
        supervisor.phase == .running || canAutoStart
    }

    /// Whether the local prompt rewriter model is downloaded and fits on this Mac
    /// so Direct Private Cloud can reword prompts locally without booting the VM.
    var canRewordLocally: Bool {
        rewordingDownload.state == .installed && rewordingDownload.fits
    }

    /// Rewording needs the store open, Cloak running (or ready to auto-start, or
    /// standalone local rewriter ready in Direct Private Cloud) and no rewording
    /// under way in any chat: one model on this Mac.
    var canReword: Bool {
        let directTokenReword = selected.map(kind(of:)) == .token && !settings.tokenTor && canRewordLocally
        return isOpen && rewording == nil && autoStarting == nil && (runningOrCanAutoStart || directTokenReword)
    }

    /// With Never reword ticked, a message is added without Cloak running;
    /// its card then says why Send is off. A task runs unless running it is
    /// certain to stop, or one runs in its conversation already. A NEAR
    /// message goes unless sending it is certain to stop (auto-starting Cloak
    /// if Tor is on and Cloak is paused). A Local message is asked unless
    /// asking is certain to stop (`llamaBlock`), or the model is answering in
    /// its conversation already.
    var canSubmit: Bool {
        guard let selected, autoStarting == nil else { return false }
        let mode = kind(of: selected)
        guard isModeAllowed(mode) else { return false }
        if mode == .llama {
            let hasContent = !Self.isBlank(draft) || !localAttachments.isEmpty
            guard hasContent, !attachingLocalFiles, !hasUnsupportedImageAttachment, isOpen, answering[selected.id] == nil else { return false }
            return llamaBlock == nil || canWaitForDownload
        }
        guard !Self.isBlank(draft) else { return false }
        if isAgent(selected) { return isOpen && runBlock(in: mode) == nil && agent.runs[selected.id] == nil }
        if mode == .near {
            return isOpen && (nearMode.sendBlock == nil || (nearMode.hasKey == true && nearMode.route == nil && canAutoStart))
        }
        if mode == .token && !settings.tokenTor {
            return isOpen && rewording == nil && (settings.neverReword || canRewordLocally)
        }
        return settings.neverReword ? isOpen : canReword
    }

    /// The download a Local question can wait for: the chosen model's own,
    /// under way. Nil while a model can answer, or something else is missing.
    var downloadToWaitFor: ModelDownload? {
        guard case .missing(let download) = llamaBlock, download === answerDownload, download.isUnderWay else { return nil }
        return download
    }

    /// A written question, with nothing attached, can wait for the Local
    /// model's download, while no other question waits.
    private var canWaitForDownload: Bool {
        waitingQuestion == nil && downloadToWaitFor != nil && localAttachments.isEmpty && !Self.isBlank(draft)
    }

    func sendBlock(_ turn: Turn, in mode: Kind, for conversation: Conversation? = nil) -> String? {
        if let reworded = turn.reworded, Self.isBlank(reworded) { return "Reword it to send." }
        return baseSendBlock(in: mode, for: conversation)
    }

    /// Why Send Original Text is off now, or nil when it is on: enforces
    /// `SecurityProfile.enforcesPromptRewriting` (`zkAPI only` locks
    /// rewriting ON so raw prompts can never bypass the local rewriter).
    func originalBlock(in mode: Kind, for conversation: Conversation? = nil) -> String? {
        if settings.securityProfile.enforcesPromptRewriting {
            return "Prompt rewriting is locked ON with the '\(settings.securityProfile.title)' security profile."
        }
        return baseSendBlock(in: mode, for: conversation)
    }

    private func baseSendBlock(in mode: Kind, for conversation: Conversation? = nil) -> String? {
        if let refusal = modeRefusal(mode) { return refusal }
        let target = conversation ?? selected
        if mode == .token, usesVenice(for: target) {
            return veniceMode.sendBlock(for: target, canAutoStart: canAutoStart)
        }
        if mode == .token, usesSurplus(for: target) {
            if settings.tokenTor && !runningOrCanAutoStart { return "Start Cloak to send." }
            return target.flatMap { surplusMode.sendBlock(for: $0) }
        }
        return switch block(in: mode) {
        case .notRunning?: "Start Cloak to send."
        case .noWallet?: "Create a wallet to send."
        case .noFunds?: "Add funds to send."
        case .closed?: "Deposit closed."
        case nil: nil
        }
    }

    /// Why Run is off now, or nil when it is on: off only where running is
    /// certain to stop, as for Send.
    func runBlock(in mode: Kind) -> String? {
        if let refusal = modeRefusal(mode) { return refusal }
        if mode == .token, usesVeniceForAgent(in: selected) {
            // The sandboxed agent runner executes inside the Linux VM, so Cloak must be running (or auto-startable).
            guard runningOrCanAutoStart else { return "Start Cloak to run." }
            return veniceMode.sendBlock(for: selected, canAutoStart: canAutoStart)
        }
        return switch block(in: mode, forAgent: true) {
        case .notRunning?: "Start Cloak to run."
        case .noWallet?: "Create a wallet to run."
        case .noFunds?: "Add funds to run."
        case .closed?: "Deposit closed."
        case nil: nil
        }
    }

    /// Whether Send and Run are off for a reason Funds fixes: no wallet,
    /// no funds, no Venice key, or a deposit closed.
    func walletBlocks(in mode: Kind) -> Bool {
        let agentActive = selected.map(isAgent) ?? false
        if mode == .token, agentActive ? usesVeniceForAgent(in: selected) : usesVenice(for: selected) {
            return veniceMode.walletBlocks(for: selected)
        }
        if mode == .token, !agentActive, usesSurplus(for: selected) {
            switch settings.surplusPays {
            case .key:
                return surplusMode.hasKey != true || surplusMode.keyAccount?.canSpend == false
            case .wallet:
                return surplusMode.presence.address == nil || (surplusMode.funds?.units == 0)
            }
        }
        return switch block(in: mode, forAgent: agentActive) {
        case .noWallet?, .noFunds?, .closed?: true
        case .notRunning?, nil: false
        }
    }

    private func block(in mode: Kind, forAgent: Bool = false) -> Block? {
        let running = (mode == .token && !forAgent && !settings.tokenTor) || runningOrCanAutoStart
        return mode == .token
            ? Block(running: running, hasWallet: wallet.presence.address != nil, lacksFunds: wallet.lacksFunds)
            : Block(running: running, closed: payer.closed)
    }
}
