import CloakChat
import Foundation

/// Modes, providers and the switches between them.
extension Chat {
    func isModeAllowed(_ mode: Kind) -> Bool {
        if mode != .llama, settings.offlineSessionEnforced { return false }
        let profile = settings.securityProfile
        return switch mode {
        case .llama: true
        case .near: profile.allowsNear
        case .token: profile.allowsTokenInference
        case .v: profile.allowsZkAPI
        }
    }

    func modeRefusal(_ mode: Kind) -> String? {
        if mode != .llama, settings.offlineSessionEnforced {
            return "Strict Offline Session is active — \(mode.name) is blocked until you end the offline session."
        }
        return isModeAllowed(mode) ? nil : settings.securityProfile.refusalMessage(for: mode.name)
    }

    var rewordsElsewhere: Bool {
        guard !settings.neverReword, let selected, let rewording, rewording.conversation != selected.id else { return false }
        let mode = kind(of: selected)
        return (mode == .v || mode == .token) && !isAgent(selected)
    }

    func kind(of conversation: Conversation) -> Kind {
        if conversation.baseDraftModel != nil { return .token }
        if conversation.isLocalTask || conversation.isLlama { return .llama }
        guard !conversation.turns.isEmpty else { return firstMode(of: conversation.id) ?? suspendedDrafts[conversation.id]?.mode ?? kind }
        if conversation.isNear { return .near }
        if conversation.isLlama { return .llama }
        return conversation.isToken ? .token : .v
    }

    func isAgent(_ conversation: Conversation) -> Bool {
        if conversation.visaWorkKey != nil || conversation.baseDraftModel != nil { return false }
        if !conversation.turns.isEmpty { return conversation.isAgent }
        return firstMode(of: conversation.id) == nil && agentOn && kind(of: conversation).hasAgent
    }

    private func firstMode(of id: UUID) -> Kind? {
        guard let rewording, rewording.conversation == id, case .new(_, _, let mode, _, _, _) = rewording.asked else { return nil }
        return mode
    }

    func isNear(_ conversation: Conversation) -> Bool { kind(of: conversation) == .near }
    func isLlama(_ conversation: Conversation) -> Bool { kind(of: conversation) == .llama }

    func mark(_ conversation: inout Conversation, as mode: Kind) {
        guard conversation.turns.isEmpty else { return }
        // An edited first quote has no payment history. An old provider stamp
        // would make its new preview look like a legacy Tempo conversation.
        if conversation.tokenProvider == PayProvider.boundless.rawValue { conversation.tokenProvider = nil }
        conversation.token = mode == .token ? true : nil
        conversation.near = mode == .near ? true : nil
        conversation.nearModel = mode == .near ? settings.nearModel : nil
        conversation.llama = mode == .llama ? true : nil
    }

    var privateCloudAvailability: PrivateCloudAvailability {
        let profile = settings.effectiveSecurityProfile
        let veniceFunded = settings.venicePays == .key ? veniceMode.isKeyRouteAvailable() : (veniceMode.credit?.canSpend == true)
        return PrivateCloudAvailability(
            nearReady: profile.allowsNear && nearMode.hasKey == true && nearMode.keyVerification != .rejected,
            veniceReady: profile.allowsTokenInference && veniceFunded,
            surplusReady: profile.allowsTokenInference && surplusMode.isReadyForSending,
            boundlessReady: settings.boundlessRail == .tempo && profile.allowsTokenInference && wallet.presence.address != nil
                && (!wallet.rootKeyRetired || wallet.depositUsable) && !wallet.lacksFunds && wallet.look != nil,
            zkapiReady: profile.allowsZkAPI && (payer.state == .ready || payer.state == .settling) && payer.band(at: .now) != .due)
    }

    func smartPrivateDecision(for preset: SmartPrivatePreset? = nil) -> SmartPrivateDecision {
        SmartPrivateRouter.resolve(
            preset: preset ?? settings.smartPrivatePreset, availability: privateCloudAvailability,
            profile: settings.effectiveSecurityProfile, health: SmartRouterHealthTracker.shared.snapshot())
    }

