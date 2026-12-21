import CloakChat
import CloakDoor
import CloakFFI
import Foundation
import os

/// Sending a turn to its remote model.
extension Chat {
    func cancelCloudSendTasks() {
        let localTurnIDs = Set(
            conversations
                .filter { kind(of: $0) == .llama }
                .flatMap { $0.turns.map(\.id) }
        )
        for (turnID, task) in sendTasks where !localTurnIDs.contains(turnID) {
            task.cancel()
            sendTasks.removeValue(forKey: turnID)
        }
    }

    func cancelAllSendTasks() {
        for (_, task) in sendTasks {
            task.cancel()
        }
        sendTasks.removeAll()
    }

    func send(
        _ turn: UUID,
        in id: UUID,
        approvedProvider: PayProvider? = nil,
        allowDegradedNeural: Bool = false,
        reviewedFingerprint: String? = nil
    ) {
        guard isOpen, sending[turn] == nil, var conversation = conversations.first(where: { $0.id == id }),
              let index = conversation.turns.firstIndex(where: { $0.id == turn }),
              isModeAllowed(kind(of: conversation)) else { return }

        if conversation.isNear {
            if nearMode.route == nil, nearMode.hasKey == true, canAutoStart {
                startThen(in: id) { [weak self] in
                    self?.send(turn, in: id, allowDegradedNeural: allowDegradedNeural, reviewedFingerprint: reviewedFingerprint)
                }
                return
            }
            guard nearMode.sendBlock == nil, let route = nearMode.route else { return }
            let targetNearModel = resolvedNearModelID(for: conversation)
            if conversation.nearModel == nil { conversation.nearModel = targetNearModel }
            guard
                let shielded = prepareAndProtect(
                    turn, at: index, in: &conversation, allowDegradedNeural: allowDegradedNeural,
                    reviewedFingerprint: reviewedFingerprint)
            else { return }
            runSendTask(turn) {
                do {
                    let answer = try await self.nearMode.send(turn, in: shielded.wire, route: route, model: targetNearModel, restoreMap: shielded.map.isEmpty ? nil : shielded.map)
                    self.sentCloudReceipts[turn]?.nearProof = answer.proof
                    if let signature = answer.signature { self.sentCloudReceipts[turn]?.nearSignature = signature }
                    let modelMeta = self.nearMode.models.first { $0.id == targetNearModel } ?? NearModel.defaultCatalog.first { $0.id == targetNearModel }
                    let usage = CloudUsageReceipt.forNearCompletion(
                        promptTokens: answer.tokens?.input, answerTokens: answer.tokens?.output,
                        inputPerMillionUSD: modelMeta?.inputPricePerMillion.map { Decimal($0) },
                        outputPerMillionUSD: modelMeta?.outputPricePerMillion.map { Decimal($0) })
                    self.completeTurn(
                        turn, in: id, rawText: answer.text, restoreMap: shielded.map,
                        tokens: answer.tokens, nearSignature: answer.signature, nearProof: answer.proof, usage: usage
                    )
                } catch is CancellationError {
                    self.sent(turn, in: id, answer: nil, tokens: nil)
                } catch let error as NearStop {
                    if error.sent { self.applyUsageReceipt(.unresolvedNear(reason: error.kind.rawValue), for: turn) }
                    self.finish(turn, in: id, .failure(.near(error)))
                } catch {
                    let stop = NearStop(kind: .reply, sent: true, text: error.localizedDescription)
                    self.applyUsageReceipt(.unresolvedNear(reason: stop.kind.rawValue), for: turn)
                    self.finish(turn, in: id, .failure(.near(stop)))
                }
            }
            return
        }

        let mode = kind(of: conversation)
        if let approvedProvider {
            guard settings.payProvider == approvedProvider else {
                cloudComposerNotice = "The provider changed. Review the request again before sending."
                return
            }
            conversation.tokenProvider = approvedProvider.rawValue
        }
        if mode == .token, usesBoundlessBase(conversation), reviewedFingerprint == nil {
            openCloudReview(for: turn, in: id, allowDegradedNeural: allowDegradedNeural)
            return
        }
        let blockReason = sendBlock(conversation.turns[index], in: mode, for: conversation)
        let awaitingVeniceModels = mode == .token && activePayProvider(for: conversation) == .venice
            && conversation.venice == nil && veniceMode.newChat == nil && blockReason == "Loading Venice models…"
        guard blockReason == nil || awaitingVeniceModels else { return }

        if reviewedFingerprint == nil, conversation.turns[index].cloudProviderID == nil,
           let mismatch = providerSwitchNeeded(for: conversation, excluding: turn, approved: approvedProvider) {
            pendingProviderSwitch = PendingProviderSwitch(
                conversation: id, from: mismatch.from, to: mismatch.to,
                priorTurnCount: mismatch.priorTurns, action: .send(turn: turn))
            return
        }

        if mode == .v || (mode == .token && tokenUsesTor(for: conversation)) {
            if supervisor.phase != .running, canAutoStart {
                if mode == .token, !saveCloudRoute(at: index, in: &conversation, reviewed: reviewedFingerprint != nil) { return }
                startThen(in: id) { [weak self] in
                    self?.send(turn, in: id, approvedProvider: approvedProvider, allowDegradedNeural: allowDegradedNeural,
                               reviewedFingerprint: reviewedFingerprint)
                }
                return
            }
            guard supervisor.phase == .running else { return }
        }

        if mode == .token {
            let targetPay = approvedProvider ?? activePayProvider(for: conversation)
            switch targetPay {
            case .venice:
                if conversation.venice == nil {
                    guard let chatConfig = veniceMode.newChat else {
                        guard sendTasks[turn] == nil,
                              saveCloudRoute(at: index, in: &conversation, reviewed: reviewedFingerprint != nil) else { return }
                        sending[turn] = Sending(started: .now)
                        sendTasks[turn] = Task { [weak self] in
                            guard let self else { return }
                            await self.veniceMode.refreshModels()
                            self.sendTasks[turn] = nil
                            self.sending[turn] = nil
                            guard !Task.isCancelled, let latest = self.conversations.first(where: { $0.id == id }),
                                  self.activePayProvider(for: latest) == .venice else { return }
                            guard self.veniceMode.newChat != nil else {
                                let stop = self.veniceMode.listStop ?? VeniceStop(.failed, sent: false, "Venice lists no private models right now.")
                                self.finish(turn, in: id, .failure(.venice(stop))); return
                            }
                            self.send(turn, in: id, approvedProvider: approvedProvider,
                                      allowDegradedNeural: allowDegradedNeural, reviewedFingerprint: reviewedFingerprint)
                        }
                        return
                    }
                    conversation.venice = chatConfig
                }
                guard
                    let shielded = prepareAndProtect(
                        turn, at: index, in: &conversation, allowDegradedNeural: allowDegradedNeural,
                        reviewedFingerprint: reviewedFingerprint)
                else { return }
                dispatchVeniceSend(turn, in: id, wire: shielded.wire, restoreMap: shielded.map)
                return

            case .surplus:
                let chatConfig = conversation.surplus ?? surplusMode.newChat
                if conversation.surplus == nil { conversation.surplus = chatConfig }
                guard
                    let shielded = prepareAndProtect(
                        turn, at: index, in: &conversation, allowDegradedNeural: allowDegradedNeural,
                        reviewedFingerprint: reviewedFingerprint)
                else { return }
                let identity = identity(of: id)
                runSendTask(turn) {
                    do throws(SurplusStop) {
                        let answer = try await self.surplusMode.send(turn, in: shielded.wire, chat: chatConfig, identity: identity)
                        let tokens = Self.makeTokens(prompt: answer.promptTokens, answer: answer.answerTokens)
                        let matchedModel = self.surplusMode.models?.first { $0.id == chatConfig.model }
                        let usage = CloudUsageReceipt.forSurplusCompletion(
                            pays: chatConfig.pays, buyerCostMicro: answer.receipt.buyerCostMicro,
                            promptTokens: answer.promptTokens, answerTokens: answer.answerTokens,
                            inputPerMillionUSD: matchedModel?.inputPerMillion, outputPerMillionUSD: matchedModel?.outputPerMillion)
                        self.sentCloudReceipts[turn]?.surplusReceipt = answer.receipt
                        self.completeTurn(turn, in: id, rawText: answer.text, restoreMap: shielded.map, tokens: tokens, usage: usage, surplusReceipt: answer.receipt)
                    } catch {
                        let unresolved: CloudUsageReceipt? =
                            error.sent && error.walletPayment != .unsigned
                            ? .unresolvedSurplus(pays: chatConfig.pays, reason: error.kind.rawValue) : nil
                        if let unresolved { self.applyUsageReceipt(unresolved, for: turn) }
                        self.finish(turn, in: id, .failure(.surplus(error)), cloudUsage: unresolved)
                    }
                }
                return

            case .boundless:
                if usesBoundlessBase(conversation) {
                    guard let payments = basePayments, let payer = payments.payer, let reviewedFingerprint,
                          let model = cloudModelID(for: mode, conversation: conversation),
                          let shielded = prepareAndProtect(turn, at: index, in: &conversation,
                              allowDegradedNeural: allowDegradedNeural, reviewedFingerprint: reviewedFingerprint) else { return }
                    sendOnBase(turn, in: id, model: model, payer: payer, payments: payments, prepared: shielded.prepared,
                               map: shielded.map, allowDegradedNeural: allowDegradedNeural)
                    return
                }
                guard let deposits = wallet.deposits else { return }
                guard
                    let shielded = prepareAndProtect(
                        turn, at: index, in: &conversation, allowDegradedNeural: allowDegradedNeural,
                        reviewedFingerprint: reviewedFingerprint)
                else { return }
                let identity = identity(of: id), (model, exchange) = (wallet.model, wallet.exchange), attributeCloak = settings.boundlessAttribution
                runSendTask(turn) {
                    do throws(RemoteStop) {
                        let answer = try await Remote.sendWithReceipt(
                            turn, in: shielded.wire, model: model, identity: identity,
                            key: { try WalletKeychain.key() }, deposits: deposits, exchange: exchange, attributeCloak: attributeCloak)
                        let pricing = self.wallet.look?.models.first { $0.id == model }?.pricing
                        let usage = CloudUsageReceipt.forBoundlessCompletion(
                            voucherDeltaMicroUSD: answer.voucherDeltaMicroUSD,
                            promptTokens: answer.tokens?.input, answerTokens: answer.tokens?.output,
                            inputPerMillionUSD: pricing.map { Decimal($0.input) },
                            outputPerMillionUSD: pricing.map { Decimal($0.output) })
                        self.completeTurn(turn, in: id, rawText: answer.text, restoreMap: shielded.map, tokens: answer.tokens, usage: usage)
                    } catch {
                        if error.paymentUnconfirmed || error.code == .answerRefused {
                            self.applyUsageReceipt(.unresolvedBoundless(reason: error.code.rawValue), for: turn)
                        }
                        self.finish(turn, in: id, .failure(.tempo(error)))
                    }
                    await self.wallet.refresh()
                }
                return

            case .phala:
                let modelID = settings.compatModel(for: .phala), route = phalaMode.route
                guard
                    let shielded = prepareAndProtect(
                        turn, at: index, in: &conversation, allowDegradedNeural: allowDegradedNeural,
                        reviewedFingerprint: reviewedFingerprint)
                else { return }
                runSendTask(turn) {
                    do {
                        if let blk = self.phalaMode.sendBlock { throw NearStop(kind: .request, sent: false, text: blk) }
                        let body = try Self.compatRequestBody(from: shielded.wire, turn: turn, modelID: modelID, stream: nil)
                        guard let route else { throw NearStop(kind: .connect, sent: false, text: "Tor is not running") }
                        let answer = try await self.phalaMode.send(body, route: route)
                        let (rawText, tokens, _) = Self.parseCompatCompletion(answer.reply)
                        guard !rawText.isEmpty else { throw NearStop(kind: .reply, sent: true, text: "Phala's reply carried no text") }
                        let usage = CloudUsageReceipt.forProviderCompletion(
                            rail: "Phala account (API key)", promptTokens: tokens?.input, answerTokens: tokens?.output,
                            inputPerMillionUSD: self.phalaMode.selectedModel.inputPerMillion, outputPerMillionUSD: self.phalaMode.selectedModel.outputPerMillion)
                        self.sentCloudReceipts[turn]?.phala = answer.evidence
                        self.completeTurn(turn, in: id, rawText: rawText, restoreMap: shielded.map, tokens: tokens, usage: usage)
                    } catch {
                        let stop = error as? NearStop ?? NearStop(kind: .request, sent: false, text: error.localizedDescription)
                        if stop.sent { self.applyUsageReceipt(.unresolvedProvider(rail: "Phala account (API key)", reason: stop.kind.rawValue), for: turn) }
                        self.finish(turn, in: id, .failure(.phala(stop)))
                    }
                }
                return

            default:
                let provider = targetPay, modelID = settings.compatModel(for: provider)
                if provider == .pearl && modelID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    let msg = "Choose a Pearl model in Cloud → Pearl before sending."
                    finish(turn, in: id, .failure(.compat(provider: provider.shortTitle, message: msg, sent: false)))
                    return
                }
                let fk: SpendFundingKind = provider == .openGradientVerified ? .walletPayment : .accountCredit
                let rail = provider.macRoute.title
                guard
                    let shielded = prepareAndProtect(
                        turn, at: index, in: &conversation, allowDegradedNeural: allowDegradedNeural,
                        reviewedFingerprint: reviewedFingerprint)
                else { return }
                runSendTask(turn) {
                    var pearlHandle: PearlReservationHandle?
                    let pearlResidency = PearlResidency(rawValue: self.settings.pearlResidency) ?? .global
                    let pearlPosture = PearlStorePromptsPosture(rawValue: self.settings.pearlStorePrompts) ?? .unknownUserDeclared
                    let pearlViaTor = self.settings.pearlTor
                    let pearlHost: String = {
                        switch pearlResidency {
                        case .global: return "inference.pearlresearch.ai"
                        case .enterpriseEu: return "inference-eu.pearlresearch.ai"
                        case .enterpriseCustom:
                            return URL(string: self.settings.pearlCustomBaseURL)?.host() ?? "custom.pearl"
                        }
                    }()
                    let makePearlReceipt: (Tokens?, Int?, UInt64?, String, Bool, String) -> PearlUsageReceiptDTO = { toks, cached, cost, status, stopped, summary in
                        PearlUsageReceiptDTO(
                            residency: pearlResidency, endpointHost: pearlHost, modelId: modelID,
                            promptTokens: toks.map { UInt64(max(0, $0.input)) },
                            completionTokens: toks.map { UInt64(max(0, $0.output)) },
                            cachedPromptTokens: cached.map { UInt64(max(0, $0)) },
                            estimatedMicroUsd: cost, status: status, clientStopped: stopped,
                            storePromptsPosture: pearlPosture, viaTor: pearlViaTor, redactedSummary: summary
                        )
                    }
                    let finishCancelledPearl: () async -> Void = {
                        guard let handle = pearlHandle else { return }
                        let wasSent = handle.wasSent
                        let stopMsg = "Chat turn stopped via Pearl \(pearlResidency.shortBadge)"
                        let stopReceipt = wasSent ? makePearlReceipt(nil, nil, nil, "client_stopped", true, stopMsg) : nil
                        _ = await handle.settle(receipt: stopReceipt, sentToUpstream: wasSent)
                    }
                    do {
                        let reqData = try Self.compatRequestBody(from: shielded.wire, turn: turn, modelID: modelID, stream: false)
                        if provider == .pearl {
                            let estPrompt = max(1, (reqData.count + 3) / 4)
                            let meta = self.compatModels[.pearl]?.first { $0.id == modelID }
                            let estMicro: UInt64 = {
                                guard let inD = meta?.inputPerMillion, let outD = meta?.outputPerMillion else { return 50_000 }
                                let inCost = Door.safeMicroUSD(tokens: estPrompt, ratePerMillion: NSDecimalNumber(decimal: inD).doubleValue)
                                let outCost = Door.safeMicroUSD(tokens: 1_024, ratePerMillion: NSDecimalNumber(decimal: outD).doubleValue)
                                let (sum, ov) = inCost.addingReportingOverflow(outCost)
                                return ov ? .max : max(1, sum)
                            }()
                            do {
                                let (handle, _) = try await PearlReservationHandle.reserve(dataDir: Launch.layout.support.path, estimatedMicroUSD: estMicro)
                                pearlHandle = handle
                            } catch {
                                self.finish(turn, in: id, .failure(.compat(provider: provider.shortTitle, message: error.localizedDescription, sent: false)))
                                return
                            }
                        }
                        let activePearlHandle = pearlHandle
                        let (resData, evidenceNote) = try await AppDelegate.compatDoorHTTPWithEvidence(
                            route: provider.macRoute,
                            suffix: "/chat/completions",
                            method: "POST",
                            body: reqData,
                            onBeforeNetworkSend: { activePearlHandle?.markSent() }
                        )
                        guard !Task.isCancelled else {
                            await finishCancelledPearl()
                            self.sent(turn, in: id, answer: nil, tokens: nil)
                            return
                        }
                        if let evidenceNote {
                            self.sentCloudReceipts[turn]?.providerEvidenceNote = evidenceNote
                        } else if provider == .engy && self.settings.engyRequestTOPLOC {
                            self.sentCloudReceipts[turn]?.providerEvidenceNote = "TOPLOC proof was requested, but none was returned by Engy."
                        }
                        let (rawText, tokens, cachedTokens) = Self.parseCompatCompletion(resData)
                        guard !rawText.isEmpty else {
                            if let handle = pearlHandle {
                                _ = await handle.settle(receipt: makePearlReceipt(tokens, cachedTokens, nil, "failed", false, "Pearl returned an empty response"), sentToUpstream: true)
                            }
                            let unresolved = CloudUsageReceipt.unresolvedProvider(rail: rail, fundingKind: fk, reason: "empty_response")
                            self.applyUsageReceipt(unresolved, for: turn)
                            self.finish(turn, in: id, .failure(.compat(provider: provider.shortTitle, message: "\(provider.shortTitle) returned an empty response.", sent: true)), cloudUsage: unresolved)
                            return
                        }
                        let meta = self.compatModels[provider]?.first { $0.id == modelID }
                        let usage = CloudUsageReceipt.forProviderCompletion(
                            rail: rail,
                            fundingKind: fk,
                            promptTokens: tokens?.input,
                            answerTokens: tokens?.output,
                            cachedInputTokens: cachedTokens,
                            inputPerMillionUSD: meta?.inputPerMillion,
                            outputPerMillionUSD: meta?.outputPerMillion
                        )
                        if let handle = pearlHandle {
                            _ = await handle.settle(receipt: makePearlReceipt(tokens, cachedTokens, usage.computeValueMicroUSD, "completed", false, "Completed Chat turn via Pearl \(pearlResidency.shortBadge)"), sentToUpstream: true)
                        }
                        self.completeTurn(turn, in: id, rawText: rawText, restoreMap: shielded.map, tokens: tokens, usage: usage)
                    } catch is CancellationError {
                        await finishCancelledPearl()
                        self.sent(turn, in: id, answer: nil, tokens: nil)
                    } catch {
                        if Task.isCancelled {
                            await finishCancelledPearl()
                            self.sent(turn, in: id, answer: nil, tokens: nil)
                            return
                        }
                        let doorErr = error as? CloakDoor.Failure
                        let sent = doorErr.map { !Door.isDefinitePreChargeFailure($0) } ?? false
                        if let handle = pearlHandle {
                            let failReceipt = sent ? makePearlReceipt(nil, nil, nil, "failed", false, "Pearl Chat failure: \(doorErr?.message ?? error.localizedDescription)") : nil
                            _ = await handle.settle(receipt: failReceipt, sentToUpstream: sent)
                        }
                        let unresolved: CloudUsageReceipt? = sent ? .unresolvedProvider(rail: rail, fundingKind: fk, reason: doorErr?.code ?? "request_failed") : nil
                        if let unresolved { self.applyUsageReceipt(unresolved, for: turn) }
                        let msg = doorErr?.message ?? error.localizedDescription
                        self.finish(turn, in: id, .failure(.compat(provider: provider.shortTitle, message: msg, sent: sent)), cloudUsage: unresolved)
                    }
                }
                return
            }
        }

