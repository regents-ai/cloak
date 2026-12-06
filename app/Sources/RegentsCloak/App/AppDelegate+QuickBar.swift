import AppKit
import CloakChat
import CloakSupervisor

/// The Quick Bar and its answers.
extension AppDelegate {
    private var recommendedChatDownload: ModelDownload? {
        let chatDownloads = downloads.filter { !$0.rewords }
        return chatDownloads.first(where: { $0.fits && $0.model.engine == .vmlx })
            ?? chatDownloads.first(where: \.fits)
            ?? chatDownloads.first
    }

    private func readyQuickBarCloudProvider() -> String? {
        let settings = AppSettings.standard
        guard settings.securityProfile.allowsAnyCloud else { return nil }
        let nearReady = settings.securityProfile.allowsNear && nearMode.sendBlock == nil
        let veniceReady: Bool = {
            guard settings.securityProfile.allowsTokenInference else { return false }
            guard !settings.tokenTor || supervisor.phase == .running else { return false }
            guard let vm = madeChat?.veniceMode else { return false }
            switch settings.venicePays {
            case .key: return vm.isKeyRouteAvailable()
            case .wallet: return vm.presence.address != nil
            }
        }()
        let surplusReady: Bool = {
            guard settings.securityProfile.allowsTokenInference else { return false }
            guard !settings.tokenTor || supervisor.phase == .running else { return false }
            guard let sm = madeChat?.surplusMode else { return false }
            return sm.isReadyForSending
        }()
        if settings.doorPayment == .near {
            if nearReady { return "NEAR AI" }
            if veniceReady { return "Venice" }
            if surplusReady { return "Surplus" }
        } else if settings.doorPayment == .surplus || settings.payProvider == .surplus {
            if surplusReady { return "Surplus" }
            if veniceReady { return "Venice" }
            if nearReady { return "NEAR AI" }
        } else {
            if veniceReady { return "Venice" }
            if surplusReady { return "Surplus" }
            if nearReady { return "NEAR AI" }
        }
        return nil
    }

