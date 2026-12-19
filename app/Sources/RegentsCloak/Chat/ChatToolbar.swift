import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

let torSymbol = "point.3.connected.trianglepath.dotted"

enum CloudPickerProvider: String, CaseIterable, Identifiable {
    case zkapi, near, phala, blackthorn, boundless, venice, surplus, chutes
    case orbioIncognito, orbioGateway, openGradientPrivate, openGradientVerified
    case pearl, primeInference, openRouter, engy, deepInfra, akashMl, malibu, gray
    var id: Self { self }
    static let privateGroup: [Self] = [
        .zkapi, .near, .phala, .blackthorn, .boundless, .venice, .surplus, .chutes,
        .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified,
    ]
    static let otherGroup: [Self] = [
        .pearl, .primeInference, .openRouter, .engy, .deepInfra, .akashMl, .malibu, .gray,
    ]
    var title: String {
        switch self {
        case .zkapi: Chat.Kind.v.name
        case .near: Chat.Kind.near.name
        case .phala: "Phala"
        case .blackthorn: "Blackthorn"
        case .boundless: "Boundless"
        case .venice: "Venice"
        case .surplus: "Surplus"
        case .chutes: "Chutes"; case .orbioIncognito: "Orbio Incognito"; case .orbioGateway: "Orbio Gateway"
        case .openGradientPrivate: "OpenGradient Private"; case .openGradientVerified: "OpenGradient Verified"
        case .pearl: "Pearl"; case .primeInference: "Prime"; case .openRouter: "OpenRouter"; case .engy: "Engy"; case .deepInfra: "DeepInfra"; case .akashMl: "AkashML"; case .malibu: "Malibu"
        case .gray: "Gray.ai"
        }
    }
    var logo: SettingsView.CloudProviderTab {
        switch self {
        case .zkapi: .zkapi
        case .near: .near
        case .phala: .phala
        case .blackthorn: .blackthorn
        case .boundless: .boundless
        case .venice: .venice
        case .surplus: .surplus
        case .chutes: .chutes; case .orbioIncognito, .orbioGateway: .orbio; case .openGradientPrivate, .openGradientVerified: .openGradient
        case .pearl: .pearl; case .primeInference: .primeInference; case .openRouter: .openRouter; case .engy: .engy; case .deepInfra: .deepInfra; case .akashMl: .akashMl; case .malibu: .malibu
        case .gray: .gray
        }
    }
    var chatKind: Chat.Kind { self == .zkapi ? .v : (self == .near ? .near : .token) }
    var payProvider: PayProvider? {
        switch self {
        case .zkapi, .near: nil
        case .phala: .phala
        case .blackthorn: .blackthorn
        case .boundless: .boundless
        case .venice: .venice
        case .surplus: .surplus
        case .chutes: .chutes; case .orbioIncognito: .orbioIncognito; case .orbioGateway: .orbioGateway
        case .openGradientPrivate: .openGradientPrivate; case .openGradientVerified: .openGradientVerified
        case .pearl: .pearl; case .primeInference: .primeInference; case .openRouter: .openRouter; case .engy: .engy; case .deepInfra: .deepInfra; case .akashMl: .akashMl; case .malibu: .malibu
        case .gray: .gray
        }
    }
    func isAllowed(in profile: SecurityProfile) -> Bool {
        switch self { case .zkapi: profile.allowsZkAPI; case .near: profile.allowsNear; default: profile.allowsTokenInference }
    }

    static func from(kind: Chat.Kind, payProvider: PayProvider) -> Self? {
        switch kind {
        case .llama: nil
        case .near: .near
        case .v: .zkapi
        case .token: allCases.first { $0.payProvider == payProvider } ?? .boundless
        }
    }

    struct ModelEntry: Identifiable {
        let id: String
        var name: String
        let detail: String
        let selected: Bool
        var section: String? = nil
        var isUncensored: Bool = false
        var priceSummary: String? = nil
        var veniceTier: VeniceTier? = nil
        var createdAt: Date? = nil
        var freshnessBadge: CloudModelFreshness.Badge? = nil
        var privacyBadge: CloudModelPrivacyBadge? = nil
        var servingOptions: [CloudModelServingOption] = []

        var isUncensoredOrAbliterated: Bool {
            if isUncensored || section == "NEAR AI Red" { return true }
            let haystack = "\(id) \(name) \(detail)".lowercased()
            return haystack.contains("uncensored") || haystack.contains("abliterated") || haystack.contains("unbound")
        }
    }

    private static let usdPerMillionFormat = Decimal.FormatStyle.Currency(code: "USD").precision(.fractionLength(2...4))

    static func priceText(_ input: Decimal, _ output: Decimal) -> String {
        "\(input.formatted(usdPerMillionFormat)) / \(output.formatted(usdPerMillionFormat)) per 1M"
    }

    @MainActor
    static func privateRoutePoolForCurrentApp() -> [CloudPrivateRouteMatch] {
        if let chat = AppDelegate.current?.madeChat {
            return privateRoutePool(chat: chat)
        }
        guard AppSettings.standard.effectiveSecurityProfile.allowsNear else { return [] }
        return NearModel.defaultCatalog.map {
            CloudPrivateRouteMatch(
                providerID: Self.near.rawValue,
                providerTitle: "NEAR AI",
                modelID: $0.id,
                modelName: $0.name,
                strength: .verifiedTEE,
                guaranteeLabel: "Verified TEE",
                priceSummary: $0.pricingLabel,
                isConfigured: false
            )
        }
    }

    @MainActor
    static func privateRoutePool(chat: Chat) -> [CloudPrivateRouteMatch] {
        let profile = chat.settings.effectiveSecurityProfile
        var pool: [CloudPrivateRouteMatch] = []
        if profile.allowsNear {
            let configured = chat.nearMode.hasKey == true && chat.nearMode.keyVerification != .rejected
            for m in chat.nearMode.models {
                pool.append(CloudPrivateRouteMatch(
                    providerID: Self.near.rawValue,
                    providerTitle: "NEAR AI",
                    modelID: m.id,
                    modelName: m.name,
                    strength: .verifiedTEE,
                    guaranteeLabel: "Verified TEE",
                    priceSummary: m.pricingLabel,
                    isConfigured: configured
                ))
            }
        }
        if profile.allowsTokenInference {
            let phalaReady = chat.phalaMode.hasKey == true
            for m in chat.phalaMode.models {
                let price = m.inputPerMillion.flatMap { i in m.outputPerMillion.map { Self.priceText(i, $0) } }
                pool.append(CloudPrivateRouteMatch(
                    providerID: Self.phala.rawValue,
                    providerTitle: "Phala",
                    modelID: m.id,
                    modelName: m.name,
                    strength: .verifiedTEE,
                    guaranteeLabel: "Attested Gateway",
                    priceSummary: price,
                    isConfigured: phalaReady
                ))
            }
            let veniceReady: Bool = switch chat.settings.venicePays {
            case .key: chat.veniceMode.isKeyRouteAvailable()
            case .wallet: (chat.veniceMode.credit?.usd ?? 0) > 0 || (chat.veniceMode.funds?.units ?? 0) > 0
            }
            for m in chat.veniceMode.offered where !m.offline && m.tier.isVenicePrivate {
                pool.append(CloudPrivateRouteMatch(
                    providerID: Self.venice.rawValue,
                    providerTitle: "Venice",
                    modelID: m.id,
                    modelName: m.name,
                    strength: .zeroRetentionContract,
                    guaranteeLabel: m.tier == .tee ? "Venice TEE · zero-retention" : "Venice Private · zero-retention",
                    priceSummary: Self.priceText(m.input, m.output),
                    isConfigured: veniceReady
                ))
            }
            let orbioReady = chat.compatIsReady(.orbioIncognito)
            for m in chat.compatModels[.orbioIncognito] ?? [] {
                let price = (m.inputPerMillion != nil && m.outputPerMillion != nil) ? Self.priceText(m.inputPerMillion!, m.outputPerMillion!) : nil
                pool.append(CloudPrivateRouteMatch(
                    providerID: Self.orbioIncognito.rawValue,
                    providerTitle: "Orbio Incognito",
                    modelID: m.id,
                    modelName: m.name,
                    strength: .verifiedTEE,
                    guaranteeLabel: "Attested TEE",
                    priceSummary: price,
                    isConfigured: orbioReady
                ))
            }
        }
        return pool
    }

    @MainActor
    private func isTorEnabled(settings: AppSettings) -> Bool {
        switch self {
        case .near: settings.nearTor
        case .orbioIncognito, .orbioGateway: settings.orbioTor
        case .primeInference: settings.primeTor
        case .pearl: settings.pearlTor
        case .blackthorn: settings.blackthornTor
        case .gray: settings.grayViaTor
        default: settings.tokenTor
        }
    }

