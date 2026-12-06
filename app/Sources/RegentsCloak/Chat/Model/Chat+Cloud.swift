import CloakChat
import CloakDoor
import CloakSupervisor
import Foundation

/// Cloud review, protection and receipts before a send.
extension Chat {
    /// Sends the turn, reworded or as written, after the conversation's
    /// earlier turns as sent and answered, and keeps the answer with it.
    /// A turn sent after later ones moves to the end first, so the
    /// conversation is in the order its turns were sent and each request is
    /// the one before it plus more. A turn already sending ignores duplicate
    /// presses so accidental double-clicks never charge twice. A NEAR
    /// conversation's turn goes to NEAR only; a V conversation's through the
    /// payer only, in the owner's turn; a Private Cloud conversation's to
    /// the Tempo wallet's provider only.
    /// Builds the exact outbound cloud request payload + `PreparedCloudRequest` metadata.
    /// Used by BOTH **Review cloud request** and actual **Send** dispatch so the user always
    /// reviews and approves the exact request that leaves this Mac.
    func prepareCloudSend(
        _ turn: UUID,
        in conversation: Conversation,
        allowDegradedNeural: Bool = false,
        commitMap: Bool
    ) -> Result<(wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest), SendStop.Reason> {
        let mode = kind(of: conversation)
        var policy = settings.doorPrivacyPolicy
        if allowDegradedNeural {
            policy.neuralPIIFailurePolicy = .allowDegradedRegexOnly
        }

        var workingMap = privacyMaps[conversation.id] ?? RedactionMap()
        let wire: Conversation
        let maskedCount: Int
        let degradedNeuralReason: String?

        if policy.isActive {
            let activeNeural: NeuralSpanDetector? = policy.neuralPII ? NeuralPIIManager.shared.detector : nil
            switch ChatPrivacyProtector.prepareOutbound(
                conversation,
                targetTurn: turn,
                map: &workingMap,
                policy: policy,
                neuralDetector: activeNeural
            ) {
            case .blockedSecrets(let kinds):
                return .failure(.secretBlocked(CloudRequestInspector.secretBlockedMessage(kinds: kinds)))
            case .blockedNeuralPII(let detail):
                return .failure(.neuralPIIBlocked(detail))
            case .ready(let preparedWire, let count, let degraded):
                wire = preparedWire
                maskedCount = count
                degradedNeuralReason = degraded
            }
        } else {
            wire = conversation
            maskedCount = 0
            degradedNeuralReason = nil
        }

        let targetTurn = conversation.turns.first { $0.id == turn }
        let wireMessages = CloudRequestInspector.wireMessages(from: wire, targetTurn: turn)
        let outgoingText = wireMessages.last?.content ?? targetTurn?.sent ?? ""
        let replacements = CloudRequestReplacement.extract(from: workingMap.aliases, in: wireMessages)
        let priorTurnCount = max(0, (wireMessages.count - 1) / 2)

        let providerName = activeProviderName(for: mode, conversation: conversation) ?? mode.name
        let modelName = activeModelName(for: mode, conversation: conversation)
        let destination = "\(providerName) · \(modelName)"
        let transport: String = switch mode {
        case .near:
            settings.nearTor
                ? "Tor · hardware-attested NEAR enclave · \(Near.encryptionLabel)"
                : "Direct HTTPS · hardware-attested NEAR enclave · \(Near.encryptionLabel)"
        case .token:
            if usesVenice(for: conversation) {
                settings.tokenTor ? "Tor · Venice AI" : "Direct HTTPS · Venice AI"
            } else if usesSurplus(for: conversation) {
                (settings.tokenTor ? "Tor · Surplus Intelligence" : "Direct HTTPS · Surplus Intelligence")
                    + (settings.surplusRequireZDR
                        ? " · ZDR required"
                        : (settings.surplusPrivacyLevel == .default ? " · Trusted sellers" : " · \(settings.surplusPrivacyLevel.shortName)"))
            } else {
                (settings.tokenTor ? "Tor · Boundless" : "Direct HTTPS · Boundless")
                    + (settings.boundlessAttribution ? " · User-Agent: Cloak" : "")
            }
        case .v:
            "Tor · fresh circuit · unlinkable zkAPI"
        case .llama:
            "On this Mac"
        }

        let spending: CloudSpendingSummary = switch mode {
        case .near:
            CloudSpendingSummary(
                method: "NEAR API key",
                detail: "Billed to your configured NEAR AI account.")
        case .token:
            if usesVenice(for: conversation) {
                switch conversation.venice?.pays ?? settings.venicePays {
                case .key:
                    CloudSpendingSummary(
                        method: "Venice account — DIEM / credits",
                        detail: "Uses available DIEM daily credits or account credits on your Venice API key.")
                case .wallet:
                    CloudSpendingSummary(
                        method: "Base USDC wallet (Venice x402)",
                        detail: "Paid per request from your local Base USDC prepaid credit.")
                }
            } else if usesSurplus(for: conversation) {
                switch settings.surplusPays {
                case .key:
                    CloudSpendingSummary(
                        method: "Surplus API key",
                        detail: "Billed to your configured Surplus buyer account (marketplace-checked routing, not client-attested).")
                case .wallet:
                    CloudSpendingSummary(
                        method: "Base USDC x402 wallet (Surplus)",
                        detail: "Paid per request via gasless EIP-3009 Base USDC (capped at \(Money.dollars(microUSD: surplusMode.effectiveTurnCapMicroUSD()))/turn).")
                }
            } else {
                CloudSpendingSummary(
                    method: "Tempo USDC.e wallet (Boundless)",
                    detail: "Paid per request from your local Tempo deposit.")
            }
        case .v:
            CloudSpendingSummary(
                method: "Ethereum ETH deposit (zkAPI)",
                detail: "Fresh one-time ZK ticket per turn from your zkAPI deposit.")
        case .llama:
            CloudSpendingSummary(method: "Free", detail: "Runs on this Mac.")
        }

        let localExclusionNote: String = {
            if let sourceTitle = conversation.continuedFromTitle, !sourceTitle.isEmpty {
                return "Linked continuation from local chat “\(sourceTitle)”. Local files, AI Profile, USER.md, MEMORY.md, approved folders, and earlier local turns were not copied."
            }
            return "Local files, AI Profile, USER.md, MEMORY.md, and approved folders are not included."
        }()
        let includedContext = CloudIncludedContext(
            priorTurnCount: priorTurnCount,
            projectName: settings.activeProjectProfile?.name,
            privateTermsCount: policy.privateTerms.count,
            localContextExcludedNote: localExclusionNote)

        let costEstimate = buildCostEstimate(
            for: mode,
            conversation: conversation,
            wireMessages: wireMessages)

        let prepared = PreparedCloudRequest(
            conversationID: conversation.id,
            turnID: turn,
            providerName: providerName,
            modelName: modelName,
            destination: destination,
            transport: transport,
            outgoingText: outgoingText,
            wireMessages: wireMessages,
            replacements: replacements,
            replacementCount: max(maskedCount, replacements.count),
            includedContext: includedContext,
            spending: spending,
            costEstimate: costEstimate,
            rewrittenLocally: targetTurn?.reworded != nil,
            restoresInReply: policy.maskEntities && !workingMap.isEmpty,
            degradedNotice: degradedNeuralReason)

        if commitMap {
            if !workingMap.isEmpty {
                privacyMaps[conversation.id] = workingMap
            }
            if prepared.replacementCount > 0 {
                shieldedCounts[turn] = prepared.replacementCount
            }
            degradedPrivacyTurns[turn] = degradedNeuralReason
        }
        return .success((wire, workingMap, prepared))
    }

