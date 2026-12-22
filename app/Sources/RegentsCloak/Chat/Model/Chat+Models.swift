import CloakChat
import CloakSupervisor
import Foundation

/// Which model rewords and answers, and their downloads.
extension Chat {
    var localModelCapabilities: LocalModelCapabilities {
        if let ext = settings.externalLocalSelection {
            let server = DiscoveredLocalModel.ServerKind(rawValue: ext.serverName) ?? .lmStudio
            return LocalModelCatalog.externalCapabilities(
                server: server,
                modelID: ext.modelID,
                discoveredSupportsVideo: ext.supportsVideo
            )
        }
        return LocalModelCatalog.builtInRecord(for: answerDownload?.model.name)?.capabilities
            ?? LocalModelCapabilities(images: false, tools: false, streaming: true, reasoningEffort: true)
    }

    var localModelSupportsImages: Bool { localModelCapabilities.images }

    var recommendedVisionDownload: ModelDownload? {
        let vision = downloads.filter { $0.fits && (LocalModelCatalog.builtInRecord(for: $0.model.name)?.capabilities.images == true) }
        return vision.first(where: { $0.state == .installed }) ?? vision.first
    }

    func switchToRecommendedVisionModel() {
        guard let target = recommendedVisionDownload else { return }
        settings.selectExternalLocal(nil)
        settings.answerModel = target.model.name
        if target.state != .installed && !target.isUnderWay { target.start() }
    }

    var rewordingDownload: ModelDownload { downloads.first(where: \.rewords)! }

    var recommendedLocalDownload: ModelDownload {
        let chatDownloads = downloads.filter { !$0.rewords }
        let preferred = MacHardwareProfile.current.localModelGuidance.recommendedBuiltInID
        return chatDownloads.first(where: { $0.fits && $0.model.name == preferred })
            ?? chatDownloads.first(where: { $0.fits && $0.model.engine == .vmlx })
            ?? chatDownloads.last(where: \.fits)
            ?? rewordingDownload
    }

    var recommendedLocalDownloads: [ModelDownload] {
        let chatDownloads = downloads.filter { !$0.rewords && $0.fits }
        let hw = MacHardwareProfile.current
        let tier: LocalChipTier = switch hw.tier { case .base: .base; case .pro: .pro; case .max: .max; case .ultra: .ultra }
        var ordered: [ModelDownload] = [], seen: Set<String> = []
        if recommendedLocalDownload.fits && !recommendedLocalDownload.rewords {
            ordered.append(recommendedLocalDownload); seen.insert(recommendedLocalDownload.model.name)
        }
        for rec in LocalModelCatalog.recommendedList(for: .everyday, memoryGiB: hw.memoryGiB, chipTier: tier, chipGeneration: hw.generation) {
            if let id = rec.builtInModelName, let dl = chatDownloads.first(where: { $0.model.name == id }), seen.insert(id).inserted {
                ordered.append(dl)
            }
        }
        return ordered
    }

    static let starterModelName = "qwen35-4b-vmlx"

    var neededLocalDownload: ModelDownload? {
        switch llamaBlock {
        case nil, .engineUnavailable: return nil
        case .missing(let download): return download
        case .unknown, .mac: return recommendedLocalDownload
        }
    }

    func downloadNeededLocalModel() {
        guard let needed = neededLocalDownload else { return }
        if needed.model.memory > 0, !needed.rewords { settings.answerModel = needed.model.name }
        needed.start()
    }

    var betterLocalDownload: ModelDownload? {
        let better = recommendedLocalDownload
        guard !settings.betterModelOfferClosed, settings.externalLocalSelection == nil,
              settings.answerModel == Self.starterModelName, better.model.name != Self.starterModelName,
              better.fits, !better.rewords,
              downloads.first(where: { $0.model.name == Self.starterModelName })?.state == .installed
        else { return nil }
        return better
    }

    func chooseLocalModel(_ download: ModelDownload) {
        settings.selectExternalLocal(nil)
        settings.answerModel = download.model.name
    }

    func resolvedNearModelID(for conversation: Conversation? = nil) -> String {
        if let pinned = conversation?.nearModel, !pinned.isEmpty { return pinned }
        if let conversation, conversation.isNear, !conversation.turns.isEmpty { return Near.model }
        return settings.nearModel
    }

    var answerDownload: ModelDownload? {
        if let chosen = settings.answerModel {
            return downloads.first { $0.model.name == chosen } ?? recommendedLocalDownload
        }
        return recommendedLocalDownload
    }