    @MainActor
    private func isZDREnabled(settings: AppSettings) -> Bool {
        switch self {
        case .openRouter: settings.openrouterRequireZDR
        case .engy: settings.engyRequireZDR
        case .surplus: settings.surplusRequireZDR
        default: false
        }
    }

    @MainActor
    func applyServingOption(
        _ option: CloudModelServingOption,
        modelID: String,
        displayName: String,
        chat: Chat,
        select: @MainActor (CloudPickerProvider, String, String) -> Void,
        openConfigure: @MainActor (CloudPickerProvider) -> Void
    ) {
        chat.settings.markCloudModelConfigured(provider: rawValue, modelID: modelID)
        switch option.action {
        case .keepModel(let torEnabled, let zdrEnabled):
            if let tor = torEnabled {
                switch self {
                case .near: chat.settings.nearTor = tor
                case .orbioIncognito, .orbioGateway: chat.settings.orbioTor = tor
                case .primeInference: chat.settings.primeTor = tor
                case .pearl:
                    chat.settings.pearlTor = tor
                    PearlStore.syncViaTor(tor)
                case .blackthorn: chat.settings.blackthornTor = tor
                case .gray:
                    chat.settings.grayViaTor = tor
                    GrayStore.syncViaTor(tor)
                default: chat.settings.tokenTor = tor
                }
            }
            if let zdr = zdrEnabled {
                switch self {
                case .openRouter: chat.settings.openrouterRequireZDR = zdr
                case .engy: chat.settings.engyRequireZDR = zdr
                case .surplus: chat.settings.surplusRequireZDR = zdr
                default: break
                }
            }
            select(self, modelID, displayName)
        case .switchProvider(let targetProviderID, let targetModelID, let targetModelName):
            guard let targetProvider = CloudPickerProvider(rawValue: targetProviderID) else {
                select(self, modelID, displayName)
                return
            }
            chat.settings.markCloudModelConfigured(provider: targetProvider.rawValue, modelID: targetModelID)
            select(targetProvider, targetModelID, targetModelName)
            if option.requiresSetup {
                openConfigure(targetProvider)
            }
        }
    }

    @MainActor
    func enrich(_ raw: ModelEntry, chat: Chat, privatePool: [CloudPrivateRouteMatch], now: Date = .now) -> ModelEntry {
        var entry = raw
        entry.freshnessBadge = CloudModelFreshnessStore.shared.badge(
            provider: rawValue,
            modelID: raw.id,
            inlineCreatedAt: raw.createdAt,
            now: now
        )
        let matches = CloudModelServingPlanner.findPrivateMatches(
            for: raw.id,
            excludingProviderID: rawValue,
            candidates: privatePool
        )
        let ctx = CloudModelServingPlanner.Context(
            providerID: rawValue,
            providerTitle: title,
            modelID: raw.id,
            modelName: raw.name,
            priceSummary: raw.priceSummary,
            veniceTier: raw.veniceTier,
            torEnabled: isTorEnabled(settings: chat.settings),
            zdrEnabled: isZDREnabled(settings: chat.settings),
            surplusZDRAvailable: chat.surplusMode.providerCatalog?.zdrRoutingAvailable == true,
            privateMatches: matches
        )
        entry.privacyBadge = CloudModelServingPlanner.privacyBadge(for: ctx)
        entry.servingOptions = CloudModelServingPlanner.servingOptions(for: ctx)
        return entry
    }

    @MainActor
    func newModelNames(chat: Chat, now: Date = .now) -> [String] {
        let items: [(id: String, name: String, createdAt: Date?)] = switch self {
        case .near: chat.nearMode.models.map { ($0.id, $0.name, $0.createdAt) }
        case .phala: chat.phalaMode.models.map { ($0.id, $0.name, $0.createdAt) }
        case .venice: chat.veniceMode.offered.filter { !$0.offline }.map { ($0.id, $0.name, $0.createdAt) }
        case .surplus: chat.surplusMode.offered.map { ($0.id, $0.name, $0.createdAt) }
        case .boundless:
            if chat.settings.boundlessRail != .tempo {
                (chat.basePayments?.models ?? []).map { ($0.id, Chat.shortModelName($0.id), nil) }
            } else { (chat.wallet.look?.models ?? []).map { ($0.id, Chat.shortModelName($0.id), $0.createdAt) } }
        case .zkapi: (chat.payer.models ?? []).map { ($0.id, Chat.shortModelName($0.id), $0.createdAt) }
        default: payProvider.map { (chat.compatModels[$0] ?? []).map { ($0.id, $0.name, $0.createdAt) } } ?? []
        }
        return items.compactMap { item in
            CloudModelFreshnessStore.shared.badge(provider: rawValue, modelID: item.id, inlineCreatedAt: item.createdAt, now: now) != nil ? item.name : nil
        }
    }

    @MainActor
    func activeModelMetadata(chat: Chat, conversation: Conversation?, now: Date = .now) -> (freshness: CloudModelFreshness.Badge?, privacy: CloudModelPrivacyBadge?) {
        let entries = modelEntries(chat: chat, conversation: conversation, isActive: true)
        if let active = entries.first(where: \.selected) {
            return (active.freshnessBadge, active.privacyBadge)
        }
        let activeID: String? = switch self {
        case .near: chat.resolvedNearModelID(for: conversation)
        case .phala: chat.phalaMode.selectedModelID
        case .venice: conversation?.venice?.model ?? chat.veniceMode.effectiveChoice?.id
        case .surplus: conversation?.surplus?.model ?? chat.surplusMode.effectiveChoice?.id
        case .boundless: chat.resolvedTokenModel(for: .boundless, conversation: conversation, preferSettingsFallback: false).id
        case .zkapi: chat.payer.model ?? chat.settings.vModel
        default: payProvider.map { chat.settings.compatModel(for: $0) }
        }
        guard let activeID, !activeID.isEmpty else { return (nil, nil) }
        let pool = Self.privateRoutePool(chat: chat)
        let veniceTier: VeniceTier? = self == .venice ? (conversation?.venice?.tier ?? chat.veniceMode.effectiveChoice?.tier) : nil
        let synthetic = enrich(
            ModelEntry(id: activeID, name: Chat.shortModelName(activeID), detail: "", selected: true, veniceTier: veniceTier),
            chat: chat,
            privatePool: pool,
            now: now
        )
        return (synthetic.freshnessBadge, synthetic.privacyBadge)
    }

    private static func surplusEntry(_ m: SurplusModel, selected: String?, isActive: Bool) -> ModelEntry {
        let disc = m.bestDiscountPct.map { $0 >= 1 ? "-\(Int($0.rounded()))% · " : "" } ?? ""
        let price = priceText(m.inputPerMillion, m.outputPerMillion)
        return ModelEntry(id: m.id, name: m.name, detail: "\(disc)\(m.provider) · \(price)", selected: isActive && m.id == selected, priceSummary: price, createdAt: m.createdAt)
    }

    @MainActor
    func filteredModelEntries(
        chat: Chat,
        conversation: Conversation?,
        isActive: Bool,
        query q: String,
        uncensoredOnly: Bool = false,
        limit: Int
    ) -> (total: Int, uncensoredCount: Int, items: [ModelEntry]) {
        let pool = Self.privateRoutePool(chat: chat)
        let now = Date.now
        let entries: [ModelEntry]
        if self == .surplus {
            let all = chat.surplusMode.offered, sel = conversation?.surplus?.model ?? chat.surplusMode.effectiveChoice?.id
            entries = all.map { enrich(Self.surplusEntry($0, selected: sel, isActive: isActive), chat: chat, privatePool: pool, now: now) }
        } else {
            entries = modelEntries(chat: chat, conversation: conversation, isActive: isActive, privatePool: pool, now: now)
        }
        let matched = q.isEmpty ? entries : entries.filter { Self.matchesFilter($0, query: q) }
        let uncensoredCount = matched.count(where: \.isUncensoredOrAbliterated)
        let scoped = uncensoredOnly && uncensoredCount > 0 ? matched.filter(\.isUncensoredOrAbliterated) : matched
        let ordered = Self.floatNewToTop(scoped)
        return (entries.count, uncensoredCount, self == .boundless ? ordered : Array(ordered.prefix(limit)))
    }

    static func matchesFilter(_ entry: ModelEntry, query q: String) -> Bool {
        if entry.name.lowercased().contains(q) || entry.id.lowercased().contains(q) || entry.detail.lowercased().contains(q) { return true }
        if q == "new", entry.freshnessBadge != nil { return true }
        if (q.contains("uncensored") || q.contains("abliterated") || q.contains("unbound")), entry.isUncensoredOrAbliterated { return true }
        if let priv = entry.privacyBadge, priv.label.lowercased().contains(q) { return true }
        return false
    }

