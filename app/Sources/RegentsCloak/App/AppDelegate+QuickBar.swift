import AppKit
import CloakChat
import CloakDoor
import CloakSupervisor
import os

/// The Quick Bar and its answers.
extension AppDelegate {
    private var recommendedChatDownload: ModelDownload? {
        let chatDownloads = downloads.filter { !$0.rewords }
        return chatDownloads.first(where: { $0.fits && $0.model.engine == .vmlx })
            ?? chatDownloads.first(where: \.fits) ?? chatDownloads.first
    }

    private func readyQuickBarCloudProvider() -> String? {
        let settings = AppSettings.standard
        guard settings.securityProfile.allowsAnyCloud else { return nil }
        let nearReady = settings.securityProfile.allowsNear && nearMode.sendBlock == nil
        let tokenBase = settings.securityProfile.allowsTokenInference && (!settings.tokenTor || supervisor.phase == .running)
        let veniceReady = tokenBase && (madeChat?.veniceMode).map {
            settings.venicePays == .key ? $0.isKeyRouteAvailable() : $0.presence.address != nil
        } == true
        let surplusReady = tokenBase && madeChat?.surplusMode.isReadyForSending == true
        let order: [(String, Bool)] = if settings.doorPayment == .near {
            [("NEAR AI", nearReady), ("Venice", veniceReady), ("Surplus", surplusReady)]
        } else if settings.doorPayment == .surplus || settings.payProvider == .surplus {
            [("Surplus", surplusReady), ("Venice", veniceReady), ("NEAR AI", nearReady)]
        } else {
            [("Venice", veniceReady), ("Surplus", surplusReady), ("NEAR AI", nearReady)]
        }
        return order.first(where: \.1)?.0
    }