    static func shortModelName(_ id: String) -> String {
        id.split(separator: "/").last.map(String.init) ?? id
    }

    func usesVeniceForAgent(in conversation: Conversation?) -> Bool {
        if let conversation, !conversation.turns.isEmpty {
            return conversation.isVenice || conversation.tokenProvider == "venice"
        }
        return usesVenice(for: conversation)
    }

    func activeProviderName(for mode: Kind, conversation: Conversation? = nil) -> String? {
        let isAgentThread = conversation.map(isAgent) ?? agentOn
        return switch mode {
        case .llama, .v: nil
        case .near: "NEAR"
        case .token:
            isAgentThread ? (usesVeniceForAgent(in: conversation) ? "Venice" : "Boundless") : activePayProvider(for: conversation).shortTitle
        }
    }

    func resolvedTokenModel(
        for provider: PayProvider,
        conversation: Conversation?,
        preferSettingsFallback: Bool
    ) -> (id: String?, name: String?) {
        if let conversation, conversation.isAgent, provider == .boundless || provider == .boundlessKey,
           let model = conversation.turns.last(where: { $0.cloudProviderID == provider.rawValue })?.cloudModelID {
            return (model, BoundlessMode.modelTitle(model))
        }
        switch provider {
        case .venice:
            if let pinnedID = conversation?.venice?.model {
                let name = veniceMode.models?.first { $0.id == pinnedID }?.name
                    ?? (preferSettingsFallback && settings.veniceModel?.id == pinnedID ? settings.veniceModel?.name : nil)
                return (pinnedID, name)
            }
            return (veniceMode.effectiveChoice?.id, veniceMode.effectiveChoice?.name)
        case .surplus:
            if let pinnedID = conversation?.surplus?.model {
                let name = surplusMode.models?.first { $0.id == pinnedID }?.name
                    ?? (preferSettingsFallback && settings.surplusModel?.id == pinnedID ? settings.surplusModel?.name : nil)
                return (pinnedID, name)
            }
            return (surplusMode.effectiveChoice?.id, surplusMode.effectiveChoice?.name)
        case .boundless:
            if let model = conversation?.baseDraftModel { return (model, nil) }
            let rail = boundlessRail(for: conversation)
            if rail == .key { return (nil, nil) }
            if rail.isBase {
                let pinned = conversation?.turns.last(where: { $0.boundlessNetwork == rail.rawValue })?.cloudModelID
                let model = pinned ?? (rail == .sepolia ? settings.sepoliaModel : settings.baseModel)
                return (model.isEmpty ? nil : model, nil)
            }
            return (wallet.model, nil)
        case .phala:
            return (phalaMode.selectedModelID, phalaMode.selectedModel.name)
        default:
            let mid = settings.compatModel(for: provider)
            return (mid, compatModels[provider]?.first { $0.id == mid }?.name)
        }
    }

    func activeModelName(for mode: Kind, conversation: Conversation? = nil) -> String {
        switch mode {
        case .llama:
            if let ext = settings.externalLocalSelection { return "\(ext.displayName) · \(ext.serverName)" }
            guard let model = answerDownload?.model else { return "No model" }
            if activeUnfilteredLora != nil { return "\(model.label) · Unfiltered" }
            return supervisor.usesManagedMlxServe(for: model, lora: nil) ? "\(model.label) · mlx-serve" : model.label
        case .near:
            return NearModel.displayName(for: resolvedNearModelID(for: conversation), in: nearMode.models)
        case .token:
            let provider = activePayProvider(for: conversation)
            let resolved = resolvedTokenModel(for: provider, conversation: conversation, preferSettingsFallback: true)
            if provider == .boundless, let id = resolved.id { return BoundlessMode.modelTitle(id) }
            return resolved.name ?? resolved.id.map(Self.shortModelName) ?? "Auto"
        case .v:
            if let live = payer.model { return Self.shortModelName(live) }
            if let chosen = settings.vModel, !chosen.isEmpty { return Self.shortModelName(chosen) }
            return "Auto"
        }
    }