    private static func floatNewToTop(_ entries: [ModelEntry]) -> [ModelEntry] {
        let fresh = entries.filter { $0.freshnessBadge != nil }
        guard !fresh.isEmpty else { return entries }
        return fresh + entries.filter { $0.freshnessBadge == nil }
    }

    @MainActor
    func modelEntries(chat: Chat, conversation: Conversation?, isActive: Bool, privatePool: [CloudPrivateRouteMatch]? = nil, now: Date = .now) -> [ModelEntry] {
        let pool = privatePool ?? Self.privateRoutePool(chat: chat)
        let raw: [ModelEntry]
        switch self {
        case .near:
            let sel = chat.resolvedNearModelID(for: conversation)
            let standard = chat.nearMode.standardModels.map {
                ModelEntry(id: $0.id, name: $0.name, detail: $0.compactSummary.isEmpty ? "Sealed hardware" : $0.compactSummary, selected: isActive && $0.id == sel, priceSummary: $0.pricingLabel, createdAt: $0.createdAt)
            }
            let red = chat.nearMode.redTeamModels.map {
                ModelEntry(
                    id: $0.id,
                    name: $0.name,
                    detail: $0.compactSummary.isEmpty ? "Sealed hardware" : $0.compactSummary,
                    selected: isActive && $0.id == sel,
                    section: "NEAR AI Red",
                    isUncensored: true,
                    priceSummary: $0.pricingLabel,
                    createdAt: $0.createdAt
                )
            }
            raw = standard + red
        case .phala:
            let sel = chat.phalaMode.selectedModelID
            let make: (PhalaModel, String?) -> ModelEntry = { m, section in
                let price = m.inputPerMillion.flatMap { i in m.outputPerMillion.map { Self.priceText(i, $0) } }
                return ModelEntry(
                    id: m.id,
                    name: m.name,
                    detail: price ?? "Verified TEE",
                    selected: isActive && m.id == sel,
                    section: section,
                    isUncensored: m.isUncensored,
                    priceSummary: price,
                    createdAt: m.createdAt
                )
            }
            raw = chat.phalaMode.standardModels.map { make($0, nil) } + chat.phalaMode.uncensoredModels.map { make($0, "") }
        case .venice:
            let sel = conversation?.venice?.model ?? chat.veniceMode.effectiveChoice?.id
            raw = chat.veniceMode.offered.filter { !$0.offline }.map {
                let price = Self.priceText($0.input, $0.output)
                return ModelEntry(id: $0.id, name: $0.name, detail: "\($0.tier.name) · \(price)", selected: isActive && $0.id == sel, priceSummary: price, veniceTier: $0.tier, createdAt: $0.createdAt)
            }
        case .surplus:
            let sel = conversation?.surplus?.model ?? chat.surplusMode.effectiveChoice?.id
            raw = chat.surplusMode.offered.map { Self.surplusEntry($0, selected: sel, isActive: isActive) }
        case .boundless:
            if let payments = chat.basePayments, chat.settings.boundlessRail != .tempo {
                let pinned = chat.boundlessRail(for: conversation) == payments.rail
                    ? chat.resolvedTokenModel(for: .boundless, conversation: conversation, preferSettingsFallback: true).id : nil
                raw = payments.models.map { model in
                    let price = model.pricing.map { Self.priceText($0.input, $0.output) }
                    return ModelEntry(id: model.id, name: Chat.shortModelName(model.id), detail: price ?? "Price unavailable",
                                      selected: isActive && model.id == pinned, priceSummary: price)
                }
                break
            }
            raw = (chat.wallet.look?.models ?? []).sorted { $0.pricing.output < $1.pricing.output }.map {
                let price = Self.priceText(Decimal($0.pricing.input), Decimal($0.pricing.output))
                return ModelEntry(
                    id: $0.id, name: Chat.shortModelName($0.id), detail: price,
                    selected: isActive && chat.boundlessRail(for: conversation) == .tempo && $0.id == chat.wallet.model,
                    priceSummary: price, createdAt: $0.createdAt)
            }
        case .zkapi:
            let models = chat.payer.models ?? []
            let rec = Payer.recommendedModels.compactMap { id in models.first { $0.id == id } }
            raw = (rec + models.filter { !Payer.recommendedModels.contains($0.id) }).map { m in
                let hold = Money.dollars(microUSD: m.cap)
                let price = chat.payer.prices?[m.id]?.perMillion.map { Self.priceText($0.input, $0.output) }
                let det = price.map { "\($0) · \(hold) hold" } ?? "\(hold) temporary hold"
                return ModelEntry(id: m.id, name: Chat.shortModelName(m.id), detail: det, selected: isActive && m.id == chat.payer.model, priceSummary: price, createdAt: m.createdAt)
            }
        default:
            guard let pay = payProvider else { return [] }
            let sel = chat.settings.compatModel(for: pay)
            raw = (chat.compatModels[pay] ?? []).map { m in
                let price = (m.inputPerMillion != nil && m.outputPerMillion != nil) ? Self.priceText(m.inputPerMillion!, m.outputPerMillion!) : nil
                let det = [m.subtitle, price].compactMap { $0 }.joined(separator: " · ")
                return ModelEntry(id: m.id, name: m.name, detail: det, selected: isActive && m.id == sel, priceSummary: price, createdAt: m.createdAt)
            }
        }
        let names = self == .boundless ? Dictionary(grouping: raw, by: \.name) : [:]
        return raw.map {
            var item = $0
            if (names[item.name]?.count ?? 0) > 1 { item.name = item.id }
            return enrich(item, chat: chat, privatePool: pool, now: now)
        }
    }

    @MainActor
    func isLoadingModels(chat: Chat) -> Bool {
        if self == .boundless {
            return chat.settings.boundlessRail == .tempo ? chat.wallet.working > 0 : chat.basePayments?.refreshing == true
        }
        if self == .phala { return chat.phalaMode.loadingModels }
        return payProvider.map { $0.isCompat && chat.compatLoading.contains($0) } ?? false
    }

    @MainActor
    func emptyModelHint(chat: Chat, filter: String, uncensoredOnly: Bool = false) -> String {
        if let pay = payProvider, pay.isCompat, let err = chat.compatErrors[pay] { return err }
        if uncensoredOnly {
            return filter.isEmpty
                ? "No uncensored or abliterated models available on \(title)."
                : "No uncensored or abliterated models match “\(filter)”."
        }
        if !filter.isEmpty { return "No models match “\(filter)”." }
        return switch self {
        case .zkapi: "Start Tor to load Anon Inference models."
        case .boundless:
            if let payments = chat.basePayments, payments.rail != .tempo {
                payments.refusal ?? payments.message ?? "Open Boundless in Cloud to load models."
            } else { "Open Boundless in Cloud to load Tempo models." }
        case .venice: "Venice models appear once Cloak can reach Venice."
        case .phala: chat.phalaMode.modelsError ?? "Phala models appear once Cloak can reach Phala."
        case .surplus: chat.surplusMode.listStop?.message ?? "Surplus models appear once Cloak can reach Surplus."
        default: "Configure \(title) in Cloud AI or tap Refresh to load its model catalog."
        }
    }

    @MainActor
    func applyModelChoice(id modelID: String, displayName: String, chat: Chat) {
        switch self {
        case .near: chat.settings.nearModel = modelID
        case .zkapi: chat.settings.vModel = modelID
        case .boundless:
            if chat.settings.boundlessRail == .tempo { chat.wallet.model = modelID }
            else { chat.basePayments?.model = modelID }
        case .venice:
            if let m = chat.veniceMode.offered.first(where: { $0.id == modelID }) {
                chat.settings.veniceModel = VeniceChoice(id: m.id, name: m.name, tier: m.tier)
            }
        case .surplus:
            chat.settings.surplusModel = SurplusChoice(id: modelID, name: displayName)
        default:
            if let pay = payProvider { chat.settings.setCompatModel(modelID, for: pay) }
        }
    }

