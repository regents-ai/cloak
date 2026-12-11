import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

let torSymbol = "point.3.connected.trianglepath.dotted"

enum CloudPickerProvider: String, CaseIterable, Identifiable {
    case zkapi, near, phala, boundless, venice, surplus, chutes, orbioIncognito, orbioGateway, openGradientPrivate, openGradientVerified
    case primeInference, openRouter, engy, deepInfra, akashMl
    var id: Self { self }
    static let privateGroup: [Self] = [.zkapi, .near, .phala, .boundless, .venice, .surplus, .chutes, .orbioIncognito, .orbioGateway, .openGradientPrivate, .openGradientVerified]
    static let otherGroup: [Self] = [.primeInference, .openRouter, .engy, .deepInfra, .akashMl]
    var title: String {
        switch self {
        case .zkapi: Chat.Kind.v.name; case .near: Chat.Kind.near.name; case .phala: "Phala"; case .boundless: "Boundless"; case .venice: "Venice"; case .surplus: "Surplus"
        case .chutes: "Chutes"; case .orbioIncognito: "Orbio Incognito"; case .orbioGateway: "Orbio Gateway"
        case .openGradientPrivate: "OpenGradient Private"; case .openGradientVerified: "OpenGradient Verified"
        case .primeInference: "Prime"; case .openRouter: "OpenRouter"; case .engy: "Engy"; case .deepInfra: "DeepInfra"; case .akashMl: "AkashML"
        }
    }
    var logo: SettingsView.CloudProviderTab {
        switch self {
        case .zkapi: .zkapi; case .near: .near; case .phala: .phala; case .boundless: .boundless; case .venice: .venice; case .surplus: .surplus
        case .chutes: .chutes; case .orbioIncognito, .orbioGateway: .orbio; case .openGradientPrivate, .openGradientVerified: .openGradient
        case .primeInference: .primeInference; case .openRouter: .openRouter; case .engy: .engy; case .deepInfra: .deepInfra; case .akashMl: .akashMl
        }
    }
    var chatKind: Chat.Kind { self == .zkapi ? .v : (self == .near ? .near : .token) }
    var payProvider: PayProvider? {
        switch self {
        case .zkapi, .near: nil; case .phala: .phala; case .boundless: .boundless; case .venice: .venice; case .surplus: .surplus
        case .chutes: .chutes; case .orbioIncognito: .orbioIncognito; case .orbioGateway: .orbioGateway
        case .openGradientPrivate: .openGradientPrivate; case .openGradientVerified: .openGradientVerified
        case .primeInference: .primeInference; case .openRouter: .openRouter; case .engy: .engy; case .deepInfra: .deepInfra; case .akashMl: .akashMl
        }
    }
    func isAllowed(in profile: SecurityProfile) -> Bool {
        switch self { case .zkapi: profile.allowsZkAPI; case .near: profile.allowsNear; default: profile.allowsTokenInference }
    }
}

struct TitlebarModePill: View {
    @Bindable var chat: Chat; let kind: Chat.Kind; var conversation: Conversation? = nil; var isPopout = false; let showLlamaSettings, showNearSettings: () -> Void
    @State private var localServerModels: [DiscoveredLocalModel]?
    @State private var inspectedCloud: CloudPickerProvider?
    @State private var modelFilter = ""
    @State private var availDiskText = ""
    @AppStorage("sh.regents.cloak.pickerShowCredits") private var showCredits = false
    @Environment(\.colorSchemeContrast) private var contrast
    @ScaledMetric(relativeTo: .body) private var chevronSize: CGFloat = 9

    private var target: Conversation? { conversation ?? chat.selected }
    private var primaryPlaceLabel: String { kind == .token ? (chat.activeProviderName(for: kind, conversation: target) ?? "Boundless") : kind.name }
    private var modelLabel: String { (kind == .llama ? chat.settings.externalLocalSelection?.displayName : nil) ?? chat.activeModelName(for: kind, conversation: target) }
    private var hasTurnsLocked: Bool { target?.turns.isEmpty == false }
    private var activeCloudProvider: CloudPickerProvider? {
        switch kind {
        case .llama: nil; case .near: .near; case .v: .zkapi
        case .token: CloudPickerProvider.allCases.first { $0.payProvider == chat.activePayProvider(for: target) } ?? .boundless
        }
    }