        guard
            let shielded = prepareAndProtect(
                turn, at: index, in: &conversation, allowDegradedNeural: allowDegradedNeural,
                reviewedFingerprint: reviewedFingerprint)
        else { return }
        let identity = identity(of: id)
        runSendTask(turn) {
            do throws(PayStop) {
                let answer = try await self.payer.sendWithReceipt(turn, in: shielded.wire, identity: identity)
                let rates = self.payer.prices?[answer.model]?.perMillion
                let usage = CloudUsageReceipt.forZkAPICompletion(
                    promptTokens: answer.tokens?.input, answerTokens: answer.tokens?.output,
                    inputPerMillionUSD: rates?.input, outputPerMillionUSD: rates?.output)
                self.completeTurn(turn, in: id, rawText: answer.text, restoreMap: shielded.map, tokens: answer.tokens, usage: usage)
            } catch {
                if [.providerFailed, .answerRefused, .timedOut, .ended].contains(error.code) {
                    self.applyUsageReceipt(.unresolvedZkAPI(reason: error.code.rawValue), for: turn)
                }
                self.finish(turn, in: id, .failure(.zkapi(error)))
            }
            self.payer.follow()
        }
    }

    private func sendOnBase(_ turn: UUID, in id: UUID, model: String, payer: String, payments: BoundlessMode,
                            prepared: PreparedCloudRequest, map: RedactionMap, allowDegradedNeural: Bool) {
        let network = payments.rail, identity = identity(of: id)
        let workKey = conversations.first(where: { $0.id == id })?.visaWorkKey
        let attempt = UUID()
        runSendTask(turn) {
            defer { self.boundlessPartial[turn] = nil }
            var nextSave = ContinuousClock.now
            var disclosed = false
            do {
                let messages = prepared.wireMessages.map { ["role": $0.role, "content": $0.content] }
                let bytes = try JSONSerialization.data(withJSONObject: [
                    "model": model, "messages": messages, "stream": true, "max_tokens": 1024,
                    "stream_options": ["include_usage": true]
                ], options: [.sortedKeys, .withoutEscapingSlashes])
                let call = BoundlessMode.Request(id: attempt, network: network, model: model, body: bytes, messages: prepared.wireMessages,
                    identity: identity, stream: true, reviewedPayer: payer, fingerprint: prepared.fingerprint, turnID: turn, app: nil,
                    current: {
                        guard self.isOpen, self.sending[turn] != nil,
                              let live = self.conversations.first(where: { $0.id == id }),
                              !self.isAgent(live), self.activePayProvider(for: live) == .boundless,
                              live.turns.contains(where: { $0.id == turn && $0.boundlessNetwork == network.rawValue }),
                              case .success(let check) = self.prepareCloudSend(turn, in: live, allowDegradedNeural: allowDegradedNeural)
                        else { return false }
                        return check.prepared.fingerprint == prepared.fingerprint
                    }, disclose: {
                        disclosed = true
                        self.recordSentReceipt(for: turn, prepared: prepared)
                    }, progress: { text in
                        let partial = self.restoreAnswer(text, turn: turn, using: map)
                        self.boundlessPartial[turn] = partial
                        // Save progress with the draft, never as a completed reply in the next prompt.
                        let now = ContinuousClock.now
                        if now >= nextSave, let i = self.conversations.firstIndex(where: { $0.id == id }),
                           let j = self.conversations[i].turns.firstIndex(where: { $0.id == turn }) {
                            nextSave = now.advanced(by: .seconds(2))
                            self.conversations[i].turns[j].interruptedAnswer = partial
                            self.saveConversationAsync(self.conversations[i])
                        }
                    }, sink: nil, visaWorkKey: workKey)
                let result = try await payments.send(call)
                self.completeTurn(turn, in: id, rawText: result.text, restoreMap: map, usage: result.receipt.usage)
            } catch let cancelled as BoundlessMode.PaymentCancelled {
                self.finish(turn, in: id, .failure(.boundlessCancelled))
                if cancelled.edit { self.editBaseRequest(turn, in: id, model: cancelled.model) }
            } catch {
                let receipt = payments.journal?.entries.first(where: { $0.id == attempt })
                let detail = (error as? BoundlessPayment.Failure)?.message
                    ?? (disclosed ? "The quote request stopped. Open Boundless to check activity." : "Couldn’t prepare a quote.")
                if let partial = self.boundlessPartial[turn], !partial.isEmpty,
                   var live = self.conversations.first(where: { $0.id == id }),
                   let index = live.turns.firstIndex(where: { $0.id == turn }) {
                    live.turns[index].interruptedAnswer = partial
                    self.update(live)
                }
                let reason = SendStop.Reason.compat(provider: "Boundless", message: detail, sent: disclosed)
                self.finish(turn, in: id, .failure(reason), cloudUsage: receipt?.dispatched == true ? receipt?.usage : nil)
            }
        }
    }

    private func runSendTask(_ turn: UUID, _ work: @escaping @MainActor () async -> Void) {
        sendTasks[turn] = Task { [weak self] in
            defer { self?.sendTasks[turn] = nil }
            await work()
        }
    }

    private func completeTurn(
        _ turn: UUID, in id: UUID, rawText: String, restoreMap: RedactionMap,
        tokens: Tokens? = nil, nearSignature: NearResponseSignature? = nil, nearProof: NearProof? = nil,
        usage: CloudUsageReceipt? = nil, surplusReceipt: SurplusTurnReceipt? = nil
    ) {
        if let usage { applyUsageReceipt(usage, for: turn) }
        let restored = restoreAnswer(rawText, turn: turn, using: restoreMap)
        finish(
            turn, in: id, .success(restored), tokens: tokens, nearSignature: nearSignature,
            nearProof: nearProof, cloudUsage: usage, surplusReceipt: surplusReceipt
        )
    }

    private static func makeTokens(prompt: Int?, answer: Int?) -> Tokens? {
        guard let prompt, let answer else { return nil }
        return Tokens(input: prompt, output: answer)
    }

    private static func compatRequestBody(from wire: Conversation, turn: UUID, modelID: String, stream: Bool?) throws -> Data {
        let msgs = CloudRequestInspector.wireMessages(from: wire, targetTurn: turn).map { ["role": $0.role, "content": $0.content] }
        var obj: [String: Any] = ["model": modelID, "messages": msgs]
        if let stream { obj["stream"] = stream }
        return try JSONSerialization.data(withJSONObject: obj)
    }

    private func saveCloudRoute(at index: Int, in conversation: inout Conversation, reviewed: Bool) -> Bool {
        let mode = kind(of: conversation)
        let prior = conversation.turns[index]
        let provider = mode == .token ? activePayProvider(for: conversation).rawValue : mode.rawValue
        let model = cloudModelID(for: mode, conversation: conversation)
        let network = mode == .token && usesBoundlessBase(conversation) ? boundlessRail(for: conversation).rawValue : nil
        let route = network != nil ? "boundless_x402" : provider
        if !reviewed, let previous = prior.cloudProviderID,
           previous != route || prior.boundlessNetwork != network || (prior.cloudModelID != nil && prior.cloudModelID != model) {
            openCloudReview(for: prior.id, in: conversation.id)
            cloudReviewStaleNotice = "The provider or model changed since the last attempt. Review it before sending."
            return false
        }
        if mode == .token {
            if let old = conversations.first(where: { $0.id == conversation.id })?.lastTokenProvider, old != provider {
                identities[conversation.id] = Self.newIdentity()
            }
            conversation.tokenProvider = provider
        }
        conversation.turns[index].cloudProviderID = route
        conversation.turns[index].boundlessNetwork = network
        conversation.turns[index].boundlessPayer = network == nil ? nil : basePayments?.payer
        conversation.turns[index].cloudModelID = model
        guard update(conversation) else {
            cloudComposerNotice = "Couldn’t save the provider and model. Nothing was sent. Save this chat and try again."
            return false
        }
        return true
    }

    private func prepareAndProtect(
        _ turn: UUID, at index: Int, in conversation: inout Conversation,
        allowDegradedNeural: Bool,
        reviewedFingerprint: String?
    ) -> (wire: Conversation, map: RedactionMap, prepared: PreparedCloudRequest)? {
        if index != conversation.turns.count - 1 {
            conversation.turns.append(conversation.turns.remove(at: index))
        }
        guard saveCloudRoute(at: conversation.turns.count - 1, in: &conversation, reviewed: reviewedFingerprint != nil),
              let shielded = protectCloudSend(turn, in: conversation, allowDegradedNeural: allowDegradedNeural,
                                              reviewedFingerprint: reviewedFingerprint) else { return nil }
        sending[turn] = Sending(started: .now)
        sendStops[turn] = nil
        if conversation.turns.last?.boundlessNetwork == nil {
            recordSentReceipt(for: turn, prepared: shielded.prepared)
        }
        return shielded
    }

    func applyUsageReceipt(_ usage: CloudUsageReceipt, for turn: UUID) {
        sentCloudReceipts[turn]?.usage = usage
        sentCloudReceipts[turn]?.spending = CloudSpendingSummary(method: usage.spendingSummaryMethod, detail: usage.note)
        if inspectingSentReceipt?.turnID == turn, let updated = sentCloudReceipts[turn] { inspectingSentReceipt = updated }
        if let convIndex = conversations.firstIndex(where: { $0.turns.contains(where: { $0.id == turn }) }),
           let turnIndex = conversations[convIndex].turns.firstIndex(where: { $0.id == turn }),
           conversations[convIndex].turns[turnIndex].cloudUsage != usage {
            conversations[convIndex].turns[turnIndex].cloudUsage = usage
            saveConversationAsync(conversations[convIndex])
        }
    }

    private func dispatchVeniceSend(_ turn: UUID, in id: UUID, wire: Conversation, restoreMap: RedactionMap) {
        let identity = identity(of: id)
        let pays = wire.venice?.pays ?? settings.venicePays
        let modelID = wire.venice?.model
        let cachedModel = modelID.flatMap { target in veniceMode.models?.first { $0.id == target } }
        let spendLedger = AppDelegate.current?.spendLedger
        let spendPolicy = AppSettings.spendPolicy(in: .standard)
        let estMaxMicroUSD: UInt64 = {
            let cap = spendPolicy.enabled ? min(spendPolicy.perCallLimitMicroUSD, 50_000) : 50_000
            guard let m = cachedModel else { return cap }
            let wireMsgs = CloudRequestInspector.wireMessages(from: wire, targetTurn: turn)
            let est = CloudCostEstimate.estimate(
                wireMessages: wireMsgs, inputPerMillionUSD: m.input, outputPerMillionUSD: m.output,
                fundingKind: pays == .key ? .accountCredit : .walletPayment
            )
            return max(1, est.estimatedReplyHighMicroUSD ?? cap)
        }()
        runSendTask(turn) { [weak self] in
            var reservationID: UUID?
            if let spendLedger {
                let net: PaymentNetwork.ID? = pays == .key ? nil : .base
                let quote = SpendQuote(
                    idempotencyKey: "chat-venice-\(turn.uuidString)-\(UUID().uuidString)",
                    service: "Chat · Venice",
                    provider: "venice",
                    network: net,
                    expectedChainID: net.map { PaymentNetwork.network(for: $0).chainID },
                    asset: pays == .key ? "Venice credits" : "USDC",
                    maxMicroUSD: estMaxMicroUSD,
                    leavesThisMac: restoreMap.isEmpty ? "Venice chat turn" : "Alias-shielded Venice chat turn",
                    fundingKind: pays == .key ? .accountCredit : .walletPayment
                )
                switch await spendLedger.authorize(quote, policy: spendPolicy) {
                case .approved(let resID): reservationID = resID
                case .idempotentReplay:
                    self?.finish(turn, in: id, .failure(.venice(VeniceStop(.failed, sent: false, "Duplicate Venice authorization."))))
                    return
                case .rejected(let reason):
                    await AppDelegate.current?.door.refreshSpendSnapshot()
                    self?.finish(turn, in: id, .failure(.venice(VeniceStop(.spendLimit, sent: false, reason.message))))
                    return
                }
            }
            guard let owner = self, !Task.isCancelled else {
                if let spendLedger, let resID = reservationID {
                    await spendLedger.release(reservationID: resID, failed: false)
                    await AppDelegate.current?.door.refreshSpendSnapshot()
                }
                self?.sent(turn, in: id, answer: nil, tokens: nil)
                return
            }
            let activeResID = reservationID
            let mapArg = restoreMap.isEmpty ? nil : restoreMap
            owner.veniceMode.send(turn, in: wire, identity: identity, restoreMap: mapArg) { [weak self] result in
                switch result {
                case .success(let answer):
                    let liveModel = modelID.flatMap { target in self?.veniceMode.models?.first { $0.id == target } }
                    let matchedModel = liveModel ?? cachedModel
                    let usage = CloudUsageReceipt.forVeniceCompletion(
                        pays: pays, usageCost: answer.usageCost,
                        promptTokens: answer.promptTokens, answerTokens: answer.answerTokens,
                        inputPerMillionUSD: matchedModel?.input, outputPerMillionUSD: matchedModel?.output
                    )
                    if let spendLedger, let activeResID {
                        Task {
                            if let actual = usage.computeValueMicroUSD {
                                await spendLedger.settle(
                                    reservationID: activeResID,
                                    actualMicroUSD: actual,
                                    costSource: usage.costSource == .reported ? .reported : .estimated,
                                    diemCreditsMicroUSD: usage.diemCreditsMicroUSD,
                                    usdCreditsMicroUSD: usage.usdCreditsMicroUSD
                                )
                            } else {
                                await spendLedger.markAmbiguous(reservationID: activeResID)
                            }
                            await AppDelegate.current?.door.refreshSpendSnapshot()
                        }
                    }
                    guard let self else { return }
                    let tokens = Self.makeTokens(prompt: answer.promptTokens, answer: answer.answerTokens)
                    self.completeTurn(turn, in: id, rawText: answer.text, restoreMap: restoreMap, tokens: tokens, usage: usage)
                case .failure(let stop):
                    let mayHaveCharged = !stop.isDefinitePreCharge
                    if let spendLedger, let activeResID {
                        Task {
                            if mayHaveCharged {
                                await spendLedger.markAmbiguous(reservationID: activeResID)
                            } else {
                                await spendLedger.release(reservationID: activeResID, failed: true)
                            }
                            await AppDelegate.current?.door.refreshSpendSnapshot()
                        }
                    }
                    guard let self else { return }
                    if mayHaveCharged { self.applyUsageReceipt(.unresolvedVenice(pays: pays, reason: stop.kind.title), for: turn) }
                    self.finish(turn, in: id, .failure(.venice(stop)))
                }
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
        tokens: Tokens? = nil, nearSignature: NearResponseSignature? = nil, nearProof: NearProof? = nil,
        cloudUsage: CloudUsageReceipt? = nil, surplusReceipt: SurplusTurnReceipt? = nil
    ) {
        if case .failure(let reason) = result {
            logger.error("a send stopped: \(reason.code, privacy: .public) \(reason.detail, privacy: .private)")
            if !reason.mayHaveGone { sentCloudReceipts.removeValue(forKey: turn) }
            if Self.shouldRotateTorIdentity(for: reason) { identities[id] = Self.newIdentity() }
            if conversations.contains(where: { $0.id == id }) { sendStops[turn] = SendStop(reason: reason) }
        }
        sent(
            turn, in: id, answer: try? result.get(), tokens: tokens, nearSignature: nearSignature,
            nearProof: nearProof, cloudUsage: cloudUsage ?? sentCloudReceipts[turn]?.usage, surplusReceipt: surplusReceipt
        )
    }

    private static func shouldRotateTorIdentity(for reason: SendStop.Reason) -> Bool {
        switch reason {
        case .venice(let s): [.unreachable, .failed, .torExitBlocked].contains(s.kind)
        case .surplus(let s): [.unreachable, .failed, .torExitBlocked].contains(s.kind)
        case .tempo(let s): [.torDown, .torExitBlocked, .failed].contains(s.code)
        case .zkapi(let s): [.torDown, .providerFailed, .timedOut, .ended, .failed].contains(s.code)
        case .near, .phala, .compat, .boundlessCancelled, .secretBlocked, .neuralPIIBlocked: false
        }
    }

    static func parseCompatCompletion(_ data: Data) -> (String, Tokens?, Int?) {
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return ("", nil, nil) }
        var text = ""
        if let choices = root["choices"] as? [[String: Any]], let first = choices.first {
            if let msg = first["message"] as? [String: Any] {
                if let s = msg["content"] as? String { text = s }
                else if let parts = msg["content"] as? [[String: Any]] { text = parts.compactMap { $0["text"] as? String }.joined() }
            } else if let t = first["text"] as? String { text = t }
        } else if let t = root["text"] as? String { text = t }
        var tokens: Tokens? = nil
        var cachedTokens: Int? = nil
        if let u = root["usage"] as? [String: Any] {
            if let i = (u["prompt_tokens"] as? NSNumber)?.intValue, let o = (u["completion_tokens"] as? NSNumber)?.intValue {
                tokens = Tokens(input: i, output: o)
            }
            let details = u["prompt_tokens_details"] as? [String: Any]
            cachedTokens = (details?["cached_tokens"] as? NSNumber)?.intValue
                ?? (u["cache_read_input_tokens"] as? NSNumber)?.intValue
                ?? (u["input_cache_read"] as? NSNumber)?.intValue
        }
        return (text, tokens, cachedTokens)
    }

    private func sent(
        _ turn: UUID, in id: UUID, answer: String?, tokens: Tokens?,
        nearSignature: NearResponseSignature? = nil, nearProof: NearProof? = nil, cloudUsage: CloudUsageReceipt? = nil,
        surplusReceipt: SurplusTurnReceipt? = nil
    ) {
        if let presses = sending[turn]?.presses, presses > 1 { sending[turn]?.presses -= 1 } else { sending[turn] = nil }
        guard var conversation = conversations.first(where: { $0.id == id }),
              let index = conversation.turns.firstIndex(where: { $0.id == turn }) else { return }
        guard let answer else {
            if let cloudUsage {
                conversation.turns[index].cloudUsage = cloudUsage
                if conversation.turns[index].boundlessNetwork == nil { conversation.turns[index].answeredAt = .now }
                update(conversation)
            }
            return
        }
        conversation.turns[index].answer = answer
        conversation.turns[index].interruptedAnswer = nil
        conversation.turns[index].tokens = tokens
        conversation.turns[index].nearSignature = nearSignature
        conversation.turns[index].nearProof = nearProof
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