    func activeModelFullName(for mode: Kind, conversation: Conversation? = nil) -> String {
        switch mode {
        case .llama:
            if let ext = settings.externalLocalSelection { return "\(ext.modelID) via \(ext.serverName)" }
            guard let model = answerDownload?.model else { return "No local model selected" }
            if activeUnfilteredLora != nil { return "\(model.label) (Unfiltered LoRA)" }
            return supervisor.usesManagedMlxServe(for: model, lora: nil) ? "\(model.label) (Managed mlx-serve)" : model.label
        case .near:
            return resolvedNearModelID(for: conversation)
        case .token:
            let provider = activePayProvider(for: conversation)
            let resolved = resolvedTokenModel(for: provider, conversation: conversation, preferSettingsFallback: false)
            if let id = resolved.id {
                return resolved.name.map { "\($0) (\(id))" } ?? id
            }
            return provider == .surplus ? Surplus.defaultModelID : "Auto (first available private model once Tor starts)"
        case .v:
            if let live = payer.model { return live }
            if let chosen = settings.vModel, !chosen.isEmpty { return chosen }
            return "Auto (lowest-cost model once Tor starts)"
        }
    }

    func compatIsReady(_ provider: PayProvider) -> Bool {
        switch provider {
        case .orbioIncognito: AppDelegate.current?.orbioMode.isConnected == true && AppDelegate.current?.orbioMode.status?.incognitoWorkerReady == true
        case .orbioGateway: AppDelegate.current?.orbioMode.isConnected == true
        case .openGradientPrivate: AppDelegate.current?.openGradientMode.isPrivateConfigured == true
        case .openGradientVerified: AppDelegate.current?.openGradientMode.walletAddress != nil && settings.walletTermsAccepted && AppDelegate.current?.openGradientMode.status?.paymentUncertainPending != true
        case .phala: phalaMode.hasKey == true
        case .chutes: compatKeyPresent[.chutes] == true && !settings.chutesE2EEEnabled
        default: compatKeyPresent[provider] == true
        }
    }

    func refreshCompatKeyStatuses() {
        Task {
            for p in PayProvider.allCases {
                if let kc = p.providerKeychain {
                    compatKeyPresent[p] = (try? await kc.has()) ?? false
                }
            }
            AppDelegate.current?.orbioMode.refreshStatus()
            AppDelegate.current?.openGradientMode.refreshStatus()
        }
    }

    func loadCompatModels(for provider: PayProvider, force: Bool = false) async {
        guard provider.isCompat,
              settings.effectiveSecurityProfile.allowsTokenInference,
              !settings.offlineSessionEnforced else { return }
        if !force, let cached = compatModels[provider], !cached.isEmpty { return }
        guard !compatLoading.contains(provider) else { return }
        let initialResidency = PearlResidency(rawValue: settings.pearlResidency) ?? .global
        let initialCustomURL = settings.pearlCustomBaseURL.trimmingCharacters(in: .whitespacesAndNewlines)
        let initialKeyFP = provider == .pearl ? PearlStore.currentKeyFingerprint() : ""
        if provider == .pearl, initialKeyFP.isEmpty { return }
        let keyID = boundlessKeyID
        func current() -> Bool { provider != .boundlessKey || keyID == boundlessKeyID }
        compatLoading.insert(provider)
        compatErrors[provider] = nil
        defer { if current() { compatLoading.remove(provider) } }
        do {
            let data = try await AppDelegate.compatDoorHTTP(
                route: provider.macRoute, suffix: "/models", method: "GET", body: nil
            )
            guard current(), settings.effectiveSecurityProfile.allowsTokenInference,
                  !settings.offlineSessionEnforced else { return }
            if provider == .pearl {
                let liveResidency = PearlResidency(rawValue: settings.pearlResidency) ?? .global
                let liveCustomURL = settings.pearlCustomBaseURL.trimmingCharacters(in: .whitespacesAndNewlines)
                let liveKeyFP = PearlStore.currentKeyFingerprint()
                guard liveResidency == initialResidency,
                      liveCustomURL == initialCustomURL,
                      !liveKeyFP.isEmpty,
                      liveKeyFP == initialKeyFP else { return }
            }
            let parsed = Self.parseCompatModels(data)
            CloudModelFreshnessStore.shared.observe(
                provider: provider.rawValue,
                items: parsed.map { CloudModelFreshness.Item(id: $0.id, createdAt: $0.createdAt) }
            )
            compatModels[provider] = parsed
            if provider == .pearl {
                let endpointHost: String = switch initialResidency {
                case .global: "inference.pearlresearch.ai"
                case .enterpriseEu: "inference-eu.pearlresearch.ai"
                case .enterpriseCustom: URL(string: initialCustomURL)?.host() ?? initialCustomURL
                }
                PearlStore.commitCatalogSnapshot(
                    rawModelsData: data,
                    residency: initialResidency,
                    endpointOrigin: endpointHost,
                    customBaseURL: initialCustomURL.isEmpty ? nil : initialCustomURL,
                    expectedKeyFingerprint: initialKeyFP
                )
            } else if settings.compatChatModels[provider.rawValue] == nil, let first = parsed.first {
                settings.setCompatModel(first.id, for: provider)
            }
        } catch {
            guard current(), settings.effectiveSecurityProfile.allowsTokenInference,
                  !settings.offlineSessionEnforced else { return }
            if provider == .pearl {
                let liveResidency = PearlResidency(rawValue: settings.pearlResidency) ?? .global
                let liveCustomURL = settings.pearlCustomBaseURL.trimmingCharacters(in: .whitespacesAndNewlines)
                guard liveResidency == initialResidency,
                      liveCustomURL == initialCustomURL,
                      PearlStore.currentKeyFingerprint() == initialKeyFP else { return }
            }
            compatErrors[provider] = error.localizedDescription
        }
    }

