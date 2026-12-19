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
            $0.filteredModelEntries(
                chat: chat,
                conversation: chat.selected,
                isActive: true,
                query: query,
                uncensoredOnly: uncensoredOnly,
                limit: 80
            )
        }
        VStack(alignment: .leading, spacing: 8) {
            Text("Models").font(.headline)
            if kind != .llama, chat.selected?.turns.isEmpty == false {
                Text("Choosing a different model starts a new chat with \(providerName).")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if kind == .v || (kind == .token && activePay != .venice && activePay != .surplus) {
                Text("This also sets the default model for future \(providerName) messages.")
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
                        cloudModels(for: cloud, total: result.total, uncensoredCount: result.uncensoredCount, filtered: result.items)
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

    @ViewBuilder
    private func cloudModels(
        for provider: CloudPickerProvider,
        total: Int,
        uncensoredCount: Int,
        filtered: [CloudPickerProvider.ModelEntry]
    ) -> some View {
        if total == 0 && provider.isLoadingModels(chat: chat) {
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text("Loading \(provider.title) models…").font(.callout).foregroundStyle(.secondary)
            }.padding(8)
        } else if filtered.isEmpty, !searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            status("No models match your search.")
            Button("Clear search") { searchQuery = "" }.controlSize(.small)
        } else if filtered.isEmpty {
            status(provider.emptyModelHint(chat: chat, filter: searchQuery, uncensoredOnly: uncensoredOnly && uncensoredCount > 0))
        } else {
            ForEach(Array(filtered.enumerated()), id: \.element.id) { index, item in
                let prevSection = index > 0 ? filtered[index - 1].section : nil
                if let section = item.section, section != prevSection {
                    Divider()
                    if !section.isEmpty {
                        Text(section).font(.caption.weight(.semibold)).foregroundStyle(.secondary).padding(.horizontal, 8)
                    }
                }
                CloudModelPickerRow(
                    item: item,
                    onSelect: { handleCloudModelSelection(item, on: provider) },
                    onChooseServingMode: item.servingOptions.count >= 2 ? {
                        pendingServingChoice = item
                    } : nil
                )
            }
        }
        if provider == .near, let error = chat.nearMode.modelsError {
            status(error)
        }
    }

    private func handleCloudModelSelection(_ item: CloudPickerProvider.ModelEntry, on provider: CloudPickerProvider) {
        if item.servingOptions.count >= 2,
           !chat.settings.hasConfiguredCloudModel(provider: provider.rawValue, modelID: item.id) {
            pendingServingChoice = item
            return
        }
        commitCloudModelSelection(id: item.id, displayName: item.name, on: provider, selected: item.selected)
    }

    private func applyServingOption(_ option: CloudModelServingOption, for item: CloudPickerProvider.ModelEntry, on provider: CloudPickerProvider) {
        pendingServingChoice = nil
        provider.applyServingOption(
            option,
            modelID: item.id,
            displayName: item.name,
            chat: chat,
            select: { targetProvider, id, name in
                let sameRoute = targetProvider == provider
                commitCloudModelSelection(id: id, displayName: name, on: targetProvider, selected: sameRoute && item.selected)
            },
            openConfigure: { targetProvider in
                showingModels = false
                AppDelegate.current?.showPrivateCloudSettings(targetProvider.logo, returnTo: CloakReturnLink(sphere: .chat, label: "Chat"))
            }
        )
    }

    private func commitCloudModelSelection(id: String, displayName: String, on provider: CloudPickerProvider, selected: Bool) {
        showingModels = false
        if !selected {
            chat.agentOn = false
            if provider.chatKind != kind || provider.payProvider != activePay {
                chat.selectMode(provider.chatKind, inPopout: isPopout)
                if let pay = provider.payProvider { chat.selectPayProvider(pay) }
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
