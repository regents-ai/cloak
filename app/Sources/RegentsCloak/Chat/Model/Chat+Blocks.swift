import CloakChat
import CloakSupervisor
import Foundation

/// Whether a message can be reworded, sent or run now, and what stops it.
extension Chat {
    var canAutoStart: Bool {
        let startable = supervisor.phase == .paused || supervisor.phase == .ready || supervisor.phase == .needsAttention(.modelMissing)
        return startable && settings.effectiveSecurityProfile.allowsAnyCloud && rewordingDownload.state == .installed && autoStarting == nil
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
        if isAgent(selected) { return isOpen && runBlock(in: mode, for: selected) == nil && agent.runs[selected.id] == nil }
        if mode == .near {
            return isOpen && (nearMode.sendBlock == nil || (nearMode.hasKey == true && nearMode.route == nil && canAutoStart))
        }
        if mode == .token, usesBoundlessBase(selected) {
            return isOpen && rewording == nil && baseSendBlock(in: mode, for: selected) == nil
                && (!requiresLocalRewrite(for: mode) || canReword)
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
            if let pinned = target?.lastTokenProvider, PayProvider(rawValue: pinned) == nil {
                return "The saved provider is unavailable. Start a new chat to choose another."
            }
            let provider = activePayProvider(for: target)
            if provider == .boundlessKey && settings.boundlessRail != .key {
                return "Choose API key in Cloud → Boundless to continue this chat."
            }
            if provider == .boundless {
                let rail = boundlessRail(for: target)
                if let raw = target?.turns.last(where: { $0.cloudProviderID != nil })?.boundlessNetwork,
                   BoundlessRail(rawValue: raw) == nil { return "This chat uses an unavailable network." }
                if rail != settings.boundlessRail { return "Choose \(rail.label) in Cloud → Boundless to continue this chat." }
                if rail == .key { return "Choose Base or Tempo to continue this wallet chat." }
                if rail.isBase {
                    guard let payments = basePayments else { return "Open Boundless in Cloud." }
                    if let reason = payments.refusal { return reason }
                    if payments.busy || payments.refreshing { return "Waiting for Boundless…" }
                    guard let payer = payments.payer else { return "Open Boundless in Cloud to check your wallet." }
                    if let pinned = target?.turns.last(where: { $0.boundlessPayer != nil })?.boundlessPayer,
                       pinned.caseInsensitiveCompare(payer) != .orderedSame {
                        return "This chat used a different Boundless address. Start a new chat to change wallets."
                    }
                    if payments.receipts.contains(where: \.blocksNewRequest) { return "Refresh the previous payment in Cloud → Boundless." }
                    if let balance = payments.balance, balance < 1_000 { return "Add \(rail.token) on \(rail.label) to send." }
                    guard let model = resolvedTokenModel(for: provider, conversation: target, preferSettingsFallback: false).id,
                          payments.models.contains(where: { $0.id == model }) else {
                        return "Check the model in Cloud → Boundless. Start a new chat to change a pinned model."
                    }
                    return nil
                }
            }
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
                if provider == .orbioIncognito, let conv = target, !conv.turns.isEmpty {
                    return "Orbio Incognito accepts a single prompt per chat. Start a new chat or switch to Orbio Gateway."
                }
                if provider == .chutes && settings.chutesE2EEEnabled {
                    return "Chutes encrypted sessions aren't available yet, so sending is paused. Turn off Require encrypted enclave in Cloud → Chutes to use Standard HTTPS."
                }
                if !compatIsReady(provider) {
                    return switch provider {
                    case .orbioIncognito:
                        AppDelegate.current?.orbioMode.isConnected == true
                            ? "Orbio Incognito worker is unavailable. Check Cloud AI → Orbio."
                            : "Connect Orbio in Cloud AI to send."
                    case .orbioGateway: "Connect Orbio in Cloud AI to send."
                    case .openGradientPrivate: "Sign in or save an OpenGradient key in Cloud AI to send."
                    case .openGradientVerified:
                        !settings.walletTermsAccepted
                            ? "Accept Beta Wallet Terms in Settings → Cloud to send."
                            : (AppDelegate.current?.openGradientMode.status?.paymentUncertainPending == true
                                ? "An earlier OpenGradient Base $OPG payment is pending confirmation."
                                : "Create an OpenGradient Base wallet in Cloud AI to send.")
                    default: "Save a \(provider.shortTitle) API key in Cloud AI to send."
                    }
                }
                if provider == .boundlessKey {
                    let selectedID = settings.compatModel(for: provider)
                    if compatLoading.contains(provider), compatModels[provider] == nil { return "Loading Boundless models…" }
                    if compatModels[provider]?.contains(where: { $0.id == selectedID }) != true {
                        return "Choose an available model in Cloud → Boundless."
                    }
                }
                return nil
            }
        }
        return switch block(in: mode, for: target) {
        case .notRunning?: "Start Tor to send."
        case .noWallet?: "Create a wallet to send."
        case .noFunds?: "Add funds to send."
        case .closed?: "Deposit closed."
        case nil: nil
        }
    }

    func runBlock(in mode: Kind, for conversation: Conversation?) -> String? {
        if let refusal = modeRefusal(mode) { return refusal }
        if mode == .token {
            guard runningOrCanAutoStart else { return "Start Tor to run." }
            if usesVeniceForAgent(in: conversation) { return veniceMode.sendBlock(for: conversation, canAutoStart: canAutoStart) }
            guard let target = boundlessTarget(in: conversation) else {
                return "Choose this agent’s model and payment method in Cloud → Boundless."
            }
            if let reason = baseSendBlock(in: mode, for: conversation) { return reason }
            return boundlessAgentBlock(target)
        }
        return switch block(in: mode, for: conversation, forAgent: true) {
        case .notRunning?: "Start Tor to run."
        case .noWallet?: "Create a wallet to run."
        case .noFunds?: "Add funds to run."
        case .closed?: "Deposit closed."
        case nil: nil
        }
    }

    func walletBlocks(in mode: Kind, for conversation: Conversation?) -> Bool {
        let agentActive = conversation.map(isAgent) ?? false
        if mode == .token {
            let provider = activePayProvider(for: conversation)
            if provider == .boundless, usesBoundlessBase(conversation) {
                return basePayments?.payer == nil || basePayments?.balance == 0
            }
            if provider == .venice { return veniceMode.walletBlocks(for: conversation) }
            if provider == .surplus {
                return settings.surplusPays == .key
                    ? (surplusMode.hasKey != true || surplusMode.keyAccount?.canSpend == false)
                    : (surplusMode.presence.address == nil || surplusMode.funds?.units == 0)
            }
            if provider.isCompat || provider == .phala { return !compatIsReady(provider) }
        }
        return switch block(in: mode, for: conversation, forAgent: agentActive) {
        case .noWallet?, .noFunds?, .closed?: true
        case .notRunning?, nil: false
        }
    }

    private func block(in mode: Kind, for conversation: Conversation?, forAgent: Bool = false) -> Block? {
        let running = (mode == .token && !forAgent && !tokenUsesTor(for: conversation)) || runningOrCanAutoStart
        return mode == .token
            ? Block(running: running, hasWallet: wallet.presence.address != nil, lacksFunds: wallet.lacksFunds)
            : Block(running: running, closed: payer.closed)
    }
}