    /// Builds a deterministic, zero-network pre-send cost and available-capacity
    /// estimate for **Review request** across all four cloud modes.
    private func buildCostEstimate(
        for mode: Kind,
        conversation: Conversation,
        wireMessages: [CloudWireMessage]
    ) -> CloudCostEstimate? {
        switch mode {
        case .llama:
            return nil

        case .near:
            let modelID = resolvedNearModelID(for: conversation)
            let model = nearMode.models.first(where: { $0.id == modelID })
                ?? NearModel.defaultCatalog.first(where: { $0.id == modelID })
            let inRate = model?.inputPricePerMillion.map { Decimal($0) }
            let outRate = model?.outputPricePerMillion.map { Decimal($0) }
            let capacity: (String?, Bool) = switch nearMode.keyVerification {
            case .rejected:
                ("Saved NEAR API key was rejected — replace in Settings", true)
            case .verified:
                ("NEAR AI API key verified", false)
            case .unchecked:
                (nearMode.hasKey == false ? "No NEAR API key saved" : nil, nearMode.hasKey == false)
            }
            return CloudCostEstimate.estimate(
                wireMessages: wireMessages,
                inputPerMillionUSD: inRate,
                outputPerMillionUSD: outRate,
                fundingKind: .accountCredit,
                availableCapacityNote: capacity.0,
                isCapacityWarning: capacity.1)

        case .token:
            if usesVenice(for: conversation) {
                let pays = conversation.venice?.pays ?? settings.venicePays
                let modelID = conversation.venice?.model ?? veniceMode.effectiveChoice?.id
                let model = modelID.flatMap { id in veniceMode.models?.first(where: { $0.id == id }) }
                let now = Date.now
                let capacity: (String?, Bool)
                switch pays {
                case .key:
                    switch veniceMode.accountReadiness(at: now) {
                    case .ready(let account):
                        var parts: [String] = []
                        if let diem = account.diem {
                            parts.append("\(VeniceAccountCreditSection.formatDIEM(diem)) DIEM available")
                        } else if let usd = account.usd {
                            parts.append("\(usd.formatted(.currency(code: "USD"))) credits available")
                        }
                        if let refresh = account.nextRefreshText(now: now) {
                            parts.append("Refreshes \(refresh.lowercased())")
                        }
                        capacity = (parts.isEmpty ? "Venice API key ready" : parts.joined(separator: " · "), false)
                    case .zeroCredit(let account):
                        let suffix = account.nextRefreshText(now: now).map { " · Refreshes \($0.lowercased())" } ?? ""
                        capacity = ("0 credits remaining on Venice key\(suffix)", true)
                    case .expired:
                        capacity = ("Venice API key expired — replace at venice.ai/settings/api", true)
                    case .accessDenied:
                        capacity = ("Venice API key access denied", true)
                    case .noKey:
                        capacity = ("No Venice API key saved", true)
                    case .checkFailed:
                        capacity = ("Couldn't verify Venice credit balance", true)
                    case .uncheckedSaved, .keychainUnreadable:
                        capacity = (nil, false)
                    }
                case .wallet:
                    if let usd = veniceMode.credit?.usd {
                        capacity = ("\(usd.formatted(.currency(code: "USD"))) Venice x402 credit left", usd <= 0)
                    } else if let onChain = veniceMode.funds {
                        capacity = ("\(onChain.text) USDC in Base wallet (top up x402 credit if needed)", false)
                    } else {
                        capacity = (nil, false)
                    }
                }
                return CloudCostEstimate.estimate(
                    wireMessages: wireMessages,
                    inputPerMillionUSD: model?.input,
                    outputPerMillionUSD: model?.output,
                    fundingKind: pays == .key ? .accountCredit : .walletPayment,
                    availableCapacityNote: capacity.0,
                    isCapacityWarning: capacity.1)
            } else {
                let model = wallet.look?.models.first(where: { $0.id == wallet.model })
                let capacity: (String?, Bool) = {
                    if let deposit = wallet.look?.deposit, deposit.gone != true {
                        return ("\(deposit.left.text) Tempo deposit left", deposit.left.units == 0)
                    }
                    if let balance = wallet.look?.balance {
                        return ("\(balance.text) Tempo USDC.e wallet balance", wallet.lacksFunds)
                    }
                    return (nil, false)
                }()
                return CloudCostEstimate.estimate(
                    wireMessages: wireMessages,
                    inputPerMillionUSD: model.map { Decimal($0.pricing.input) },
                    outputPerMillionUSD: model.map { Decimal($0.pricing.output) },
                    fundingKind: .walletPayment,
                    availableCapacityNote: capacity.0,
                    isCapacityWarning: capacity.1)
            }

        case .v:
            let modelID = payer.model ?? settings.vModel
            let price = modelID.flatMap { payer.prices?[$0]?.perMillion }
            let cap = modelID.flatMap { id in payer.models?.first(where: { $0.id == id })?.cap }
            let now = Date.now
            let capacity: (String?, Bool) = {
                if payer.closed {
                    return ("zkAPI ETH deposit closed — fund a new deposit in Funds", true)
                }
                if let band = payer.band(at: now) {
                    if band == .due {
                        return ("zkAPI ETH deposit expired — withdraw now in Funds", true)
                    }
                    if let gwei = payer.withdrawal?.privateBalance ?? payer.funding?.amount, gwei > 0 {
                        let ethText = UnifiedBalanceSummary.formatETH(gwei: gwei)
                        let exp = payer.expiryCountdownText(now: now).map { " · \($0)" } ?? ""
                        return ("\(ethText) zkAPI deposit active\(exp)", band == .near)
                    }
                    if band == .near, let exp = payer.expiryCountdownText(now: now) {
                        return ("zkAPI ETH deposit expiring (\(exp))", true)
                    }
                } else if let gwei = payer.withdrawal?.privateBalance ?? payer.funding?.amount, gwei > 0 {
                    return ("\(UnifiedBalanceSummary.formatETH(gwei: gwei)) zkAPI deposit active", false)
                }
                return (nil, false)
            }()
            return CloudCostEstimate.estimate(
                wireMessages: wireMessages,
                inputPerMillionUSD: price?.input,
                outputPerMillionUSD: price?.output,
                protocolMaxHoldMicroUSD: cap,
                fundingKind: .walletPayment,
                availableCapacityNote: capacity.0,
                isCapacityWarning: capacity.1)
        }
    }