    func selectProjectProfile(_ id: UUID?) {
        settings.activateProjectProfile(id)
        guard let profile = settings.activeProjectProfile else { return }
        switch profile.route {
        case .keepCurrent: break
        case .local: selectMode(.llama)
        case .near: selectMode(.near)
        case .venice: selectMode(.token); selectPayProvider(.venice)
        case .surplus: selectMode(.token); selectPayProvider(.surplus)
        case .boundless:
            selectMode(.token)
            selectPayProvider(settings.boundlessRail.provider)
        case .zkapi: selectMode(.v)
        }
    }

    struct ChatSuggestion: Identifiable {
        let preset: SmartPrivatePreset
        let title, modelDisplayName, providerDisplayName, badge: String
        let targetMode: Kind; let payProvider: PayProvider?; let modelID: String?; let localDownloadName: String?
        let ready: Bool; let fallbackSummary: String
        var id: SmartPrivatePreset { preset }
        var subtitle: String { ready ? "\(modelDisplayName) · \(providerDisplayName) · \(badge)" : fallbackSummary }
    }

    func chatSuggestions() -> [ChatSuggestion] {
        var used: Set<String> = []
        let installedLocal = downloads.filter { !$0.rewords && $0.fits && $0.state == .installed }
        let fastLocal = installedLocal.first { $0.model.name == Self.starterModelName } ?? installedLocal.min { $0.total < $1.total }
        let codingLocal = installedLocal.first { LocalModelCatalog.builtInRecord(for: $0.model.name)?.capabilities.tools == true } ?? installedLocal.max { $0.total < $1.total }

        func nearPick(_ matchers: [String]) -> (id: String, name: String)? {
            guard !settings.offlineSessionEnforced, settings.securityProfile.allowsNear, nearMode.hasKey == true, nearMode.keyVerification != .rejected else { return nil }
            let catalog = nearMode.standardModels.isEmpty ? NearModel.defaultCatalog : nearMode.standardModels
            for q in matchers {
                if let m = catalog.first(where: { !used.contains("near::\($0.id)") && ($0.id.lowercased().contains(q) || $0.name.lowercased().contains(q)) }) {
                    return (m.id, m.name)
                }
            }
            return catalog.first(where: { !used.contains("near::\($0.id)") }).map { ($0.id, $0.name) }
        }

        func pickFor(_ preset: SmartPrivatePreset) -> ChatSuggestion {
            let d = smartPrivateDecision(for: preset)
            if preset == .fast, let local = fastLocal {
                let key = "llama::\(local.model.name)"; used.insert(key)
                return ChatSuggestion(preset: preset, title: preset.title, modelDisplayName: local.model.label, providerDisplayName: "Local", badge: "Free · Offline", targetMode: .llama, payProvider: nil, modelID: nil, localDownloadName: local.model.name, ready: true, fallbackSummary: d.summary)
            }
            let preferredMatchers: [String] = switch preset {
            case .coding: ["coder", "deepseek-v3", "sonnet", "qwen3-30b", "qwen"]
            case .reasoning: ["glm", "gpt-oss-120b", "deepseek-r1", "opus", "thinking", "r1"]
            case .fast: ["haiku", "flash", "mini", "20b", "8b", "llama-3.3", "30b"]
            }
            if !settings.offlineSessionEnforced && settings.securityProfile.allowsTokenInference {
                if surplusMode.isReadyForSending, let m = surplusMode.offered.first(where: { m in !used.contains("token:surplus:\(m.id)") && preferredMatchers.contains { m.id.lowercased().contains($0) || m.name.lowercased().contains($0) } }) {
                    used.insert("token:surplus:\(m.id)")
                    return ChatSuggestion(preset: preset, title: preset.title, modelDisplayName: m.name, providerDisplayName: "Surplus", badge: "Order-book", targetMode: .token, payProvider: .surplus, modelID: m.id, localDownloadName: nil, ready: true, fallbackSummary: d.summary)
                }
                if (settings.venicePays == .key ? veniceMode.isKeyRouteAvailable() : (veniceMode.credit?.canSpend == true)),
                   let m = veniceMode.offered.first(where: { m in !m.offline && !used.contains("token:venice:\(m.id)") && preferredMatchers.contains { m.id.lowercased().contains($0) || m.name.lowercased().contains($0) } }) {
                    used.insert("token:venice:\(m.id)")
                    return ChatSuggestion(preset: preset, title: preset.title, modelDisplayName: m.name, providerDisplayName: "Venice", badge: "ZDR", targetMode: .token, payProvider: .venice, modelID: m.id, localDownloadName: nil, ready: true, fallbackSummary: d.summary)
                }
            }
            if let np = nearPick(preferredMatchers) {
                used.insert("near::\(np.id)")
                return ChatSuggestion(preset: preset, title: preset.title, modelDisplayName: np.name, providerDisplayName: "NEAR AI", badge: "TEE", targetMode: .near, payProvider: nil, modelID: np.id, localDownloadName: nil, ready: true, fallbackSummary: d.summary)
            }
            if !settings.offlineSessionEnforced && settings.securityProfile.allowsTokenInference {
                for p in PayProvider.allCases where p.isCompat && compatIsReady(p) {
                    let list = compatModels[p] ?? []
                    let picked = list.first(where: { m in !used.contains("token:\(p.rawValue):\(m.id)") && preferredMatchers.contains { m.id.lowercased().contains($0) || m.name.lowercased().contains($0) } })
                        ?? list.first(where: { !used.contains("token:\(p.rawValue):\($0.id)") })
                    let mid = picked?.id ?? p.defaultModelID, mname = picked?.name ?? Self.shortModelName(mid)
                    if !used.contains("token:\(p.rawValue):\(mid)") {
                        used.insert("token:\(p.rawValue):\(mid)")
                        return ChatSuggestion(preset: preset, title: preset.title, modelDisplayName: mname, providerDisplayName: p.shortTitle, badge: "Cloud", targetMode: .token, payProvider: p, modelID: mid, localDownloadName: nil, ready: true, fallbackSummary: d.summary)
                    }
                }
            }
            if let local = (preset == .coding ? codingLocal : installedLocal.first(where: { !used.contains("llama::\($0.model.name)") })) ?? fastLocal,
               !used.contains("llama::\(local.model.name)") {
                used.insert("llama::\(local.model.name)")
                return ChatSuggestion(preset: preset, title: preset.title, modelDisplayName: local.model.label, providerDisplayName: "Local", badge: "Free · Offline", targetMode: .llama, payProvider: nil, modelID: nil, localDownloadName: local.model.name, ready: true, fallbackSummary: d.summary)
            }
            let targetMode: Kind = switch d.rail { case .near: .near; case .zkapi: .v; case .venice, .surplus, .boundless: .token }
            let targetPay: PayProvider? = switch d.rail { case .venice: .venice; case .surplus: .surplus; case .boundless: .boundless; case .near, .zkapi: nil }
            return ChatSuggestion(preset: preset, title: preset.title, modelDisplayName: d.rail.title, providerDisplayName: d.rail.privacyBadge, badge: d.rail.privacyBadge, targetMode: targetMode, payProvider: targetPay, modelID: nil, localDownloadName: nil, ready: d.ready, fallbackSummary: d.summary)
        }
        return [pickFor(.coding), pickFor(.reasoning), pickFor(.fast)]
    }