    @MainActor
    func loadModels(chat: Chat, force: Bool = false) async {
        switch self {
        case .near: if force || chat.nearMode.models.isEmpty { await chat.nearMode.refreshModels(force: force) }
        case .venice: if force || chat.veniceMode.models == nil { await chat.veniceMode.refreshModels() }
        case .phala: await chat.phalaMode.refreshModels(force: force)
        case .surplus: if force || chat.surplusMode.models == nil { await chat.surplusMode.refreshModels(force: force) }
        case .boundless:
            if let payments = chat.basePayments, payments.rail != .tempo {
                if force || payments.models.isEmpty { await payments.refresh() }
            } else if force || chat.wallet.look == nil { await chat.wallet.refresh() }
        case .zkapi:
            if chat.supervisor.phase == .running {
                if force || chat.payer.models == nil { try? await chat.payer.loadModels() }
                if force || chat.payer.prices == nil { try? await chat.payer.loadPrices() }
            }
        default:
            if let pay = payProvider { await chat.loadCompatModels(for: pay, force: force) }
        }
    }
}

struct UncensoredModelFilterChip: View {
    @Binding var isOn: Bool
    let count: Int

    var body: some View {
        Button { isOn.toggle() } label: {
            HStack(spacing: 5) {
                Image(systemName: "shield.slash").font(.caption2).accessibilityHidden(true)
                Text("Uncensored / Abliterated").font(.caption.weight(.medium))
                Text("\(count)")
                    .font(.caption2.weight(.semibold).monospacedDigit())
                    .padding(.horizontal, 5).padding(.vertical, 1)
                    .background(isOn ? Color.white.opacity(0.22) : Color.primary.opacity(0.08), in: Capsule())
            }
            .foregroundStyle(isOn ? Color.white : Color.primary)
            .padding(.horizontal, 8).padding(.vertical, 4)
            .background(
                isOn ? AnyShapeStyle(.tint) : AnyShapeStyle(Color.primary.opacity(0.06)),
                in: RoundedRectangle(cornerRadius: 6)
            )
            .overlay {
                if !isOn {
                    RoundedRectangle(cornerRadius: 6).stroke(Color.primary.opacity(0.14), lineWidth: 1)
                }
            }
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isOn ? .isSelected : [])
        .accessibilityLabel("Filter Uncensored / Abliterated models, \(count) available")
    }
}

struct TitlebarModePill: View {
    @Bindable var chat: Chat; let kind: Chat.Kind; var conversation: Conversation? = nil; var isPopout = false; let showLlamaSettings, showNearSettings: () -> Void
    private struct PendingServingChoice {
        let provider: CloudPickerProvider
        let entry: CloudPickerProvider.ModelEntry
    }

    @State private var localServerModels: [DiscoveredLocalModel]?
    @State private var inspectedCloud: CloudPickerProvider?
    @State private var pendingServingChoice: PendingServingChoice?
    @State private var modelFilter = ""
    @State private var uncensoredOnly = false
    @State private var availDiskText = ""
    @State private var showUnconfiguredCloud = false
    @AppStorage("sh.regents.cloak.pickerShowCredits") private var showCredits = false
    @Environment(\.colorSchemeContrast) private var contrast
    @ScaledMetric(relativeTo: .body) private var chevronSize: CGFloat = 9

    private var target: Conversation? { conversation ?? chat.selected }
    private var primaryPlaceLabel: String { kind == .token ? (chat.activeProviderName(for: kind, conversation: target) ?? "Boundless") : kind.name }
    private var modelLabel: String { (kind == .llama ? chat.settings.externalLocalSelection?.displayName : nil) ?? chat.activeModelName(for: kind, conversation: target) }
    private var hasTurnsLocked: Bool { target.map { chat.separatesModes(for: $0) } ?? false }
    private var activeCloudProvider: CloudPickerProvider? {
        CloudPickerProvider.from(kind: kind, payProvider: chat.activePayProvider(for: target))
    }
    private var activeCloudMeta: (freshness: CloudModelFreshness.Badge?, privacy: CloudModelPrivacyBadge?) {
        activeCloudProvider?.activeModelMetadata(chat: chat, conversation: target) ?? (nil, nil)
    }
    private var pillTooltip: String {
        var parts = ["Run on \(primaryPlaceLabel) · \(chat.activeModelFullName(for: kind, conversation: target))"]
        if let freshness = activeCloudMeta.freshness { parts.append(freshness.tooltip) }
        if let privacy = activeCloudMeta.privacy { parts.append("\(privacy.label): \(privacy.tooltip)") }
        parts.append("Click to choose where this chat runs.")
        return parts.joined(separator: " ")
    }

