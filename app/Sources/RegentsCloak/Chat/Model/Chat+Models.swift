import CloakChat
import CloakSupervisor
import Foundation

/// Which model rewords and answers, and their downloads.
extension Chat {
    var localModelCapabilities: LocalModelCapabilities {
        if let ext = settings.externalLocalSelection {
            let server = DiscoveredLocalModel.ServerKind(rawValue: ext.serverName) ?? .lmStudio
            return LocalModelCatalog.externalCapabilities(server: server, modelID: ext.modelID)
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

    var firstLocalDownload: ModelDownload {
        downloads.first { $0.fits && $0.model.name == Self.starterModelName } ?? recommendedLocalDownload
    }

    static let starterModelName = "qwen35-4b-vmlx"

    var neededLocalDownload: ModelDownload? {
        switch llamaBlock {
        case nil: return nil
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

    func activeModelName(for mode: Kind, conversation: Conversation? = nil) -> String {
        let isAgentThread = conversation.map(isAgent) ?? agentOn
        switch mode {
        case .llama:
            if let ext = settings.externalLocalSelection { return "\(ext.displayName) · \(ext.serverName)" }
            guard let label = answerDownload?.model.label else { return "No model" }
            return activeUnfilteredLora != nil ? "\(label) · Unfiltered" : label
        case .near:
            return NearModel.displayName(for: resolvedNearModelID(for: conversation), in: nearMode.models)
        case .token:
            let provider = isAgentThread ? (usesVeniceForAgent(in: conversation) ? PayProvider.venice : .boundless) : activePayProvider(for: conversation)
            switch provider {
            case .venice:
                if let pinnedID = conversation?.venice?.model {
                    return veniceMode.models?.first { $0.id == pinnedID }?.name
                        ?? (settings.veniceModel?.id == pinnedID ? settings.veniceModel?.name : nil)
                        ?? Self.shortModelName(pinnedID)
                }
                return veniceMode.effectiveChoice?.name ?? "Auto"
            case .surplus:
                if let pinnedID = conversation?.surplus?.model {
                    return surplusMode.models?.first { $0.id == pinnedID }?.name
                        ?? (settings.surplusModel?.id == pinnedID ? settings.surplusModel?.name : nil)
                        ?? Self.shortModelName(pinnedID)
                }
                return surplusMode.effectiveChoice?.name ?? "Auto"
            case .boundless:
                return Self.shortModelName(wallet.model)
            case .phala:
                return phalaMode.selectedModel.name
            default:
                let mid = settings.compatModel(for: provider)
                return compatModels[provider]?.first { $0.id == mid }?.name ?? Self.shortModelName(mid)
            }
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
            return activeUnfilteredLora != nil ? "\(model.label) (Unfiltered LoRA)" : model.label
        case .near:
            return resolvedNearModelID(for: conversation)
        case .token:
            let provider = activePayProvider(for: conversation)
            switch provider {
            case .venice:
                if let pinnedID = conversation?.venice?.model {
                    return veniceMode.models?.first { $0.id == pinnedID }.map { "\($0.name) (\($0.id))" } ?? pinnedID
                }
                return veniceMode.effectiveChoice.map { "\($0.name) (\($0.id))" }
                    ?? "Auto (first available private model once Tor starts)"
            case .surplus:
                if let pinnedID = conversation?.surplus?.model {
                    return surplusMode.models?.first { $0.id == pinnedID }.map { "\($0.name) (\($0.id))" } ?? pinnedID
                }
                return surplusMode.effectiveChoice.map { "\($0.name) (\($0.id))" } ?? Surplus.defaultModelID
            case .boundless:
                return wallet.model
            case .phala:
                return "\(phalaMode.selectedModel.name) (\(phalaMode.selectedModelID))"
            default:
                let mid = settings.compatModel(for: provider)
                return compatModels[provider]?.first { $0.id == mid }.map { "\($0.name) (\($0.id))" } ?? mid
            }
        case .v:
            if let live = payer.model { return live }
            if let chosen = settings.vModel, !chosen.isEmpty { return chosen }
            return "Auto (lowest-cost model once Tor starts)"
        }
    }

    func compatIsReady(_ provider: PayProvider) -> Bool {
        switch provider {
        case .orbioIncognito, .orbioGateway: AppDelegate.current?.orbioMode.isConnected == true
        case .openGradientPrivate: AppDelegate.current?.openGradientMode.isPrivateConfigured == true
        case .openGradientVerified: AppDelegate.current?.openGradientMode.walletAddress != nil
        case .phala: phalaMode.hasKey == true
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
        guard provider.isCompat, settings.securityProfile.allowsTokenInference else { return }
        if !force, let cached = compatModels[provider], !cached.isEmpty { return }
        guard !compatLoading.contains(provider) else { return }
        compatLoading.insert(provider); compatErrors[provider] = nil
        defer { compatLoading.remove(provider) }
        do {
            let data = try await AppDelegate.compatDoorHTTP(route: provider.macRoute, suffix: "/models", method: "GET", body: nil)
            let parsed = Self.parseCompatModels(data)
            compatModels[provider] = parsed
            if settings.compatChatModels[provider.rawValue] == nil, let first = parsed.first {
                settings.setCompatModel(first.id, for: provider)
            }
        } catch {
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
                    inP = dec(p["input"]); outP = dec(p["output"])
                }
            }
            var tags: [String] = []
            if let ctx, ctx > 0 { tags.append(ctx >= 1_000_000 ? "\(ctx / 1_000_000)M ctx" : "\(ctx / 1_000)K ctx") }
            if (obj["supports_tools"] as? Bool) == true { tags.append("Tools") }
            if let owner = (obj["owned_by"] as? String)?.split(separator: ":").last.map(String.init), !owner.isEmpty, tags.isEmpty { tags.append(owner) }
            return CompatModelInfo(id: id, name: name, contextLength: ctx, inputPerMillion: inP, outputPerMillion: outP, subtitle: tags.isEmpty ? nil : tags.joined(separator: " · "))
        }
    }

    var activeUnfilteredLora: Manifest.Model.Adapter? {
        guard settings.unfilteredLocal else { return nil }
        return answerDownload?.model.unfilteredLora
    }

    enum LlamaBlock {
        case unknown, mac(ModelDownload), missing(ModelDownload)

        @MainActor var words: String {
            switch self {
            case .unknown: "Choose a model in Settings."
            case .mac: "This Mac can't run the chosen model."
            case .missing(let download):
                download.model.memory == 0 ? "Download the Unfiltered adapter to ask." : "Download the model to ask."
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
        return nil
    }
}
