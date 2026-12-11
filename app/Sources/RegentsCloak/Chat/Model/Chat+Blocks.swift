import CloakChat
import CloakSupervisor
import Foundation

/// Whether a message can be reworded, sent or run now, and what stops it.
extension Chat {
    var canAutoStart: Bool {
        let startable = supervisor.phase == .paused || supervisor.phase == .ready || supervisor.phase == .needsAttention(.modelMissing)
        return startable && settings.securityProfile.allowsAnyCloud && rewordingDownload.state == .installed && autoStarting == nil
    }

    private var runningOrCanAutoStart: Bool { supervisor.phase == .running || canAutoStart }
    var canRewordLocally: Bool { rewordingDownload.state == .installed && rewordingDownload.fits }

    var canReword: Bool {
        let directTokenReword = selected.map(kind(of:)) == .token && !tokenUsesTor(for: selected) && canRewordLocally
        return isOpen && rewording == nil && autoStarting == nil && (runningOrCanAutoStart || directTokenReword)
    }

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
        if mode == .token && !tokenUsesTor(for: selected) {
            return isOpen && rewording == nil && (settings.neverReword || canRewordLocally)
        }
        return settings.neverReword ? isOpen : canReword
    }

    var downloadToWaitFor: ModelDownload? {
        guard case .missing(let download) = llamaBlock, download === answerDownload, download.isUnderWay else { return nil }
        return download
    }

    private var canWaitForDownload: Bool {
        waitingQuestion == nil && downloadToWaitFor != nil && localAttachments.isEmpty && !Self.isBlank(draft)
    }

    func sendBlock(_ turn: Turn, in mode: Kind, for conversation: Conversation? = nil) -> String? {
        if settings.securityProfile.enforcesPromptRewriting, mode != .llama, mode != .near {
            guard let reworded = turn.reworded, !Self.isBlank(reworded) else { return "Rewrite it to send under \(settings.securityProfile.title)." }
        } else if let reworded = turn.reworded, Self.isBlank(reworded) { return "Reword it to send." }
        return baseSendBlock(in: mode, for: conversation)
    }

    func originalBlock(in mode: Kind, for conversation: Conversation? = nil) -> String? {
        if settings.securityProfile.enforcesPromptRewriting {
            return "Prompt rewriting is locked ON with the '\(settings.securityProfile.title)' security profile."
        }
        return baseSendBlock(in: mode, for: conversation)
    }

    private func baseSendBlock(in mode: Kind, for conversation: Conversation? = nil) -> String? {
        if let refusal = modeRefusal(mode) { return refusal }
        let target = conversation ?? selected
        if mode == .token {
            let provider = activePayProvider(for: target)
            if provider == .venice { return veniceMode.sendBlock(for: target, canAutoStart: canAutoStart) }
            if provider == .surplus {
                if settings.tokenTor && !runningOrCanAutoStart { return "Start Tor to send." }
                return target.flatMap { surplusMode.sendBlock(for: $0) }
            }
            if provider == .phala {
                if settings.tokenTor && !runningOrCanAutoStart { return "Start Tor to send." }
                return phalaMode.sendBlock
            }
            if provider.isCompat {
                if tokenUsesTor(for: target) && !runningOrCanAutoStart { return "Start Tor to send." }
                if !compatIsReady(provider) {
                    return switch provider {
                    case .orbioIncognito, .orbioGateway: "Connect Orbio in Cloud AI to send."
                    case .openGradientPrivate: "Sign in or save an OpenGradient key in Cloud AI to send."
                    case .openGradientVerified: "Create an OpenGradient Base wallet in Cloud AI to send."
                    default: "Save a \(provider.shortTitle) API key in Cloud AI to send."
                    }
                }
                return nil
            }
        }
        return switch block(in: mode) {
        case .notRunning?: "Start Tor to send."
        case .noWallet?: "Create a wallet to send."
        case .noFunds?: "Add funds to send."
        case .closed?: "Deposit closed."
        case nil: nil
        }
    }

    func runBlock(in mode: Kind) -> String? {
        if let refusal = modeRefusal(mode) { return refusal }
        if mode == .token, usesVeniceForAgent(in: selected) {
            guard runningOrCanAutoStart else { return "Start Tor to run." }
            return veniceMode.sendBlock(for: selected, canAutoStart: canAutoStart)
        }
        return switch block(in: mode, forAgent: true) {
        case .notRunning?: "Start Tor to run."
        case .noWallet?: "Create a wallet to run."
        case .noFunds?: "Add funds to run."
        case .closed?: "Deposit closed."
        case nil: nil
        }
    }

    func walletBlocks(in mode: Kind) -> Bool {
        let agentActive = selected.map(isAgent) ?? false
        if mode == .token {
            let provider = agentActive ? (usesVeniceForAgent(in: selected) ? PayProvider.venice : .boundless) : activePayProvider(for: selected)
            if provider == .venice { return veniceMode.walletBlocks(for: selected) }
            if provider == .surplus {
                return settings.surplusPays == .key
                    ? (surplusMode.hasKey != true || surplusMode.keyAccount?.canSpend == false)
                    : (surplusMode.presence.address == nil || surplusMode.funds?.units == 0)
            }
            if provider.isCompat || provider == .phala { return !compatIsReady(provider) }
        }
        return switch block(in: mode, forAgent: agentActive) {
        case .noWallet?, .noFunds?, .closed?: true
        case .notRunning?, nil: false
        }
    }

    private func block(in mode: Kind, forAgent: Bool = false) -> Block? {
        let running = (mode == .token && !forAgent && !tokenUsesTor(for: selected)) || runningOrCanAutoStart
        return mode == .token
            ? Block(running: running, hasWallet: wallet.presence.address != nil, lacksFunds: wallet.lacksFunds)
            : Block(running: running, closed: payer.closed)
    }
}
