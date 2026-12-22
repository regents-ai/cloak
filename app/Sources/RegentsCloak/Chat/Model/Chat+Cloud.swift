import CloakChat
import CloakDoor
import CloakFFI
import CloakSupervisor
import Foundation

/// Cloud review, protection and receipts before a send.
extension Chat {
    func cloudModelID(for mode: Kind, conversation: Conversation) -> String? {
        switch mode {
        case .llama: nil
        case .v: payer.model ?? settings.vModel
        case .near: resolvedNearModelID(for: conversation)
        case .token:
            resolvedTokenModel(for: activePayProvider(for: conversation), conversation: conversation, preferSettingsFallback: false)
                .id
        }
    }

    // Bind the actual payment settings, not the periodically refreshed balance and estimate.
    private func approvalFields(for mode: Kind, conversation: Conversation) -> [String] {
        let policy = AppSettings.spendPolicy(in: .standard)
        var fields = [mode.rawValue, cloudModelID(for: mode, conversation: conversation) ?? "",
                      settings.effectiveSecurityProfile.rawValue, String(settings.walletTermsAccepted)]
        if policy.enabled {
            fields += [String(policy.perCallLimitMicroUSD), String(policy.dailyLimitMicroUSD),
                       policy.monthlyLimitMicroUSD.map(String.init) ?? ""]
            for list in [policy.allowedNetworks.map(\.rawValue), Array(policy.allowedProviders), Array(policy.allowedRecipients)] {
                fields.append(String(list.count))
                fields += list.sorted()
            }
        }
        guard mode == .token else { return fields }
        let provider = activePayProvider(for: conversation)
        fields.append(provider.rawValue)
        switch provider {
        case .boundless:
            let rail = boundlessRail(for: conversation)
            fields.append(rail.rawValue)
            if rail == .tempo { fields.append(wallet.presence.address ?? "") }
            else {
                fields += [rail.host, basePayments?.payer ?? "", String(basePayments?.cap ?? 0), "stream", "1024"]
            }
        case .venice:
            if (conversation.venice?.pays ?? settings.venicePays) == .wallet { fields.append(veniceMode.presence.address ?? "") }
        case .surplus:
            let config = conversation.surplus ?? surplusMode.newChat
            fields += [config.privacyLevel.rawValue, config.routeObjective.rawValue, String(config.trustedOnly), String(config.requireZDR)]
            if config.pays == .wallet {
                fields += [
                    surplusMode.presence.address ?? "", String(surplusMode.effectiveTurnCapMicroUSD()),
                    String(surplusMode.exactUsageActive),
                ]
            }
            fields += config.providerPin ?? []
        case .pearl: fields += [settings.pearlResidency, settings.pearlCustomBaseURL, settings.pearlStorePrompts]
        default: break
        }
        return fields
    }

