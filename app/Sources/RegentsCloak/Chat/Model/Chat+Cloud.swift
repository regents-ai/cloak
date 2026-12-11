import CloakChat
import CloakDoor
import CloakSupervisor
import Foundation

/// Cloud review, protection and receipts before a send.
extension Chat {
    func prepareCloudSend(
        _ turn: UUID,
        in conversation: Conversation,
        allowDegradedNeural: Bool = false,
        commitMap: Bool
    ) -> Result<(wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest), SendStop.Reason> {
        let mode = kind(of: conversation)
        var policy = settings.doorPrivacyPolicy
        if allowDegradedNeural { policy.neuralPIIFailurePolicy = .allowDegradedRegexOnly }

        var workingMap = privacyMaps[conversation.id] ?? RedactionMap()
        let wire: Conversation
        let maskedCount: Int
        let degradedNeuralReason: String?

        if policy.isActive {
            let activeNeural: NeuralSpanDetector? = policy.neuralPII ? NeuralPIIManager.shared.detector : nil
            switch ChatPrivacyProtector.prepareOutbound(conversation, targetTurn: turn, map: &workingMap, policy: policy, neuralDetector: activeNeural) {
            case .blockedSecrets(let kinds): return .failure(.secretBlocked(CloudRequestInspector.secretBlockedMessage(kinds: kinds)))
            case .blockedNeuralPII(let detail): return .failure(.neuralPIIBlocked(detail))
            case .ready(let preparedWire, let count, let degraded):
                wire = preparedWire; maskedCount = count; degradedNeuralReason = degraded
            }
        } else {
            wire = conversation; maskedCount = 0; degradedNeuralReason = nil
        }

        let targetTurn = conversation.turns.first { $0.id == turn }
        let wireMessages = CloudRequestInspector.wireMessages(from: wire, targetTurn: turn)
        let outgoingText = wireMessages.last?.content ?? targetTurn?.sent ?? ""
        let replacements = CloudRequestReplacement.extract(from: workingMap.aliases, in: wireMessages)
        let priorTurnCount = max(0, (wireMessages.count - 1) / 2)
        let providerName = activeProviderName(for: mode, conversation: conversation) ?? mode.name
        let modelName = activeModelName(for: mode, conversation: conversation)

        let activePay = activePayProvider(for: conversation)
        let transport: String = switch mode {
        case .near:
            (settings.nearTor ? "Tor" : "Direct HTTPS") + " · hardware-attested NEAR enclave · \(Near.encryptionLabel)"
        case .token:
            if activePay == .venice {
                settings.tokenTor ? "Tor · Venice AI" : "Direct HTTPS · Venice AI"
            } else if activePay == .surplus {
                (settings.tokenTor ? "Tor · Surplus Intelligence" : "Direct HTTPS · Surplus Intelligence")
                    + (settings.surplusRequireZDR ? " · ZDR required"
                        : (settings.surplusPrivacyLevel == .default ? " · Trusted sellers" : " · \(settings.surplusPrivacyLevel.shortName)"))
            } else if activePay == .phala {
                (settings.tokenTor ? "Tor" : "Direct HTTPS") + " · hardware-checked Phala gateway"
            } else if activePay.isCompat {
                (tokenUsesTor(for: conversation) ? "Tor · " : "Direct HTTPS · ") + activePay.title
            } else {
                (settings.tokenTor ? "Tor · Boundless" : "Direct HTTPS · Boundless")
                    + (settings.boundlessAttribution ? " · User-Agent: Cloak" : "")
            }
        case .v: "Tor · fresh circuit · unlinkable zkAPI"
        case .llama: "On this Mac"
        }

        let spending: CloudSpendingSummary = switch mode {
        case .near:
            CloudSpendingSummary(method: "NEAR API key", detail: "Billed to your configured NEAR AI account.")
        case .token:
            if activePay == .venice {
                switch conversation.venice?.pays ?? settings.venicePays {
                case .key: CloudSpendingSummary(method: "Venice account — DIEM / credits", detail: "Uses available DIEM daily credits or account credits on your Venice API key.")
                case .wallet: CloudSpendingSummary(method: "Base USDC wallet (Venice x402)", detail: "Paid per request from your local Base USDC prepaid credit.")
                }
            } else if activePay == .surplus {
                switch settings.surplusPays {
                case .key: CloudSpendingSummary(method: "Surplus API key", detail: "Billed to your configured Surplus buyer account (marketplace-checked routing, not client-attested).")
                case .wallet: CloudSpendingSummary(method: "Base USDC x402 wallet (Surplus)", detail: "Paid per request via gasless EIP-3009 Base USDC (capped at \(Money.dollars(microUSD: surplusMode.effectiveTurnCapMicroUSD()))/turn).")
                }
            } else if activePay == .phala {
                CloudSpendingSummary(method: "Phala API key", detail: "Billed to your Phala account.")
            } else if activePay.isCompat {
                CloudSpendingSummary(method: activePay.title, detail: activePay.pickerSubtitle)
            } else {
                CloudSpendingSummary(method: "Tempo USDC.e wallet (Boundless)", detail: "Paid per request from your local Tempo deposit.")
            }
        case .v:
            CloudSpendingSummary(method: "Ethereum ETH deposit (zkAPI)", detail: "Fresh one-time ZK ticket per turn from your zkAPI deposit.")
        case .llama:
            CloudSpendingSummary(method: "Free", detail: "Runs on this Mac.")
        }

        let localExclusionNote = (conversation.continuedFromTitle.flatMap { $0.isEmpty ? nil : $0 }).map {
            "Linked continuation from local chat “\($0)”. Local files, AI Profile, USER.md, MEMORY.md, approved folders, and earlier local turns were not copied."
        } ?? "Local files, AI Profile, USER.md, MEMORY.md, and approved folders are not included."

        let prepared = PreparedCloudRequest(
            conversationID: conversation.id,
            turnID: turn,
            providerName: providerName,
            modelName: modelName,
            destination: "\(providerName) · \(modelName)",
            transport: transport,
            outgoingText: outgoingText,
            wireMessages: wireMessages,
            replacements: replacements,
            replacementCount: max(maskedCount, replacements.count),
            includedContext: CloudIncludedContext(
                priorTurnCount: priorTurnCount,
                projectName: settings.activeProjectProfile?.name,
                privateTermsCount: policy.privateTerms.count,
                localContextExcludedNote: localExclusionNote),
            spending: spending,
            costEstimate: buildCostEstimate(for: mode, conversation: conversation, wireMessages: wireMessages),
            rewrittenLocally: targetTurn?.reworded != nil,
            restoresInReply: policy.maskEntities && !workingMap.isEmpty,
            degradedNotice: degradedNeuralReason)

        if commitMap {
            if !workingMap.isEmpty { privacyMaps[conversation.id] = workingMap }
            if prepared.replacementCount > 0 { shieldedCounts[turn] = prepared.replacementCount }
            degradedPrivacyTurns[turn] = degradedNeuralReason
        }
        return .success((wire, workingMap, prepared))
    }

