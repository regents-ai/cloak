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

    var firstLocalDownload: ModelDownload {
        downloads.first { $0.fits && $0.model.name == Self.starterModelName } ?? recommendedLocalDownload
    }

    static let starterModelName = "qwen35-4b-vmlx"

    var neededLocalDownload: ModelDownload? {
        switch llamaBlock {
        case nil: return nil
        case .missing(let download):
            let untouched = settings.answerModel == nil && download.model.memory > 0 && download.done == 0 && !download.isUnderWay
            return untouched && firstLocalDownload.state != .installed ? firstLocalDownload : download
        case .unknown, .mac: return firstLocalDownload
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
            if isAgentThread { usesVeniceForAgent(in: conversation) ? "Venice" : "Boundless" }
            else if usesVenice(for: conversation) { "Venice" }
            else if usesSurplus(for: conversation) { "Surplus" }
            else { "Boundless" }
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
            if isAgentThread ? usesVeniceForAgent(in: conversation) : usesVenice(for: conversation) {
                if let pinnedID = conversation?.venice?.model {
                    return veniceMode.models?.first { $0.id == pinnedID }?.name
                        ?? (settings.veniceModel?.id == pinnedID ? settings.veniceModel?.name : nil)
                        ?? Self.shortModelName(pinnedID)
                }
                return veniceMode.effectiveChoice?.name ?? "Auto"
            }
            if !isAgentThread && usesSurplus(for: conversation) {
                if let pinnedID = conversation?.surplus?.model {
                    return surplusMode.models?.first { $0.id == pinnedID }?.name
                        ?? (settings.surplusModel?.id == pinnedID ? settings.surplusModel?.name : nil)
                        ?? Self.shortModelName(pinnedID)
                }
                return surplusMode.effectiveChoice?.name ?? "Auto"
            }
            return Self.shortModelName(wallet.model)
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
            switch activeProviderName(for: mode, conversation: conversation) {
            case "Venice":
                if let pinnedID = conversation?.venice?.model {
                    return veniceMode.models?.first { $0.id == pinnedID }.map { "\($0.name) (\($0.id))" } ?? pinnedID
                }
                return veniceMode.effectiveChoice.map { "\($0.name) (\($0.id))" }
                    ?? "Auto (first available private model once Cloak starts)"
            case "Surplus":
                if let pinnedID = conversation?.surplus?.model {
                    return surplusMode.models?.first { $0.id == pinnedID }.map { "\($0.name) (\($0.id))" } ?? pinnedID
                }
                return surplusMode.effectiveChoice.map { "\($0.name) (\($0.id))" } ?? Surplus.defaultModelID
            default:
                return wallet.model
            }
        case .v:
            if let live = payer.model { return live }
            if let chosen = settings.vModel, !chosen.isEmpty { return chosen }
            return "Auto (lowest-cost model once Cloak starts)"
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
