import CloakChat
import CloakSupervisor
import Foundation

/// Which model rewords and answers, and their downloads.
extension Chat {
    /// Verified end-to-end capabilities of the currently selected Local model & engine.
    var localModelCapabilities: LocalModelCapabilities {
        if let ext = settings.externalLocalSelection {
            let server = DiscoveredLocalModel.ServerKind(rawValue: ext.serverName) ?? .lmStudio
            return LocalModelCatalog.externalCapabilities(server: server, modelID: ext.modelID)
        }
        return LocalModelCatalog.builtInRecord(for: answerDownload?.model.name)?.capabilities
            ?? LocalModelCapabilities(images: false, tools: false, streaming: true, reasoningEffort: true)
    }

    /// True only when the active Local engine delivers raw image pixels end-to-end.
    var localModelSupportsImages: Bool {
        localModelCapabilities.images
    }

    /// Best built-in vision-capable local model download that fits this Mac (prefers already installed).
    var recommendedVisionDownload: ModelDownload? {
        let visionDownloads = downloads.filter { dl in
            dl.fits && (LocalModelCatalog.builtInRecord(for: dl.model.name)?.capabilities.images == true)
        }
        if let installed = visionDownloads.first(where: { $0.state == .installed }) {
            return installed
        }
        return visionDownloads.first
    }

    /// Switches Local directly to a vision-capable built-in model (or kicks off its download).
    func switchToRecommendedVisionModel() {
        guard let target = recommendedVisionDownload else { return }
        settings.selectExternalLocal(nil)
        settings.answerModel = target.model.name
        if target.state != .installed && !target.isUnderWay {
            target.start()
        }
    }

    /// The download of the model that rewords, which every Start needs.
    var rewordingDownload: ModelDownload {
        // The manifest lists the model that rewords among those that answer
        // Local chats (decision 21).
        downloads.first(where: \.rewords)!
    }

    /// The best everyday Local answer model that fits this Mac's memory,
    /// matching `Settings → Local Models`'s hardware guidance (`Inkling 2 Mini
    /// (Fast)` on 16 GB+ Macs, `Qwen 3.5 4B (Fast + Vision)` on 8 GB Macs).
    var recommendedLocalDownload: ModelDownload {
        let chatDownloads = downloads.filter { !$0.rewords }
        let preferred = MacHardwareProfile.current.localModelGuidance.recommendedBuiltInID
        return chatDownloads.first(where: { $0.fits && $0.model.name == preferred })
            ?? chatDownloads.first(where: { $0.fits && $0.model.engine == .vmlx })
            ?? chatDownloads.last(where: \.fits)
            ?? rewordingDownload
    }

    /// The Local model a Mac starts with: the 3.1 GB starter on every Mac
    /// that can run it, so the first answer comes after a short download,
    /// else the recommended one. A better one is offered once it is in place
    /// (`betterLocalDownload`).
    var firstLocalDownload: ModelDownload {
        downloads.first { $0.fits && $0.model.name == Self.starterModelName } ?? recommendedLocalDownload
    }

    static let starterModelName = "qwen35-4b-vmlx"

    /// The download Local needs before it can answer: the chosen model's, or
    /// its Unfiltered adapter's; the first model's while nothing is chosen,
    /// nothing has begun and it is not in place yet, or while the chosen
    /// model is unknown or too large for this Mac. Nil while Local can answer.
    var neededLocalDownload: ModelDownload? {
        switch llamaBlock {
        case nil:
            return nil
        case .missing(let download):
            let untouched = settings.answerModel == nil && download.model.memory > 0 && download.done == 0 && !download.isUnderWay
            return untouched && firstLocalDownload.state != .installed ? firstLocalDownload : download
        case .unknown, .mac:
            return firstLocalDownload
        }
    }

    /// Starts `neededLocalDownload`, choosing its model to answer Local
    /// chats; one already in place is only chosen.
    func downloadNeededLocalModel() {
        guard let needed = neededLocalDownload else { return }
        if needed.model.memory > 0, !needed.rewords {
            settings.answerModel = needed.model.name
        }
        needed.start()
    }