    func applySuggestion(_ s: ChatSuggestion, inPopout: Bool = false) {
        settings.smartPrivatePreset = s.preset
        agentOn = false
        if let localName = s.localDownloadName, let dl = downloads.first(where: { $0.model.name == localName }) {
            chooseLocalModel(dl); selectMode(.llama, inPopout: inPopout); return
        }
        selectMode(s.targetMode, inPopout: inPopout)
        if s.targetMode == .near, let mid = s.modelID { settings.nearModel = mid }
        else if s.targetMode == .token, let p = s.payProvider {
            selectPayProvider(p)
            if let mid = s.modelID {
                switch p {
                case .surplus: settings.surplusModel = SurplusChoice(id: mid, name: s.modelDisplayName)
                case .venice: if let m = veniceMode.offered.first(where: { $0.id == mid }) { settings.veniceModel = VeniceChoice(id: m.id, name: m.name, tier: m.tier) }
                case .boundless:
                    if settings.boundlessRail == .tempo { wallet.model = mid }
                    else { basePayments?.model = mid }
                default: settings.setCompatModel(mid, for: p)
                }
            }
        }
    }

    func activePayProvider(for conversation: Conversation?) -> PayProvider {
        if conversation?.baseDraftModel != nil { return .boundless }
        if let conversation, conversation.isAgent {
            if conversation.isVenice { return .venice }
            return conversation.tokenProvider.flatMap(PayProvider.init(rawValue:)) ?? .boundless
        }
        if let raw = conversation?.lastTokenProvider, let p = PayProvider(rawValue: raw) { return p }
        return settings.payProvider
    }

