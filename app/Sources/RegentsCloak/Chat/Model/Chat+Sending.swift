import CloakChat
import CloakDoor
import Foundation
import os

/// Sending a turn to its remote model.
extension Chat {
    func send(
        _ turn: UUID,
        in id: UUID,
        approvedProvider: PayProvider? = nil,
        allowDegradedNeural: Bool = false,
        precomputed: (wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest)? = nil
    ) {
        guard sending[turn] == nil, var conversation = conversations.first(where: { $0.id == id }),
            let index = conversation.turns.firstIndex(where: { $0.id == turn })
        else { return }
        guard isModeAllowed(kind(of: conversation)) else { return }
        if conversation.isNear {
            if nearMode.route == nil, nearMode.hasKey == true, canAutoStart {
                startThen(in: id) { [weak self] in self?.send(turn, in: id, allowDegradedNeural: allowDegradedNeural) }
                return
            }
            guard nearMode.sendBlock == nil, let route = nearMode.route else { return }
            let targetNearModel = resolvedNearModelID(for: conversation)
            if conversation.nearModel == nil {
                conversation.nearModel = targetNearModel
                update(conversation)
            }
            press(turn, at: index, in: &conversation)
            guard let shielded = protectCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else {
                sending[turn] = nil
                return
            }
            recordSentReceipt(for: turn, prepared: shielded.prepared)
            let wireConversation = shielded.wire
            let restoreMap = shielded.map
            sendTasks[turn] = Task {
                defer { sendTasks[turn] = nil }
                do throws(NearStop) {
                    let answer = try await nearMode.send(turn, in: wireConversation, route: route, model: targetNearModel)
                    let restored = restoreAnswer(answer.text, turn: turn, using: restoreMap)
                    if let signature = answer.signature {
                        sentCloudReceipts[turn]?.nearSignature = signature
                    }
                    let modelMeta = nearMode.models.first(where: { $0.id == targetNearModel })
                        ?? NearModel.defaultCatalog.first(where: { $0.id == targetNearModel })
                    let usage = CloudUsageReceipt.forNearCompletion(
                        promptTokens: answer.tokens?.input,
                        answerTokens: answer.tokens?.output,
                        inputPerMillionUSD: modelMeta?.inputPricePerMillion.map { Decimal($0) },
                        outputPerMillionUSD: modelMeta?.outputPricePerMillion.map { Decimal($0) })
                    sentCloudReceipts[turn]?.usage = usage
                    sentCloudReceipts[turn]?.spending = CloudSpendingSummary(
                        method: usage.spendingSummaryMethod,
                        detail: usage.note)
                    finish(turn, in: id, .success(restored), tokens: answer.tokens, nearSignature: answer.signature, cloudUsage: usage)
                } catch {
                    if error.sent {
                        let unresolved = CloudUsageReceipt.unresolvedNear(reason: error.kind.rawValue)
                        sentCloudReceipts[turn]?.usage = unresolved
                        sentCloudReceipts[turn]?.spending = CloudSpendingSummary(
                            method: unresolved.spendingSummaryMethod,
                            detail: unresolved.note)
                    }
                    finish(turn, in: id, .failure(.near(error)))
                }
            }
            return
        }
        let mode = kind(of: conversation)
        let blockReason = sendBlock(conversation.turns[index], in: mode, for: conversation)
        let awaitingVeniceModels =
            mode == .token && settings.payProvider == .venice
            && conversation.venice == nil && veniceMode.newChat == nil
            && blockReason == "Loading Venice models…"
        guard blockReason == nil || awaitingVeniceModels else { return }
        if let mismatch = providerSwitchNeeded(for: conversation, excluding: turn, approved: approvedProvider) {
            pendingProviderSwitch = PendingProviderSwitch(
                conversation: id,
                from: mismatch.from,
                to: mismatch.to,
                priorTurnCount: mismatch.priorTurns,
                action: .send(turn: turn))
            return
        }
        let needsRunning = mode == .v || settings.tokenTor
        if needsRunning {
            if supervisor.phase != .running, canAutoStart {
                startThen(in: id) { [weak self] in
                    self?.send(turn, in: id, approvedProvider: approvedProvider, allowDegradedNeural: allowDegradedNeural)
                }
                return
            }
            guard supervisor.phase == .running else { return }
        }
        if mode == .token {
            // Route according to the active Private Cloud provider toggle
            // (after explicit user confirmation if switching mid-thread).
            let shouldUseVenice = settings.payProvider == .venice
            if shouldUseVenice {
                if conversation.venice == nil {
                    guard let chatConfig = veniceMode.newChat else {
                        // Load Venice models first if Cloak just started, locking the turn in
                        // `sending[turn]` so edits/rewords cannot race the fetch and failures
                        // surface through `sendStops[turn]`.
                        guard sendTasks[turn] == nil else { return }
                        press(turn, at: index, in: &conversation)
                        guard protectCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) != nil else {
                            sending[turn] = nil
                            return
                        }
                        sendTasks[turn] = Task { [weak self] in
                            guard let self else { return }
                            await self.veniceMode.refreshModels()
                            self.sendTasks[turn] = nil
                            guard !Task.isCancelled, self.settings.payProvider == .venice else {
                                self.sent(turn, in: id, answer: nil, tokens: nil)
                                return
                            }
                            guard let chatConfig = self.veniceMode.newChat else {
                                let stop = self.veniceMode.listStop
                                    ?? VeniceStop(.failed, sent: false, "Venice lists no private models right now.")
                                self.finish(turn, in: id, .failure(.venice(stop)))
                                return
                            }
                            guard var latest = self.conversations.first(where: { $0.id == id }),
                                latest.turns.contains(where: { $0.id == turn })
                            else {
                                self.sent(turn, in: id, answer: nil, tokens: nil)
                                return
                            }
                            latest.venice = chatConfig
                            if let prior = latest.lastTokenProvider, prior != PayProvider.venice.rawValue {
                                self.identities[id] = Self.newIdentity()
                            }
                            latest.tokenProvider = PayProvider.venice.rawValue
                            self.update(latest)
                            guard let shielded = self.protectCloudSend(turn, in: latest, allowDegradedNeural: allowDegradedNeural) else {
                                self.sending[turn] = nil
                                return
                            }
                            self.recordSentReceipt(for: turn, prepared: shielded.prepared)
                            self.dispatchVeniceSend(turn, in: id, wire: shielded.wire, restoreMap: shielded.map)
                        }
                        return
                    }
                    conversation.venice = chatConfig
                }
                if let prior = conversation.lastTokenProvider, prior != PayProvider.venice.rawValue {
                    identities[id] = Self.newIdentity()
                }
                conversation.tokenProvider = PayProvider.venice.rawValue
                update(conversation)
                press(turn, at: index, in: &conversation)
                guard let shielded = protectCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else {
                    sending[turn] = nil
                    return
                }
                recordSentReceipt(for: turn, prepared: shielded.prepared)
                dispatchVeniceSend(turn, in: id, wire: shielded.wire, restoreMap: shielded.map)
                return
            }
            if settings.payProvider == .surplus {
                let chatConfig = conversation.surplus ?? surplusMode.newChat
                if conversation.surplus == nil {
                    conversation.surplus = chatConfig
                }
                if let prior = conversation.lastTokenProvider, prior != PayProvider.surplus.rawValue {
                    identities[id] = Self.newIdentity()
                }
                conversation.tokenProvider = PayProvider.surplus.rawValue
                update(conversation)
                press(turn, at: index, in: &conversation)
                guard let shielded = protectCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else {
                    sending[turn] = nil
                    return
                }
                recordSentReceipt(for: turn, prepared: shielded.prepared)
                let wireConversation = shielded.wire
                let restoreMap = shielded.map
                let identity = identity(of: id)
                sendTasks[turn] = Task { [weak self] in
                    guard let self else { return }
                    defer { self.sendTasks[turn] = nil }
                    do throws(SurplusStop) {
                        let answer = try await self.surplusMode.send(
                            turn, in: wireConversation, chat: chatConfig, identity: identity)
                        let tokens: Tokens? =
                            if let i = answer.promptTokens, let o = answer.answerTokens {
                                Tokens(input: i, output: o)
                            } else { nil }
                        let restored = self.restoreAnswer(answer.text, turn: turn, using: restoreMap)
                        self.sentCloudReceipts[turn]?.surplusReceipt = answer.receipt
                        self.finish(turn, in: id, .success(restored), tokens: tokens, surplusReceipt: answer.receipt)
                    } catch {
                        self.finish(turn, in: id, .failure(.surplus(error)))
                    }
                }
                return
            }
            guard let deposits = wallet.deposits else { return }
            if let prior = conversation.lastTokenProvider, prior != PayProvider.boundless.rawValue {
                identities[id] = Self.newIdentity()
            }
            conversation.tokenProvider = PayProvider.boundless.rawValue
            update(conversation)
            press(turn, at: index, in: &conversation)
            guard let shielded = protectCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else {
                sending[turn] = nil
                return
            }
            recordSentReceipt(for: turn, prepared: shielded.prepared)
            let wireConversation = shielded.wire
            let restoreMap = shielded.map
            let identity = identity(of: id)
            let (model, exchange) = (wallet.model, wallet.exchange)
            let attributeCloak = settings.boundlessAttribution
            sendTasks[turn] = Task {
                defer { sendTasks[turn] = nil }
                let result: Result<String, SendStop.Reason>
                var tokens: Tokens?
                var usageReceipt: CloudUsageReceipt?
                do throws(RemoteStop) {
                    let answer = try await Remote.sendWithReceipt(
                        turn, in: wireConversation, model: model, identity: identity,
                        key: { try WalletKeychain.key() }, deposits: deposits, exchange: exchange,
                        attributeCloak: attributeCloak)
                    let pricing = wallet.look?.models.first(where: { $0.id == model })?.pricing
                    let usage = CloudUsageReceipt.forBoundlessCompletion(
                        voucherDeltaMicroUSD: answer.voucherDeltaMicroUSD,
                        promptTokens: answer.tokens?.input,
                        answerTokens: answer.tokens?.output,
                        inputPerMillionUSD: pricing.map { Decimal($0.input) },
                        outputPerMillionUSD: pricing.map { Decimal($0.output) })
                    sentCloudReceipts[turn]?.usage = usage
                    sentCloudReceipts[turn]?.spending = CloudSpendingSummary(
                        method: usage.spendingSummaryMethod,
                        detail: usage.note)
                    tokens = answer.tokens
                    usageReceipt = usage
                    result = .success(restoreAnswer(answer.text, turn: turn, using: restoreMap))
                } catch {
                    if error.code == .answerRefused {
                        let unresolved = CloudUsageReceipt.unresolvedBoundless(reason: error.code.rawValue)
                        sentCloudReceipts[turn]?.usage = unresolved
                        sentCloudReceipts[turn]?.spending = CloudSpendingSummary(
                            method: unresolved.spendingSummaryMethod,
                            detail: unresolved.note)
                    }
                    result = .failure(.tempo(error))
                }
                finish(turn, in: id, result, tokens: tokens, cloudUsage: usageReceipt)
                await wallet.refresh()
            }
            return
        }
        press(turn, at: index, in: &conversation)
        guard let shielded = protectCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else {
            sending[turn] = nil
            return
        }
        recordSentReceipt(for: turn, prepared: shielded.prepared)
        let wireConversation = shielded.wire
        let restoreMap = shielded.map
        let identity = identity(of: id)
        sendTasks[turn] = Task {
            defer { sendTasks[turn] = nil }
            let result: Result<String, SendStop.Reason>
            var tokens: Tokens?
            var usageReceipt: CloudUsageReceipt?
            do throws(PayStop) {
                let answer = try await payer.sendWithReceipt(turn, in: wireConversation, identity: identity)
                let rates = payer.prices?[answer.model]?.perMillion
                let usage = CloudUsageReceipt.forZkAPICompletion(
                    promptTokens: answer.tokens?.input,
                    answerTokens: answer.tokens?.output,
                    inputPerMillionUSD: rates?.input,
                    outputPerMillionUSD: rates?.output)
                sentCloudReceipts[turn]?.usage = usage
                sentCloudReceipts[turn]?.spending = CloudSpendingSummary(
                    method: usage.spendingSummaryMethod,
                    detail: usage.note)
                tokens = answer.tokens
                usageReceipt = usage
                result = .success(restoreAnswer(answer.text, turn: turn, using: restoreMap))
            } catch {
                if [.providerFailed, .answerRefused, .timedOut, .ended].contains(error.code) {
                    let unresolved = CloudUsageReceipt.unresolvedZkAPI(reason: error.code.rawValue)
                    sentCloudReceipts[turn]?.usage = unresolved
                    sentCloudReceipts[turn]?.spending = CloudSpendingSummary(
                        method: unresolved.spendingSummaryMethod,
                        detail: unresolved.note)
                }
                result = .failure(.zkapi(error))
            }
            finish(turn, in: id, result, tokens: tokens, cloudUsage: usageReceipt)
            // Its settlement, and the deposit's new balance.
            payer.follow()
        }
    }

    private func dispatchVeniceSend(_ turn: UUID, in id: UUID, wire: Conversation, restoreMap: RedactionMap) {
        let identity = identity(of: id)
        let pays = wire.venice?.pays ?? settings.venicePays
        let modelID = wire.venice?.model
        veniceMode.send(
            turn,
            in: wire,
            identity: identity,
            restoreMap: restoreMap.isEmpty ? nil : restoreMap
        ) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let answer):
                let tokens: Tokens? =
                    if let i = answer.promptTokens, let o = answer.answerTokens {
                        Tokens(input: i, output: o)
                    } else { nil }
                let matchedModel = modelID.flatMap { target in
                    self.veniceMode.models?.first { $0.id == target }
                }
                let usage = CloudUsageReceipt.forVeniceCompletion(
                    pays: pays,
                    usageCost: answer.usageCost,
                    promptTokens: answer.promptTokens,
                    answerTokens: answer.answerTokens,
                    inputPerMillionUSD: matchedModel?.input,
                    outputPerMillionUSD: matchedModel?.output)
                self.sentCloudReceipts[turn]?.usage = usage
                self.sentCloudReceipts[turn]?.spending = CloudSpendingSummary(
                    method: usage.spendingSummaryMethod,
                    detail: usage.note)
                let restored = self.restoreAnswer(answer.text, turn: turn, using: restoreMap)
                self.finish(turn, in: id, .success(restored), tokens: tokens, cloudUsage: usage)
            case .failure(let stop):
                if stop.sent {
                    let unresolved = CloudUsageReceipt.unresolvedVenice(pays: pays, reason: stop.kind.title)
                    self.sentCloudReceipts[turn]?.usage = unresolved
                    self.sentCloudReceipts[turn]?.spending = CloudSpendingSummary(
                        method: unresolved.spendingSummaryMethod,
                        detail: unresolved.note)
                }
                self.finish(turn, in: id, .failure(.venice(stop)))
            }
        }
    }

    /// The conversation's own Tor identity, made the first time.
    private func identity(of id: UUID) -> String {
        let identity = identities[id] ?? Self.newIdentity()
        identities[id] = identity
        return identity
    }

    /// One press of Send ended: why it stopped, kept with its turn, or its
    /// answer, with the tokens and optional response signature NEAR gave for it.
    private func finish(
        _ turn: UUID,
        in id: UUID,
        _ result: Result<String, SendStop.Reason>,
        tokens: Tokens? = nil,
        nearSignature: NearResponseSignature? = nil,
        cloudUsage: CloudUsageReceipt? = nil,
        surplusReceipt: SurplusTurnReceipt? = nil
    ) {
        if case .failure(let reason) = result {
            logger.error("a send stopped: \(reason.code, privacy: .public) \(reason.detail, privacy: .private)")
            if !reason.mayHaveGone {
                sentCloudReceipts.removeValue(forKey: turn)
            }
            if Self.shouldRotateTorIdentity(for: reason) {
                identities[id] = Self.newIdentity()
            }
            if conversations.contains(where: { $0.id == id }) {
                sendStops[turn] = SendStop(reason: reason)
            }
        }
        sent(turn, in: id, answer: try? result.get(), tokens: tokens, nearSignature: nearSignature, cloudUsage: cloudUsage, surplusReceipt: surplusReceipt)
    }

    /// Rotates a conversation's Tor SOCKS identity after a Tor drop, timeout, or
    /// Cloudflare/WAF exit block so retrying immediately builds a fresh Tor circuit.
    private static func shouldRotateTorIdentity(for reason: SendStop.Reason) -> Bool {
        switch reason {
        case .venice(let stop):
            [.unreachable, .failed, .torExitBlocked].contains(stop.kind)
        case .surplus(let stop):
            [.unreachable, .failed, .torExitBlocked].contains(stop.kind)
        case .tempo(let stop):
            [.torDown, .torExitBlocked, .failed].contains(stop.code)
        case .zkapi(let stop):
            [.torDown, .providerFailed, .timedOut, .ended, .failed].contains(stop.code)
        case .near, .secretBlocked, .neuralPIIBlocked:
            false
        }
    }

    /// Moves a turn sent after later ones to the end, counts the press, and
    /// clears why the turn's last send stopped.
    private func press(_ turn: UUID, at index: Int, in conversation: inout Conversation) {
        if index != conversation.turns.count - 1 {
            conversation.turns.append(conversation.turns.remove(at: index))
            update(conversation)
        }
        if sending[turn] == nil { sending[turn] = Sending(started: .now) } else { sending[turn]?.presses += 1 }
        sendStops[turn] = nil
    }

    /// One press of Send on the turn ended; its answer, when one came, is
    /// kept with it, and with it the tokens NEAR counted for that answer,
    /// in place of an earlier answer's. A conversation deleted meanwhile
    /// takes its answer with it.
    private func sent(
        _ turn: UUID,
        in id: UUID,
        answer: String?,
        tokens: Tokens?,
        nearSignature: NearResponseSignature? = nil,
        cloudUsage: CloudUsageReceipt? = nil,
        surplusReceipt: SurplusTurnReceipt? = nil
    ) {
        if let presses = sending[turn]?.presses, presses > 1 { sending[turn]?.presses -= 1 } else { sending[turn] = nil }
        guard let answer, var conversation = conversations.first(where: { $0.id == id }),
            let index = conversation.turns.firstIndex(where: { $0.id == turn })
        else { return }
        conversation.turns[index].answer = answer
        conversation.turns[index].tokens = tokens
        conversation.turns[index].nearSignature = nearSignature
        conversation.turns[index].cloudUsage = cloudUsage
        conversation.turns[index].answeredAt = .now
        if let surplusReceipt {
            conversation.turns[index].surplusReceipt = surplusReceipt
        }
        update(conversation)
        answerArrived(turn, in: id)
        if settings.localVoiceAutoSpeak, selection == id, !Self.isBlank(answer) {
            voice.speak(answer, turnID: turn)
        }
    }

    /// 32 random bytes, as hex: Tor's user name for one conversation, or for
    /// NEAR's or Intel's connections in NEAR mode.
    static func newIdentity() -> String {
        (0..<32).map { _ in String(format: "%02x", UInt8.random(in: .min ... .max)) }.joined()
    }
}