    /// The recommended Local model, offered once in Local while the starter
    /// is the one chosen and in place, and this Mac can run the larger one.
    /// Nil once the offer is closed or the larger model is chosen.
    var betterLocalDownload: ModelDownload? {
        let better = recommendedLocalDownload
        guard !settings.betterModelOfferClosed, settings.externalLocalSelection == nil,
            settings.answerModel == Self.starterModelName, better.model.name != Self.starterModelName,
            better.fits, !better.rewords,
            downloads.first(where: { $0.model.name == Self.starterModelName })?.state == .installed
        else { return nil }
        return better
    }

    /// Makes `download`'s model the one that answers Local chats, as the
    /// model picker does.
    func chooseLocalModel(_ download: ModelDownload) {
        settings.selectExternalLocal(nil)
        settings.answerModel = download.model.name
    }

    /// Resolves the NEAR Confidential TEE model ID for `conversation`:
    /// uses the conversation's pinned `nearModel`, defaults legacy answered NEAR
    /// threads to `Near.model`, and uses `settings.nearModel` for new threads.
    func resolvedNearModelID(for conversation: Conversation? = nil) -> String {
        if let pinned = conversation?.nearModel, !pinned.isEmpty {
            return pinned
        }
        if let conversation, conversation.isNear, !conversation.turns.isEmpty {
            return Near.model
        }
        return settings.nearModel
    }

    /// The download of the model chosen to answer Local chats
    /// (`AppSettings.answerModel`). Never silently falls back to the prompt
    /// rewriter (`Qwen 3.5 9B`), which Settings marks as not selectable for Local chat.
    var answerDownload: ModelDownload? {
        if let chosen = settings.answerModel {
            return downloads.first { $0.model.name == chosen } ?? recommendedLocalDownload
        }
        return recommendedLocalDownload
    }

    /// Strips a leading `vendor/` prefix from a model identifier for compact
    /// titlebar/header display while preserving the model's full name.
    static func shortModelName(_ id: String) -> String {
        id.split(separator: "/").last.map(String.init) ?? id
    }

    /// Whether a built-in agent thread in Private Cloud should route to Venice
    /// (DIEM / account credits or Base USDC x402) rather than Boundless (Tempo).
    /// Existing agent threads stay pinned to the provider they started on.
    func usesVeniceForAgent(in conversation: Conversation?) -> Bool {
        if let conversation, !conversation.turns.isEmpty {
            return conversation.isVenice || conversation.tokenProvider == "venice"
        }
        return usesVenice(for: conversation)
    }

    /// Provider label shown beside the model name where a mode routes to a
    /// named remote provider. Built-in Pi Agent in Private Cloud supports both
    /// Venice (DIEM/account credits or Base USDC x402) and Boundless + Tempo.
    func activeProviderName(for mode: Kind, conversation: Conversation? = nil) -> String? {
        let isAgentThread = conversation.map(isAgent) ?? agentOn
        return switch mode {
        case .llama, .v: nil
        case .near: "NEAR"
        case .token:
            if isAgentThread {
                usesVeniceForAgent(in: conversation) ? "Venice" : "Boundless"
            } else if usesVenice(for: conversation) {
                "Venice"
            } else if usesSurplus(for: conversation) {
                "Surplus"
            } else {
                "Boundless"
            }
        }
    }

    /// Concise active model label for `mode` and `conversation`, always non-empty
    /// so users can glance at what model will answer in every mode.
    func activeModelName(for mode: Kind, conversation: Conversation? = nil) -> String {
        let isAgentThread = conversation.map(isAgent) ?? agentOn
        switch mode {
        case .llama:
            if let ext = settings.externalLocalSelection {
                return "\(ext.displayName) · \(ext.serverName)"
            }
            guard let label = answerDownload?.model.label else { return "No model" }
            return activeUnfilteredLora != nil ? "\(label) · Unfiltered" : label
        case .near:
            return NearModel.displayName(for: resolvedNearModelID(for: conversation), in: nearMode.models)
        case .token:
            if (isAgentThread ? usesVeniceForAgent(in: conversation) : usesVenice(for: conversation)) {
                if let pinnedID = conversation?.venice?.model {
                    if let live = veniceMode.models?.first(where: { $0.id == pinnedID }) {
                        return live.name
                    }
                    if settings.veniceModel?.id == pinnedID, let savedName = settings.veniceModel?.name {
                        return savedName
                    }
                    return Self.shortModelName(pinnedID)
                }
                if let choice = veniceMode.effectiveChoice {
                    return choice.name
                }
                return "Auto"
            }
            if !isAgentThread && usesSurplus(for: conversation) {
                if let pinnedID = conversation?.surplus?.model {
                    if let live = surplusMode.models?.first(where: { $0.id == pinnedID }) {
                        return live.name
                    }
                    if settings.surplusModel?.id == pinnedID, let savedName = settings.surplusModel?.name {
                        return savedName
                    }
                    return Self.shortModelName(pinnedID)
                }
                if let choice = surplusMode.effectiveChoice {
                    return choice.name
                }
                return "Auto"
            }
            return Self.shortModelName(wallet.model)
        case .v:
            if let live = payer.model {
                return Self.shortModelName(live)
            }
            if let chosen = settings.vModel, !chosen.isEmpty {
                return Self.shortModelName(chosen)
            }
            return "Auto"
        }
    }