    private func buildCostEstimate(for mode: Kind, conversation: Conversation, wireMessages: [CloudWireMessage]) -> CloudCostEstimate? {
        switch mode {
        case .llama: return nil
        case .near:
            let modelID = resolvedNearModelID(for: conversation)
            let model = nearMode.models.first { $0.id == modelID } ?? NearModel.defaultCatalog.first { $0.id == modelID }
            let capacity: (String?, Bool) = switch nearMode.keyVerification {
            case .rejected: ("Saved NEAR API key was rejected — replace in Settings", true)
            case .verified: ("NEAR AI API key verified", false)
            case .unchecked: (nearMode.hasKey == false ? "No NEAR API key saved" : nil, nearMode.hasKey == false)
            }
            return CloudCostEstimate.estimate(
                wireMessages: wireMessages,
                inputPerMillionUSD: model?.inputPricePerMillion.map { Decimal($0) },
                outputPerMillionUSD: model?.outputPricePerMillion.map { Decimal($0) },
                fundingKind: .accountCredit, availableCapacityNote: capacity.0, isCapacityWarning: capacity.1)
        case .token:
            if usesVenice(for: conversation) {
                let pays = conversation.venice?.pays ?? settings.venicePays
                let modelID = conversation.venice?.model ?? veniceMode.effectiveChoice?.id
                let model = modelID.flatMap { id in veniceMode.models?.first { $0.id == id } }
                let now = Date.now
                let capacity: (String?, Bool)
                switch pays {
                case .key:
                    switch veniceMode.accountReadiness(at: now) {
                    case .ready(let account):
                        var parts: [String] = []
                        if let diem = account.diem { parts.append("\(VeniceAccountCreditSection.formatDIEM(diem)) DIEM available") }
                        else if let usd = account.usd { parts.append("\(usd.formatted(.currency(code: "USD"))) credits available") }
                        if let refresh = account.nextRefreshText(now: now) { parts.append("Refreshes \(refresh.lowercased())") }
                        capacity = (parts.isEmpty ? "Venice API key ready" : parts.joined(separator: " · "), false)
                    case .zeroCredit(let account):
                        let suffix = account.nextRefreshText(now: now).map { " · Refreshes \($0.lowercased())" } ?? ""
                        capacity = ("0 credits remaining on Venice key\(suffix)", true)
                    case .expired: capacity = ("Venice API key expired — replace at venice.ai/settings/api", true)
                    case .accessDenied: capacity = ("Venice API key access denied", true)
                    case .noKey: capacity = ("No Venice API key saved", true)
                    case .checkFailed: capacity = ("Couldn't verify Venice credit balance", true)
                    case .uncheckedSaved, .keychainUnreadable: capacity = (nil, false)
                    }
                case .wallet:
                    if let usd = veniceMode.credit?.usd { capacity = ("\(usd.formatted(.currency(code: "USD"))) Venice x402 credit left", usd <= 0) }
                    else if let onChain = veniceMode.funds { capacity = ("\(onChain.text) USDC in Base wallet (top up x402 credit if needed)", false) }
                    else { capacity = (nil, false) }
                }
                return CloudCostEstimate.estimate(
                    wireMessages: wireMessages, inputPerMillionUSD: model?.input, outputPerMillionUSD: model?.output,
                    fundingKind: pays == .key ? .accountCredit : .walletPayment,
                    availableCapacityNote: capacity.0, isCapacityWarning: capacity.1)
            } else if usesSurplus(for: conversation) {
                let pays = settings.surplusPays
                let modelID = surplusMode.effectiveChoice?.id
                let model = modelID.flatMap { id in surplusMode.models?.first { $0.id == id } }
                let capacity: (String?, Bool) = switch pays {
                case .key:
                    if let usd = surplusMode.keyAccount?.usd { ("\(usd.formatted(.currency(code: "USD"))) Surplus account balance", usd <= 0) }
                    else if surplusMode.hasKey == false { ("No Surplus API key saved", true) }
                    else { (nil, false) }
                case .wallet:
                    if let f = surplusMode.funds { ("\(f.text) Base USDC (cap \(Money.dollars(microUSD: surplusMode.effectiveTurnCapMicroUSD()))/turn)", f.units == 0) }
                    else if surplusMode.presence == .absent { ("No Surplus Base USDC wallet created", true) }
                    else { (nil, false) }
                }
                return CloudCostEstimate.estimate(
                    wireMessages: wireMessages,
                    inputPerMillionUSD: model?.inputPerMillion, outputPerMillionUSD: model?.outputPerMillion,
                    fundingKind: pays == .key ? .accountCredit : .walletPayment,
                    availableCapacityNote: capacity.0, isCapacityWarning: capacity.1)
            } else if activePayProvider(for: conversation) == .phala {
                let model = phalaMode.selectedModel, keyed = phalaMode.hasKey == true
                return CloudCostEstimate.estimate(
                    wireMessages: wireMessages, inputPerMillionUSD: model.inputPerMillion, outputPerMillionUSD: model.outputPerMillion,
                    fundingKind: .accountCredit, availableCapacityNote: keyed ? "Phala API key saved" : "No Phala API key saved", isCapacityWarning: !keyed)
            } else if activePayProvider(for: conversation).isCompat {
                let p = activePayProvider(for: conversation), mid = settings.compatModel(for: p)
                let meta = compatModels[p]?.first { $0.id == mid }
                return CloudCostEstimate.estimate(
                    wireMessages: wireMessages, inputPerMillionUSD: meta?.inputPerMillion, outputPerMillionUSD: meta?.outputPerMillion,
                    fundingKind: p == .openGradientVerified ? .walletPayment : .accountCredit,
                    availableCapacityNote: compatIsReady(p) ? "\(p.shortTitle) ready" : "Configure \(p.shortTitle) in Cloud AI",
                    isCapacityWarning: !compatIsReady(p))
            } else {
                let model = wallet.look?.models.first { $0.id == wallet.model }
                let capacity: (String?, Bool) = if let deposit = wallet.look?.deposit, deposit.gone != true {
                    ("\(deposit.left.text) Tempo deposit left", deposit.left.units == 0)
                } else if let balance = wallet.look?.balance {
                    ("\(balance.text) Tempo USDC.e wallet balance", wallet.lacksFunds)
                } else { (nil, false) }
                return CloudCostEstimate.estimate(
                    wireMessages: wireMessages,
                    inputPerMillionUSD: model.map { Decimal($0.pricing.input) },
                    outputPerMillionUSD: model.map { Decimal($0.pricing.output) },
                    fundingKind: .walletPayment, availableCapacityNote: capacity.0, isCapacityWarning: capacity.1)
            }
        case .v:
            let modelID = payer.model ?? settings.vModel
            let price = modelID.flatMap { payer.prices?[$0]?.perMillion }
            let cap = modelID.flatMap { id in payer.models?.first { $0.id == id }?.cap }
            let now = Date.now
            let gwei = payer.withdrawal?.privateBalance ?? payer.funding?.amount
            let capacity: (String?, Bool)
            if payer.closed {
                capacity = ("zkAPI ETH deposit closed — fund a new deposit in Funds", true)
            } else if let band = payer.band(at: now) {
                if band == .due { capacity = ("zkAPI ETH deposit expired — withdraw now in Funds", true) }
                else if let gwei, gwei > 0 {
                    let exp = payer.expiryCountdownText(now: now).map { " · \($0)" } ?? ""
                    capacity = ("\(UnifiedBalanceSummary.formatETH(gwei: gwei)) zkAPI deposit active\(exp)", band == .near)
                } else if band == .near, let exp = payer.expiryCountdownText(now: now) {
                    capacity = ("zkAPI ETH deposit expiring (\(exp))", true)
                } else { capacity = (nil, false) }
            } else if let gwei, gwei > 0 {
                capacity = ("\(UnifiedBalanceSummary.formatETH(gwei: gwei)) zkAPI deposit active", false)
            } else { capacity = (nil, false) }
            return CloudCostEstimate.estimate(
                wireMessages: wireMessages, inputPerMillionUSD: price?.input, outputPerMillionUSD: price?.output,
                protocolMaxHoldMicroUSD: cap, fundingKind: .walletPayment,
                availableCapacityNote: capacity.0, isCapacityWarning: capacity.1)
        }
    }

