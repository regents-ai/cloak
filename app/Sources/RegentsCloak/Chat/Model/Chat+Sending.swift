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
              let index = conversation.turns.firstIndex(where: { $0.id == turn }),
              isModeAllowed(kind(of: conversation)) else { return }

        if conversation.isNear {
            if nearMode.route == nil, nearMode.hasKey == true, canAutoStart {
                startThen(in: id) { [weak self] in self?.send(turn, in: id, allowDegradedNeural: allowDegradedNeural) }
                return
            }
            guard nearMode.sendBlock == nil, let route = nearMode.route else { return }
            let targetNearModel = resolvedNearModelID(for: conversation)
            if conversation.nearModel == nil { conversation.nearModel = targetNearModel; update(conversation) }
            guard let shielded = prepareAndProtect(turn, at: index, in: &conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else { return }
            sendTasks[turn] = Task {
                defer { sendTasks[turn] = nil }
                do throws(NearStop) {
                    let answer = try await nearMode.send(turn, in: shielded.wire, route: route, model: targetNearModel)
                    let restored = restoreAnswer(answer.text, turn: turn, using: shielded.map)
                    if let signature = answer.signature { sentCloudReceipts[turn]?.nearSignature = signature }
                    let modelMeta = nearMode.models.first { $0.id == targetNearModel } ?? NearModel.defaultCatalog.first { $0.id == targetNearModel }
                    let usage = CloudUsageReceipt.forNearCompletion(
                        promptTokens: answer.tokens?.input, answerTokens: answer.tokens?.output,
                        inputPerMillionUSD: modelMeta?.inputPricePerMillion.map { Decimal($0) },
                        outputPerMillionUSD: modelMeta?.outputPricePerMillion.map { Decimal($0) })
                    applyUsageReceipt(usage, for: turn)
                    finish(turn, in: id, .success(restored), tokens: answer.tokens, nearSignature: answer.signature, cloudUsage: usage)
                } catch {
                    if error.sent { applyUsageReceipt(.unresolvedNear(reason: error.kind.rawValue), for: turn) }
                    finish(turn, in: id, .failure(.near(error)))
                }
            }
            return
        }

        let mode = kind(of: conversation)
        let blockReason = sendBlock(conversation.turns[index], in: mode, for: conversation)
        let awaitingVeniceModels = mode == .token && settings.payProvider == .venice
            && conversation.venice == nil && veniceMode.newChat == nil && blockReason == "Loading Venice models…"
        guard blockReason == nil || awaitingVeniceModels else { return }

        if let mismatch = providerSwitchNeeded(for: conversation, excluding: turn, approved: approvedProvider) {
            pendingProviderSwitch = PendingProviderSwitch(
                conversation: id, from: mismatch.from, to: mismatch.to,
                priorTurnCount: mismatch.priorTurns, action: .send(turn: turn))
            return
        }

        if mode == .v || (mode == .token && tokenUsesTor(for: conversation)) {
            if supervisor.phase != .running, canAutoStart {
                startThen(in: id) { [weak self] in
                    self?.send(turn, in: id, approvedProvider: approvedProvider, allowDegradedNeural: allowDegradedNeural)
                }
                return
            }
            guard supervisor.phase == .running else { return }
        }

        if mode == .token {
            switch settings.payProvider {
            case .venice:
                if conversation.venice == nil {
                    guard let chatConfig = veniceMode.newChat else {
                        guard sendTasks[turn] == nil else { return }
                        press(turn, at: index, in: &conversation)
                        guard protectCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) != nil else {
                            sending[turn] = nil; return
                        }
                        sendTasks[turn] = Task { [weak self] in
                            guard let self else { return }
                            await self.veniceMode.refreshModels()
                            self.sendTasks[turn] = nil
                            guard !Task.isCancelled, self.settings.payProvider == .venice else {
                                self.sent(turn, in: id, answer: nil, tokens: nil); return
                            }
                            guard let chatConfig = self.veniceMode.newChat else {
                                let stop = self.veniceMode.listStop ?? VeniceStop(.failed, sent: false, "Venice lists no private models right now.")
                                self.finish(turn, in: id, .failure(.venice(stop))); return
                            }
                            guard var latest = self.conversations.first(where: { $0.id == id }),
                                  latest.turns.contains(where: { $0.id == turn }) else {
                                self.sent(turn, in: id, answer: nil, tokens: nil); return
                            }
                            latest.venice = chatConfig
                            self.stampTokenProvider(.venice, on: &latest)
                            guard let shielded = self.protectCloudSend(turn, in: latest, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else {
                                self.sending[turn] = nil; return
                            }
                            self.recordSentReceipt(for: turn, prepared: shielded.prepared)
                            self.dispatchVeniceSend(turn, in: id, wire: shielded.wire, restoreMap: shielded.map)
                        }
                        return
                    }
                    conversation.venice = chatConfig
                }
                stampTokenProvider(.venice, on: &conversation)
                guard let shielded = prepareAndProtect(turn, at: index, in: &conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else { return }
                dispatchVeniceSend(turn, in: id, wire: shielded.wire, restoreMap: shielded.map)
                return

            case .surplus:
                let chatConfig = conversation.surplus ?? surplusMode.newChat
                if conversation.surplus == nil { conversation.surplus = chatConfig }
                stampTokenProvider(.surplus, on: &conversation)
                guard let shielded = prepareAndProtect(turn, at: index, in: &conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else { return }
                let identity = identity(of: id)
                sendTasks[turn] = Task { [weak self] in
                    guard let self else { return }
                    defer { self.sendTasks[turn] = nil }
                    do throws(SurplusStop) {
                        let answer = try await self.surplusMode.send(turn, in: shielded.wire, chat: chatConfig, identity: identity)
                        let tokens: Tokens? = if let i = answer.promptTokens, let o = answer.answerTokens { Tokens(input: i, output: o) } else { nil }
                        let matchedModel = self.surplusMode.models?.first { $0.id == chatConfig.model }
                        let usage = CloudUsageReceipt.forSurplusCompletion(pays: chatConfig.pays, buyerCostMicro: answer.receipt.buyerCostMicro, promptTokens: answer.promptTokens, answerTokens: answer.answerTokens, inputPerMillionUSD: matchedModel?.inputPerMillion, outputPerMillionUSD: matchedModel?.outputPerMillion)
                        self.applyUsageReceipt(usage, for: turn)
                        let restored = self.restoreAnswer(answer.text, turn: turn, using: shielded.map)
                        self.sentCloudReceipts[turn]?.surplusReceipt = answer.receipt
                        self.finish(turn, in: id, .success(restored), tokens: tokens, cloudUsage: usage, surplusReceipt: answer.receipt)
                    } catch {
                        let unresolved: CloudUsageReceipt? = error.sent ? .unresolvedSurplus(pays: chatConfig.pays, reason: error.kind.rawValue) : nil
                        if let unresolved { self.applyUsageReceipt(unresolved, for: turn) }
                        self.finish(turn, in: id, .failure(.surplus(error)), cloudUsage: unresolved)
                    }
                }
                return

            case .boundless:
                guard let deposits = wallet.deposits else { return }
                stampTokenProvider(.boundless, on: &conversation)
                guard let shielded = prepareAndProtect(turn, at: index, in: &conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else { return }
                let identity = identity(of: id), (model, exchange) = (wallet.model, wallet.exchange), attributeCloak = settings.boundlessAttribution
                sendTasks[turn] = Task {
                    defer { sendTasks[turn] = nil }
                    let result: Result<String, SendStop.Reason>
                    var tokens: Tokens?
                    var usageReceipt: CloudUsageReceipt?
                    do throws(RemoteStop) {
                        let answer = try await Remote.sendWithReceipt(
                            turn, in: shielded.wire, model: model, identity: identity,
                            key: { try WalletKeychain.key() }, deposits: deposits, exchange: exchange, attributeCloak: attributeCloak)
                        let pricing = wallet.look?.models.first { $0.id == model }?.pricing
                        let usage = CloudUsageReceipt.forBoundlessCompletion(
                            voucherDeltaMicroUSD: answer.voucherDeltaMicroUSD,
                            promptTokens: answer.tokens?.input, answerTokens: answer.tokens?.output,
                            inputPerMillionUSD: pricing.map { Decimal($0.input) },
                            outputPerMillionUSD: pricing.map { Decimal($0.output) })
                        applyUsageReceipt(usage, for: turn)
                        tokens = answer.tokens; usageReceipt = usage
                        result = .success(restoreAnswer(answer.text, turn: turn, using: shielded.map))
                    } catch {
                        if error.code == .answerRefused { applyUsageReceipt(.unresolvedBoundless(reason: error.code.rawValue), for: turn) }
                        result = .failure(.tempo(error))
                    }
                    finish(turn, in: id, result, tokens: tokens, cloudUsage: usageReceipt)
                    await wallet.refresh()
                }
                return

            case .phala:
                let modelID = settings.compatModel(for: .phala), route = phalaMode.route
                stampTokenProvider(.phala, on: &conversation)
                guard let shielded = prepareAndProtect(turn, at: index, in: &conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else { return }
                let msgs = CloudRequestInspector.wireMessages(from: shielded.wire, targetTurn: turn).map { ["role": $0.role, "content": $0.content] }
                sendTasks[turn] = Task { [weak self] in
                    guard let self else { return }
                    defer { self.sendTasks[turn] = nil }
                    do {
                        let body = try JSONSerialization.data(withJSONObject: ["model": modelID, "messages": msgs])
                        guard let route else { throw NearStop(kind: .connect, sent: false, text: "Tor is not running") }
                        let answer = try await self.phalaMode.send(body, route: route)
                        let (rawText, tokens) = Self.parseCompatCompletion(answer.reply)
                        guard !rawText.isEmpty else { throw NearStop(kind: .reply, sent: true, text: "Phala's reply carried no text") }
                        self.sentCloudReceipts[turn]?.phala = answer.evidence
                        self.finish(turn, in: id, .success(self.restoreAnswer(rawText, turn: turn, using: shielded.map)), tokens: tokens)
                    } catch {
                        let stop = error as? NearStop ?? NearStop(kind: .request, sent: false, text: error.localizedDescription)
                        if stop.sent { self.applyUsageReceipt(.unresolvedProvider(rail: "Phala account (API key)", reason: stop.kind.rawValue), for: turn) }
                        self.finish(turn, in: id, .failure(.phala(stop)))
                    }
                }
                return

            default:
                let provider = settings.payProvider, modelID = settings.compatModel(for: provider)
                stampTokenProvider(provider, on: &conversation)
                guard let shielded = prepareAndProtect(turn, at: index, in: &conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else { return }
                let msgs = CloudRequestInspector.wireMessages(from: shielded.wire, targetTurn: turn).map { ["role": $0.role, "content": $0.content] }
                sendTasks[turn] = Task { [weak self] in
                    guard let self else { return }
                    defer { self.sendTasks[turn] = nil }
                    do {
                        let reqData = try JSONSerialization.data(withJSONObject: ["model": modelID, "messages": msgs, "stream": false])
                        let resData = try await AppDelegate.compatDoorHTTP(route: provider.macRoute, suffix: "/chat/completions", method: "POST", body: reqData)
                        let (rawText, tokens) = Self.parseCompatCompletion(resData)
                        guard !rawText.isEmpty else {
                            self.finish(turn, in: id, .failure(.compat(provider: provider.shortTitle, message: "\(provider.shortTitle) returned an empty response.", sent: true))); return
                        }
                        let restored = self.restoreAnswer(rawText, turn: turn, using: shielded.map)
                        self.finish(turn, in: id, .success(restored), tokens: tokens)
                    } catch {
                        let msg = (error as? CloakDoor.Failure)?.message ?? error.localizedDescription
                        self.finish(turn, in: id, .failure(.compat(provider: provider.shortTitle, message: msg, sent: false)))
                    }
                }
                return
            }
        }

        guard let shielded = prepareAndProtect(turn, at: index, in: &conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else { return }
        let identity = identity(of: id)
        sendTasks[turn] = Task {
            defer { sendTasks[turn] = nil }
            let result: Result<String, SendStop.Reason>
            var tokens: Tokens?
            var usageReceipt: CloudUsageReceipt?
            do throws(PayStop) {
                let answer = try await payer.sendWithReceipt(turn, in: shielded.wire, identity: identity)
                let rates = payer.prices?[answer.model]?.perMillion
                let usage = CloudUsageReceipt.forZkAPICompletion(
                    promptTokens: answer.tokens?.input, answerTokens: answer.tokens?.output,
                    inputPerMillionUSD: rates?.input, outputPerMillionUSD: rates?.output)
                applyUsageReceipt(usage, for: turn)
                tokens = answer.tokens; usageReceipt = usage
                result = .success(restoreAnswer(answer.text, turn: turn, using: shielded.map))
            } catch {
                if [.providerFailed, .answerRefused, .timedOut, .ended].contains(error.code) {
                    applyUsageReceipt(.unresolvedZkAPI(reason: error.code.rawValue), for: turn)
                }
                result = .failure(.zkapi(error))
            }
            finish(turn, in: id, result, tokens: tokens, cloudUsage: usageReceipt)
            payer.follow()
        }
    }

    private func stampTokenProvider(_ provider: PayProvider, on conversation: inout Conversation) {
        if let prior = conversation.lastTokenProvider, prior != provider.rawValue {
            identities[conversation.id] = Self.newIdentity()
        }
        conversation.tokenProvider = provider.rawValue
        update(conversation)
    }

    private func prepareAndProtect(
        _ turn: UUID, at index: Int, in conversation: inout Conversation,
        allowDegradedNeural: Bool,
        precomputed: (wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest)?
    ) -> (wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest)? {
        press(turn, at: index, in: &conversation)
        guard let shielded = protectCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural, precomputed: precomputed) else {
            sending[turn] = nil
            return nil
        }
        recordSentReceipt(for: turn, prepared: shielded.prepared)
        return shielded
    }

    private func applyUsageReceipt(_ usage: CloudUsageReceipt, for turn: UUID) {
        sentCloudReceipts[turn]?.usage = usage
        sentCloudReceipts[turn]?.spending = CloudSpendingSummary(method: usage.spendingSummaryMethod, detail: usage.note)
    }

    private func dispatchVeniceSend(_ turn: UUID, in id: UUID, wire: Conversation, restoreMap: RedactionMap) {
        let identity = identity(of: id)
        let pays = wire.venice?.pays ?? settings.venicePays
        let modelID = wire.venice?.model
        veniceMode.send(turn, in: wire, identity: identity, restoreMap: restoreMap.isEmpty ? nil : restoreMap) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let answer):
                let tokens: Tokens? = if let i = answer.promptTokens, let o = answer.answerTokens { Tokens(input: i, output: o) } else { nil }
                let matchedModel = modelID.flatMap { target in self.veniceMode.models?.first { $0.id == target } }
                let usage = CloudUsageReceipt.forVeniceCompletion(
                    pays: pays, usageCost: answer.usageCost,
                    promptTokens: answer.promptTokens, answerTokens: answer.answerTokens,
                    inputPerMillionUSD: matchedModel?.input, outputPerMillionUSD: matchedModel?.output)
                self.applyUsageReceipt(usage, for: turn)
                let restored = self.restoreAnswer(answer.text, turn: turn, using: restoreMap)
                self.finish(turn, in: id, .success(restored), tokens: tokens, cloudUsage: usage)
            case .failure(let stop):
                if stop.sent { self.applyUsageReceipt(.unresolvedVenice(pays: pays, reason: stop.kind.title), for: turn) }
                self.finish(turn, in: id, .failure(.venice(stop)))
            }
        }
    }

    private func identity(of id: UUID) -> String {
        let identity = identities[id] ?? Self.newIdentity()
        identities[id] = identity
        return identity
    }

    private func finish(
        _ turn: UUID, in id: UUID, _ result: Result<String, SendStop.Reason>,
        tokens: Tokens? = nil, nearSignature: NearResponseSignature? = nil,
        cloudUsage: CloudUsageReceipt? = nil, surplusReceipt: SurplusTurnReceipt? = nil
    ) {
        if case .failure(let reason) = result {
            logger.error("a send stopped: \(reason.code, privacy: .public) \(reason.detail, privacy: .private)")
            if !reason.mayHaveGone { sentCloudReceipts.removeValue(forKey: turn) }
            if Self.shouldRotateTorIdentity(for: reason) { identities[id] = Self.newIdentity() }
            if conversations.contains(where: { $0.id == id }) { sendStops[turn] = SendStop(reason: reason) }
        }
        sent(turn, in: id, answer: try? result.get(), tokens: tokens, nearSignature: nearSignature, cloudUsage: cloudUsage, surplusReceipt: surplusReceipt)
    }

    private static func shouldRotateTorIdentity(for reason: SendStop.Reason) -> Bool {
        switch reason {
        case .venice(let s): [.unreachable, .failed, .torExitBlocked].contains(s.kind)
        case .surplus(let s): [.unreachable, .failed, .torExitBlocked].contains(s.kind)
        case .tempo(let s): [.torDown, .torExitBlocked, .failed].contains(s.code)
        case .zkapi(let s): [.torDown, .providerFailed, .timedOut, .ended, .failed].contains(s.code)
        case .near, .phala, .compat, .secretBlocked, .neuralPIIBlocked: false
        }
    }

    private static func parseCompatCompletion(_ data: Data) -> (String, Tokens?) {
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return ("", nil) }
        var text = ""
        if let choices = root["choices"] as? [[String: Any]], let first = choices.first {
            if let msg = first["message"] as? [String: Any] {
                if let s = msg["content"] as? String { text = s }
                else if let parts = msg["content"] as? [[String: Any]] { text = parts.compactMap { $0["text"] as? String }.joined() }
            } else if let t = first["text"] as? String { text = t }
        } else if let t = root["text"] as? String { text = t }
        var tokens: Tokens? = nil
        if let u = root["usage"] as? [String: Any], let i = (u["prompt_tokens"] as? NSNumber)?.intValue, let o = (u["completion_tokens"] as? NSNumber)?.intValue {
            tokens = Tokens(input: i, output: o)
        }
        return (text, tokens)
    }

    private func press(_ turn: UUID, at index: Int, in conversation: inout Conversation) {
        if index != conversation.turns.count - 1 {
            conversation.turns.append(conversation.turns.remove(at: index))
            update(conversation)
        }
        if sending[turn] == nil { sending[turn] = Sending(started: .now) } else { sending[turn]?.presses += 1 }
        sendStops[turn] = nil
    }

    private func sent(
        _ turn: UUID, in id: UUID, answer: String?, tokens: Tokens?,
        nearSignature: NearResponseSignature? = nil, cloudUsage: CloudUsageReceipt? = nil,
        surplusReceipt: SurplusTurnReceipt? = nil
    ) {
        if let presses = sending[turn]?.presses, presses > 1 { sending[turn]?.presses -= 1 } else { sending[turn] = nil }
        guard var conversation = conversations.first(where: { $0.id == id }),
              let index = conversation.turns.firstIndex(where: { $0.id == turn }) else { return }
        guard let answer else { if let cloudUsage { conversation.turns[index].cloudUsage = cloudUsage; conversation.turns[index].answeredAt = .now; update(conversation) }; return }
        conversation.turns[index].answer = answer
        conversation.turns[index].tokens = tokens
        conversation.turns[index].nearSignature = nearSignature
        conversation.turns[index].cloudUsage = cloudUsage
        conversation.turns[index].answeredAt = .now
        if let surplusReceipt { conversation.turns[index].surplusReceipt = surplusReceipt }
        update(conversation)
        answerArrived(turn, in: id)
        if settings.localVoiceAutoSpeak, selection == id, !Self.isBlank(answer) { voice.speak(answer, turnID: turn) }
    }

    static func newIdentity() -> String {
        (0..<32).map { _ in String(format: "%02x", UInt8.random(in: .min ... .max)) }.joined()
    }
}
