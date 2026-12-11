import CloakChat
import CloakSupervisor
import SwiftUI

/// Chooses a model from the route already selected in Chat.
struct ChatProviderModelPicker: View {
    let chat: Chat
    let kind: Chat.Kind
    let showLlamaSettings: () -> Void
    @State private var showingModels = false
    @State private var serverModels: [DiscoveredLocalModel]?
    @State private var surplusSearch = ""

    private var activeProvider: String? { chat.activeProviderName(for: kind, conversation: chat.selected) }
    private var activePay: PayProvider { chat.activePayProvider(for: chat.selected) }
    private var usesVenice: Bool { activePay == .venice }
    private var usesSurplus: Bool { activePay == .surplus }

    private var providerName: String {
        switch kind {
        case .near: "NEAR"
        case .token: activePay.shortTitle
        case .v: Chat.Kind.v.name
        case .llama: chat.settings.externalLocalSelection?.serverName ?? "This Mac"
        }
    }

    var body: some View {
        Button {
            serverModels = nil
            showingModels.toggle()
        } label: {
            Label("Models", systemImage: "square.stack").labelStyle(.iconOnly).frame(width: 26, height: 26)
        }
        .buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.93))
        .disabled(!chat.isOpen)
        .accessibilityLabel("Choose \(providerName) model")
        .tip("Choose a model on \(providerName)")
        .popover(isPresented: $showingModels, arrowEdge: .bottom) {
            VStack(alignment: .leading, spacing: 8) {
                Text("Models").font(.headline)
                if kind != .llama, chat.selected?.turns.isEmpty == false {
                    Text("Choosing a different model starts a new chat with \(providerName).").font(.caption).foregroundStyle(.secondary)
                }
                if kind == .v || (kind == .token && !usesVenice && !usesSurplus) {
                    Text("This also sets the default model for future \(providerName) messages.").font(.caption).foregroundStyle(.secondary)
                }
                if kind == .token && (usesSurplus || (activePay.isCompat && (chat.compatModels[activePay]?.count ?? 0) > 6)) {
                    TextField("Filter \(providerName) models…", text: $surplusSearch)
                        .textFieldStyle(.roundedBorder)
                        .controlSize(.small)
                }
                ScrollView {
                    VStack(alignment: .leading, spacing: 4) {
                        switch kind {
                        case .near: nearModels
                        case .token:
                            if usesVenice { veniceModels } else if usesSurplus { surplusModels } else if activePay == .phala { phalaModels } else if activePay.isCompat { compatModels(activePay) } else { boundlessModels }
                        case .v: zkAPIModels
                        case .llama:
                            if let server = chat.settings.externalLocalSelection { externalModels(server) } else { builtInModels }
                        }
                    }
                }
                .frame(minHeight: 190, maxHeight: 440)
            }
            .padding(12)
            .frame(width: 368)
            .task { await loadModels() }
        }
    }

    @ViewBuilder
    private var nearModels: some View {
        let selected = chat.resolvedNearModelID(for: chat.selected)
        nearRows(chat.nearMode.standardModels, selected: selected)
        if !chat.nearMode.redTeamModels.isEmpty {
            Divider()
            Text("NEAR AI Red").font(.caption.weight(.semibold)).foregroundStyle(.secondary).padding(.horizontal, 8)
            nearRows(chat.nearMode.redTeamModels, selected: selected)
        }
        if let error = chat.nearMode.modelsError { status(error) }
    }

    private func nearRows(_ models: [NearModel], selected: String) -> some View {
        ForEach(models) { model in
            row(model.name, detail: model.compactSummary.isEmpty ? "Sealed hardware" : model.compactSummary, selected: model.id == selected) {
                chat.settings.nearModel = model.id
            }
        }
    }

    @ViewBuilder
    private var veniceModels: some View {
        let models = chat.veniceMode.offered.filter { !$0.offline }
        let selected = chat.selected?.venice?.model ?? chat.veniceMode.effectiveChoice?.id
        if models.isEmpty { status("Venice models will appear when Cloak can reach Venice.") }
        ForEach(models) { model in
            row(model.name, detail: "\(model.tier.name) · \(price(model.input, model.output))", selected: model.id == selected) {
                chat.settings.veniceModel = VeniceChoice(id: model.id, name: model.name, tier: model.tier)
            }
        }
    }

    @ViewBuilder
    private var surplusModels: some View {
        let query = surplusSearch.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let all = chat.surplusMode.offered
        let filtered = Array((query.isEmpty ? all : all.filter {
            $0.id.lowercased().contains(query) || $0.name.lowercased().contains(query) || $0.provider.lowercased().contains(query)
        }).prefix(80))
        let selected = chat.selected?.surplus?.model ?? chat.surplusMode.effectiveChoice?.id
        if all.isEmpty {
            status(chat.surplusMode.listStop?.message ?? "Surplus models will appear when Cloak can reach Surplus Intelligence.")
        } else if filtered.isEmpty {
            status("No Surplus models match “\(surplusSearch)”.")
        }
        ForEach(filtered) { model in
            let discount = model.bestDiscountPct.map { $0 >= 1 ? "-\(Int($0.rounded()))% · " : "" } ?? ""
            row(model.name, detail: "\(discount)\(model.provider) · \(price(model.inputPerMillion, model.outputPerMillion))", selected: model.id == selected) {
                chat.settings.surplusModel = SurplusChoice(id: model.id, name: model.name)
            }
        }
    }

    @ViewBuilder
    private var phalaModels: some View {
        let phala = chat.phalaMode
        if phala.loadingModels && phala.models.isEmpty { status("Loading Phala models…") }
        else if phala.models.isEmpty { status(phala.modelsError ?? "Phala models will appear when Cloak can reach Phala.") }
        phalaRows(phala.standardModels, selected: phala.selectedModelID)
        if !phala.uncensoredModels.isEmpty { Divider(); phalaRows(phala.uncensoredModels, selected: phala.selectedModelID) }
    }

    private func phalaRows(_ models: [PhalaModel], selected: String) -> some View {
        ForEach(models) { model in
            row(model.name, detail: model.inputPerMillion.flatMap { i in model.outputPerMillion.map { price(i, $0) } } ?? "Verified TEE", selected: model.id == selected) {
                chat.settings.setCompatModel(model.id, for: .phala)
            }
        }
    }

    @ViewBuilder
    private var boundlessModels: some View {
        let models = (chat.wallet.look?.models ?? []).sorted { $0.pricing.output < $1.pricing.output }
        if models.isEmpty { status("Set up Boundless in Funds to load its model list.") }
        ForEach(models) { model in
            row(model.id, detail: price(Decimal(model.pricing.input), Decimal(model.pricing.output)), selected: model.id == chat.wallet.model) {
                chat.wallet.model = model.id
            }
        }
    }

    @ViewBuilder
    private var zkAPIModels: some View {
        let models = chat.payer.models ?? []
        let recommended = Payer.recommendedModels.compactMap { id in models.first { $0.id == id } }
        if models.isEmpty { status("Start Tor to load Anon Inference models.") }
        ForEach(recommended + models.filter { !Payer.recommendedModels.contains($0.id) }) { model in
            let hold = Money.dollars(microUSD: model.cap)
            let detail = chat.payer.prices?[model.id]?.perMillion.map { "\(price($0.input, $0.output)) · \(hold) temporary hold" } ?? "\(hold) temporary hold"
            row(model.id, detail: detail, selected: model.id == chat.payer.model) {
                chat.settings.vModel = model.id
            }
        }
    }

    @ViewBuilder
    private func compatModels(_ provider: PayProvider) -> some View {
        let query = surplusSearch.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let all = chat.compatModels[provider] ?? []
        let filtered = Array((query.isEmpty ? all : all.filter { $0.id.lowercased().contains(query) || $0.name.lowercased().contains(query) }).prefix(80))
        let selected = chat.settings.compatModel(for: provider)
        if chat.compatLoading.contains(provider) && all.isEmpty {
            HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Loading \(provider.shortTitle) models…").font(.callout).foregroundStyle(.secondary) }.padding(8)
        } else if all.isEmpty {
            status(chat.compatErrors[provider] ?? "Configure \(provider.shortTitle) in Cloud AI to load its model list.")
        } else if filtered.isEmpty {
            status("No \(provider.shortTitle) models match “\(surplusSearch)”.")
        }
        ForEach(filtered) { model in
            let p = (model.inputPerMillion != nil && model.outputPerMillion != nil) ? price(model.inputPerMillion!, model.outputPerMillion!) : nil
            let detail = [model.subtitle, p].compactMap { $0 }.joined(separator: " · ")
            row(model.name, detail: detail, selected: model.id == selected) { chat.settings.setCompatModel(model.id, for: provider) }
        }
    }

    @ViewBuilder
    private var builtInModels: some View {
        let models = chat.downloads.filter { !$0.rewords && $0.fits }
        if models.isEmpty { status("No built-in chat models fit this Mac.") }
        ForEach(models, id: \.model.name) { download in
            let installed = download.state == .installed
            let selected = chat.answerDownload === download
            let status = download.chatStatus(chat.supervisor, unfiltered: chat.settings.unfilteredLocal)
            RoutePickerRow(symbol: kind.symbol, tint: kind.tint, title: download.model.label,
                           subtitle: installed ? "" : "Manage in Local Models", selected: selected, state: status, titleLineLimit: nil) {
                showingModels = false
                if !selected { chat.chooseLocalModel(download) }
                if download.state != .installed { showLlamaSettings() }
            }
            .help(download.model.label)
        }
    }

    @ViewBuilder
    private func externalModels(_ server: AppSettings.ExternalLocalSelection) -> some View {
        let models = (serverModels ?? []).filter { $0.baseURL == server.baseURL }
        if serverModels == nil { status("Looking for models on \(server.serverName)…") }
        else if models.isEmpty { status("Cloak couldn't find any models on \(server.serverName).") }
        ForEach(models) { model in
            row(model.displayName, detail: "\(server.serverName) · another app", selected: model.modelID == server.modelID) {
                chat.settings.selectExternalLocal(model)
            }
        }
    }

    private func row(
        _ title: String, detail: String, state: (text: String, tone: Tone)? = nil, selected: Bool,
        choose: @escaping () -> Void
    ) -> some View {
        RoutePickerRow(symbol: kind.symbol, tint: kind.tint, providerLogo: CloudProviderLogo.forChat(kind: kind, providerName: activeProvider), title: title, subtitle: detail, selected: selected, state: state) {
            showingModels = false
            if !selected {
                if kind != .llama { chat.startChatForModelChange(in: kind) }
                choose()
            }
        }
        .accessibilityAddTraits(selected ? .isSelected : [])
        .help(title)
    }

    private func status(_ text: String) -> some View {
        Text(text).font(.callout).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading).padding(8)
    }

    private func price(_ input: Decimal, _ output: Decimal) -> String {
        let dollars = Decimal.FormatStyle.Currency(code: "USD").precision(.fractionLength(2...4))
        return "\(input.formatted(dollars)) in · \(output.formatted(dollars)) out per 1M tokens"
    }

    private func loadModels() async {
        switch kind {
        case .near: await chat.nearMode.refreshModels()
        case .token:
            if usesVenice { if chat.veniceMode.models == nil { await chat.veniceMode.refreshModels() } }
            else if usesSurplus { if chat.surplusMode.models == nil { await chat.surplusMode.refreshModels() } }
            else if activePay == .phala { await chat.phalaMode.refreshModels() }
            else if activePay.isCompat { await chat.loadCompatModels(for: activePay) }
            else if chat.wallet.look == nil { await chat.wallet.refresh() }
        case .v:
            if chat.supervisor.phase == .running {
                if chat.payer.models == nil { try? await chat.payer.loadModels() }
                if chat.payer.prices == nil { try? await chat.payer.loadPrices() }
            }
        case .llama:
            if chat.settings.externalLocalSelection != nil { serverModels = await LocalServerDiscovery.discover() }
        }
    }
}