    var body: some View {
        let meta = activeCloudMeta
        Button { chat.showingModelPicker.toggle() } label: {
            HStack(spacing: 5) {
                if let logo = CloudProviderLogo.forChat(kind: kind, providerName: primaryPlaceLabel) { CloudProviderLogo(provider: logo, size: 14) }
                else { Image(systemName: kind.symbol).imageScale(.small).foregroundStyle(kind.tint).accessibilityHidden(true) }
                Text(primaryPlaceLabel).fontWeight(.medium).lineLimit(1).fixedSize(horizontal: true, vertical: false)
                Text("·").foregroundStyle(.tertiary).accessibilityHidden(true)
                Text(modelLabel).foregroundStyle(contrast == .increased ? Color.primary : Color.secondary).lineLimit(1).truncationMode(.tail).frame(minWidth: 0)
                if let privacy = meta.privacy {
                    Image(systemName: privacy.symbol)
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(privacy.isCurrentlyPrivate ? Color.green : Color.teal)
                        .accessibilityLabel(privacy.label)
                }
                Image(systemName: "chevron.down").font(.system(size: chevronSize, weight: .semibold)).foregroundStyle(.tertiary).accessibilityHidden(true)
            }.fixedSize(horizontal: false, vertical: true).padding(.horizontal, 8).padding(.vertical, 4)
        }
        .buttonStyle(.tactile(cornerRadius: 8, pressScale: 0.97, hoverOpacity: 0.08))
        .arrivalPulse(kind == .llama ? .localChatComposer : .cloudChatComposer, cornerRadius: 8)
        .popover(isPresented: $chat.showingModelPicker, arrowEdge: .bottom) {
            HStack(alignment: .top, spacing: 0) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        if chat.settings.effectiveSecurityProfile.allowsAnyCloud {
                            HStack(spacing: 8) {
                                Text("Models & Providers").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                                Spacer(minLength: 4)
                                Toggle("Show Credits", isOn: $showCredits)
                                    .toggleStyle(.switch)
                                    .controlSize(.mini)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .tip("Show funds and account credits for every cloud provider")
                            }
                            .padding(.horizontal, 6)
                            Divider()
                        }
                        if hasTurnsLocked {
                            Text("Switching between local and cloud opens a new chat so history stays isolated.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        localSection
                        Divider()
                        cloudSection
                        if chat.settings.effectiveSecurityProfile == .privateCloud { Divider(); suggestionsSection }
                        Divider()
                        HStack(spacing: 12) {
                            Button("Local Models…") { chat.showingModelPicker = false; showLlamaSettings() }.buttonStyle(.link)
                            if chat.settings.effectiveSecurityProfile.allowsAnyCloud {
                                Button("Cloud AI…") { chat.showingModelPicker = false; AppDelegate.current?.showCloudAndFunds() }.buttonStyle(.link)
                            }
                            Spacer()
                            Button("Welcome") { chat.showingModelPicker = false; chat.showingTour = true }.buttonStyle(.link)
                        }.font(.caption).padding(.horizontal, 4)
                    }.padding(12)
                }
                .frame(width: 392)
                if let inspected = inspectedCloud, chat.settings.effectiveSecurityProfile.allowsAnyCloud {
                    Divider()
                    if let choice = pendingServingChoice, choice.provider == inspected {
                        CloudModelServingChooserView(
                            modelName: choice.entry.name,
                            providerTitle: inspected.title,
                            freshnessBadge: choice.entry.freshnessBadge,
                            options: choice.entry.servingOptions,
                            onBack: { pendingServingChoice = nil },
                            onSelect: { applyServingOption($0, for: choice) }
                        )
                        .frame(width: 344)
                    } else {
                        cloudModelSublist(for: inspected).frame(width: 344)
                    }
                }
            }
            .frame(maxHeight: 620)
            .task {
                availDiskText = await Task.detached(priority: .utility) { Self.availableDiskLabel() }.value
                inspectedCloud = activeCloudProvider
                pendingServingChoice = nil
                modelFilter = ""
                uncensoredOnly = false
                chat.refreshCompatKeyStatuses()
                if showCredits { await refreshCloudCreditsIfNeeded() }
                if let p = activeCloudProvider { await p.loadModels(chat: chat) }
                localServerModels = nil
                let models = await LocalServerDiscovery.discover()
                if !Task.isCancelled { localServerModels = models }
            }
            .onChange(of: showCredits) { _, on in
                if on { Task { await refreshCloudCreditsIfNeeded() } }
            }
            .onChange(of: chat.showingModelPicker) { _, open in
                if !open { pendingServingChoice = nil }
            }
        }
        .tip(pillTooltip)
    }

    private nonisolated static func availableDiskLabel() -> String {
        let vals = try? URL(fileURLWithPath: NSHomeDirectory()).resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey, .volumeAvailableCapacityKey])
        let bytes = vals?.volumeAvailableCapacityForImportantUsage ?? vals?.volumeAvailableCapacity.map(Int64.init) ?? 0
        guard bytes > 0 else { return "" }
        return bytes.formatted(.byteCount(style: .file))
    }

    private var pickerDownloads: [ModelDownload] {
        let chatDls = chat.downloads.filter { !$0.rewords && $0.fits }, hw = MacHardwareProfile.current
        let tier: LocalChipTier = switch hw.tier { case .base: .base; case .pro: .pro; case .max: .max; case .ultra: .ultra }
        let activeName = chat.answerDownload?.model.name
        var ordered: [ModelDownload] = [], seen: Set<String> = []
        for role in [LocalModelRole.everyday, .fastSmall, .codingTools] {
            if let id = LocalModelCatalog.recommended(for: role, memoryGiB: hw.memoryGiB, chipTier: tier, chipGeneration: hw.generation)?.builtInModelName,
               let dl = chatDls.first(where: { $0.model.name == id }), seen.insert(id).inserted { ordered.append(dl) }
        }
        for dl in chatDls where (dl.state == .installed || dl.hasTransfer || dl.model.name == activeName) && seen.insert(dl.model.name).inserted { ordered.append(dl) }
        return ordered.isEmpty ? chatDls : ordered
    }

    private var localSection: some View {
        let pinnedSet = Set(chat.settings.pinnedLocalModels)
        let availableDls = pickerDownloads
        let pinnedDls = availableDls.filter { pinnedSet.contains($0.model.name) }
        let otherDls = availableDls.filter { !pinnedSet.contains($0.model.name) }
        return VStack(alignment: .leading, spacing: 4) {
            Text(Chat.Kind.llama.name).font(.caption.weight(.semibold)).foregroundStyle(.secondary).padding(.horizontal, 6)
            ForEach(pinnedDls, id: \.model.name) { localRow(for: $0, pinned: true) }
            if !pinnedDls.isEmpty && !otherDls.isEmpty { Divider().opacity(0.45).padding(.vertical, 2) }
            ForEach(otherDls, id: \.model.name) { localRow(for: $0, pinned: false) }
            localServerChoices
        }
    }

    private func localRow(for dl: ModelDownload, pinned: Bool) -> some View {
        let selected = kind == .llama && chat.settings.externalLocalSelection == nil && chat.answerDownload?.model.name == dl.model.name
        let rec = LocalModelCatalog.builtInRecord(for: dl.model.name)
        let note = ([rec?.highlightBadge, rec?.capabilities.images == true ? "Vision" : nil, rec?.capabilities.tools == true ? "Tools" : nil]).compactMap(\.self).joined(separator: " · ")
        let status = dl.chatStatus(chat.supervisor, unfiltered: chat.settings.unfilteredLocal)
        return LocalModelPickerRow(download: dl, pinned: pinned, subtitle: note, status: status, selected: selected, availDiskText: availDiskText) {
            chat.settings.selectExternalLocal(nil); chat.settings.answerModel = dl.model.name
            if kind != .llama { chat.selectMode(.llama, inPopout: isPopout) }
            chat.showingModelPicker = false
            if dl.state == .stopped(nil) && !dl.hasTransfer { dl.start() }
        }
    }

    @ViewBuilder private var localServerChoices: some View {
        let saved = chat.settings.externalLocalSelection, models = localServerModels ?? []
        if localServerModels == nil { Text("Looking for local servers…").font(.caption).foregroundStyle(.secondary).padding(.horizontal, 6) }
        if let saved, !models.contains(where: { $0.baseURL == saved.baseURL && $0.modelID == saved.modelID }) {
            RoutePickerRow(symbol: "server.rack", tint: Chat.Kind.llama.tint, title: saved.displayName, subtitle: saved.serverName, selected: kind == .llama, state: localServerModels == nil ? nil : ("Not found", .attention)) {
                if kind != .llama { chat.selectMode(.llama, inPopout: isPopout) }; chat.showingModelPicker = false
            }.help(saved.displayName)
        }
        ForEach(models) { m in
            RoutePickerRow(symbol: "server.rack", tint: Chat.Kind.llama.tint, title: m.displayName, subtitle: "\(m.server.rawValue) · another app", selected: kind == .llama && saved?.baseURL == m.baseURL && saved?.modelID == m.modelID) {
                chat.settings.selectExternalLocal(m); if kind != .llama { chat.selectMode(.llama, inPopout: isPopout) }; chat.showingModelPicker = false
            }.help(m.displayName)
        }
    }

    private var cloudSection: some View {
        let profile = chat.settings.effectiveSecurityProfile
        let allAllowed = (CloudPickerProvider.privateGroup + CloudPickerProvider.otherGroup).filter { $0.isAllowed(in: profile) }
        let ready = allAllowed.filter { providerState(for: $0).isReady || activeCloudProvider == $0 }
        let unconfigured = allAllowed.filter { !providerState(for: $0).isReady && activeCloudProvider != $0 }
        return VStack(alignment: .leading, spacing: 4) {
            Text("Cloud Providers").font(.caption.weight(.semibold)).foregroundStyle(.secondary).padding(.horizontal, 6)
            if !profile.allowsAnyCloud {
                HStack(spacing: 6) {
                    Image(systemName: "lock.laptopcomputer").foregroundStyle(.secondary)
                    Text(chat.settings.offlineSessionEnforced ? "Cloud routes are off during Strict Offline Session." : "Cloud routes are off with the Local only profile.").font(.caption).foregroundStyle(.secondary)
                }.padding(.horizontal, 6).padding(.vertical, 4)
            } else {
                if !ready.isEmpty {
                    ForEach(ready) { cloudProviderRow($0) }
                }
                if !unconfigured.isEmpty {
                    if ready.isEmpty {
                        ForEach(unconfigured) { cloudProviderRow($0) }
                    } else {
                        DisclosureGroup(isExpanded: $showUnconfiguredCloud) {
                            VStack(alignment: .leading, spacing: 3) {
                                ForEach(unconfigured) { cloudProviderRow($0) }
                            }
                            .padding(.top, 3)
                        } label: {
                            Text("More Providers (\(unconfigured.count))")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.secondary)
                        }
                        .padding(.horizontal, 6)
                        .padding(.top, 4)
                    }
                }
            }
        }
    }

    private func cloudProviderRow(_ p: CloudPickerProvider) -> some View {
        let isActive = activeCloudProvider == p, isInspected = inspectedCloud == p
        let state = providerState(for: p)
        let newNames = p.newModelNames(chat: chat)
        return CloudProviderPickerRow(
            provider: p,
            subtitle: providerSubtitle(p),
            state: state,
            newModelNames: newNames,
            showCredits: showCredits,
            isActive: isActive,
            isInspected: isInspected,
            onSelect: {
                pendingServingChoice = nil
                modelFilter = ""
                uncensoredOnly = false
                inspectedCloud = p
                Task { await p.loadModels(chat: chat) }
            },
            onInspect: {
                guard inspectedCloud != p else { return }
                pendingServingChoice = nil
                modelFilter = ""
                uncensoredOnly = false
                inspectedCloud = p
                Task { await p.loadModels(chat: chat) }
            },
            onConfigure: { openConfigure(for: p) }
        )
    }

    private func openConfigure(for p: CloudPickerProvider) {
        chat.showingModelPicker = false
        AppDelegate.current?.showPrivateCloudSettings(p.logo, returnTo: CloakReturnLink(sphere: .chat, label: "Chat"))
    }

    private func refreshCloudCreditsIfNeeded() async {
        let profile = chat.settings.effectiveSecurityProfile
        guard profile.allowsAnyCloud else { return }
        chat.refreshCompatKeyStatuses()
        if profile == .privateCloud {
            if let orbio = AppDelegate.current?.orbioMode, orbio.isConnected, orbio.status?.connection.keyInfo == nil {
                orbio.refreshBalance()
            }
            if let og = AppDelegate.current?.openGradientMode {
                if og.walletAddress == nil && og.presence == .looking { await og.findWallet(); og.refreshStatus() }
                if og.walletAddress != nil && og.opgWallet == nil { og.refreshOpgWalletStatus() }
            }
        }
        let torAvailable = !chat.settings.tokenTor || chat.supervisor.phase == .running
        guard profile.allowsTokenInference && torAvailable else { return }
        let walletReady = chat.settings.walletTermsAccepted
        await withTaskGroup(of: Void.self) { group in
            if walletReady {
                if chat.settings.boundlessRail == .tempo, chat.wallet.look == nil { group.addTask { await chat.wallet.refresh() } }
                else if let payments = chat.basePayments, payments.rail != .tempo, payments.models.isEmpty {
                    group.addTask { await payments.refresh() }
                }
            }
            if chat.settings.venicePays == .key && chat.veniceMode.hasKey == true && chat.veniceMode.keyAccount == nil {
                group.addTask { await chat.veniceMode.refreshKeyAccount() }
            } else if walletReady && chat.veniceMode.keyAccount == nil && chat.veniceMode.credit == nil && chat.veniceMode.funds == nil {
                group.addTask { await chat.veniceMode.refresh() }
            }
            if walletReady && chat.surplusMode.keyAccount == nil && chat.surplusMode.funds == nil {
                group.addTask { await chat.surplusMode.refresh() }
            }
        }
    }

    private func providerSubtitle(_ p: CloudPickerProvider) -> String {
        if p == .boundless, let payments = chat.basePayments, payments.rail != .tempo {
            let rail = payments.rail
            let id = chat.boundlessRail(for: target) == rail
                ? chat.resolvedTokenModel(for: .boundless, conversation: target, preferSettingsFallback: true).id
                : payments.model
            let route = "\(rail.label) · \(rail.token)"
            return id.flatMap { $0.isEmpty ? nil : "\(route) · \(Chat.shortModelName($0))" } ?? route
        }
        return switch p {
        case .zkapi: "Unlinkable zkAPI · ETH deposit"
        case .near: "Sealed hardware · NEAR key"
        case .boundless: "Tempo USDC.e · \(Chat.shortModelName(chat.wallet.model))"
        case .venice: "Zero-retention · \(chat.settings.venicePays == .key ? "DIEM / key" : "Base USDC")"
        case .surplus: "Order-book · \(chat.settings.surplusPays == .key ? "API key" : "Base USDC")"
        default: p.payProvider?.pickerSubtitle ?? ""
        }
    }

    @ViewBuilder private func cloudModelSublist(for p: CloudPickerProvider) -> some View {
        let q = modelFilter.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let (totalCount, uncensoredCount, filtered) = p.filteredModelEntries(
            chat: chat,
            conversation: target,
            isActive: activeCloudProvider == p,
            query: q,
            uncensoredOnly: uncensoredOnly,
            limit: 80
        )
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                CloudProviderLogo(provider: p.logo, size: 16).frame(width: 22, height: 22)
                    .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                VStack(alignment: .leading, spacing: 1) {
                    Text(p.title).font(.callout.weight(.semibold)).lineLimit(1)
                    Text(providerSubtitle(p)).font(.caption2).foregroundStyle(.secondary).lineLimit(2).truncationMode(.middle)
                }
                Spacer(minLength: 4)
                Button("Configure…") { openConfigure(for: p) }.controlSize(.mini)
            }
            if totalCount > 6 || !modelFilter.isEmpty {
                TextField("Filter \(totalCount) models…", text: $modelFilter).textFieldStyle(.roundedBorder).controlSize(.small)
            }
            if uncensoredCount > 0 {
                UncensoredModelFilterChip(isOn: $uncensoredOnly, count: uncensoredCount)
            }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 3) {
                    if totalCount == 0, p.isLoadingModels(chat: chat) {
                        HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Loading \(p.title) models…").font(.caption).foregroundStyle(.secondary) }.padding(8)
                    } else if filtered.isEmpty, !q.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("No models match your search.").font(.caption).foregroundStyle(.secondary)
                            Button("Clear search") { modelFilter = "" }.controlSize(.small)
                        }.padding(6)
                    } else if filtered.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(
                                p.emptyModelHint(
                                    chat: chat,
                                    filter: modelFilter,
                                    uncensoredOnly: uncensoredOnly && uncensoredCount > 0
                                )
                            )
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                            HStack(spacing: 8) {
                                if p != .boundless {
                                    Button("Use \(p.title)") { pickCloud(p.chatKind, provider: p.payProvider) }.buttonStyle(
                                        .cloakProminent
                                    ).controlSize(.small)
                                }
                                Button("Refresh") { Task { await p.loadModels(chat: chat, force: true) } }.controlSize(.small)
                            }
                        }.padding(6)
                    } else {
                        ForEach(filtered) { item in
                            CloudModelPickerRow(
                                item: item,
                                onSelect: { handleModelSelection(item, on: p) },
                                onChooseServingMode: item.servingOptions.count >= 2 ? {
                                    pendingServingChoice = PendingServingChoice(provider: p, entry: item)
                                } : nil
                            )
                        }
                    }
                }
            }
        }.padding(12)
    }

    private func handleModelSelection(_ item: CloudPickerProvider.ModelEntry, on p: CloudPickerProvider) {
        if p == .boundless, item.selected {
            chat.showingModelPicker = false
            return
        }
        if item.servingOptions.count >= 2,
           !chat.settings.hasConfiguredCloudModel(provider: p.rawValue, modelID: item.id) {
            pendingServingChoice = PendingServingChoice(provider: p, entry: item)
            return
        }
        selectModel(item.id, displayName: item.name, on: p)
    }

    private func applyServingOption(_ option: CloudModelServingOption, for choice: PendingServingChoice) {
        pendingServingChoice = nil
        choice.provider.applyServingOption(
            option,
            modelID: choice.entry.id,
            displayName: choice.entry.name,
            chat: chat,
            select: { targetProvider, id, name in selectModel(id, displayName: name, on: targetProvider) },
            openConfigure: { openConfigure(for: $0) }
        )
    }

    private func selectModel(_ modelID: String, displayName: String, on p: CloudPickerProvider) {
        p.applyModelChoice(id: modelID, displayName: displayName, chat: chat)
        pickCloud(p.chatKind, provider: p.payProvider)
    }

    private func pickCloud(_ mode: Chat.Kind, provider: PayProvider? = nil) {
        chat.agentOn = false
        chat.selectMode(mode, inPopout: isPopout)
        if let provider { chat.selectPayProvider(provider) }
        chat.showingModelPicker = false
    }

    private var suggestionsSection: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("Suggestions").font(.caption.weight(.semibold)).foregroundStyle(.secondary).padding(.horizontal, 6)
            ForEach(chat.chatSuggestions()) { s in
                RoutePickerRow(symbol: s.preset == .coding ? "chevron.left.forwardslash.chevron.right" : (s.preset == .reasoning ? "brain.head.profile" : "bolt"),
                               tint: .secondary, title: s.title, subtitle: s.subtitle, selected: false) {
                    chat.applySuggestion(s, inPopout: isPopout); chat.showingModelPicker = false
                }
            }
        }
    }

    private func providerState(for p: CloudPickerProvider) -> CloudProviderPickerState {
        switch p {
        case .boundless:
            if let payments = chat.basePayments, payments.rail != .tempo {
                let rail = payments.rail
                let label = payments.balance.map(rail.money) ?? rail.label
                if let hint = payments.setupHint { return .setup("Configure", label, hint) }
                return .ready(label, detail: "\(rail.label) · Pay per request")
            }
            if let d = chat.wallet.look?.deposit, d.gone != true, d.left.units > 0 {
                return chat.wallet.rootKeyRetired
                    ? .setup("Configure", d.left.text, "Boundless root key retired — reconfigure in Cloud AI")
                    : .ready(d.left.text, detail: "Ready · \(d.left.text) active deposit")
            }
            if chat.wallet.rootKeyRetired {
                return .setup("Configure", chat.wallet.look?.balance.text ?? "$0.00", "Boundless root key retired")
            }
            if chat.wallet.readStop != nil && chat.wallet.look == nil {
                return .setup("Configure", "Check failed", "Could not read Boundless balance")
            }
            if let b = chat.wallet.look?.balance, b.units > 0 {
                return chat.wallet.lacksFunds
                    ? .setup("Fund", b.text, "Low Tempo balance (\(b.text))")
                    : .ready(b.text, detail: "Ready · \(b.text) Tempo")
            }
            if chat.wallet.presence == .absent { return .noWallet("Create a Tempo wallet in Cloud AI") }
            return .setup("Fund", chat.wallet.look?.balance.text ?? "$0.00", "Add Tempo USDC.e to use Boundless")
        case .near:
            guard chat.nearMode.hasKey == true else { return .apiKey(saved: false, title: "NEAR AI") }
            return switch chat.nearMode.keyVerification {
            case .rejected: .setup("Fix key", "Key rejected", "NEAR API key was rejected")
            case .verified: .ready("API key", detail: "NEAR API key verified")
            case .unchecked: .ready("API key", detail: "NEAR API key saved")
            }
        case .surplus:
            switch chat.settings.surplusPays {
            case .key:
                guard chat.surplusMode.hasKey == true else { return .apiKey(saved: false, title: "Surplus") }
                if chat.surplusMode.keyAccountStop != nil { return .setup("Fix key", "Key error", "Surplus API key check failed") }
                if let usd = chat.surplusMode.keyAccount?.usd {
                    let text = usd.formatted(.currency(code: "USD"))
                    let ready = usd > 0 && chat.surplusMode.keyAccount?.canSpend != false
                    return ready ? .ready(text, detail: "Ready · \(text) Surplus balance") : .setup("Fund", text, "Surplus balance is empty")
                }
                return .apiKey(saved: true, title: "Surplus")
            case .wallet:
                if let f = chat.surplusMode.funds, f.units > 0 { return .ready(f.usdcText, detail: "Ready · \(f.usdcText) Base") }
                if chat.surplusMode.presence == .absent { return .noWallet("Create a Surplus Base wallet in Cloud AI") }
                return .setup("Fund", chat.surplusMode.funds?.usdcText ?? "$0.00", "Fund Base USDC to use Surplus")
            }
        case .venice:
            switch chat.settings.venicePays {
            case .key:
                switch chat.veniceMode.accountReadiness(at: .now) {
                case .ready(let a):
                    let diem = a.diem.flatMap { $0 > 0 ? "\(VeniceAccountCreditSection.formatDIEM($0)) DIEM" : nil }
                    let usd = a.usd.flatMap { $0 > 0 ? $0.formatted(.currency(code: "USD")) : nil }
                    let parts = [diem, usd].compactMap { $0 }
                    let credits = parts.isEmpty ? (a.bundledCredits.flatMap { $0 > 0 ? $0.formatted(.currency(code: "USD")) : nil } ?? "API key") : parts.joined(separator: " · ")
                    return .ready(credits)
                case .zeroCredit: return .setup("Top up", "$0.00", "Venice account has 0 credits")
                case .expired: return .setup("Fix key", "Expired", "Venice API key expired")
                case .accessDenied: return .setup("Fix key", "Denied", "Venice API key access denied")
                case .checkFailed: return .setup("Configure", "Check failed", "Could not verify Venice credits")
                case .uncheckedSaved: return .apiKey(saved: true, title: "Venice")
                case .noKey: return .apiKey(saved: false, title: "Venice")
                case .keychainUnreadable: return .setup("Configure", "Locked", "Keychain unavailable for Venice key")
                }
            case .wallet:
                if let u = chat.veniceMode.credit?.usd, u > 0 {
                    let text = u.formatted(.currency(code: "USD"))
                    return .ready(text, detail: "Ready · \(text) Venice credit")
                }
                if let f = chat.veniceMode.funds, f.units > 0 { return .ready("\(f.usdcText) Base", action: "Top up", detail: "\(f.usdcText) Base USDC ready") }
                if chat.veniceMode.presence == .absent { return .noWallet("Create a Venice Base wallet in Cloud AI") }
                return .setup("Fund", "$0.00", "Add Venice credit or Base USDC")
            }
        case .zkapi:
            let now = Date.now, privGwei = chat.payer.withdrawal?.privateBalance ?? 0
            let fundGwei = UnifiedBalanceSummary.gwei(fromWeiString: chat.payer.funding?.ethBalance)
            let ethText = privGwei > 0 ? UnifiedBalanceSummary.formatETH(gwei: privGwei) : (fundGwei > 0 ? "\(UnifiedBalanceSummary.formatETH(gwei: fundGwei)) wallet" : "0 ETH")
            if chat.payer.closed { return .setup("Configure", "Closed", "zkAPI deposit is closed") }
            if let band = chat.payer.band(at: now) {
                if band == .due { return .setup("Renew", "Expired", "zkAPI deposit expired") }
                if band == .near {
                    let exp = chat.payer.expiryCountdownText(now: now) ?? "Expiring"
                    return .setup("Renew", privGwei > 0 ? UnifiedBalanceSummary.formatETH(gwei: privGwei) : exp, "zkAPI deposit expiring soon (\(exp))")
                }
            }
            if privGwei > 0 { return .ready(ethText, detail: "Ready · \(ethText) deposit") }
            if chat.payer.readStop != nil { return .setup("Configure", "Check failed", "Could not read zkAPI deposit") }
            return .setup("Deposit", ethText, "Deposit ETH in Cloud AI to use Anon Inference")
        case .orbioIncognito, .orbioGateway:
            let orbio = AppDelegate.current?.madeOrbioMode, bal = orbio?.status?.connection.keyInfo?.balanceUsd
            if orbio?.isConnected == true {
                let credits = bal.flatMap { $0.isFinite ? $0.formatted(.currency(code: "USD")) : nil } ?? "Connected"
                if bal.map({ !$0.isFinite || $0 <= 0 }) == true { return .setup("Fund", credits, "Orbio balance is $0.00") }
                if p == .orbioIncognito && orbio?.status?.incognitoWorkerReady == false {
                    return .setup("Configure", credits, orbio?.status?.incognitoWorkerDetail ?? "Orbio Incognito worker not ready")
                }
                return .ready(credits, detail: "Ready · \(credits) Orbio")
            }
            return orbio?.isRefreshUncertain == true
                ? .setup("Reconnect", "Reconnect", "Orbio session needs reconnection")
                : .setup("Sign in", "Not signed in", "Sign in to Orbio in Cloud AI")
        case .openGradientPrivate:
            let og = AppDelegate.current?.madeOpenGradientMode
            guard og?.isPrivateConfigured == true else { return .setup("Sign in", "Not signed in", "Sign in or add an OpenGradient key in Cloud AI") }
            let kindLabel = og?.status?.authKind == "chatSession" ? "Signed in" : "API key"
            return .ready(kindLabel, detail: "OpenGradient Private ready (\(kindLabel))")
        case .openGradientVerified:
            let og = AppDelegate.current?.madeOpenGradientMode
            guard og?.walletAddress != nil else { return .noWallet("Create an OpenGradient Base $OPG wallet in Cloud AI") }
            if og?.status?.paymentUncertainPending == true {
                return .setup("Configure", og?.opgWallet?.opgBalanceDisplay ?? "Pending", "Pending $OPG payment needs verification")
            }
            if let w = og?.opgWallet {
                let funded = !w.opgBalanceWei.isEmpty && w.opgBalanceWei != "0"
                let disp = w.opgBalanceDisplay.isEmpty ? "0 OPG" : w.opgBalanceDisplay
                if funded && w.hasMinimumGas { return .ready(disp) }
                return .setup("Fund", disp, funded ? "Needs Base ETH for Permit2 gas" : "Fund Base $OPG wallet in Cloud AI")
            }
            return .setup("Configure", "Wallet ready", "Check $OPG balance in Cloud AI")
        default:
            let hasKey = p == .phala ? (chat.phalaMode.hasKey == true) : (p.payProvider.map { chat.compatKeyPresent[$0] == true } ?? false)
            return .apiKey(saved: hasKey, title: p.title)
        }
    }
}

