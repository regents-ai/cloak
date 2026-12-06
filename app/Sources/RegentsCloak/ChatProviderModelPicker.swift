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

    private var usesVenice: Bool {
        chat.activeProviderName(for: kind, conversation: chat.selected) == "Venice"
    }

    private var usesSurplus: Bool {
        chat.activeProviderName(for: kind, conversation: chat.selected) == "Surplus"
    }

    private var providerName: String {
        switch kind {
        case .near: "NEAR"
        case .token: usesVenice ? "Venice" : (usesSurplus ? "Surplus" : "Boundless")
        case .v: Chat.Kind.v.name
        case .llama: chat.settings.externalLocalSelection?.serverName ?? "This Mac"
        }
    }

    var body: some View {
        Button {
            serverModels = nil
            showingModels.toggle()
        } label: {
            Label("Models", systemImage: "square.stack")
                .labelStyle(.iconOnly)
        }
        .disabled(!chat.isOpen)
        .accessibilityLabel("Choose \(providerName) model")
        .tip("Choose a model on \(providerName)")
        .popover(isPresented: $showingModels, arrowEdge: .bottom) {
            VStack(alignment: .leading, spacing: 8) {
                Text("Models")
                    .font(.headline)
                if kind != .llama, chat.selected?.turns.isEmpty == false {
                    Text("Choosing a different model starts a new chat with \(providerName).")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                if kind == .v || (kind == .token && !usesVenice && !usesSurplus) {
                    Text("This also sets the default model for future \(providerName) messages.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                if kind == .token && usesSurplus {
                    TextField("Filter 500+ Surplus models…", text: $surplusSearch)
                        .textFieldStyle(.roundedBorder)
                        .controlSize(.small)
                }
                ScrollView {
                    VStack(alignment: .leading, spacing: 4) {
                        switch kind {
                        case .near: nearModels
                        case .token:
                            if usesVenice {
                                veniceModels
                            } else if usesSurplus {
                                surplusModels
                            } else {
                                boundlessModels
                            }
                        case .v: zkAPIModels
                        case .llama:
                            if let server = chat.settings.externalLocalSelection {
                                externalModels(server)
                            } else {
                                builtInModels
                            }
                        }
                    }
                }
                // Leave room for rows that arrive after the popover opens.
                .frame(minHeight: 190, maxHeight: 440)
            }
            .padding(12)
            .frame(width: 348)
            .task { await loadModels() }
        }
    }

    @ViewBuilder
    private var nearModels: some View {
        let selected = chat.resolvedNearModelID(for: chat.selected)
        nearRows(chat.nearMode.standardModels, selected: selected)
        if !chat.nearMode.redTeamModels.isEmpty {
            Divider()
            Text("NEAR AI Red")
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
                .padding(.horizontal, 8)
            nearRows(chat.nearMode.redTeamModels, selected: selected)
        }
        if let error = chat.nearMode.modelsError {
            status(error)
        }
    }

    private func nearRows(_ models: [NearModel], selected: String) -> some View {
        ForEach(models) { model in
            row(model.name, detail: model.compactSummary.isEmpty ? "Sealed hardware" : model.compactSummary,
                selected: model.id == selected) {
                chat.settings.nearModel = model.id
            }
        }
    }

    @ViewBuilder
    private var veniceModels: some View {
        let models = chat.veniceMode.offered.filter { !$0.offline }
        let selected = chat.selected?.venice?.model ?? chat.veniceMode.effectiveChoice?.id
        if models.isEmpty {
            status("Venice models will appear when Cloak can reach Venice.")
        }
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
        let filtered: [SurplusModel] = if query.isEmpty {
            Array(all.prefix(80))
        } else {
            Array(all.filter {
                $0.id.lowercased().contains(query)
                    || $0.name.lowercased().contains(query)
                    || $0.provider.lowercased().contains(query)
            }.prefix(80))
        }
        let selected = chat.selected?.surplus?.model ?? chat.surplusMode.effectiveChoice?.id
        if all.isEmpty {
            status(chat.surplusMode.listStop?.message ?? "Surplus models will appear when Cloak can reach Surplus Intelligence.")
        } else if filtered.isEmpty {
            status("No Surplus models match “\(surplusSearch)”.")
        }
        ForEach(filtered) { model in
            let discount = model.bestDiscountPct.map { pct in
                pct >= 1 ? "-\(Int(pct.rounded()))% · " : ""
            } ?? ""
            let detail = "\(discount)\(model.provider) · \(price(model.inputPerMillion, model.outputPerMillion))"
            row(model.name, detail: detail, selected: model.id == selected) {
                chat.settings.surplusModel = SurplusChoice(id: model.id, name: model.name)
            }
        }
    }

    @ViewBuilder
    private var boundlessModels: some View {
        let models = (chat.wallet.look?.models ?? []).sorted { $0.pricing.output < $1.pricing.output }
        if models.isEmpty {
            status("Set up Boundless in Funds to load its model list.")
        }
        ForEach(models) { model in
            row(model.id, detail: price(Decimal(model.pricing.input), Decimal(model.pricing.output)),
                selected: model.id == chat.wallet.model) {
                chat.wallet.model = model.id
            }
        }
    }

    @ViewBuilder
    private var zkAPIModels: some View {
        let models = chat.payer.models ?? []
        let recommended = Payer.recommendedModels.compactMap { id in models.first { $0.id == id } }
        if models.isEmpty {
            status("Start Cloak to load Anon Inference models.")
        }
        ForEach(recommended + models.filter { !Payer.recommendedModels.contains($0.id) }) { model in
            let hold = Money.dollars(microUSD: model.cap)
            let prices = chat.payer.prices?[model.id]?.perMillion
            let detail = prices.map { "\(price($0.input, $0.output)) · \(hold) temporary hold" } ?? "\(hold) temporary hold"
            row(model.id, detail: detail, selected: model.id == chat.payer.model) {
                chat.settings.vModel = model.id
            }
        }
    }

    @ViewBuilder
    private var builtInModels: some View {
        let models = chat.downloads.filter { !$0.rewords && $0.fits }
        if models.isEmpty {
            status("No built-in chat models fit this Mac.")
        }
        ForEach(models, id: \.model.name) { download in
            row(download.model.label, detail: "", state: download.stateWord,
                selected: chat.answerDownload?.model.name == download.model.name) {
                chat.settings.answerModel = download.model.name
                if download.state != .installed { showLlamaSettings() }
            }
        }
    }

    @ViewBuilder
    private func externalModels(_ server: AppSettings.ExternalLocalSelection) -> some View {
        let models = (serverModels ?? []).filter { $0.baseURL == server.baseURL }
        if serverModels == nil {
            status("Looking for models on \(server.serverName)…")
        } else if models.isEmpty {
            status("Cloak couldn't find any models on \(server.serverName).")
        }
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
        RoutePickerRow(symbol: kind.symbol, tint: kind.tint, title: title, subtitle: detail, selected: selected, state: state) {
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
        Text(text)
            .font(.callout)
            .foregroundStyle(.secondary)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(8)
    }

    private func price(_ input: Decimal, _ output: Decimal) -> String {
        let dollars = Decimal.FormatStyle.Currency(code: "USD").precision(.fractionLength(2...4))
        return "\(input.formatted(dollars)) in · \(output.formatted(dollars)) out per 1M tokens"
    }

    private func loadModels() async {
        switch kind {
        case .near:
            await chat.nearMode.refreshModels()
        case .token:
            if usesVenice {
                if chat.veniceMode.models == nil { await chat.veniceMode.refreshModels() }
            } else if usesSurplus {
                if chat.surplusMode.models == nil { await chat.surplusMode.refreshModels() }
            } else if chat.wallet.look == nil {
                await chat.wallet.refresh()
            }
        case .v:
            if chat.supervisor.phase == .running {
                if chat.payer.models == nil { try? await chat.payer.loadModels() }
                if chat.payer.prices == nil { try? await chat.payer.loadPrices() }
            }
        case .llama:
            if chat.settings.externalLocalSelection != nil {
                serverModels = await LocalServerDiscovery.discover()
            }
        }
    }
}