    /// Opens the explicit "Try a cloud model…" continuation sheet from a local answer.
    /// Preserves per-thread mode locking and never silently copies local files, memory, or history.
    func beginCloudContinuation(from conversationID: UUID, turn: Turn) {
        guard settings.securityProfile.allowsAnyCloud,
            let source = conversations.first(where: { $0.id == conversationID }),
            kind(of: source) == .llama
        else { return }
        pendingCloudContinuation = PendingCloudContinuation(
            sourceConversationID: source.id,
            sourceConversationTitle: source.title,
            sourceTurn: turn,
            hadAttachments: !(turn.attachments ?? []).isEmpty,
            hadEarlierTurns: source.turns.count > 1)
    }

    /// Creates a brand-new linked cloud conversation (defaulting to NEAR E2EE v4 when allowed)
    /// containing ONLY the explicitly chosen prompt text, selects it, and immediately opens
    /// **Review cloud request** so nothing leaves this Mac before review.
    func confirmCloudContinuation(
        _ pending: PendingCloudContinuation,
        targetMode: Kind,
        payProvider: PayProvider? = nil,
        question: String,
        includeLocalAnswer: Bool
    ) {
        pendingCloudContinuation = nil
        guard isOpen, targetMode != .llama, isModeAllowed(targetMode),
            let source = conversations.first(where: { $0.id == pending.sourceConversationID })
        else { return }
        let excerpt: String? = includeLocalAnswer ? pending.sourceTurn.answer : nil
        let built = CloudRequestInspector.buildLinkedContinuation(
            question: question,
            localAnswerExcerpt: excerpt,
            sourceConversation: source,
            sourceTurn: pending.sourceTurn)
        guard !Self.isBlank(built.draft) else { return }

        // Never carry over local composer attachments, memory, or local history.
        resetLocalAttachments()
        agentOn = false
        if targetMode == .token, let payProvider {
            settings.payProvider = payProvider
        }
        kind = targetMode
        conversations.insert(built.conversation, at: 0)
        selection = built.conversation.id
        draft = built.draft
        openDraftCloudReview()
    }