    private static func extractOpenAIReply(from data: Data) -> String? {
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let message = ((root["choices"] as? [[String: Any]])?.first)?["message"] as? [String: Any] else { return nil }
        if let content = message["content"] as? String { return content.trimmingCharacters(in: .whitespacesAndNewlines) }
        if let parts = message["content"] as? [[String: Any]] {
            return parts.compactMap { $0["text"] as? String }.joined().trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return nil
    }

    private func quickBarExchange(useTor: Bool) -> Exchange {
        { [unowned self] request, keep in
            useTor
                ? try await self.supervisor.exchange(request: request, keep: keep)
                : try await self.supervisor.exchangeDirect(request: request, keep: keep)
        }
    }

    func makeQuickPrompt() -> QuickPrompt {
        QuickPrompt(
            settings: .standard,
            capabilities: { [unowned self] in
                let chatDownloads = self.downloads.filter { !$0.rewords }
                let appleFMReady = AppSettings.standard.localUseAppleFoundationModels && AppleFoundationEngine.currentStatus().isAvailable
                let hasLocal = appleFMReady || chatDownloads.contains { $0.state == .installed } || AppSettings.externalLocalSelection(in: .standard) != nil
                let recTitle = self.recommendedChatDownload.map { LocalModelCatalog.builtInRecord(for: $0.model.name)?.name ?? $0.model.name } ?? "Inkling 2 Mini"
                if AppSettings.standard.securityProfile.allowsNear && self.nearMode.hasKey == nil {
                    Task { try? await self.nearMode.find() }
                }
                let pinnedSet = Set(AppSettings.standard.pinnedLocalModels)
                let installedOpts = chatDownloads.filter { $0.state == .installed }.map {
                    QuickBarLocalModelOption(id: $0.model.name, label: $0.model.label, pinned: pinnedSet.contains($0.model.name))
                }
                return QuickBarCapabilities(
                    hasLocalModel: hasLocal, isDownloadingLocalModel: chatDownloads.contains { $0.isUnderWay },
                    recommendedLocalModelTitle: recTitle, privateCloudProvider: self.readyQuickBarCloudProvider(),
                    appleFoundationReady: appleFMReady, localModels: installedOpts,
                    selectedLocalModelID: AppSettings.standard.answerModel ?? installedOpts.first?.id)
            },
            startRecommendedDownload: { [unowned self] in self.recommendedChatDownload?.start() },
            openLocalModels: { [unowned self] in self.showLocalModelsSettings(.models) },
            instantAnswer: { [unowned self] text, route, onStage, onPartial in
                switch route {
                case .local:
                    if AppSettings.standard.localUseAppleFoundationModels && AppleFoundationEngine.currentStatus().isAvailable {
                        onStage(.answering)
                        let reply = try await AppleFoundationEngine.answerPrompt(text, onPartial: onPartial)
                        return QuickBarAnswer(text: reply, route: .local, providerLabel: AppleFoundationEngine.displayLabel, scrubbedSecretCount: 0)
                    }
                    if let ext = AppSettings.externalLocalSelection(in: .standard) {
                        onStage(.answering)
                        let reqPayload: [String: Any] = ["model": ext.modelID, "messages": [["role": "user", "content": text]], "stream": false]
                        let reqBody = try JSONSerialization.data(withJSONObject: reqPayload, options: [.withoutEscapingSlashes])
                        let responseData = try await LocalServerDiscovery.complete(baseURL: ext.baseURL, modelID: ext.modelID, body: reqBody)
                        guard let reply = Self.extractOpenAIReply(from: responseData), !reply.isEmpty else {
                            throw LocalServerDiscovery.DiscoveryError.unreachable("\(ext.serverName) returned an empty reply.")
                        }
                        return QuickBarAnswer(text: reply, route: .local, providerLabel: ext.serverName, scrubbedSecretCount: 0)
                    }
                    let installed = self.downloads.filter { !$0.rewords && $0.state == .installed }
                    guard let model = installed.first(where: { $0.model.name == AppSettings.standard.answerModel })?.model ?? installed.first?.model else { return nil }
                    let answer = try await self.supervisor.answer([.user(text)], with: model, reasoningEffort: .fast, onStage: onStage, onPartial: onPartial)
                    return QuickBarAnswer(text: answer.text, route: .local, providerLabel: nil, scrubbedSecretCount: 0)

                case .privateCloud:
                    let settings = AppSettings.standard
                    guard settings.securityProfile.allowsAnyCloud, let provider = self.readyQuickBarCloudProvider() else {
                        throw LocalServerDiscovery.DiscoveryError.unreachable("Private Cloud is unavailable with the '\(settings.securityProfile.title)' security profile.")
                    }
                    let privacyPolicy = AppSettings.doorPrivacyPolicy(in: .standard)
                    let initialData = try JSONSerialization.data(withJSONObject: ["messages": [["role": "user", "content": text]], "stream": false], options: [.withoutEscapingSlashes])
                    if privacyPolicy.blockSecrets {
                        let findings = PrivacyShield.scanRequestJSONForSecrets(initialData)
                        if !findings.isEmpty { throw LocalServerDiscovery.DiscoveryError.unreachable(CloudRequestInspector.secretBlockedMessage(kinds: findings.map(\.kind))) }
                    }
                    var redactionMap = RedactionMap(), outgoingText = text
                    if privacyPolicy.maskEntities {
                        var degraded: String?
                        let detector = privacyPolicy.neuralPII ? NeuralPIIManager.shared.detector : nil
                        outgoingText = try redactionMap.maskStrict(text, privateTerms: privacyPolicy.privateTerms, neuralDetector: detector, failurePolicy: privacyPolicy.neuralPIIFailurePolicy, degradedReason: &degraded).masked
                    }
                    let payload: [String: Any] = ["messages": [["role": "user", "content": outgoingText]], "stream": false]
                    let spendLedger = self.spendLedger, spendPolicy = AppSettings.spendPolicy(in: .standard)
                    let providerSlug = provider == "NEAR AI" ? "near" : (provider == "Surplus" ? "surplus" : "venice")
                    let isAccountCredit = provider == "NEAR AI" || (provider == "Venice" && settings.venicePays == .key) || (provider == "Surplus" && settings.surplusPays == .key)
                    let networkID: PaymentNetwork.ID? = isAccountCredit ? nil : .base, spec = networkID.map(PaymentNetwork.network(for:))
                    let effectiveSurplusCap = SurplusMode.effectiveTurnCapMicroUSD(surplusMaxTurnMicroUSD: settings.surplusMaxTurnMicroUSD, spendPolicy: spendPolicy)
                    let baseEst: UInt64 = spendPolicy.enabled ? min(spendPolicy.perCallLimitMicroUSD, 50_000) : 50_000, estMaxMicroUSD: UInt64 = provider == "Surplus" ? min(baseEst, effectiveSurplusCap) : baseEst
                    let preSnap: SpendSnapshot? = (provider == "Surplus" && spendPolicy.enabled) ? await spendLedger.snapshot() : nil
                    let quote = SpendQuote(
                        idempotencyKey: "quickbar-\(UUID().uuidString)", appID: nil, service: "Quick Bar · \(provider)", provider: providerSlug,
                        network: networkID, expectedChainID: spec?.chainID, asset: isAccountCredit ? "\(provider) credits" : (spec?.stableAsset ?? "USDC"),
                        maxMicroUSD: estMaxMicroUSD, leavesThisMac: privacyPolicy.maskEntities ? "Alias-shielded Quick Bar prompt" : "Quick Bar prompt",
                        fundingKind: isAccountCredit ? .accountCredit : .walletPayment)
                    let reservationID: UUID
                    switch await spendLedger.authorize(quote, policy: spendPolicy) {
                    case .approved(let id): reservationID = id
                    case .idempotentReplay: throw LocalServerDiscovery.DiscoveryError.unreachable("Quick Bar payment authorization was already settled.")
                    case .rejected(let reason): throw LocalServerDiscovery.DiscoveryError.unreachable(reason.message)
                    }
                    var surplusCap = effectiveSurplusCap
                    if let preSnap, spendPolicy.enabled {
                        surplusCap = min(surplusCap, preSnap.remainingTodayMicroUSD(limit: spendPolicy.dailyLimitMicroUSD))
                        if let m = spendPolicy.monthlyLimitMicroUSD { surplusCap = min(surplusCap, preSnap.remainingThisMonthMicroUSD(limit: m)) }
                    }
                    let responseData: Data, usageReceipt: CloudUsageReceipt?
                    do {
                        (responseData, usageReceipt) = try await self.completeQuickBarCloud(provider: provider, payload: payload, settings: settings, surplusMaxTurnCapMicroUSD: surplusCap, spendPolicy: spendPolicy)
                    } catch {
                        let preCharge = (error as? NearStop).map { !$0.sent } ?? (error as? VeniceStop).map { !$0.sent } ?? (error as? SurplusStop).map { !$0.sent } ?? false
                        if preCharge { await spendLedger.release(reservationID: reservationID, failed: true) } else { await spendLedger.markAmbiguous(reservationID: reservationID) }
                        await self.door.refreshSpendSnapshot(); throw error
                    }
                    if let actual = usageReceipt?.computeValueMicroUSD {
                        await spendLedger.settle(reservationID: reservationID, actualMicroUSD: actual, costSource: usageReceipt?.costSource == .reported ? .reported : .estimated)
                    } else { await spendLedger.markAmbiguous(reservationID: reservationID) }
                    await self.door.refreshSpendSnapshot()
                    let restoredData = redactionMap.isEmpty ? responseData : PrivacyShield.restoreCompletionJSON(responseData, map: redactionMap).data
                    guard let reply = Self.extractOpenAIReply(from: restoredData), !reply.isEmpty else {
                        throw LocalServerDiscovery.DiscoveryError.unreachable("\(provider) returned an empty reply.")
                    }
                    return QuickBarAnswer(text: reply, route: .privateCloud, providerLabel: provider, scrubbedSecretCount: 0, usage: usageReceipt)
                }
            },
            hand: { [unowned self] text in conversations.compose(text); showChat() })
    }

    private func completeQuickBarCloud(provider: String, payload: [String: Any], settings: AppSettings, surplusMaxTurnCapMicroUSD: UInt64, spendPolicy: SpendPolicy) async throws -> (Data, CloudUsageReceipt?) {
        if provider == "NEAR AI" {
            let nearRoute: NearRoute
            if settings.nearTor {
                guard let socket = supervisor.torSocket else {
                    throw LocalServerDiscovery.DiscoveryError.unreachable("Start Cloak to route NEAR AI through Tor.")
                }
                nearRoute = .tor(socket: socket, service: Chat.newIdentity(), intel: Chat.newIdentity())
            } else { nearRoute = .direct }
            let defaultModel = settings.nearModel
            let body = try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
            let responseData: Data
            do throws(NearStop) {
                responseData = try await near.complete(
                    defaultModel: defaultModel, allowedModels: nearMode.allowedModelIDs, route: nearRoute,
                    proofAge: settings.proofFreshness, key: { try NearKeychain.key() }, body: body, requireSignature: settings.nearRequireSignature)
                nearMode.noteKeyVerified()
            } catch {
                if error.kind == .key { nearMode.noteKeyRejected() }
                throw error
            }
            let tokens = Remote.parseTokens(from: responseData)
            let nearModel = nearMode.models.first { $0.id == defaultModel } ?? NearModel.defaultCatalog.first { $0.id == defaultModel }
            return (responseData, CloudUsageReceipt.forNearCompletion(
                promptTokens: tokens?.input, answerTokens: tokens?.output,
                inputPerMillionUSD: nearModel?.inputPricePerMillion.map { Decimal($0) },
                outputPerMillionUSD: nearModel?.outputPricePerMillion.map { Decimal($0) }))
        }

        let useTor = settings.tokenTor, identity = Chat.newIdentity(), exchange = quickBarExchange(useTor: useTor)
        if provider == "Surplus" {
            let transport = Remote.surplusTransport(identity: identity) {
                useTor ? try await self.supervisor.surplus($0) : try await self.supervisor.surplusDirect($0)
            }
            let capMicro = min(surplusMaxTurnCapMicroUSD, spendPolicy.enabled ? min(settings.surplusMaxTurnMicroUSD, spendPolicy.perCallLimitMicroUSD) : settings.surplusMaxTurnMicroUSD)
            let auth: SurplusAuth
            var allowanceMicro: UInt64 = 0, walletAddress: String?, beforeFunds: Amount?
            switch settings.surplusPays {
            case .key: auth = .key(try ProviderKeychain.surplus.key())
            case .wallet:
                if let existingGuard = settings.surplusUncertainPayment, existingGuard.expiresAt > .now {
                    throw SurplusStop(.uncertainPaymentPending, sent: false, "Earlier signed Surplus payment is still pending verification.")
                }
                guard let address = try await SurplusWalletKeychain.address() else {
                    throw LocalServerDiscovery.DiscoveryError.unreachable("Create and fund your Surplus Base USDC wallet in Settings → Cloud → Surplus first.")
                }
                walletAddress = address
                if let status = try? await Remote.surplusPermit2Status(address: address, exchange: exchange) {
                    allowanceMicro = status.permit2Allowance.units; beforeFunds = status.usdcBalance
                }
                auth = .wallet(
                    Remote.veniceSigner(address: address, key: { try SurplusWalletKeychain.key() }, exchange: exchange),
                    permit2Typed: { try await Remote.surplusPermit2Typed($0, key: { try SurplusWalletKeychain.key() }, exchange: exchange) })
            }
            let modelID = settings.surplusModel?.id.trimmingCharacters(in: .whitespacesAndNewlines)
            let chosenModel = (modelID?.isEmpty == false ? modelID! : Surplus.defaultModelID)
            var surplusBody = payload; surplusBody["model"] = chosenModel
            let surplusData = try JSONSerialization.data(withJSONObject: surplusBody, options: [.withoutEscapingSlashes])
            let chatConfig = SurplusChat(
                model: chosenModel, pays: settings.surplusPays, privacyLevel: settings.surplusPrivacyLevel,
                requireZDR: settings.surplusRequireZDR, trustedOnly: settings.surplusTrustedOnly, routeObjective: settings.surplusRouteObjective)
            let catalog = try? await Surplus.providers(transport: transport)
            let signedFlag = OSAllocatedUnfairLock(initialState: false)
            let surplusResult: (data: Data, receipt: SurplusTurnReceipt)
            do {
                surplusResult = try await Surplus(auth: auth, transport: transport).complete(
                    body: surplusData, chat: chatConfig, providers: catalog, maxTurnCapMicroUSD: capMicro,
                    spendPolicy: spendPolicy, preferPermit2Upto: settings.surplusPreferExactUsage && allowanceMicro > 0, permit2AllowanceMicroUSD: allowanceMicro,
                    onSigning: { terms in
                        signedFlag.withLock { $0 = true }
                        await MainActor.run {
                            settings.surplusUncertainPayment = SurplusPaymentGuard(
                                address: walletAddress, amount: terms.amount, beforeUsdc: beforeFunds, submittedAt: .now,
                                timeoutSeconds: terms.maxTimeoutSeconds, scheme: terms.scheme, nonce: terms.signedNonce)
                        }
                    })
                if signedFlag.withLock({ $0 }) { settings.surplusUncertainPayment = nil }
            } catch {
                if signedFlag.withLock({ $0 }) {
                    switch error.kind {
                    case .badKey, .noFunds, .zdrUnavailable, .privacyLevelUnavailable, .modelGone, .notUSDC, .exceedsTurnSpendCap, .networkNotAllowed, .permit2AllowanceRequired:
                        settings.surplusUncertainPayment = nil
                    default: break
                    }
                }
                throw error
            }
            let tokens = Remote.parseTokens(from: surplusResult.data), matchedModel = madeChat?.surplusMode.models?.first { $0.id == chosenModel }
            let receipt = CloudUsageReceipt.forSurplusCompletion(pays: settings.surplusPays, buyerCostMicro: surplusResult.receipt.buyerCostMicro, promptTokens: tokens?.input, answerTokens: tokens?.output, inputPerMillionUSD: matchedModel?.inputPerMillion, outputPerMillionUSD: matchedModel?.outputPerMillion)
            return (surplusResult.data, receipt)
        }

        let transport = Remote.veniceTransport(identity: identity) {
            useTor ? try await self.supervisor.venice($0) : try await self.supervisor.veniceDirect($0)
        }
        let auth: VeniceAuth
        switch settings.venicePays {
        case .key: auth = .key(try ProviderKeychain.venice.key())
        case .wallet:
            guard let address = try await VeniceWalletKeychain.address() else {
                throw LocalServerDiscovery.DiscoveryError.unreachable("Create and fund your Venice Base USDC wallet in Funds first.")
            }
            auth = .wallet(Remote.veniceSigner(address: address, key: { try VeniceWalletKeychain.key() }, exchange: exchange))
        }
        var veniceBody = payload
        let preferredModelID = settings.veniceModel?.id.trimmingCharacters(in: .whitespacesAndNewlines)
        if let preferred = preferredModelID, !preferred.isEmpty { veniceBody["model"] = preferred }
        let veniceData = try JSONSerialization.data(withJSONObject: veniceBody, options: [.withoutEscapingSlashes])
        let responseData = try await Venice(auth: auth, transport: transport).complete(body: veniceData)
        let tokens = Remote.parseTokens(from: responseData)
        let matchedModel = preferredModelID.flatMap { id in madeChat?.veniceMode.models?.first { $0.id == id } }
        let usage = CloudUsageReceipt.forVeniceCompletion(
            pays: settings.venicePays, usageCost: VeniceCost.parse(fromCompletionJSON: responseData),
            promptTokens: tokens?.input, answerTokens: tokens?.output,
            inputPerMillionUSD: matchedModel?.input, outputPerMillionUSD: matchedModel?.output)
        if settings.venicePays == .key { Task { await self.madeChat?.veniceMode.refreshKeyAccount() } }
        else { Task { await self.madeChat?.veniceMode.refreshBalances() } }
        return (responseData, usage)
    }
}
