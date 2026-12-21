import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

/// Chooses a model from the route already selected in Chat.
struct ChatProviderModelPicker: View {
    let chat: Chat
    let kind: Chat.Kind
    var isPopout: Bool = false
    let showLlamaSettings: () -> Void
    @State private var showingModels = false
    @State private var serverModels: [DiscoveredLocalModel]?
    @State private var searchQuery = ""
    @State private var uncensoredOnly = false
    @State private var pendingServingChoice: CloudPickerProvider.ModelEntry?

    private var activeProvider: String? { chat.activeProviderName(for: kind, conversation: chat.selected) }
    private var activePay: PayProvider { chat.activePayProvider(for: chat.selected) }
    private var cloudProvider: CloudPickerProvider? { CloudPickerProvider.from(kind: kind, payProvider: activePay) }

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
            pendingServingChoice = nil
            searchQuery = ""
            uncensoredOnly = false
            showingModels.toggle()
        } label: {
            Label("Models", systemImage: "square.stack").labelStyle(.iconOnly).frame(width: 26, height: 26)
        }
        .buttonStyle(.tactile(cornerRadius: 6, pressScale: 0.93))
        .disabled(!chat.isOpen)
        .accessibilityLabel("Choose \(providerName) model")
        .tip("Choose a model on \(providerName)")
        .popover(isPresented: $showingModels, arrowEdge: .bottom) {
            Group {
                if let cloud = cloudProvider, let choice = pendingServingChoice {
                    CloudModelServingChooserView(
                        modelName: choice.name,
                        providerTitle: cloud.title,
                        freshnessBadge: choice.freshnessBadge,
                        options: choice.servingOptions,
                        onBack: { pendingServingChoice = nil },
                        onSelect: { applyServingOption($0, for: choice, on: cloud) }
                    )
                } else {
                    modelListContent
                }
            }
            .frame(width: 368)
            .task { await loadModels() }
            .onChange(of: showingModels) { _, open in
                if !open {
                    pendingServingChoice = nil
                    uncensoredOnly = false
                }
            }
        }
    }

    @ViewBuilder
    private var modelListContent: some View {
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let cloudResult = cloudProvider.map {
            $0.filteredModelEntries(chat: chat, conversation: chat.selected, isActive: true, query: query,
                                    uncensoredOnly: uncensoredOnly, limit: 80)
        }
        VStack(alignment: .leading, spacing: 8) {
            Text("Models").font(.headline).help("Selected models also become the default for this provider.")
            if kind != .llama, chat.selected?.turns.isEmpty == false {
                Text("Choosing a different model starts a new chat with \(providerName).")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let cloud = cloudProvider, (cloudResult?.total ?? 0) > 6 || !searchQuery.isEmpty {
                TextField("Filter \(cloud.title) models…", text: $searchQuery)
                    .textFieldStyle(.roundedBorder)
                    .controlSize(.small)
            }
            if let result = cloudResult, result.uncensoredCount > 0 {
                UncensoredModelFilterChip(isOn: $uncensoredOnly, count: result.uncensoredCount)
            }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 4) {
                    if let cloud = cloudProvider, let result = cloudResult {
                        CloudModelRows(chat: chat, provider: cloud, models: result, filter: $searchQuery, uncensoredOnly: uncensoredOnly,
                            select: { commitCloudModelSelection(id: $0.id, displayName: $0.name, on: cloud, selected: $0.selected) },
                            configure: { pendingServingChoice = $0 })
                    } else if let server = chat.settings.externalLocalSelection {
                        externalModels(server)
                    } else {
                        builtInModels
                    }
                }
            }
            .frame(minHeight: 190, maxHeight: 440)
        }
        .padding(12)
    }

    private func applyServingOption(_ option: CloudModelServingOption, for item: CloudPickerProvider.ModelEntry, on provider: CloudPickerProvider) {
        pendingServingChoice = nil
        provider.applyServingOption(option, modelID: item.id, displayName: item.name, chat: chat,
            select: { target, id, name in
                commitCloudModelSelection(id: id, displayName: name, on: target, selected: target == provider && item.selected)
            }, openConfigure: { target in
                showingModels = false
                AppDelegate.current?.showPrivateCloudSettings(target.logo, returnTo: CloakReturnLink(sphere: .chat, label: "Chat"))
            })
    }

    private func commitCloudModelSelection(id: String, displayName: String, on provider: CloudPickerProvider, selected: Bool) {
        showingModels = false
        if !selected {
            chat.agentOn = false
            let targetPay = provider.payment(for: chat)
            if provider == .boundless, chat.selected?.baseDraftModel != nil, chat.changeBaseDraftModel(to: id) {
                return
            }
            if provider.chatKind != kind || targetPay != activePay {
                chat.selectMode(provider.chatKind, inPopout: isPopout)
                if let pay = targetPay { chat.selectPayProvider(pay) }
            } else {
                chat.startChatForModelChange(in: provider.chatKind)
            }
            provider.applyModelChoice(id: id, displayName: displayName, chat: chat)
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
            RoutePickerRow(
                symbol: kind.symbol,
                tint: kind.tint,
                title: download.model.label,
                subtitle: installed ? "" : "Manage in Local Models",
                selected: selected,
                state: status,
                titleLineLimit: nil
            ) {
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
        _ title: String,
        detail: String,
        state: (text: String, tone: Tone)? = nil,
        selected: Bool,
        choose: @escaping () -> Void
    ) -> some View {
        RoutePickerRow(
            symbol: kind.symbol,
            tint: kind.tint,
            providerLogo: CloudProviderLogo.forChat(kind: kind, providerName: activeProvider),
            title: title,
            subtitle: detail,
            selected: selected,
            state: state
        ) {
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

    private func loadModels() async {
        if let cloud = cloudProvider {
            await cloud.loadModels(chat: chat)
        } else if chat.settings.externalLocalSelection != nil {
            serverModels = await LocalServerDiscovery.discover()
        }
    }
}

/// The two pickers have different navigation, but model choice and filtering work the same way.
struct CloudModelRows: View {
    let chat: Chat
    let provider: CloudPickerProvider
    let models: CloudPickerProvider.FilteredModels
    @Binding var filter: String
    let uncensoredOnly: Bool
    var useProvider: (() -> Void)? = nil
    let select, configure: (CloudPickerProvider.ModelEntry) -> Void

    var body: some View {
        if models.total == 0 && provider.isLoadingModels(chat: chat) {
            ProgressView().controlSize(.small).padding(8).accessibilityLabel("Loading \(provider.title) models")
        } else if models.items.isEmpty, !filter.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            Button("Clear search", systemImage: "xmark.circle") { filter = "" }.controlSize(.small)
        } else if models.items.isEmpty {
            Text(provider.emptyModelHint(chat: chat, filter: filter, uncensoredOnly: uncensoredOnly && models.uncensoredCount > 0))
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack {
                if provider != .boundless, let useProvider { Button("Use \(provider.title)", action: useProvider) }
                Button("Refresh", systemImage: "arrow.clockwise") { Task { await provider.loadModels(chat: chat, force: true) } }
                    .labelStyle(.iconOnly).help("Refresh models")
            }.controlSize(.small)
        } else {
            ForEach(Array(models.items.enumerated()), id: \.element.id) { index, item in
                if let section = item.section, index == 0 || section != models.items[index - 1].section {
                    Divider()
                    if !section.isEmpty { Text(section).font(.caption.weight(.semibold)).foregroundStyle(.secondary) }
                }
                let offersChoice = item.servingOptions.count >= 2
                CloudModelPickerRow(item: item, onSelect: {
                    if offersChoice, !(provider == .boundless && item.selected),
                       !chat.settings.hasConfiguredCloudModel(provider: provider.rawValue, modelID: item.id) {
                        configure(item)
                    } else { select(item) }
                }, onChooseServingMode: offersChoice ? { configure(item) } : nil)
            }
        }
        if provider == .near, let error = chat.nearMode.modelsError { Text(error).font(.caption).foregroundStyle(.secondary) }
    }
}