    func tokenUsesTor(for conversation: Conversation? = nil) -> Bool {
        let p = activePayProvider(for: conversation)
        if p == .primeInference { return settings.primeTor }
        if p.usesOrbioTor { return settings.orbioTor }
        if p.usesPearlTor { return settings.pearlTor }
        if p.usesGrayTor { return settings.grayViaTor }
        return p.usesTokenTor ? settings.tokenTor : false
    }

    var basePayments: BoundlessMode? { AppDelegate.current?.boundless }

    // Existing unstamped Boundless chats used a Tempo deposit. Never move them
    // to a different chain just because the next new chat uses that chain.
    func boundlessRail(for conversation: Conversation?) -> BoundlessRail {
        if conversation?.baseDraftModel != nil { return .base }
        if activePayProvider(for: conversation) == .boundlessKey { return .key }
        guard let conversation,
              !conversation.turns.isEmpty,
              conversation.isAgent || conversation.lastTokenProvider == PayProvider.boundless.rawValue else {
            return settings.boundlessRail
        }
        guard let turn = conversation.turns.last(where: { $0.cloudProviderID != nil }) else { return .tempo }
        return turn.boundlessNetwork.flatMap(BoundlessRail.init(rawValue:)) ?? .tempo
    }

    func usesBoundlessBase(_ conversation: Conversation?) -> Bool {
        activePayProvider(for: conversation) == .boundless && boundlessRail(for: conversation).isBase
    }

    func usesVenice(for conversation: Conversation?) -> Bool { activePayProvider(for: conversation) == .venice }
    func usesSurplus(for conversation: Conversation?) -> Bool { activePayProvider(for: conversation) == .surplus }

    func selectPayProvider(_ provider: PayProvider) {
        if selected?.baseDraftModel != nil && provider != .boundless {
            newConversation()
            kind = .token
        }
        let changed = settings.payProvider != provider
        if changed { settings.payProvider = provider; pendingProviderSwitch = nil }
        guard !settings.offlineSessionEnforced, settings.securityProfile.allowsTokenInference else { return }
        if provider.isCompat {
            Task { await loadCompatModels(for: provider) }
            return
        }
        if provider == .phala {
            Task { await phalaMode.refreshModels() }
            return
        }
        let keyMode = (provider == .venice && settings.venicePays == .key) || (provider == .surplus && settings.surplusPays == .key)
        guard changed, keyMode || settings.walletTermsAccepted, supervisor.phase == .running || !settings.tokenTor else { return }
        Task {
            switch provider {
            case .boundless:
                if settings.boundlessRail == .tempo { await wallet.refresh() }
                else { await basePayments?.refresh() }
            case .venice: if veniceMode.models == nil { await veniceMode.refresh() }
            case .surplus: if surplusMode.models == nil { await surplusMode.refresh() }
            default: break
            }
        }
    }

    func providerSwitchNeeded(
        for conversation: Conversation, excluding turn: UUID? = nil, approved: PayProvider? = nil
    ) -> (from: PayProvider, to: PayProvider, priorTurns: Int)? {
        guard kind(of: conversation) == .token, !isAgent(conversation) else { return nil }
        let target = settings.payProvider
        guard approved != target, let raw = conversation.lastTokenProvider,
              let prior = PayProvider(rawValue: raw), prior != target else { return nil }
        let priorTurns = conversation.turns.filter { $0.id != turn && $0.answer != nil }.count
        return priorTurns > 0 ? (prior, target, priorTurns) : nil
    }