    func beginCloudContinuation(from conversationID: UUID, turn: Turn) {
        guard settings.securityProfile.allowsAnyCloud,
              let source = conversations.first(where: { $0.id == conversationID }),
              kind(of: source) == .llama else { return }
        pendingCloudContinuation = PendingCloudContinuation(
            sourceConversationID: source.id, sourceConversationTitle: source.title,
            sourceTurn: turn, hadAttachments: !(turn.attachments ?? []).isEmpty, hadEarlierTurns: source.turns.count > 1)
    }

    func confirmCloudContinuation(
        _ pending: PendingCloudContinuation, targetMode: Kind, payProvider: PayProvider? = nil,
        question: String, includeLocalAnswer: Bool
    ) {
        pendingCloudContinuation = nil
        guard isOpen, targetMode != .llama, isModeAllowed(targetMode),
              let source = conversations.first(where: { $0.id == pending.sourceConversationID }) else { return }
        let built = CloudRequestInspector.buildLinkedContinuation(
            question: question, localAnswerExcerpt: includeLocalAnswer ? pending.sourceTurn.answer : nil,
            sourceConversation: source, sourceTurn: pending.sourceTurn)
        guard !Self.isBlank(built.draft) else { return }
        resetLocalAttachments()
        agentOn = false
        if targetMode == .token, let payProvider { settings.payProvider = payProvider }
        kind = targetMode
        conversations.insert(built.conversation, at: 0)
        selection = built.conversation.id
        draft = built.draft
        // Defer presenting the cloud review sheet until CloudContinuationSheet finishes dismissing
        // so AppKit never drops a same-tick sibling sheet swap.
        pendingDraftReviewAfterContinuation = true
    }