    var body: some View {
        Button { chat.showingModelPicker.toggle() } label: {
            HStack(spacing: 5) {
                if let logo = CloudProviderLogo.forChat(kind: kind, providerName: primaryPlaceLabel) { CloudProviderLogo(provider: logo, size: 14) }
                else { Image(systemName: kind.symbol).imageScale(.small).foregroundStyle(kind.tint).accessibilityHidden(true) }
                Text(primaryPlaceLabel).fontWeight(.medium).lineLimit(1).fixedSize(horizontal: true, vertical: false)
                Text("·").foregroundStyle(.tertiary).accessibilityHidden(true)
                Text(modelLabel).foregroundStyle(contrast == .increased ? Color.primary : Color.secondary).lineLimit(1).truncationMode(.tail).frame(minWidth: 0)
                Image(systemName: "chevron.down").font(.system(size: chevronSize, weight: .semibold)).foregroundStyle(.tertiary).accessibilityHidden(true)
            }.fixedSize(horizontal: false, vertical: true).padding(.horizontal, 8).padding(.vertical, 4)
        }
        .buttonStyle(.tactile(cornerRadius: 8, pressScale: 0.97, hoverOpacity: 0.08))
        .arrivalPulse(kind == .llama ? .localChatComposer : .cloudChatComposer, cornerRadius: 8)
        .popover(isPresented: $chat.showingModelPicker, arrowEdge: .bottom) {
            HStack(alignment: .top, spacing: 0) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        if chat.settings.securityProfile.allowsAnyCloud {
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
                        if chat.settings.securityProfile == .privateCloud { Divider(); suggestionsSection }
                        Divider()
                        HStack(spacing: 12) {
                            Button("Local Models…") { chat.showingModelPicker = false; showLlamaSettings() }.buttonStyle(.link)
                            if chat.settings.securityProfile.allowsAnyCloud {
                                Button("Cloud AI…") { chat.showingModelPicker = false; AppDelegate.current?.showCloudAndFunds() }.buttonStyle(.link)
                            }
                            Spacer()
                            Button("Welcome") { chat.showingModelPicker = false; chat.showingTour = true }.buttonStyle(.link)
                        }.font(.caption).padding(.horizontal, 4)
                    }.padding(12)
                }
                .frame(width: 392)
                if let inspected = inspectedCloud, chat.settings.securityProfile.allowsAnyCloud {
                    Divider()
                    cloudModelSublist(for: inspected).frame(width: 316)
                }
            }
            .frame(maxHeight: 620)
            .task {
                availDiskText = Self.availableDiskLabel()
                inspectedCloud = activeCloudProvider
                modelFilter = ""
                chat.refreshCompatKeyStatuses()
                if showCredits { await refreshCloudCreditsIfNeeded() }
                if let p = activeCloudProvider { await loadModels(for: p) }
                localServerModels = nil
                let models = await LocalServerDiscovery.discover()
                if !Task.isCancelled { localServerModels = models }
            }
            .onChange(of: showCredits) { _, on in
                if on { Task { await refreshCloudCreditsIfNeeded() } }
            }
        }
        .tip("Run on \(primaryPlaceLabel) · \(chat.activeModelFullName(for: kind, conversation: target)). Click to choose where this chat runs.")
    }

    private static func availableDiskLabel() -> String {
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
        let pinnedDls = pickerDownloads.filter { pinnedSet.contains($0.model.name) }
        let otherDls = pickerDownloads.filter { !pinnedSet.contains($0.model.name) }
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
        let profile = chat.settings.securityProfile
        let priv = CloudPickerProvider.privateGroup.filter { $0.isAllowed(in: profile) }
        let other = CloudPickerProvider.otherGroup.filter { $0.isAllowed(in: profile) }
        return VStack(alignment: .leading, spacing: 4) {
            Text("Private Cloud & zkAPI").font(.caption.weight(.semibold)).foregroundStyle(.secondary).padding(.horizontal, 6)
            if !profile.allowsAnyCloud {
                HStack(spacing: 6) {
                    Image(systemName: "lock.laptopcomputer").foregroundStyle(.secondary)
                    Text("Cloud routes are off with the Local only profile.").font(.caption).foregroundStyle(.secondary)
                }.padding(.horizontal, 6).padding(.vertical, 4)
            } else {
                ForEach(priv) { cloudProviderRow($0) }
                if !other.isEmpty {
                    Text("Other Cloud Providers").font(.caption.weight(.semibold)).foregroundStyle(.secondary).padding(.horizontal, 6).padding(.top, 6)
                    ForEach(other) { cloudProviderRow($0) }
                }
            }
        }
    }

    private func cloudProviderRow(_ p: CloudPickerProvider) -> some View {
        let isActive = activeCloudProvider == p, isInspected = inspectedCloud == p
        let state = providerState(for: p)
        return CloudProviderPickerRow(
            provider: p,
            subtitle: providerSubtitle(p),
            state: state,
            showCredits: showCredits,
            isActive: isActive,
            isInspected: isInspected,
            onSelect: { modelFilter = ""; inspectedCloud = p; Task { await loadModels(for: p) } },
            onInspect: { if inspectedCloud != p { modelFilter = ""; inspectedCloud = p; Task { await loadModels(for: p) } } },
            onConfigure: { openConfigure(for: p) }
        )
    }

    private func openConfigure(for p: CloudPickerProvider) {
        chat.showingModelPicker = false
        AppDelegate.current?.showPrivateCloudSettings(p.logo, returnTo: CloakReturnLink(sphere: .chat, label: "Chat"))
    }

    private func refreshCloudCreditsIfNeeded() async {
        guard chat.settings.securityProfile.allowsAnyCloud else { return }
        chat.refreshCompatKeyStatuses()
        if let orbio = AppDelegate.current?.orbioMode, orbio.isConnected, orbio.status?.connection.keyInfo == nil {
            orbio.refreshBalance()
        }
        if let og = AppDelegate.current?.openGradientMode {
            if og.walletAddress == nil && og.presence == .looking { await og.findWallet(); og.refreshStatus() }
            if og.walletAddress != nil && og.opgWallet == nil { og.refreshOpgWalletStatus() }
        }
        let torAvailable = !chat.settings.tokenTor || chat.supervisor.phase == .running
        guard chat.settings.securityProfile.allowsTokenInference && torAvailable else { return }
        let walletReady = chat.settings.walletTermsAccepted
        await withTaskGroup(of: Void.self) { group in
            if walletReady && chat.wallet.look == nil { group.addTask { await chat.wallet.refresh() } }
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
        switch p {
        case .zkapi: "Unlinkable zkAPI · ETH deposit"
        case .near: "Sealed hardware · NEAR key"
        case .boundless: "Tempo USDC.e · \(Chat.shortModelName(chat.wallet.model))"
        case .venice: "Zero-retention · \(chat.settings.venicePays == .key ? "DIEM / key" : "Base USDC")"
        case .surplus: "Order-book · \(chat.settings.surplusPays == .key ? "API key" : "Base USDC")"
        default: p.payProvider?.pickerSubtitle ?? ""
        }
    }

    @ViewBuilder private func cloudModelSublist(for p: CloudPickerProvider) -> some View {
        let entries = modelEntries(for: p)
        let q = modelFilter.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let filtered = Array((q.isEmpty ? entries : entries.filter { $0.name.lowercased().contains(q) || $0.id.lowercased().contains(q) || $0.detail.lowercased().contains(q) }).prefix(80))
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                CloudProviderLogo(provider: p.logo, size: 16).frame(width: 22, height: 22)
                    .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                VStack(alignment: .leading, spacing: 1) {
                    Text(p.title).font(.callout.weight(.semibold)).lineLimit(1)
                    Text(providerSubtitle(p)).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer(minLength: 4)
                Button("Configure…") { openConfigure(for: p) }.controlSize(.mini)
            }
            if entries.count > 6 {
                TextField("Filter \(entries.count) models…", text: $modelFilter).textFieldStyle(.roundedBorder).controlSize(.small)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 3) {
                    if entries.isEmpty, p == .phala ? chat.phalaMode.loadingModels : (p.payProvider.map { $0.isCompat && chat.compatLoading.contains($0) } ?? false) {
                        HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Loading \(p.title) models…").font(.caption).foregroundStyle(.secondary) }.padding(8)
                    } else if filtered.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(emptyModelHint(for: p)).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            HStack(spacing: 8) {
                                Button("Use \(p.title)") { pickCloud(p.chatKind, provider: p.payProvider) }.buttonStyle(.cloakProminent).controlSize(.small)
                                Button("Refresh") { Task { await loadModels(for: p, force: true) } }.controlSize(.small)
                            }
                        }.padding(6)
                    } else {
                        ForEach(filtered) { item in
                            Button { selectModel(item.id, displayName: item.name, on: p) } label: {
                                HStack(alignment: .top, spacing: 6) {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(item.name).font(.callout.weight(item.selected ? .semibold : .medium)).foregroundStyle(.primary).lineLimit(1)
                                        if !item.detail.isEmpty { Text(item.detail).font(.caption2).foregroundStyle(.secondary).lineLimit(2) }
                                    }
                                    Spacer(minLength: 4)
                                    if item.selected { Image(systemName: "checkmark").font(.caption2.weight(.semibold)).foregroundStyle(Color.accentColor).padding(.top, 2) }
                                }
                                .padding(.horizontal, 8).padding(.vertical, 5)
                                .background(item.selected ? Color.accentColor.opacity(0.11) : .clear, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                            }
                            .buttonStyle(.tactile(cornerRadius: 7, pressScale: 0.985, hoverOpacity: 0.07, suppressHover: item.selected))
                            .help(item.id)
                        }
                    }
                }
            }
        }.padding(12)
    }

    private struct SublistModel: Identifiable { let id, name, detail: String; let selected: Bool }

    private func modelEntries(for p: CloudPickerProvider) -> [SublistModel] {
        let onThis = activeCloudProvider == p
        switch p {
        case .near:
            let sel = chat.resolvedNearModelID(for: target)
            return (chat.nearMode.standardModels + chat.nearMode.redTeamModels).map {
                SublistModel(id: $0.id, name: $0.name, detail: $0.compactSummary.isEmpty ? "Sealed hardware" : $0.compactSummary, selected: onThis && $0.id == sel)
            }
        case .phala:
            let sel = chat.phalaMode.selectedModelID
            return (chat.phalaMode.standardModels + chat.phalaMode.uncensoredModels).map { m in
                let price = m.inputPerMillion.flatMap { i in m.outputPerMillion.map { Self.priceText(i, $0) } }
                return SublistModel(id: m.id, name: m.name, detail: price ?? "Verified TEE", selected: onThis && m.id == sel)
            }
        case .venice:
            let sel = target?.venice?.model ?? chat.veniceMode.effectiveChoice?.id
            return chat.veniceMode.offered.filter { !$0.offline }.map {
                SublistModel(id: $0.id, name: $0.name, detail: "\($0.tier.name) · \(Self.priceText($0.input, $0.output))", selected: onThis && $0.id == sel)
            }
        case .surplus:
            let sel = target?.surplus?.model ?? chat.surplusMode.effectiveChoice?.id
            return chat.surplusMode.offered.map {
                let disc = $0.bestDiscountPct.map { $0 >= 1 ? "-\(Int($0.rounded()))% · " : "" } ?? ""
                return SublistModel(id: $0.id, name: $0.name, detail: "\(disc)\($0.provider) · \(Self.priceText($0.inputPerMillion, $0.outputPerMillion))", selected: onThis && $0.id == sel)
            }
        case .boundless:
            return (chat.wallet.look?.models ?? []).sorted { $0.pricing.output < $1.pricing.output }.map {
                SublistModel(id: $0.id, name: Chat.shortModelName($0.id), detail: Self.priceText(Decimal($0.pricing.input), Decimal($0.pricing.output)), selected: onThis && $0.id == chat.wallet.model)
            }
        case .zkapi:
            let models = chat.payer.models ?? []
            let rec = Payer.recommendedModels.compactMap { id in models.first { $0.id == id } }
            return (rec + models.filter { !Payer.recommendedModels.contains($0.id) }).map { m in
                let hold = Money.dollars(microUSD: m.cap)
                let det = chat.payer.prices?[m.id]?.perMillion.map { "\(Self.priceText($0.input, $0.output)) · \(hold) hold" } ?? "\(hold) temporary hold"
                return SublistModel(id: m.id, name: Chat.shortModelName(m.id), detail: det, selected: onThis && m.id == chat.payer.model)
            }
        default:
            guard let pay = p.payProvider else { return [] }
            let sel = chat.settings.compatModel(for: pay)
            return (chat.compatModels[pay] ?? []).map { m in
                let price = (m.inputPerMillion != nil && m.outputPerMillion != nil) ? Self.priceText(m.inputPerMillion!, m.outputPerMillion!) : nil
                let det = [m.subtitle, price].compactMap { $0 }.joined(separator: " · ")
                return SublistModel(id: m.id, name: m.name, detail: det, selected: onThis && m.id == sel)
            }
        }
    }

    private func emptyModelHint(for p: CloudPickerProvider) -> String {
        if let pay = p.payProvider, pay.isCompat, let err = chat.compatErrors[pay] { return err }
        if !modelFilter.isEmpty { return "No models match “\(modelFilter)”." }
        return switch p {
        case .zkapi: "Start Tor to load Anon Inference models."
        case .boundless: "Load Boundless in Cloud AI to view live pricing."
        case .venice: "Venice models appear once Cloak can reach Venice."
        case .phala: chat.phalaMode.modelsError ?? "Phala models appear once Cloak can reach Phala."
        case .surplus: chat.surplusMode.listStop?.message ?? "Surplus models appear once Cloak can reach Surplus."
        default: "Configure \(p.title) in Cloud AI or tap Refresh to load its model catalog."
        }
    }

    private func selectModel(_ modelID: String, displayName: String, on p: CloudPickerProvider) {
        chat.agentOn = false
        switch p {
        case .near: chat.settings.nearModel = modelID; chat.selectMode(.near, inPopout: isPopout)
        case .zkapi: chat.settings.vModel = modelID; chat.selectMode(.v, inPopout: isPopout)
        case .boundless: chat.wallet.model = modelID; chat.selectMode(.token, inPopout: isPopout); chat.selectPayProvider(.boundless)
        case .venice:
            if let m = chat.veniceMode.offered.first(where: { $0.id == modelID }) { chat.settings.veniceModel = VeniceChoice(id: m.id, name: m.name, tier: m.tier) }
            chat.selectMode(.token, inPopout: isPopout); chat.selectPayProvider(.venice)
        case .surplus:
            chat.settings.surplusModel = SurplusChoice(id: modelID, name: displayName)
            chat.selectMode(.token, inPopout: isPopout); chat.selectPayProvider(.surplus)
        default:
            if let pay = p.payProvider { chat.settings.setCompatModel(modelID, for: pay); chat.selectMode(.token, inPopout: isPopout); chat.selectPayProvider(pay) }
        }
        chat.showingModelPicker = false
    }

    private func loadModels(for p: CloudPickerProvider, force: Bool = false) async {
        switch p {
        case .near: if force || chat.nearMode.models.isEmpty { await chat.nearMode.refreshModels(force: force) }
        case .venice: if force || chat.veniceMode.models == nil { await chat.veniceMode.refreshModels() }
        case .phala: await chat.phalaMode.refreshModels(force: force)
        case .surplus: if force || chat.surplusMode.models == nil { await chat.surplusMode.refreshModels(force: force) }
        case .boundless: if force || chat.wallet.look == nil { await chat.wallet.refresh() }
        case .zkapi:
            if chat.supervisor.phase == .running {
                if force || chat.payer.models == nil { try? await chat.payer.loadModels() }
                if force || chat.payer.prices == nil { try? await chat.payer.loadPrices() }
            }
        default:
            if let pay = p.payProvider { await chat.loadCompatModels(for: pay, force: force) }
        }
    }

    private static func priceText(_ input: Decimal, _ output: Decimal) -> String {
        let fmt = Decimal.FormatStyle.Currency(code: "USD").precision(.fractionLength(2...4))
        return "\(input.formatted(fmt)) / \(output.formatted(fmt)) per 1M"
    }

    private func pickCloud(_ mode: Chat.Kind, provider: PayProvider? = nil) {
        chat.agentOn = false; chat.selectMode(mode, inPopout: isPopout)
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
            if let d = chat.wallet.look?.deposit, d.gone != true, d.left.units > 0 {
                if chat.wallet.rootKeyRetired {
                    return .init(isReady: false, actionLabel: "Configure", creditsText: d.left.text, detail: "Boundless root key retired — reconfigure in Cloud AI")
                }
                return .init(isReady: true, actionLabel: "Configure", creditsText: d.left.text, detail: "Ready · \(d.left.text) active deposit")
            }
            if chat.wallet.rootKeyRetired {
                return .init(isReady: false, actionLabel: "Configure", creditsText: chat.wallet.look?.balance.text ?? "$0.00", detail: "Boundless root key retired")
            }
            if chat.wallet.readStop != nil && chat.wallet.look == nil {
                return .init(isReady: false, actionLabel: "Configure", creditsText: "Check failed", detail: "Could not read Boundless balance")
            }
            if let b = chat.wallet.look?.balance, b.units > 0 {
                let funded = !chat.wallet.lacksFunds
                return .init(isReady: funded, actionLabel: funded ? "Configure" : "Fund", creditsText: b.text, detail: funded ? "Ready · \(b.text) Tempo" : "Low Tempo balance (\(b.text))")
            }
            if chat.wallet.presence == .absent {
                return .init(isReady: false, actionLabel: "Add wallet", creditsText: "No wallet", detail: "Create a Tempo wallet in Cloud AI")
            }
            return .init(isReady: false, actionLabel: "Fund", creditsText: chat.wallet.look?.balance.text ?? "$0.00", detail: "Add Tempo USDC.e to use Boundless")
        case .near:
            if chat.nearMode.hasKey == true {
                switch chat.nearMode.keyVerification {
                case .rejected: return .init(isReady: false, actionLabel: "Fix key", creditsText: "Key rejected", detail: "NEAR API key was rejected")
                case .verified: return .init(isReady: true, actionLabel: "Configure", creditsText: "API key", detail: "NEAR API key verified")
                case .unchecked: return .init(isReady: true, actionLabel: "Configure", creditsText: "API key", detail: "NEAR API key saved")
                }
            }
            return .init(isReady: false, actionLabel: "Add key", creditsText: "No key", detail: "Add a NEAR AI API key in Cloud AI")
        case .phala:
            return chat.phalaMode.hasKey == true
                ? .init(isReady: true, actionLabel: "Configure", creditsText: "API key", detail: "Phala API key saved")
                : .init(isReady: false, actionLabel: "Add key", creditsText: "No key", detail: "Add a Phala API key in Cloud AI")
        case .surplus:
            switch chat.settings.surplusPays {
            case .key:
                if chat.surplusMode.hasKey != true {
                    return .init(isReady: false, actionLabel: "Add key", creditsText: "No key", detail: "Add a Surplus API key in Cloud AI")
                }
                if chat.surplusMode.keyAccountStop != nil {
                    return .init(isReady: false, actionLabel: "Fix key", creditsText: "Key error", detail: "Surplus API key check failed")
                }
                if let usd = chat.surplusMode.keyAccount?.usd {
                    let text = usd.formatted(.currency(code: "USD"))
                    let ready = usd > 0 && chat.surplusMode.keyAccount?.canSpend != false
                    return .init(isReady: ready, actionLabel: ready ? "Configure" : "Fund", creditsText: text, detail: ready ? "Ready · \(text) Surplus balance" : "Surplus balance is empty")
                }
                return .init(isReady: true, actionLabel: "Configure", creditsText: "API key", detail: "Surplus API key saved")
            case .wallet:
                if let f = chat.surplusMode.funds, f.units > 0 {
                    return .init(isReady: true, actionLabel: "Configure", creditsText: f.usdcText, detail: "Ready · \(f.usdcText) Base")
                }
                if chat.surplusMode.presence == .absent {
                    return .init(isReady: false, actionLabel: "Add wallet", creditsText: "No wallet", detail: "Create a Surplus Base wallet in Cloud AI")
                }
                return .init(isReady: false, actionLabel: "Fund", creditsText: chat.surplusMode.funds?.usdcText ?? "$0.00", detail: "Fund Base USDC to use Surplus")
            }
        case .venice:
            switch chat.settings.venicePays {
            case .key:
                switch chat.veniceMode.accountReadiness(at: .now) {
                case .ready(let a):
                    let credits: String = {
                        if let d = a.diem, d > 0 {
                            let diem = "\(VeniceAccountCreditSection.formatDIEM(d)) DIEM"
                            if let u = a.usd, u > 0 { return "\(diem) · \(u.formatted(.currency(code: "USD")))" }
                            return diem
                        }
                        if let u = a.usd, u > 0 { return u.formatted(.currency(code: "USD")) }
                        if let b = a.bundledCredits, b > 0 { return b.formatted(.currency(code: "USD")) }
                        return "API key"
                    }()
                    return .init(isReady: true, actionLabel: "Configure", creditsText: credits, detail: "Ready · \(credits)")
                case .zeroCredit: return .init(isReady: false, actionLabel: "Top up", creditsText: "$0.00", detail: "Venice account has 0 credits")
                case .expired: return .init(isReady: false, actionLabel: "Fix key", creditsText: "Expired", detail: "Venice API key expired")
                case .accessDenied: return .init(isReady: false, actionLabel: "Fix key", creditsText: "Denied", detail: "Venice API key access denied")
                case .checkFailed: return .init(isReady: false, actionLabel: "Configure", creditsText: "Check failed", detail: "Could not verify Venice credits")
                case .uncheckedSaved: return .init(isReady: true, actionLabel: "Configure", creditsText: "API key", detail: "Venice API key saved")
                case .noKey: return .init(isReady: false, actionLabel: "Add key", creditsText: "No key", detail: "Add a Venice API key in Cloud AI")
                case .keychainUnreadable: return .init(isReady: false, actionLabel: "Configure", creditsText: "Locked", detail: "Keychain unavailable for Venice key")
                }
            case .wallet:
                if let u = chat.veniceMode.credit?.usd, u > 0 {
                    let text = u.formatted(.currency(code: "USD"))
                    return .init(isReady: true, actionLabel: "Configure", creditsText: text, detail: "Ready · \(text) Venice credit")
                }
                if let f = chat.veniceMode.funds, f.units > 0 {
                    return .init(isReady: true, actionLabel: "Top up", creditsText: "\(f.usdcText) Base", detail: "\(f.usdcText) Base USDC ready")
                }
                if chat.veniceMode.presence == .absent {
                    return .init(isReady: false, actionLabel: "Add wallet", creditsText: "No wallet", detail: "Create a Venice Base wallet in Cloud AI")
                }
                return .init(isReady: false, actionLabel: "Fund", creditsText: "$0.00", detail: "Add Venice credit or Base USDC")
            }
        case .zkapi:
            let now = Date.now
            let privGwei = chat.payer.withdrawal?.privateBalance ?? 0
            let fundGwei = UnifiedBalanceSummary.gwei(fromWeiString: chat.payer.funding?.ethBalance)
            let ethText = privGwei > 0 ? UnifiedBalanceSummary.formatETH(gwei: privGwei) : (fundGwei > 0 ? "\(UnifiedBalanceSummary.formatETH(gwei: fundGwei)) wallet" : "0 ETH")
            if chat.payer.closed { return .init(isReady: false, actionLabel: "Configure", creditsText: "Closed", detail: "zkAPI deposit is closed") }
            if let band = chat.payer.band(at: now) {
                if band == .due { return .init(isReady: false, actionLabel: "Renew", creditsText: "Expired", detail: "zkAPI deposit expired") }
                if band == .near {
                    let exp = chat.payer.expiryCountdownText(now: now) ?? "Expiring"
                    return .init(isReady: false, actionLabel: "Renew", creditsText: privGwei > 0 ? UnifiedBalanceSummary.formatETH(gwei: privGwei) : exp, detail: "zkAPI deposit expiring soon (\(exp))")
                }
            }
            if privGwei > 0 {
                return .init(isReady: true, actionLabel: "Configure", creditsText: UnifiedBalanceSummary.formatETH(gwei: privGwei), detail: "Ready · \(UnifiedBalanceSummary.formatETH(gwei: privGwei)) deposit")
            }
            if chat.payer.readStop != nil {
                return .init(isReady: false, actionLabel: "Configure", creditsText: "Check failed", detail: "Could not read zkAPI deposit")
            }
            return .init(isReady: false, actionLabel: "Deposit", creditsText: ethText, detail: "Deposit ETH in Cloud AI to use Anon Inference")
        case .orbioIncognito, .orbioGateway:
            let orbio = AppDelegate.current?.orbioMode
            let conn = orbio?.status?.connection
            let bal = conn?.keyInfo?.balanceUsd
            if orbio?.isConnected == true {
                let credits = (bal != nil && bal!.isFinite) ? bal!.formatted(.currency(code: "USD")) : "Connected"
                let funded = bal.map { $0.isFinite && $0 > 0 } ?? true
                let workerReady = (p == .orbioGateway) || (orbio?.status?.incognitoWorkerReady != false)
                if !funded { return .init(isReady: false, actionLabel: "Fund", creditsText: credits, detail: "Orbio balance is $0.00") }
                if !workerReady { return .init(isReady: false, actionLabel: "Configure", creditsText: credits, detail: orbio?.status?.incognitoWorkerDetail ?? "Orbio Incognito worker not ready") }
                return .init(isReady: true, actionLabel: "Configure", creditsText: credits, detail: "Ready · \(credits) Orbio")
            }
            if orbio?.isRefreshUncertain == true {
                return .init(isReady: false, actionLabel: "Reconnect", creditsText: "Reconnect", detail: "Orbio session needs reconnection")
            }
            return .init(isReady: false, actionLabel: "Sign in", creditsText: "Not signed in", detail: "Sign in to Orbio in Cloud AI")
        case .openGradientPrivate:
            let og = AppDelegate.current?.openGradientMode
            if og?.isPrivateConfigured == true {
                let kindLabel = og?.status?.authKind == "chatSession" ? "Signed in" : "API key"
                return .init(isReady: true, actionLabel: "Configure", creditsText: kindLabel, detail: "OpenGradient Private ready (\(kindLabel))")
            }
            return .init(isReady: false, actionLabel: "Sign in", creditsText: "Not signed in", detail: "Sign in or add an OpenGradient key in Cloud AI")
        case .openGradientVerified:
            let og = AppDelegate.current?.openGradientMode
            guard og?.walletAddress != nil else {
                return .init(isReady: false, actionLabel: "Add wallet", creditsText: "No wallet", detail: "Create an OpenGradient Base $OPG wallet in Cloud AI")
            }
            if og?.status?.paymentUncertainPending == true {
                return .init(isReady: false, actionLabel: "Configure", creditsText: og?.opgWallet?.opgBalanceDisplay ?? "Pending", detail: "Pending $OPG payment needs verification")
            }
            if let w = og?.opgWallet {
                let funded = !w.opgBalanceWei.isEmpty && w.opgBalanceWei != "0"
                let disp = w.opgBalanceDisplay.isEmpty ? "0 OPG" : w.opgBalanceDisplay
                if funded && w.hasMinimumGas {
                    return .init(isReady: true, actionLabel: "Configure", creditsText: disp, detail: "Ready · \(disp)")
                }
                return .init(isReady: false, actionLabel: "Fund", creditsText: disp, detail: funded ? "Needs Base ETH for Permit2 gas" : "Fund Base $OPG wallet in Cloud AI")
            }
            return .init(isReady: false, actionLabel: "Configure", creditsText: "Wallet ready", detail: "Check $OPG balance in Cloud AI")
        default:
            let hasKey = p.payProvider.map { chat.compatKeyPresent[$0] == true } ?? false
            return hasKey
                ? .init(isReady: true, actionLabel: "Configure", creditsText: "API key", detail: "\(p.title) API key saved")
                : .init(isReady: false, actionLabel: "Add key", creditsText: "No key", detail: "Add a \(p.title) API key in Cloud AI")
        }
    }
}