private extension CloudProviderPickerState {
    static func ready(_ credits: String, action: String = "Configure", detail: String? = nil) -> Self {
        .init(isReady: true, actionLabel: action, creditsText: credits, detail: detail ?? "Ready · \(credits)")
    }
    static func setup(_ action: String, _ credits: String, _ detail: String) -> Self {
        .init(isReady: false, actionLabel: action, creditsText: credits, detail: detail)
    }
    static func apiKey(saved: Bool, title: String) -> Self {
        saved ? .ready("API key", detail: "\(title) API key saved") : .setup("Add key", "No key", "Add a \(title) API key in Cloud AI")
    }
    static func noWallet(_ detail: String) -> Self { .setup("Add wallet", "No wallet", detail) }
}

private struct CloudProviderPickerRow: View {
    let provider: CloudPickerProvider
    let subtitle: String
    let state: CloudProviderPickerState
    let newModelNames: [String]
    let showCredits: Bool
    let isActive: Bool
    let isInspected: Bool
    let onSelect: () -> Void
    let onInspect: () -> Void
    let onConfigure: () -> Void
    @State private var hovering = false

    private var newModelsTooltip: String {
        let sample = newModelNames.prefix(3).joined(separator: ", ")
        let extra = newModelNames.count > 3 ? " +\(newModelNames.count - 3) more" : ""
        return "New in \(provider.title) this week: \(sample)\(extra)."
    }