    func requiresLocalRewrite(for mode: Kind) -> Bool { settings.securityProfile.enforcesPromptRewriting && mode != .llama && mode != .near }

    func openCloudReview(for turn: UUID, in id: UUID, allowDegradedNeural: Bool = false) {
        guard let conversation = conversations.first(where: { $0.id == id }),
              let target = conversation.turns.first(where: { $0.id == turn }),
              kind(of: conversation) != .llama else { return }
        if requiresLocalRewrite(for: kind(of: conversation)), target.reworded.map(Self.isBlank) ?? true {
            if canReword { reword(target, in: id, openReview: true) }
            else { cloudComposerNotice = "Start Tor to rewrite your prompt before sending under \(settings.securityProfile.title)." }
            return
        }
        cloudReviewStaleNotice = nil
        switch prepareCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, commitMap: false) {
        case .success(let prepared):
            sendStops[turn] = nil
            reviewingCloudRequest = CloudReviewSession(
                prepared: prepared.prepared, wire: prepared.wire, map: prepared.map,
                fromComposerDraft: false, draftSnapshot: nil, picksSnapshot: nil, allowDegradedNeural: allowDegradedNeural)
        case .failure(let reason):
            sendStops[turn] = SendStop(reason: reason)
        }
    }

    func openDraftCloudReview(allowDegradedNeural: Bool = false) {
        guard let selected, kind(of: selected) != .llama, !isAgent(selected) else { return }
        let written = draft, trimmed = written.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let picked = picks, mode = kind(of: selected)
        if requiresLocalRewrite(for: mode) {
            guard canReword else { cloudComposerNotice = "Start Tor with the local rewriter installed to rewrite before sending under \(settings.securityProfile.title)."; return }
            let id = selected.id, original = picked.message(trimmed)
            draft = ""; keepDraft(in: id); picks = DetailPicks(); cloudComposerNotice = nil
            let restoreDraft: @MainActor () -> Void = { [weak self] in
                guard let self, self.selection == id, self.conversations.contains(where: { $0.id == id }) else { return }
                if Self.isBlank(self.draft) { self.picks = picked; self.draft = written } else { self.draft += "\n\n" + picked.message(written) }
            }
            startThen(in: id, onAbort: restoreDraft) { [weak self] in self?.start(id, original, .new(draft: written, picks: picked, mode: mode, sends: false, openReview: true)) }
            return
        }
        let previewTurn = Turn(original: picked.message(trimmed), reworded: nil)
        var previewConversation = selected
        mark(&previewConversation, as: mode)
        previewConversation.turns.append(previewTurn)
        cloudReviewStaleNotice = nil
        cloudComposerNotice = nil
        switch prepareCloudSend(previewTurn.id, in: previewConversation, allowDegradedNeural: allowDegradedNeural, commitMap: false) {
        case .success(let prepared):
            reviewingCloudRequest = CloudReviewSession(
                prepared: prepared.prepared, wire: prepared.wire, map: prepared.map,
                fromComposerDraft: true, draftSnapshot: written, picksSnapshot: picked, allowDegradedNeural: allowDegradedNeural)
        case .failure(let reason):
            cloudComposerNotice = reason.detail
        }
    }

    func refreshCloudReview() {
        guard let current = reviewingCloudRequest else { return }
        if current.fromComposerDraft {
            openDraftCloudReview(allowDegradedNeural: current.allowDegradedNeural)
        } else {
            openCloudReview(for: current.prepared.turnID, in: current.prepared.conversationID, allowDegradedNeural: current.allowDegradedNeural)
        }
    }

    func sendReviewedCloudRequest() {
        guard let session = reviewingCloudRequest else { return }
        let staleMessage = "The text, route, or context changed after preview. Review the updated request before sending."
        if session.fromComposerDraft {
            guard var conversation = conversations.first(where: { $0.id == session.prepared.conversationID }),
                  selection == conversation.id else { reviewingCloudRequest = nil; return }
            if requiresLocalRewrite(for: kind(of: conversation)) { reviewingCloudRequest = nil; cloudReviewStaleNotice = nil; openDraftCloudReview(allowDegradedNeural: session.allowDegradedNeural); return }
            let currentDraft = draft, currentPicks = picks
            let trimmed = currentDraft.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { reviewingCloudRequest = nil; return }
            let checkTurn = Turn(id: session.prepared.turnID, original: currentPicks.message(trimmed), reworded: nil)
            var checkConversation = conversation
            mark(&checkConversation, as: kind(of: conversation))
            checkConversation.turns.append(checkTurn)
            switch prepareCloudSend(checkTurn.id, in: checkConversation, allowDegradedNeural: session.allowDegradedNeural, commitMap: false) {
            case .failure(let reason):
                reviewingCloudRequest = nil; cloudComposerNotice = reason.detail; return
            case .success(let fresh):
                if fresh.prepared.fingerprint != session.prepared.fingerprint {
                    reviewingCloudRequest = CloudReviewSession(
                        prepared: fresh.prepared, wire: fresh.wire, map: fresh.map, fromComposerDraft: true,
                        draftSnapshot: currentDraft, picksSnapshot: currentPicks, allowDegradedNeural: session.allowDegradedNeural)
                    cloudReviewStaleNotice = staleMessage
                    return
                }
            }
            reviewingCloudRequest = nil; cloudReviewStaleNotice = nil; cloudComposerNotice = nil
            draft = ""; keepDraft(in: conversation.id); picks = DetailPicks()
            mark(&conversation, as: kind(of: conversation))
            conversation.turns.append(checkTurn)
            opened = checkTurn.id
            update(conversation)
            send(checkTurn.id, in: conversation.id, allowDegradedNeural: session.allowDegradedNeural,
                 precomputed: (session.wire, session.map, session.prepared))
            return
        }

        guard let conversation = conversations.first(where: { $0.id == session.prepared.conversationID }),
              let targetTurn = conversation.turns.first(where: { $0.id == session.prepared.turnID }) else { reviewingCloudRequest = nil; return }
        if requiresLocalRewrite(for: kind(of: conversation)), targetTurn.reworded.map(Self.isBlank) ?? true {
            reviewingCloudRequest = nil; cloudReviewStaleNotice = nil; if canReword { reword(targetTurn, in: conversation.id, openReview: true) }; return
        }
        switch prepareCloudSend(session.prepared.turnID, in: conversation, allowDegradedNeural: session.allowDegradedNeural, commitMap: false) {
        case .failure(let reason):
            reviewingCloudRequest = nil; sendStops[session.prepared.turnID] = SendStop(reason: reason); return
        case .success(let fresh):
            if fresh.prepared.fingerprint != session.prepared.fingerprint {
                reviewingCloudRequest = CloudReviewSession(
                    prepared: fresh.prepared, wire: fresh.wire, map: fresh.map, fromComposerDraft: false,
                    draftSnapshot: nil, picksSnapshot: nil, allowDegradedNeural: session.allowDegradedNeural)
                cloudReviewStaleNotice = staleMessage
                return
            }
        }
        reviewingCloudRequest = nil; cloudReviewStaleNotice = nil
        send(session.prepared.turnID, in: session.prepared.conversationID, allowDegradedNeural: session.allowDegradedNeural,
             precomputed: (session.wire, session.map, session.prepared))
    }

    func protectCloudSend(
        _ turn: UUID, in conversation: Conversation, allowDegradedNeural: Bool = false,
        precomputed: (wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest)? = nil
    ) -> (wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest)? {
        if var precomputed {
            if precomputed.wire.venice == nil { precomputed.wire.venice = conversation.venice }
            if precomputed.wire.surplus == nil { precomputed.wire.surplus = conversation.surplus }
            if precomputed.wire.tokenProvider == nil { precomputed.wire.tokenProvider = conversation.tokenProvider }
            if precomputed.wire.nearModel == nil { precomputed.wire.nearModel = conversation.nearModel }
            if !precomputed.map.isEmpty { privacyMaps[conversation.id] = precomputed.map }
            if precomputed.prepared.replacementCount > 0 { shieldedCounts[turn] = precomputed.prepared.replacementCount }
            degradedPrivacyTurns[turn] = precomputed.prepared.degradedNotice
            return precomputed
        }
        switch prepareCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, commitMap: true) {
        case .success(let result): return result
        case .failure(let reason): sendStops[turn] = SendStop(reason: reason); return nil
        }
    }

    func recordSentReceipt(for turn: UUID, prepared: PreparedCloudRequest) {
        sentCloudReceipts[turn] = SentCloudReceipt(from: prepared, sentAt: .now)
    }

    func restoreAnswer(_ raw: String, turn: UUID, using map: RedactionMap) -> String {
        let (restored, count) = map.restoreCounting(raw)
        if count > 0 { sentCloudReceipts[turn]?.restoredPlaceholderCount = count }
        return restored
    }
}