    func cancelProviderSwitch() { pendingProviderSwitch = nil }

    func confirmProviderSwitchSendContext() {
        guard let pending = pendingProviderSwitch else { return }
        pendingProviderSwitch = nil
        guard selection == pending.conversation, settings.payProvider == pending.to,
              selected?.lastTokenProvider == pending.from.rawValue else {
            cloudComposerNotice = "The chat or provider changed. Review the request again."
            return
        }
        switch pending.action {
        case .submit(let reviewedDraft, let reviewedPicks):
            guard draft == reviewedDraft, picks == reviewedPicks else {
                cloudComposerNotice = "Your message changed. Review it before sending."
                return
            }
            submit(approvedProvider: pending.to)
        case .send(let turn): send(turn, in: pending.conversation, approvedProvider: pending.to)
        case .sendOriginal(let turn): sendOriginal(turn, in: pending.conversation, approvedProvider: pending.to)
        }
    }

    func confirmProviderSwitchNewThread() {
        guard let pending = pendingProviderSwitch else { return }
        pendingProviderSwitch = nil
        switch pending.action {
        case .submit(let written, let picked):
            agentOn = false; kind = .token; draft = ""
            newConversation()
            picks = picked; draft = written; submit()
        case .send(let turn), .sendOriginal(let turn):
            let asOriginal = { if case .sendOriginal = pending.action { return true }; return false }()
            guard var oldConversation = conversations.first(where: { $0.id == pending.conversation }),
                  let oldIndex = oldConversation.turns.firstIndex(where: { $0.id == turn }) else { return }
            let oldTurn = oldConversation.turns[oldIndex]
            let newTurn = Turn(original: oldTurn.original, reworded: asOriginal ? nil : oldTurn.reworded)
            if oldTurn.answer == nil {
                oldConversation.turns.remove(at: oldIndex); sendStops[turn] = nil; update(oldConversation)
            }
            agentOn = false; kind = .token; newConversation()
            guard var fresh = selected else { return }
            if let tmTitle = oldConversation.taskmarketTitle { fresh.taskmarketTitle = tmTitle }
            mark(&fresh, as: .token); fresh.turns.append(newTurn); opened = newTurn.id; update(fresh)
            send(newTurn.id, in: fresh.id)
        }
    }

    /// Edit only a fresh linked draft. Its model is independent of the default for other chats.
    func changeBaseDraftModel(to model: String) -> Bool {
        guard var chat = selected, chat.baseDraftModel != nil, chat.turns.isEmpty,
              settings.boundlessRail == .base else { return false }
        chat.baseDraftModel = model
        reviewingCloudRequest = nil
        keepDraft()
        update(chat)
        return true
    }

    func separatesModes(for conversation: Conversation) -> Bool {
        !conversation.turns.isEmpty || conversation.isIsolatedLocal || conversation.baseDraftModel != nil
    }

    func selectMode(_ mode: Kind, inPopout: Bool = false) {
        guard isOpen, isModeAllowed(mode) else { return }
        Speed.untilDrawn("mode switch")
        let app = AppDelegate.current, popped = app?.mainSelection.poppedOutConversationID
        let followPopout = inPopout || (popped != nil && app?.popoutChat.isVisible == true && app?.mainWindow.isVisibleAndKey != true && (selection == popped || app?.popoutChat.isVisibleAndKey == true))
        if followPopout, let popped, selection != popped { selection = popped }
        if let selected, selected.isContextIsolated, separatesModes(for: selected) {
            if mode != kind(of: selected) { newConversation() }
        } else if selected?.turns.isEmpty != true {
            let typed = draft; draft = ""
            newConversation()
            if !Self.isBlank(typed) { draft = Self.isBlank(draft) ? typed : draft + "\n\n" + typed }
        }
        kind = mode
        if followPopout, let id = selection { app?.mainSelection.poppedOutConversationID = id }
    }

    func startChatForModelChange(in mode: Kind) {
        let usesAgent = selected.map(isAgent) ?? agentOn
        selectMode(mode)
        agentOn = usesAgent
    }
}