    private static func extractOpenAIReply(from data: Data) -> String? {
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let choices = root["choices"] as? [[String: Any]],
              let first = choices.first,
              let message = first["message"] as? [String: Any]
        else { return nil }
        if let content = message["content"] as? String {
            return content.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        if let parts = message["content"] as? [[String: Any]] {
            let joined = parts.compactMap { $0["text"] as? String }.joined()
            return joined.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return nil
    }

    func makeQuickPrompt() -> QuickPrompt {
        QuickPrompt(
            settings: .standard,
            capabilities: { [unowned self] in
                let chatDownloads = self.downloads.filter { !$0.rewords }
                let appleFMReady = AppSettings.standard.localUseAppleFoundationModels
                    && AppleFoundationEngine.currentStatus().isAvailable
                let hasLocal = appleFMReady
                    || chatDownloads.contains { $0.state == .installed }
                    || AppSettings.externalLocalSelection(in: .standard) != nil
                let isDownloading = chatDownloads.contains { $0.isUnderWay }
                let recTitle = self.recommendedChatDownload.map {
                    LocalModelCatalog.builtInRecord(for: $0.model.name)?.name ?? $0.model.name
                } ?? "Inkling 2 Mini"
                if AppSettings.standard.securityProfile.allowsNear && self.nearMode.hasKey == nil {
                    Task { try? await self.nearMode.find() }
                }
                return QuickBarCapabilities(
                    hasLocalModel: hasLocal,
                    isDownloadingLocalModel: isDownloading,
                    recommendedLocalModelTitle: recTitle,
                    privateCloudProvider: self.readyQuickBarCloudProvider(),
                    appleFoundationReady: appleFMReady
                )
            },
            startRecommendedDownload: { [unowned self] in
                self.recommendedChatDownload?.start()
            },
            openLocalModels: { [unowned self] in
                self.showLocalModelsSettings(.models)
            },
            instantAnswer: { [unowned self] text, route, onStage, onPartial in
                switch route {
                case .local:
                    if AppSettings.standard.localUseAppleFoundationModels
                        && AppleFoundationEngine.currentStatus().isAvailable
                    {
                        onStage(.answering)
                        let reply = try await AppleFoundationEngine.answerPrompt(text, onPartial: onPartial)
                        return QuickBarAnswer(
                            text: reply,
                            route: .local,
                            providerLabel: AppleFoundationEngine.displayLabel,
                            scrubbedSecretCount: 0
                        )
                    }
                    let installed = self.downloads.filter { !$0.rewords && $0.state == .installed }
                    let preferredName = AppSettings.standard.answerModel
                    let chosen = installed.first { $0.model.name == preferredName }?.model ?? installed.first?.model
                    guard let model = chosen else { return nil }
                    let answer = try await self.supervisor.answer(
                        [.user(text)],
                        with: model,
                        reasoningEffort: .fast,
                        onStage: onStage,
                        onPartial: onPartial
                    )
                    return QuickBarAnswer(text: answer.text, route: .local, providerLabel: nil, scrubbedSecretCount: 0)

                case .privateCloud:
                    let settings = AppSettings.standard
                    guard settings.securityProfile.allowsAnyCloud,
                          let provider = self.readyQuickBarCloudProvider()
                    else {
                        throw LocalServerDiscovery.DiscoveryError.unreachable(
                            "Private Cloud is unavailable with the '\(settings.securityProfile.title)' security profile."
                        )
                    }
                    let payload: [String: Any] = [
                        "messages": [["role": "user", "content": text]],
                        "stream": false,
                    ]
                    let body = try JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
                    let responseData: Data
                    let usageReceipt: CloudUsageReceipt?
                    if provider == "NEAR AI" {
                        let nearRoute: NearRoute
                        if settings.nearTor {
                            guard let socket = self.supervisor.torSocket else {
                                throw LocalServerDiscovery.DiscoveryError.unreachable("Start Cloak to route NEAR AI through Tor.")
                            }
                            nearRoute = .tor(socket: socket, near: Chat.newIdentity(), intel: Chat.newIdentity())
                        } else {
                            nearRoute = .direct
                        }
                        let near = self.near
                        let defaultModel = settings.nearModel
                        let allowedModels = self.nearMode.allowedModelIDs
                        let proofAge = settings.proofFreshness
                        let requireSignature = settings.nearRequireSignature
                        do throws(NearStop) {
                            responseData = try await near.complete(
                                defaultModel: defaultModel,
                                allowedModels: allowedModels,
                                route: nearRoute,
                                proofAge: proofAge,
                                key: { try NearKeychain.key() },
                                body: body,
                                requireSignature: requireSignature
                            )
                            self.nearMode.noteKeyVerified()
                        } catch {
                            if error.kind == .key {
                                self.nearMode.noteKeyRejected()
                            }
                            throw error
                        }
                        let tokens = Remote.parseTokens(from: responseData)
                        let nearModel = self.nearMode.models.first(where: { $0.id == defaultModel })
                            ?? NearModel.defaultCatalog.first(where: { $0.id == defaultModel })
                        usageReceipt = CloudUsageReceipt.forNearCompletion(
                            promptTokens: tokens?.input,
                            answerTokens: tokens?.output,
                            inputPerMillionUSD: nearModel?.inputPricePerMillion.map { Decimal($0) },
                            outputPerMillionUSD: nearModel?.outputPricePerMillion.map { Decimal($0) })
                    } else if provider == "Surplus" {
                        let useTor = settings.tokenTor
                        let identity = Chat.newIdentity()
                        let exchange: Exchange = { request, keep in
                            if useTor {
                                try await self.supervisor.exchange(request: request, keep: keep)
                            } else {
                                try await self.supervisor.exchangeDirect(request: request, keep: keep)
                            }
                        }
                        let transport = Remote.surplusTransport(identity: identity) {
                            if useTor {
                                try await self.supervisor.surplus($0)
                            } else {
                                try await self.supervisor.surplusDirect($0)
                            }
                        }
                        let auth: SurplusAuth
                        switch settings.surplusPays {
                        case .key:
                            auth = .key(try ProviderKeychain.surplus.key())
                        case .wallet:
                            guard let address = try await SurplusWalletKeychain.address() else {
                                throw LocalServerDiscovery.DiscoveryError.unreachable("Create and fund your Surplus Base USDC wallet in Settings → Cloud → Surplus first.")
                            }
                            auth = .wallet(Remote.veniceSigner(address: address, key: { try SurplusWalletKeychain.key() }, exchange: exchange))
                        }
                        var surplusBody = payload
                        let modelID = settings.surplusModel?.id.trimmingCharacters(in: .whitespacesAndNewlines)
                        let chosenModel = (modelID?.isEmpty == false ? modelID! : Surplus.defaultModelID)
                        surplusBody["model"] = chosenModel
                        let surplusData = try JSONSerialization.data(withJSONObject: surplusBody, options: [.withoutEscapingSlashes])
                        let chatConfig = SurplusChat(
                            model: chosenModel,
                            pays: settings.surplusPays,
                            privacyLevel: settings.surplusPrivacyLevel,
                            requireZDR: settings.surplusRequireZDR,
                            trustedOnly: settings.surplusTrustedOnly,
                            routeObjective: settings.surplusRouteObjective
                        )
                        let catalog = try? await Surplus.providers(transport: transport)
                        let surplusResult = try await Surplus(auth: auth, transport: transport).complete(
                            body: surplusData,
                            chat: chatConfig,
                            providers: catalog,
                            maxTurnCapMicroUSD: settings.surplusMaxTurnMicroUSD
                        )
                        responseData = surplusResult.data
                        if let micro = surplusResult.receipt.buyerCostMicro {
                            usageReceipt = CloudUsageReceipt(
                                fundingKind: settings.surplusPays == .key ? .accountCredit : .walletPayment,
                                costSource: .reported,
                                status: .settled,
                                computeValueMicroUSD: micro,
                                railLabel: settings.surplusPays == .key ? "Surplus API key" : "Base USDC wallet (Surplus x402)",
                                note: "Surplus order-book turn cost (\(UnifiedBalanceSummary.formatUSD(micro)))."
                            )
                        } else {
                            usageReceipt = nil
                        }
                    } else {
                        let useTor = settings.tokenTor
                        let identity = Chat.newIdentity()
                        let exchange: Exchange = { request, keep in
                            if useTor {
                                try await self.supervisor.exchange(request: request, keep: keep)
                            } else {
                                try await self.supervisor.exchangeDirect(request: request, keep: keep)
                            }
                        }
                        let transport = Remote.veniceTransport(identity: identity) {
                            if useTor {
                                try await self.supervisor.venice($0)
                            } else {
                                try await self.supervisor.veniceDirect($0)
                            }
                        }
                        let auth: VeniceAuth
                        switch settings.venicePays {
                        case .key:
                            auth = .key(try ProviderKeychain.venice.key())
                        case .wallet:
                            guard let address = try await VeniceWalletKeychain.address() else {
                                throw LocalServerDiscovery.DiscoveryError.unreachable("Create and fund your Venice Base USDC wallet in Funds first.")
                            }
                            auth = .wallet(Remote.veniceSigner(address: address, key: { try VeniceWalletKeychain.key() }, exchange: exchange))
                        }
                        var veniceBody = payload
                        let preferredModelID = settings.veniceModel?.id.trimmingCharacters(in: .whitespacesAndNewlines)
                        if let preferred = preferredModelID, !preferred.isEmpty {
                            veniceBody["model"] = preferred
                        }
                        let veniceData = try JSONSerialization.data(withJSONObject: veniceBody, options: [.withoutEscapingSlashes])
                        responseData = try await Venice(auth: auth, transport: transport).complete(body: veniceData)
                        let tokens = Remote.parseTokens(from: responseData)
                        let parsedCost = VeniceCost.parse(fromCompletionJSON: responseData)
                        let matchedModel = preferredModelID.flatMap { id in
                            self.madeChat?.veniceMode.models?.first(where: { $0.id == id })
                        }
                        usageReceipt = CloudUsageReceipt.forVeniceCompletion(
                            pays: settings.venicePays,
                            usageCost: parsedCost,
                            promptTokens: tokens?.input,
                            answerTokens: tokens?.output,
                            inputPerMillionUSD: matchedModel?.input,
                            outputPerMillionUSD: matchedModel?.output)
                        if settings.venicePays == .key {
                            Task { await self.madeChat?.veniceMode.refreshKeyAccount() }
                        } else {
                            Task { await self.madeChat?.veniceMode.refreshBalances() }
                        }
                    }
                    guard let reply = Self.extractOpenAIReply(from: responseData), !reply.isEmpty else {
                        throw LocalServerDiscovery.DiscoveryError.unreachable("\(provider) returned an empty reply.")
                    }
                    return QuickBarAnswer(
                        text: reply,
                        route: .privateCloud,
                        providerLabel: provider,
                        scrubbedSecretCount: 0,
                        usage: usageReceipt)
                }
            },
            hand: { [unowned self] text in
                conversations.compose(text)
                showChat()
            }
        )
    }
}