    /// Full model identifier shown inside the mode popover and tooltips.
    func activeModelFullName(for mode: Kind, conversation: Conversation? = nil) -> String {
        switch mode {
        case .llama:
            if let ext = settings.externalLocalSelection {
                return "\(ext.modelID) via \(ext.serverName)"
            }
            guard let model = answerDownload?.model else { return "No local model selected" }
            return activeUnfilteredLora != nil ? "\(model.label) (Unfiltered LoRA)" : model.label
        case .near:
            return resolvedNearModelID(for: conversation)
        case .token:
            if activeProviderName(for: mode, conversation: conversation) == "Venice" {
                if let pinnedID = conversation?.venice?.model {
                    if let live = veniceMode.models?.first(where: { $0.id == pinnedID }) {
                        return "\(live.name) (\(live.id))"
                    }
                    return pinnedID
                }
                if let choice = veniceMode.effectiveChoice {
                    return "\(choice.name) (\(choice.id))"
                }
                return "Auto (first available private model once Cloak starts)"
            }
            if activeProviderName(for: mode, conversation: conversation) == "Surplus" {
                if let pinnedID = conversation?.surplus?.model {
                    if let live = surplusMode.models?.first(where: { $0.id == pinnedID }) {
                        return "\(live.name) (\(live.id))"
                    }
                    return pinnedID
                }
                if let choice = surplusMode.effectiveChoice {
                    return "\(choice.name) (\(choice.id))"
                }
                return Surplus.defaultModelID
            }
            return wallet.model
        case .v:
            if let live = payer.model {
                return live
            }
            if let chosen = settings.vModel, !chosen.isEmpty {
                return chosen
            }
            return "Auto (lowest-cost model once Cloak starts)"
        }
    }

    /// The optional 44 MB uncensored LoRA adapter for the currently selected
    /// Local model when `settings.unfilteredLocal` is enabled; nil otherwise.
    var activeUnfilteredLora: Manifest.Model.Adapter? {
        guard settings.unfilteredLocal, let adapter = answerDownload?.model.unfilteredLora else { return nil }
        return adapter
    }

    /// Why a Local message is certain to stop if asked now.
    enum LlamaBlock {
        /// The model chosen is not one this release has.
        case unknown
        /// This Mac can't run the model chosen.
        case mac(ModelDownload)
        /// The model (or its optional Unfiltered adapter) is not on this Mac.
        case missing(ModelDownload)

        @MainActor var words: String {
            switch self {
            case .unknown: "Choose a model in Settings."
            case .mac: "This Mac can't run the chosen model."
            case .missing(let download):
                download.model.memory == 0 ? "Download the Unfiltered adapter to ask." : "Download the model to ask."
            }
        }
    }

    /// Why a Local message can't be asked now, or nil when it can: off
    /// only where asking is certain to stop. Another model never answers in
    /// the chosen one's place. Cloak need not be running.
    var llamaBlock: LlamaBlock? {
        if settings.externalLocalSelection != nil { return nil }
        guard let download = answerDownload else { return .unknown }
        guard download.fits else { return .mac(download) }
        guard download.state == .installed else { return .missing(download) }
        if let adapter = activeUnfilteredLora, let adapterDownload = adapterDownloads[adapter.name],
            adapterDownload.state != .installed
        {
            return .missing(adapterDownload)
        }
        return nil
    }
}