    var body: some View {
        HStack(spacing: 8) {
            Button(action: onSelect) {
                HStack(spacing: 8) {
                    CloudProviderLogo(provider: provider.logo, size: 15).frame(width: 18, height: 18)
                    VStack(alignment: .leading, spacing: 1) {
                        HStack(spacing: 5) {
                            Text(provider.title)
                                .font(.callout.weight(isActive ? .semibold : .medium))
                                .foregroundStyle(.primary)
                                .lineLimit(1)
                                .truncationMode(.tail)
                            if !newModelNames.isEmpty {
                                Text("· New")
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(Color.accentColor)
                                    .fixedSize()
                                    .help(newModelsTooltip)
                            }
                        }
                        Text(subtitle)
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.tail)
                    }
                    Spacer(minLength: 4)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if showCredits {
                Text(state.creditsText)
                    .font(.caption2.weight(.medium).monospacedDigit())
                    .foregroundStyle(state.isReady ? Color.secondary : Color.orange)
                    .lineLimit(1)
                    .fixedSize(horizontal: true, vertical: false)
                    .help(state.detail)
            }

            if hovering {
                Button(state.actionLabel, action: onConfigure)
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
                    .fixedSize(horizontal: true, vertical: false)
                    .help("Open \(provider.title) settings in Cloud AI")
            }

            Circle()
                .fill(state.isReady ? Color.green : Color.orange)
                .frame(width: 7, height: 7)
                .help(state.detail)
                .accessibilityLabel(state.isReady ? "\(provider.title): ready" : "\(provider.title): needs setup")

            if isActive {
                Image(systemName: "checkmark")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(Color.accentColor)
            }
            Image(systemName: "chevron.right")
                .font(.caption2.weight(.semibold))
                .foregroundStyle((isInspected || hovering) ? .primary : .tertiary)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 5)
        .background(
            ((isInspected || hovering) ? Color.primary.opacity(0.08) : (isActive ? Color.accentColor.opacity(0.09) : .clear)),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
        .contentShape(Rectangle())
        .onHover { inside in
            hovering = inside
            if inside { onInspect() }
        }
        .accessibilityAction(named: state.actionLabel, onConfigure)
    }
}

private struct LocalModelPickerRow: View {
    let download: ModelDownload; let pinned: Bool; let subtitle: String; let status: (text: String, tone: Tone)
    let selected: Bool; let availDiskText: String; let select: () -> Void
    @State private var hovering = false
    @ScaledMetric(relativeTo: .caption) private var symbolSide: CGFloat = 16

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(alignment: .top, spacing: 8) {
                Button(action: select) {
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: pinned ? "pin.fill" : "laptopcomputer").font(.caption).foregroundStyle(Chat.Kind.llama.tint).frame(width: symbolSide, height: symbolSide).padding(.top, 2).accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(download.model.label).font(.callout.weight(selected ? .semibold : .medium))
                            if !subtitle.isEmpty { Text(subtitle).font(.caption2).foregroundStyle(.secondary) }
                        }.multilineTextAlignment(.leading)
                        Spacer(minLength: 4)
                    }.contentShape(.rect)
                }.buttonStyle(.plain)
                if selected { Image(systemName: "checkmark").foregroundStyle(.tint).accessibilityHidden(true) }
                if download.state == .installed { CalmStatusLabel(status.text, status.tone, truncatable: false) }
            }
            if download.state != .installed {
                HStack {
                    if download.hasTransfer { CalmStatusLabel(status.text, status.tone) }
                    else {
                        let size = DownloadSection.text(download.total)
                        Text(availDiskText.isEmpty ? size : "\(size) · \(availDiskText) available")
                            .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 4)
                    if download.isUnderWay { Button("Pause") { download.pause() } }
                    else { Button(download.resumeTitle) { download.start() }.disabled(download.blocked != nil) }
                }.controlSize(.small)
                if download.hasTransfer { ModelProgress(download: download) }
                if !download.isUnderWay, let block = download.blocked {
                    Text(DownloadSection.text(block)).font(.caption)
                } else if let note = DownloadSection.note(download) { Text(note).font(.caption) }
                ModelSources(download: download)
            }
        }
        .padding(.horizontal, 8).padding(.vertical, 5)
        .background(selected ? Color.accentColor.opacity(0.11) : (hovering ? Color.primary.opacity(0.06) : .clear), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .onHover { hovering = $0 }
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

struct RoutePickerRow: View {
    let symbol: String; let tint: Color; var providerLogo: SettingsView.CloudProviderTab? = nil; let title, subtitle: String; let selected: Bool
    var state: (text: String, tone: Tone)?; var titleLineLimit: Int? = 1; let action: () -> Void
    @State private var hovering = false
    @ScaledMetric(relativeTo: .caption) private var symbolSide: CGFloat = 16

    var body: some View {
        Button(action: action) {
            HStack(alignment: .top, spacing: 8) {
                if let providerLogo {
                    CloudProviderLogo(provider: providerLogo, size: symbolSide - 1).frame(width: symbolSide, height: symbolSide).padding(.top, 2)
                } else {
                    Image(systemName: symbol).font(.caption).foregroundStyle(tint).frame(width: symbolSide, height: symbolSide).padding(.top, 2).accessibilityHidden(true)
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.callout.weight(selected ? .semibold : .medium)).foregroundStyle(.primary).lineLimit(titleLineLimit).multilineTextAlignment(.leading)
                    if !subtitle.isEmpty { Text(subtitle).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                }
                Spacer(minLength: 4)
                if let state { CalmStatusLabel(state.text, state.tone) }
                if selected { Image(systemName: "checkmark").font(.caption.weight(.semibold)).foregroundStyle(Color.accentColor).padding(.top, 2).accessibilityHidden(true) }
            }
            .padding(.horizontal, 8).padding(.vertical, 6)
            .background(selected ? Color.accentColor.opacity(0.11) : .clear, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        }.buttonStyle(.tactile(cornerRadius: 8, pressScale: 0.985, hoverOpacity: 0.07, suppressHover: selected)).accessibilityAddTraits(selected ? .isSelected : [])
    }
}

struct CloudModelPickerRow: View {
    let item: CloudPickerProvider.ModelEntry
    let onSelect: () -> Void
    let onChooseServingMode: (() -> Void)?
    @State private var hovering = false

    private var rowTooltip: String {
        var parts = [item.id]
        if let fresh = item.freshnessBadge { parts.append(fresh.tooltip) }
        if let priv = item.privacyBadge { parts.append("\(priv.label): \(priv.tooltip)") }
        return parts.joined(separator: "\n")
    }

    var body: some View {
        HStack(alignment: .top, spacing: 6) {
            Button(action: onSelect) {
                HStack(alignment: .top, spacing: 6) {
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(spacing: 5) {
                            Text(item.name)
                                .font(.callout.weight(item.selected ? .semibold : .medium))
                                .foregroundStyle(.primary)
                                .lineLimit(2)
                                .truncationMode(.middle)
                                .fixedSize(horizontal: false, vertical: true)
                            if let freshness = item.freshnessBadge {
                                CloudModelNewBadge(badge: freshness, compact: true)
                            }
                        }
                        if item.privacyBadge != nil || !item.detail.isEmpty {
                            TMFlowLayout(spacing: 5, lineSpacing: 2) {
                                if let privacy = item.privacyBadge {
                                    CloudModelPrivacyPill(badge: privacy, compact: true)
                                }
                                if !item.detail.isEmpty {
                                    Text(item.detail)
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                            }
                        }
                    }
                    Spacer(minLength: 4)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(rowTooltip)

            if let onChooseServingMode, hovering || item.selected {
                Button(action: onChooseServingMode) {
                    Image(systemName: "slider.horizontal.3")
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(.secondary)
                        .frame(width: 20, height: 20)
                        .contentShape(RoundedRectangle(cornerRadius: 5, style: .continuous))
                }
                .buttonStyle(.tactile(cornerRadius: 5, pressScale: 0.92, hoverOpacity: 0.12))
                .help("Compare serving options (cost, latency, and security guarantees)")
                .accessibilityLabel("Choose serving mode for \(item.name)")
            }

            if item.selected {
                Image(systemName: "checkmark")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(Color.accentColor)
                    .padding(.top, 3)
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 5)
        .background(
            item.selected ? Color.accentColor.opacity(0.11) : (hovering ? Color.primary.opacity(0.06) : .clear),
            in: RoundedRectangle(cornerRadius: 7, style: .continuous)
        )
        .contentShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
        .onHover { hovering = $0 }
        .contextMenu {
            if let onChooseServingMode {
                Button("Choose serving mode…", action: onChooseServingMode)
            }
        }
        .accessibilityAddTraits(item.selected ? .isSelected : [])
    }
}