    private static func parseCompatModels(_ data: Data) -> [CompatModelInfo] {
        guard let root = try? JSONSerialization.jsonObject(with: data) else { return [] }
        let items: [[String: Any]] = (root as? [String: Any])?["data"] as? [[String: Any]] ?? (root as? [[String: Any]]) ?? []
        func dec(_ v: Any?) -> Decimal? {
            if let s = v as? String { return Decimal(string: s) }
            if let n = v as? NSNumber { return n.decimalValue }
            return nil
        }
        return items.compactMap { obj -> CompatModelInfo? in
            guard let id = obj["id"] as? String, !id.isEmpty else { return nil }
            let name = (obj["name"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? Self.shortModelName(id)
            let ctx = (obj["context_length"] as? NSNumber)?.intValue ?? (obj["max_model_len"] as? NSNumber)?.intValue ?? (obj["context_window"] as? NSNumber)?.intValue
            var inP: Decimal? = nil, outP: Decimal? = nil
            if let ppm = obj["pricing_per_million"] as? [String: Any] {
                inP = dec(ppm["input"]); outP = dec(ppm["output"])
            } else if let p = obj["pricing"] as? [String: Any] {
                if let pt = dec(p["prompt"]), let ct = dec(p["completion"]) {
                    inP = pt < 0.01 ? pt * 1_000_000 : pt; outP = ct < 0.01 ? ct * 1_000_000 : ct
                } else {
                    inP = dec(p["input_per_million"]) ?? dec(p["input"])
                    outP = dec(p["output_per_million"]) ?? dec(p["output"])
                }
            }
            var tags: [String] = []
            if let badge = (obj["hostBadge"] as? String), !badge.isEmpty { tags.append(badge) }
            if let ctx, ctx > 0 { tags.append(ctx >= 1_000_000 ? "\(ctx / 1_000_000)M ctx" : "\(ctx / 1_000)K ctx") }
            if (obj["supports_tools"] as? Bool) == true { tags.append("Tools") }
            if let owner = (obj["owned_by"] as? String)?.split(separator: ":").last.map(String.init), !owner.isEmpty, tags.isEmpty { tags.append(owner) }
            let createdAt = CloudModelFreshness.parseTimestamp(obj["created"] ?? obj["created_at"])
            return CompatModelInfo(id: id, name: name, contextLength: ctx, inputPerMillion: inP, outputPerMillion: outP, subtitle: tags.isEmpty ? nil : tags.joined(separator: " · "), createdAt: createdAt)
        }
    }

    var activeUnfilteredLora: Manifest.Model.Adapter? {
        guard settings.unfilteredLocal else { return nil }
        return answerDownload?.model.unfilteredLora
    }

    enum LlamaBlock {
        case unknown, mac(ModelDownload), missing(ModelDownload), engineUnavailable(String)

        @MainActor var words: String {
            switch self {
            case .unknown: "Choose a model in Settings."
            case .mac: "This Mac can't run the chosen model."
            case .missing(let download):
                download.model.memory == 0 ? "Download the Unfiltered adapter to ask." : "Download the model to ask."
            case .engineUnavailable(let reason): reason
            }
        }
    }

    var llamaBlock: LlamaBlock? {
        if settings.externalLocalSelection != nil { return nil }
        guard let download = answerDownload else { return .unknown }
        guard download.fits else { return .mac(download) }
        guard download.state == .installed else { return .missing(download) }
        if let adapter = activeUnfilteredLora, let adapterDownload = adapterDownloads[adapter.name],
           adapterDownload.state != .installed {
            return .missing(adapterDownload)
        }
        if let reason = supervisor.managedMlxServeBlockReason(for: download.model, lora: activeUnfilteredLora) {
            return .engineUnavailable(reason)
        }
        return nil
    }
}