    /// Opens **Review cloud request** for an existing unsent cloud turn.
    func openCloudReview(for turn: UUID, in id: UUID, allowDegradedNeural: Bool = false) {
        guard let conversation = conversations.first(where: { $0.id == id }),
            conversation.turns.contains(where: { $0.id == turn }),
            kind(of: conversation) != .llama
        else { return }
        cloudReviewStaleNotice = nil
        switch prepareCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, commitMap: false) {
        case .success(let prepared):
            sendStops[turn] = nil
            reviewingCloudRequest = CloudReviewSession(
                prepared: prepared.prepared,
                wire: prepared.wire,
                map: prepared.map,
                fromComposerDraft: false,
                draftSnapshot: nil,
                picksSnapshot: nil,
                allowDegradedNeural: allowDegradedNeural)
        case .failure(let reason):
            sendStops[turn] = SendStop(reason: reason)
        }
    }

    /// Opens **Review cloud request** directly from the cloud composer before creating a turn.
    func openDraftCloudReview(allowDegradedNeural: Bool = false) {
        guard let selected, kind(of: selected) != .llama, !isAgent(selected) else { return }
        let written = draft
        let trimmed = written.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let picked = picks
        let original = picked.message(trimmed)
        let previewTurn = Turn(original: original, reworded: nil)
        var previewConversation = selected
        mark(&previewConversation, as: kind(of: selected))
        previewConversation.turns.append(previewTurn)
        cloudReviewStaleNotice = nil
        cloudComposerNotice = nil
        switch prepareCloudSend(previewTurn.id, in: previewConversation, allowDegradedNeural: allowDegradedNeural, commitMap: false) {
        case .success(let prepared):
            reviewingCloudRequest = CloudReviewSession(
                prepared: prepared.prepared,
                wire: prepared.wire,
                map: prepared.map,
                fromComposerDraft: true,
                draftSnapshot: written,
                picksSnapshot: picked,
                allowDegradedNeural: allowDegradedNeural)
        case .failure(let reason):
            cloudComposerNotice = reason.detail
        }
    }

    /// Re-prepares the currently open **Review cloud request** sheet against latest text/model/context.
    func refreshCloudReview() {
        guard let current = reviewingCloudRequest else { return }
        if current.fromComposerDraft {
            openDraftCloudReview(allowDegradedNeural: current.allowDegradedNeural)
        } else {
            openCloudReview(
                for: current.prepared.turnID,
                in: current.prepared.conversationID,
                allowDegradedNeural: current.allowDegradedNeural)
        }
    }

    /// Dispatches the reviewed cloud request ONLY if its fingerprint still matches current
    /// message text, destination/model, transport, and included context; otherwise refreshes
    /// the review sheet so the user never sends an outdated request unknowingly.
    func sendReviewedCloudRequest() {
        guard let session = reviewingCloudRequest else { return }
        if session.fromComposerDraft {
            guard var conversation = conversations.first(where: { $0.id == session.prepared.conversationID }),
                selection == conversation.id
            else {
                reviewingCloudRequest = nil
                return
            }
            let currentDraft = draft
            let currentPicks = picks
            let trimmed = currentDraft.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else {
                reviewingCloudRequest = nil
                return
            }
            let original = currentPicks.message(trimmed)
            let checkTurn = Turn(id: session.prepared.turnID, original: original, reworded: nil)
            var checkConversation = conversation
            mark(&checkConversation, as: kind(of: conversation))
            checkConversation.turns.append(checkTurn)
            switch prepareCloudSend(checkTurn.id, in: checkConversation, allowDegradedNeural: session.allowDegradedNeural, commitMap: false) {
            case .failure(let reason):
                reviewingCloudRequest = nil
                cloudComposerNotice = reason.detail
                return
            case .success(let fresh):
                if fresh.prepared.fingerprint != session.prepared.fingerprint {
                    reviewingCloudRequest = CloudReviewSession(
                        prepared: fresh.prepared,
                        wire: fresh.wire,
                        map: fresh.map,
                        fromComposerDraft: true,
                        draftSnapshot: currentDraft,
                        picksSnapshot: currentPicks,
                        allowDegradedNeural: session.allowDegradedNeural)
                    cloudReviewStaleNotice = "The text, route, or context changed after preview. Review the updated request before sending."
                    return
                }
            }
            // Fingerprint matches: create the turn and dispatch the exact reviewed payload.
            reviewingCloudRequest = nil
            cloudReviewStaleNotice = nil
            cloudComposerNotice = nil
            draft = ""
            keepDraft(in: conversation.id)
            picks = DetailPicks()
            let mode = kind(of: conversation)
            mark(&conversation, as: mode)
            conversation.turns.append(checkTurn)
            opened = checkTurn.id
            update(conversation)
            send(
                checkTurn.id,
                in: conversation.id,
                allowDegradedNeural: session.allowDegradedNeural,
                precomputed: (session.wire, session.map, session.prepared))
            return
        }

        // Existing unsent turn review: verify fingerprint before dispatch.
        guard let conversation = conversations.first(where: { $0.id == session.prepared.conversationID }),
            conversation.turns.contains(where: { $0.id == session.prepared.turnID })
        else {
            reviewingCloudRequest = nil
            return
        }
        switch prepareCloudSend(session.prepared.turnID, in: conversation, allowDegradedNeural: session.allowDegradedNeural, commitMap: false) {
        case .failure(let reason):
            reviewingCloudRequest = nil
            sendStops[session.prepared.turnID] = SendStop(reason: reason)
            return
        case .success(let fresh):
            if fresh.prepared.fingerprint != session.prepared.fingerprint {
                reviewingCloudRequest = CloudReviewSession(
                    prepared: fresh.prepared,
                    wire: fresh.wire,
                    map: fresh.map,
                    fromComposerDraft: false,
                    draftSnapshot: nil,
                    picksSnapshot: nil,
                    allowDegradedNeural: session.allowDegradedNeural)
                cloudReviewStaleNotice = "The text, route, or context changed after preview. Review the updated request before sending."
                return
            }
        }
        reviewingCloudRequest = nil
        cloudReviewStaleNotice = nil
        send(
            session.prepared.turnID,
            in: session.prepared.conversationID,
            allowDegradedNeural: session.allowDegradedNeural,
            precomputed: (session.wire, session.map, session.prepared))
    }

    func protectCloudSend(
        _ turn: UUID,
        in conversation: Conversation,
        allowDegradedNeural: Bool = false,
        precomputed: (wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest)? = nil
    ) -> (wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest)? {
        if let precomputed {
            if !precomputed.map.isEmpty {
                privacyMaps[conversation.id] = precomputed.map
            }
            if precomputed.prepared.replacementCount > 0 {
                shieldedCounts[turn] = precomputed.prepared.replacementCount
            }
            degradedPrivacyTurns[turn] = precomputed.prepared.degradedNotice
            return precomputed
        }
        switch prepareCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, commitMap: true) {
        case .success(let result):
            return result
        case .failure(let reason):
            sendStops[turn] = SendStop(reason: reason)
            return nil
        }
    }

    func recordSentReceipt(for turn: UUID, prepared: PreparedCloudRequest) {
        sentCloudReceipts[turn] = SentCloudReceipt(from: prepared, sentAt: .now)
    }

    func restoreAnswer(_ raw: String, turn: UUID, using map: RedactionMap) -> String {
        let (restored, count) = map.restoreCounting(raw)
        if count > 0 {
            sentCloudReceipts[turn]?.restoredPlaceholderCount = count
        }
        return restored
    }
}