    func prepareCloudSend(
        _ turn: UUID,
        in conversation: Conversation,
        allowDegradedNeural: Bool = false
    ) -> Result<(wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest), SendStop.Reason> {
        let mode = kind(of: conversation)
        let isolated = conversation.isContextIsolated
        var policy = settings.doorPrivacyPolicy(includeActiveProject: !isolated)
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
        let modelName = activeModelFullName(for: mode, conversation: conversation)

        let activePay = activePayProvider(for: conversation)
        let tokenRoute = settings.tokenTor ? "Tor" : "Direct HTTPS"
        let rail = boundlessRail(for: conversation)
        let transport: String = switch mode {
        case .near:
            (settings.nearTor ? "Tor" : "Direct HTTPS") + " · hardware-attested NEAR enclave · \(Near.encryptionLabel)"
        case .token:
            switch activePay {
            case .venice: "\(tokenRoute) · Venice AI"
            case .surplus:
                "\(tokenRoute) · Surplus Intelligence · " + (conversation.surplus ?? surplusMode.newChat).privacySummary
            case .phala: "\(tokenRoute) · hardware-checked Phala gateway"
            case .blackthorn:
                if settings.blackthornConnectionMode == "localBridge" {
                    "Localhost bridge (127.0.0.1:\(settings.blackthornPort)) · GPU-only CC + 3-party MPC"
                } else {
                    "\(settings.blackthornTor ? "Tor" : "Direct HTTPS") · Arcium Blackthorn CVM (Intel TDX + Blackwell B300)"
                }
            case .gray:
                "\(settings.grayViaTor ? "Tor" : "Direct HTTPS") · MegaETH Gray.ai (Intel TDX gateway)"
            case .boundless:
                if rail == .tempo { "\(tokenRoute) · Boundless\(settings.boundlessAttribution ? " · User-Agent: Cloak" : "")" }
                else { "\(tokenRoute) · \(rail.host) · \(rail.label)" }
            default:
                "\((activePay == .primeInference ? settings.primeTor : tokenUsesTor(for: conversation)) ? "Tor" : "Direct HTTPS") · \(activePay.title)"
            }
        case .v: "Tor · fresh circuit · unlinkable zkAPI"
        case .llama: "On this Mac"
        }

        let spending: CloudSpendingSummary = switch mode {
        case .near:
            CloudSpendingSummary(method: "NEAR API key", detail: "Billed to your configured NEAR AI account.")
        case .token:
            switch activePay {
            case .venice:
                switch conversation.venice?.pays ?? settings.venicePays {
                case .key: CloudSpendingSummary(method: "Venice account — DIEM / credits", detail: "Uses available DIEM daily credits or account credits on your Venice API key.")
                case .wallet: CloudSpendingSummary(method: "Base USDC wallet (Venice x402)", detail: "Paid per request from your local Base USDC prepaid credit.")
                }
            case .surplus:
                switch conversation.surplus?.pays ?? settings.surplusPays {
                case .key: CloudSpendingSummary(method: "Surplus API key", detail: "Billed to your configured Surplus buyer account (marketplace-checked routing, not client-attested).")
                case .wallet:
                    CloudSpendingSummary(
                        method: "Base USDC x402 wallet (Surplus)",
                        detail: "Paid per request in Base USDC (no ETH gas needed; "
                            + "capped at \(Money.dollars(microUSD: surplusMode.effectiveTurnCapMicroUSD()))/turn)."
                    )
                }
            case .phala: CloudSpendingSummary(method: "Phala API key", detail: "Billed to your Phala account.")
            case .blackthorn:
                CloudSpendingSummary(
                    method: "Arcium Blackthorn API key",
                    detail: settings.blackthornConnectionMode == "localBridge"
                        ? "Billed to your Blackthorn account via local E2EE bridge (127.0.0.1:\(settings.blackthornPort))."
                        : "Billed to your Blackthorn account via Direct CVM API (bt-api.arcium.com)."
                )
            case .gray:
                CloudSpendingSummary(
                    method: "MegaETH Gray.ai API key (gCREDIT)",
                    detail: "Prepaid gCREDIT on MegaETH (1 gCREDIT = $1.00 USD; receipt verification available in Cloud → Gray.ai)."
                )
            case .boundless:
                if rail == .tempo {
                        CloudSpendingSummary(
                            method: "Tempo USDC.e wallet (Boundless)", detail: "Paid per request from your local Tempo deposit.")
                } else {
                    CloudSpendingSummary(method: "Boundless x402 · \(rail.label)", detail:
                        "Limit \(rail.money(basePayments?.cap ?? 0)) for up to 1,024 output tokens. "
                        + "You’ll review the exact payment next. Any refund arrives separately. "
                        + "Paying shares this address with Boundless. \(basePayments?.payer ?? "Address unavailable").")
                }
            default: CloudSpendingSummary(method: activePay.title, detail: activePay.pickerSubtitle)
            }
        case .v:
            CloudSpendingSummary(method: "Ethereum ETH deposit (zkAPI)", detail: "Fresh one-time ZK ticket per turn from your zkAPI deposit.")
        case .llama:
            CloudSpendingSummary(method: "Free", detail: "Runs on this Mac.")
        }

        let isolatedLabel = conversation.visaWorkKey != nil
            ? "Visa draft isolated"
            : (conversation.taskmarketTitle != nil ? "Taskmarket brief isolated" : "Isolated chat")
        let localExclusionNote = (conversation.continuedFromTitle.flatMap { $0.isEmpty ? nil : $0 }).map {
            "Linked continuation from local chat “\($0)”. Local files, AI Profile, USER.md, MEMORY.md, approved folders, and earlier local turns were not copied."
        } ?? (isolated
            ? "\(isolatedLabel): local files, project profile, AI Profile, USER.md, MEMORY.md, and approved folders are not included."
            : "Local files, AI Profile, USER.md, MEMORY.md, and approved folders are not included.")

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
                projectName: isolated ? nil : settings.activeProjectProfile?.name,
                privateTermsCount: policy.privateTerms.count,
                localContextExcludedNote: localExclusionNote),
            spending: spending,
            costEstimate: buildCostEstimate(for: mode, conversation: conversation, wireMessages: wireMessages),
            rewrittenLocally: targetTurn?.reworded != nil,
            restoresInReply: policy.maskEntities && !workingMap.isEmpty,
            degradedNotice: degradedNeuralReason,
            approvalFields: approvalFields(for: mode, conversation: conversation),
            requiresQuote: mode == .token && usesBoundlessBase(conversation))

        return .success((wire, workingMap, prepared))
    }

    private func buildCostEstimate(for mode: Kind, conversation: Conversation, wireMessages: [CloudWireMessage]) -> CloudCostEstimate? {
        func make(_ input: Decimal?, _ output: Decimal?, hold: UInt64? = nil, _ funding: SpendFundingKind, _ cap: (String?, Bool)) -> CloudCostEstimate {
            CloudCostEstimate.estimate(
                wireMessages: wireMessages, inputPerMillionUSD: input, outputPerMillionUSD: output,
                protocolMaxHoldMicroUSD: hold, fundingKind: funding, availableCapacityNote: cap.0, isCapacityWarning: cap.1)
        }
        switch mode {
        case .llama: return nil
        case .near:
            let modelID = resolvedNearModelID(for: conversation)
            let model = nearMode.models.first { $0.id == modelID } ?? NearModel.defaultCatalog.first { $0.id == modelID }
            let cap: (String?, Bool) = switch nearMode.keyVerification {
            case .rejected: ("Saved NEAR API key was rejected — replace in Settings", true)
            case .verified: ("NEAR AI API key verified", false)
            case .unchecked: (nearMode.hasKey == false ? "No NEAR API key saved" : nil, nearMode.hasKey == false)
            }
            return make(model?.inputPricePerMillion.map { Decimal($0) }, model?.outputPricePerMillion.map { Decimal($0) }, .accountCredit, cap)
        case .token:
            let activePay = activePayProvider(for: conversation)
            switch activePay {
            case .venice:
                let pays = conversation.venice?.pays ?? settings.venicePays
                let model = (conversation.venice?.model ?? veniceMode.effectiveChoice?.id).flatMap { id in veniceMode.models?.first { $0.id == id } }
                let now = Date.now
                let cap: (String?, Bool) = switch pays {
                case .key:
                    switch veniceMode.accountReadiness(at: now) {
                    case .ready(let account):
                        {
                            let balance = account.diem.map { "\(VeniceAccountCreditSection.formatDIEM($0)) DIEM available" }
                                ?? account.usd.map { "\($0.formatted(.currency(code: "USD"))) credits available" }
                            let parts = [balance, account.nextRefreshText(now: now).map { "Refreshes \($0.lowercased())" }].compactMap { $0 }
                            return (parts.isEmpty ? "Venice API key ready" : parts.joined(separator: " · "), false)
                        }()
                    case .zeroCredit(let account):
                        ("0 credits remaining on Venice key\(account.nextRefreshText(now: now).map { " · Refreshes \($0.lowercased())" } ?? "")", true)
                    case .expired: ("Venice API key expired — replace at venice.ai/settings/api", true)
                    case .accessDenied: ("Venice API key access denied", true)
                    case .noKey: ("No Venice API key saved", true)
                    case .checkFailed: ("Couldn't verify Venice credit balance", true)
                    case .uncheckedSaved, .keychainUnreadable: (nil, false)
                    }
                case .wallet:
                    if let usd = veniceMode.credit?.usd { ("\(usd.formatted(.currency(code: "USD"))) Venice x402 credit left", usd <= 0) }
                    else if let onChain = veniceMode.funds { ("\(onChain.usdcText) in Base wallet (top up x402 credit if needed)", false) }
                    else { (nil, false) }
                }
                return make(model?.input, model?.output, pays == .key ? .accountCredit : .walletPayment, cap)
            case .surplus:
                let config = conversation.surplus ?? surplusMode.newChat
                let pays = config.pays
                let model = surplusMode.models?.first { $0.id == config.model }
                let cap: (String?, Bool) = switch pays {
                case .key:
                    if let usd = surplusMode.keyAccount?.usd { ("\(usd.formatted(.currency(code: "USD"))) Surplus account balance", usd <= 0) }
                    else if surplusMode.hasKey == false { ("No Surplus API key saved", true) }
                    else { (nil, false) }
                case .wallet:
                    if let f = surplusMode.funds {
                        (
                            "\(f.usdcText) on Base "
                                + "(cap \(Money.dollars(microUSD: surplusMode.effectiveTurnCapMicroUSD()))/turn)",
                            f.units == 0
                        )
                    }
                    else if surplusMode.presence == .absent { ("No Surplus Base USDC wallet created", true) }
                    else { (nil, false) }
                }
                return make(model?.inputPerMillion, model?.outputPerMillion, pays == .key ? .accountCredit : .walletPayment, cap)
            case .phala:
                let model = phalaMode.selectedModel, keyed = phalaMode.hasKey == true
                return make(model.inputPerMillion, model.outputPerMillion, .accountCredit, (keyed ? "Phala API key saved" : "No Phala API key saved", !keyed))
            case .boundless:
                if usesBoundlessBase(conversation), let payments = basePayments {
                    let id = cloudModelID(for: mode, conversation: conversation)
                    let price = payments.models.first { $0.id == id }?.pricing
                    let note = payments.balance.map { "\(payments.rail.money($0)) on \(payments.rail.label)" }
                    // Keep the enforceable ceiling for review. Test USDC has no dollar estimate.
                    let rate = payments.rail == .sepolia ? nil : price
                    return make(rate?.input, rate?.output, hold: payments.cap, .walletPayment, (note, payments.balance == 0))
                }
                let model = wallet.look?.models.first { $0.id == wallet.model }
                let cap: (String?, Bool) = if let deposit = wallet.look?.deposit, deposit.gone != true {
                    ("\(deposit.left.text) Tempo deposit left", deposit.left.units == 0)
                } else if let balance = wallet.look?.balance {
                    ("\(balance.text) Tempo wallet balance", wallet.lacksFunds)
                } else { (nil, false) }
                return make(model.map { Decimal($0.pricing.input) }, model.map { Decimal($0.pricing.output) }, .walletPayment, cap)
            default:
                let mid = settings.compatModel(for: activePay), meta = compatModels[activePay]?.first { $0.id == mid }, ready = compatIsReady(activePay)
                return make(meta?.inputPerMillion, meta?.outputPerMillion, activePay == .openGradientVerified ? .walletPayment : .accountCredit,
                            (ready ? "\(activePay.shortTitle) ready" : "Configure \(activePay.shortTitle) in Cloud AI", !ready))
            }
        case .v:
            let modelID = payer.model ?? settings.vModel
            let price = modelID.flatMap { payer.prices?[$0]?.perMillion }
            let cap = modelID.flatMap { id in payer.models?.first { $0.id == id }?.cap }
            let now = Date.now, gwei = payer.withdrawal?.privateBalance ?? payer.funding?.amount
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
            return make(price?.input, price?.output, hold: cap, .walletPayment, capacity)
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
        question: String, includeLocalAnswer: Bool, baseModel: String?
    ) {
        pendingCloudContinuation = nil
        guard isOpen, targetMode != .llama, isModeAllowed(targetMode),
              let source = conversations.first(where: { $0.id == pending.sourceConversationID }) else { return }
        var built = CloudRequestInspector.buildLinkedContinuation(
            question: question, localAnswerExcerpt: includeLocalAnswer ? pending.sourceTurn.answer : nil,
            sourceConversation: source, sourceTurn: pending.sourceTurn)
        guard !Self.isBlank(built.draft) else { return }
        if let baseModel {
            built.conversation.visaWorkKey = source.visaWorkKey
            built.conversation.visaBriefVersion = source.visaBriefVersion
            built.conversation.baseDraftModel = baseModel
            built.conversation.token = true
        }
        // Select first so the source keeps its unsent files before changing modes.
        conversations.insert(built.conversation, at: 0)
        selection = built.conversation.id
        agentOn = false
        if targetMode == .token, let payProvider, baseModel == nil { settings.payProvider = payProvider }
        kind = targetMode
        draft = built.draft
        // Defer presenting the cloud review sheet until CloudContinuationSheet finishes dismissing
        // so AppKit never drops a same-tick sibling sheet swap.
        pendingDraftReviewAfterContinuation = true
    }

    func requiresLocalRewrite(for mode: Kind) -> Bool {
        (settings.paranoidModeEnabled || settings.securityProfile.enforcesPromptRewriting) && mode != .llama && mode != .near
    }

    private func measuredLocalNotesCharCount() -> Int {
        guard settings.localUseMemory else { return 0 }
        let loaded = LocalMemoryStore().load(syncHermes: settings.localSyncHermesMemory)
        return loaded.user.trimmingCharacters(in: .whitespacesAndNewlines).count
            + loaded.memory.trimmingCharacters(in: .whitespacesAndNewlines).count
    }

    func openParanoidAbstractConsultation() {
        guard settings.paranoidModeEnabled, !settings.offlineSessionEnforced,
              let source = selected, kind(of: source) == .llama else { return }
        let trimmed = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let attachments = localAttachments.map {
            CloakFFI.LiveConsultationAttachmentDTO(name: $0.name, charCount: $0.text.count)
        }
        let historyMessages = source.turns.flatMap { turn -> [String] in
            var parts = [turn.original]
            if let ans = turn.answer, !ans.isEmpty { parts.append(ans) }
            return parts
        }
        let privateTerms = settings.doorPrivacyPolicy.privateTerms
        let spendPolicy = AppSettings.spendPolicy(in: .standard)
        let spendSnap = AppDelegate.current?.door.spendSnapshot ?? .empty
        let remaining = spendPolicy.enabled ? spendSnap.remainingTodayMicroUSD(limit: spendPolicy.dailyLimitMicroUSD) : nil
        let modelID = payer.model ?? settings.vModel ?? "zkapi-default"
        let quote = CloakFFI.ParanoidQuoteDTO(
            model: modelID,
            provider: "Anon Inference (zkAPI)",
            destination: "zkAPI over Tor · fresh circuit",
            privacyBoundaryNote: "zkAPI separates payment credentials from inference. The provider can still read the submitted abstract question; Cloak does not claim confidential execution or zero retention without independent evidence.",
            maxChargeMicroUsd: spendPolicy.enabled ? spendPolicy.perCallLimitMicroUSD : nil,
            remainingBudgetMicroUsd: remaining,
            ceilingEnforceable: spendPolicy.enabled,
            stoppableNow: true
        )
        guard let preview = try? CloakFFI.paranoidPrepareLiveConsultation(
            draftText: trimmed,
            localAttachments: attachments,
            localHistoryMessages: historyMessages,
            localNotesCharCount: measuredLocalNotesCharCount(),
            prohibitedLocalValues: attachments.map(\.name),
            privateTerms: privateTerms,
            priorRemoteTurns: [],
            viaTor: true,
            quote: quote
        ) else {
            cloudComposerNotice = "Could not prepare an abstract remote consultation preview."
            return
        }
        pendingParanoidConsultation = PendingParanoidConsultation(
            sourceConversationID: source.id,
            sourceConversationTitle: source.title,
            draftText: trimmed,
            attachments: attachments,
            localHistoryMessages: historyMessages,
            privateTerms: privateTerms,
            preview: preview
        )
    }

    func updateParanoidConsultationDraft(_ editedText: String) {
        guard var current = pendingParanoidConsultation else { return }
        current.draftText = editedText
        if let updated = try? CloakFFI.paranoidPrepareLiveConsultation(
            draftText: editedText,
            localAttachments: current.attachments,
            localHistoryMessages: current.localHistoryMessages,
            localNotesCharCount: measuredLocalNotesCharCount(),
            prohibitedLocalValues: current.attachments.map(\.name),
            privateTerms: current.privateTerms,
            priorRemoteTurns: [],
            viaTor: true,
            quote: current.preview.review.quote
        ) {
            current.preview = updated
            pendingParanoidConsultation = current
        }
    }

    func removeFactFromParanoidConsultation(factID: String) {
        guard let current = pendingParanoidConsultation else { return }
        if let updatedReview = try? CloakFFI.paranoidRemoveFact(
            review: current.preview.review,
            factID: factID,
            privateTerms: current.privateTerms,
            priorUserTurns: []
        ) {
            updateParanoidConsultationDraft(updatedReview.questionSent)
        }
    }

    func dispatchParanoidAbstractConsultation() {
        guard settings.paranoidModeEnabled, !settings.offlineSessionEnforced,
              let current = pendingParanoidConsultation,
              current.preview.review.blockedReason == nil,
              let source = conversations.first(where: { $0.id == current.sourceConversationID }) else { return }
        let verifiedQuestion = current.preview.review.questionSent.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !verifiedQuestion.isEmpty else { return }
        pendingParanoidConsultation = nil
        let consultationTurn = Turn(original: verifiedQuestion, reworded: nil)
        let built = CloudRequestInspector.buildLinkedContinuation(
            question: verifiedQuestion,
            localAnswerExcerpt: nil,
            sourceConversation: source,
            sourceTurn: consultationTurn
        )
        conversations.insert(built.conversation, at: 0)
        selection = built.conversation.id
        agentOn = false
        kind = .v
        draft = verifiedQuestion
        pendingDraftReviewAfterContinuation = true
    }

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
        switch prepareCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural) {
        case .success(let prepared):
            sendStops[turn] = nil
            reviewingCloudRequest = CloudReviewSession(
                prepared: prepared.prepared,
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
        switch prepareCloudSend(previewTurn.id, in: previewConversation, allowDegradedNeural: allowDegradedNeural) {
        case .success(let prepared):
            reviewingCloudRequest = CloudReviewSession(
                prepared: prepared.prepared,
                fromComposerDraft: true, draftSnapshot: written, picksSnapshot: picked, allowDegradedNeural: allowDegradedNeural)
        case .failure(let reason):
            cloudComposerNotice = reason.detail
        }
    }

    /// Editing only resumes after any unpaid reservation has been released. Never replace a newer draft.
    func editBaseRequest(_ turn: UUID?, in id: UUID, model: String?) {
        guard reviewingCloudRequest == nil, var source = selected, source.id == id, !isAgent(source), usesBoundlessBase(source),
              let payments = basePayments, boundlessRail(for: source) == payments.rail else { return }
        if let turn {
            guard let item = source.turns.first(where: { $0.id == turn }), item.answer == nil, item.interruptedAnswer == nil,
                  !payments.receipts.contains(where: { $0.turnID == turn && $0.dispatched }) else { return }
            if source.turns.last?.id == turn, Self.isBlank(draft), localAttachments.isEmpty {
                source.turns.removeLast()
                if source.turns.isEmpty {
                    source.tokenProvider = nil
                    let keepDraftModel = source.visaWorkKey != nil || source.continuedFromLocalID != nil
                    source.baseDraftModel = keepDraftModel && payments.rail == .base ? item.cloudModelID : nil
                }
                source.draft = item.original
                sendStops[turn] = nil
                opened = nil
                draft = item.original
                update(source)
            } else if let key = source.visaWorkKey, let version = source.visaBriefVersion {
                composeIsolated(item.original, visa: VisaDraftLink(key: key, version: version, model: source.baseDraftModel))
            } else { compose(item.original) }
        }
        if selected?.baseDraftModel != nil {
            keepDraft()
            composerFocus += 1
            if let model, payments.models.contains(where: { $0.id == model }) {
                if !changeBaseDraftModel(to: model), let key = source.visaWorkKey, let version = source.visaBriefVersion {
                    composeIsolated(draft, visa: VisaDraftLink(key: key, version: version, model: model))
                }
                openDraftCloudReview()
            }
            return
        }
        if let model, payments.models.contains(where: { $0.id == model }) {
            if selected?.turns.isEmpty == false {
                let selectedPicks = picks
                startChatForModelChange(in: .token)
                picks = selectedPicks
            }
            payments.model = model
        }
        kind = .token
        if settings.payProvider != .boundless { selectPayProvider(.boundless) }
        keepDraft()
        composerFocus += 1
        if model != nil { openDraftCloudReview() }
    }

    func refreshCloudReview() {
        guard let current = reviewingCloudRequest else { return }
        if !current.fromComposerDraft {
            openCloudReview(for: current.prepared.turnID, in: current.prepared.conversationID, allowDegradedNeural: current.allowDegradedNeural)
        } else if selection == current.prepared.conversationID {
            openDraftCloudReview(allowDegradedNeural: current.allowDegradedNeural)
        }
    }

    private func verifyReviewedFingerprint(
        _ session: CloudReviewSession, turnID: UUID, in conversation: Conversation,
        draftSnapshot: String? = nil, picksSnapshot: DetailPicks? = nil
    ) -> Bool {
        switch prepareCloudSend(turnID, in: conversation, allowDegradedNeural: session.allowDegradedNeural) {
        case .failure(let reason):
            reviewingCloudRequest = nil
            if session.fromComposerDraft { cloudComposerNotice = reason.detail } else { sendStops[turnID] = SendStop(reason: reason) }
            return false
        case .success(let fresh):
            guard fresh.prepared.fingerprint == session.prepared.fingerprint else {
                reviewingCloudRequest = CloudReviewSession(
                    prepared: fresh.prepared, fromComposerDraft: session.fromComposerDraft,
                    draftSnapshot: draftSnapshot, picksSnapshot: picksSnapshot, allowDegradedNeural: session.allowDegradedNeural)
                cloudReviewStaleNotice = "The request or payment details changed. Review them again before sending."
                return false
            }
            return true
        }
    }

    func sendReviewedCloudRequest() {
        guard let session = reviewingCloudRequest else { return }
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
            guard verifyReviewedFingerprint(session, turnID: checkTurn.id, in: checkConversation, draftSnapshot: currentDraft, picksSnapshot: currentPicks) else { return }
            reviewingCloudRequest = nil; cloudReviewStaleNotice = nil; cloudComposerNotice = nil
            draft = ""; keepDraft(in: conversation.id); picks = DetailPicks()
            mark(&conversation, as: kind(of: conversation))
            conversation.turns.append(checkTurn)
            opened = checkTurn.id
            update(conversation)
            send(checkTurn.id, in: conversation.id, allowDegradedNeural: session.allowDegradedNeural,
                 reviewedFingerprint: session.prepared.fingerprint)
            return
        }

        guard let conversation = conversations.first(where: { $0.id == session.prepared.conversationID }),
              let targetTurn = conversation.turns.first(where: { $0.id == session.prepared.turnID }) else { reviewingCloudRequest = nil; return }
        if requiresLocalRewrite(for: kind(of: conversation)), targetTurn.reworded.map(Self.isBlank) ?? true {
            reviewingCloudRequest = nil; cloudReviewStaleNotice = nil; if canReword { reword(targetTurn, in: conversation.id, openReview: true) }; return
        }
        guard verifyReviewedFingerprint(session, turnID: session.prepared.turnID, in: conversation) else { return }
        reviewingCloudRequest = nil; cloudReviewStaleNotice = nil
        send(session.prepared.turnID, in: session.prepared.conversationID, allowDegradedNeural: session.allowDegradedNeural,
             reviewedFingerprint: session.prepared.fingerprint)
    }

    func protectCloudSend(
        _ turn: UUID, in conversation: Conversation, allowDegradedNeural: Bool, reviewedFingerprint: String?
    ) -> (wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest)? {
        // Tor startup and model discovery can suspend between review and dispatch.
        switch prepareCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural) {
        case .failure(let reason):
            sendStops[turn] = SendStop(reason: reason)
            return nil
        case .success(let result):
            if let reviewedFingerprint, result.prepared.fingerprint != reviewedFingerprint {
                reviewingCloudRequest = CloudReviewSession(
                    prepared: result.prepared, fromComposerDraft: false, draftSnapshot: nil,
                    picksSnapshot: nil, allowDegradedNeural: allowDegradedNeural)
                cloudReviewStaleNotice = "The request or payment details changed. Review them again before sending."
                return nil
            }
            if !result.map.isEmpty { privacyMaps[conversation.id] = result.map }
            shieldedCounts[turn] = result.prepared.replacementCount > 0 ? result.prepared.replacementCount : nil
            degradedPrivacyTurns[turn] = result.prepared.degradedNotice
            return result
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