private struct CloudProviderPickerRow: View {
    let provider: CloudPickerProvider
    let subtitle: String
    let state: CloudProviderPickerState
    let showCredits: Bool
    let isActive: Bool
    let isInspected: Bool
    let onSelect: () -> Void
    let onInspect: () -> Void
    let onConfigure: () -> Void
    @State private var hovering = false

    var body: some View {
        HStack(spacing: 8) {
            Button(action: onSelect) {
                HStack(spacing: 8) {
                    CloudProviderLogo(provider: provider.logo, size: 15).frame(width: 18, height: 18)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(provider.title)
                            .font(.callout.weight(isActive ? .semibold : .medium))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                            .truncationMode(.tail)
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
                if download.state == .installed { StatusPill(status.text, status.tone).fixedSize() }
            }
            if download.state != .installed {
                HStack {
                    if download.hasTransfer { StatusPill(status.text, status.tone) }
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
                if let state { StatusPill(state.text, state.tone) }
                if selected { Image(systemName: "checkmark").font(.caption.weight(.semibold)).foregroundStyle(Color.accentColor).padding(.top, 2).accessibilityHidden(true) }
            }
            .padding(.horizontal, 8).padding(.vertical, 6)
            .background(selected ? Color.accentColor.opacity(0.11) : .clear, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        }.buttonStyle(.tactile(cornerRadius: 8, pressScale: 0.985, hoverOpacity: 0.07, suppressHover: selected)).accessibilityAddTraits(selected ? .isSelected : [])
    }
}
