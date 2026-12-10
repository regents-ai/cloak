import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

let torSymbol = "point.3.connected.trianglepath.dotted"

struct TitlebarModePill: View {
    @Bindable var chat: Chat; let kind: Chat.Kind; var conversation: Conversation? = nil; var isPopout = false; let showLlamaSettings, showNearSettings: () -> Void
    @State private var localServerModels: [DiscoveredLocalModel]?
    @Environment(\.colorSchemeContrast) private var contrast
    @ScaledMetric(relativeTo: .body) private var chevronSize: CGFloat = 9

    private var target: Conversation? { conversation ?? chat.selected }
    private var primaryPlaceLabel: String { kind == .token ? (chat.activeProviderName(for: kind, conversation: target) ?? "Boundless") : kind.name }
    private var modelLabel: String { (kind == .llama ? chat.settings.externalLocalSelection?.displayName : nil) ?? chat.activeModelName(for: kind, conversation: target) }
    private var hasTurnsLocked: Bool { target?.turns.isEmpty == false }

    var body: some View {
        Button { chat.showingModelPicker.toggle() } label: {
            HStack(spacing: 5) {
                if let logo = CloudProviderLogo.forChat(kind: kind, providerName: primaryPlaceLabel) {
                    CloudProviderLogo(provider: logo, size: 14)
                } else {
                    Image(systemName: kind.symbol).imageScale(.small).foregroundStyle(kind.tint).accessibilityHidden(true)
                }
                Text(primaryPlaceLabel).fontWeight(.medium).lineLimit(1).fixedSize(horizontal: true, vertical: false)
                Text("·").foregroundStyle(.tertiary).accessibilityHidden(true)
                Text(modelLabel).foregroundStyle(contrast == .increased ? Color.primary : Color.secondary).lineLimit(1).truncationMode(.tail).frame(minWidth: 0)
                Image(systemName: "chevron.down").font(.system(size: chevronSize, weight: .semibold)).foregroundStyle(.tertiary).accessibilityHidden(true)
            }.fixedSize(horizontal: false, vertical: true).padding(.horizontal, 8).padding(.vertical, 4)
        }
        .buttonStyle(.tactile(cornerRadius: 8, pressScale: 0.97, hoverOpacity: 0.08))
        .arrivalPulse(kind == .llama ? .localChatComposer : .cloudChatComposer, cornerRadius: 8)
        .popover(isPresented: $chat.showingModelPicker, arrowEdge: .bottom) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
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
                            if kind == .near { Button("NEAR Settings…") { chat.showingModelPicker = false; showNearSettings() }.buttonStyle(.link) }
                            else if kind != .llama { Button("Funds…") { chat.showingModelPicker = false; chat.showingWallet = true }.buttonStyle(.link) }
                        }
                        Spacer()
                        Button("Welcome") { chat.showingModelPicker = false; chat.showingTour = true }.buttonStyle(.link)
                    }.font(.caption).padding(.horizontal, 4)
                }.padding(12)
            }
            .frame(width: 348).frame(maxHeight: 620)
            .task { localServerModels = nil; let models = await LocalServerDiscovery.discover(); if !Task.isCancelled { localServerModels = models } }
        }
        .tip("Run on \(primaryPlaceLabel) · \(chat.activeModelFullName(for: kind, conversation: target)). Click to choose where this chat runs.")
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
        for dl in chatDls where (dl.state == .installed || dl.isUnderWay || dl.model.name == activeName) && seen.insert(dl.model.name).inserted { ordered.append(dl) }
        return ordered.isEmpty ? chatDls : ordered
    }

    private var localSection: some View {
        let pinnedSet = Set(chat.settings.pinnedLocalModels)
        let pinnedDls = pickerDownloads.filter { pinnedSet.contains($0.model.name) }
        let otherDls = pickerDownloads.filter { !pinnedSet.contains($0.model.name) }
        return VStack(alignment: .leading, spacing: 4) {
            Text(Chat.Kind.llama.name).font(.caption.weight(.semibold)).foregroundStyle(.secondary).padding(.horizontal, 6)
            ForEach(pinnedDls, id: \.model.name) { pickerRow(for: $0, pinned: true) }
            if !pinnedDls.isEmpty && !otherDls.isEmpty { Divider().opacity(0.45).padding(.vertical, 2) }
            ForEach(otherDls, id: \.model.name) { pickerRow(for: $0, pinned: false) }
            localServerChoices
        }
    }

    private func pickerRow(for dl: ModelDownload, pinned: Bool) -> some View {
        let selected = kind == .llama && chat.settings.externalLocalSelection == nil && chat.answerDownload?.model.name == dl.model.name
        let rec = LocalModelCatalog.builtInRecord(for: dl.model.name)
        let note = ([rec?.highlightBadge, rec?.capabilities.images == true ? "Vision" : nil, rec?.capabilities.tools == true ? "Tools" : nil]).compactMap(\.self).joined(separator: " · ")
        return RoutePickerRow(symbol: pinned ? "pin.fill" : "laptopcomputer", tint: Chat.Kind.llama.tint, title: dl.model.label, subtitle: note, selected: selected, state: dl.stateWord) {
            chat.settings.selectExternalLocal(nil); chat.settings.answerModel = dl.model.name
            if kind != .llama { chat.selectMode(.llama, inPopout: isPopout) }
            chat.showingModelPicker = false
            if dl.state != .installed { showLlamaSettings() }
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
        if saved != nil || !models.isEmpty {
            Text("Cloak connects to these servers on this Mac. The server controls where requests go next.").font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true).padding(.horizontal, 6)
        }
    }

    private var cloudSection: some View {
        let profile = chat.settings.securityProfile, activeProvider = chat.activeProviderName(for: kind, conversation: target)
        return VStack(alignment: .leading, spacing: 4) {
            Text("Cloud").font(.caption.weight(.semibold)).foregroundStyle(.secondary).padding(.horizontal, 6)
            if !profile.allowsAnyCloud {
                HStack(spacing: 6) {
                    Image(systemName: "lock.laptopcomputer").foregroundStyle(.secondary)
                    Text("Cloud routes are off with the Local only profile.").font(.caption).foregroundStyle(.secondary)
                }.padding(.horizontal, 6).padding(.vertical, 4)
            } else {
                if profile.allowsTokenInference {
                    RoutePickerRow(symbol: "arrow.triangle.branch", tint: Chat.Kind.token.tint, providerLogo: .boundless, title: "Boundless · \(Chat.shortModelName(chat.wallet.model))", subtitle: "Local rewrite · Tempo USDC.e\(chat.settings.tokenTor ? " · Tor" : "")", selected: activeProvider == "Boundless", state: boundlessRouteBadge) {
                        pickCloud(.token, provider: .boundless)
                    }
                }
                if profile.allowsNear {
                    RoutePickerRow(symbol: Chat.Kind.near.symbol, tint: Chat.Kind.near.tint, providerLogo: .near, title: "\(Chat.Kind.near.name) · \(chat.nearMode.selectedModel.name)", subtitle: "Sealed hardware · NEAR key\(chat.settings.nearTor ? " · Tor" : "")", selected: kind == .near, state: nearRouteBadge) {
                        pickCloud(.near)
                    }
                }
                if profile.allowsTokenInference {
                    RoutePickerRow(symbol: "chart.line.downtrend.xyaxis", tint: Chat.Kind.token.tint, providerLogo: .surplus, title: "Surplus · \(chat.surplusMode.effectiveChoice?.name ?? "Claude Sonnet 4.5")", subtitle: "Order-book · \(chat.settings.surplusPays == .key ? "Surplus API key" : "Base USDC x402")\(chat.settings.tokenTor ? " · Tor" : "")", selected: activeProvider == "Surplus", state: surplusRouteBadge) {
                        pickCloud(.token, provider: .surplus)
                    }
                    RoutePickerRow(symbol: "bolt.shield", tint: Chat.Kind.token.tint, providerLogo: .venice, title: "Venice · \(chat.veniceMode.effectiveChoice?.name ?? "Private Model")", subtitle: "Zero-retention · \(chat.settings.venicePays == .key ? "Venice account (DIEM / credits)" : "Base USDC")\(chat.settings.tokenTor ? " · Tor" : "")", selected: activeProvider == "Venice", state: veniceRouteBadge) {
                        pickCloud(.token, provider: .venice)
                    }
                }
                if profile.allowsZkAPI {
                    RoutePickerRow(symbol: Chat.Kind.v.symbol, tint: Chat.Kind.v.tint, providerLogo: .zkapi, title: "\(Chat.Kind.v.name) · \(chat.activeModelName(for: .v, conversation: target))", subtitle: "Unlinkable payments · Tor + local rewrite · ETH deposit", selected: kind == .v, state: zkapiRouteBadge) {
                        pickCloud(.v)
                    }
                }
            }
        }
    }

    private func pickCloud(_ mode: Chat.Kind, provider: PayProvider? = nil) {
        chat.agentOn = false; chat.selectMode(mode, inPopout: isPopout)
        if let provider { chat.selectPayProvider(provider) }
        chat.showingModelPicker = false
    }

    private var suggestionsSection: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("Suggestions").font(.caption.weight(.semibold)).foregroundStyle(.secondary).padding(.horizontal, 6)
            ForEach([SmartPrivatePreset.coding, .reasoning, .fast]) { preset in
                let d = chat.smartPrivateDecision(for: preset)
                RoutePickerRow(symbol: preset == .coding ? "chevron.left.forwardslash.chevron.right" : (preset == .reasoning ? "brain.head.profile" : "bolt"),
                               tint: .secondary, title: preset.title, subtitle: d.ready ? "\(d.rail.title) · \(d.rail.privacyBadge)" : d.summary, selected: false) {
                    chat.applySmartPrivate(preset, inPopout: isPopout); chat.showingModelPicker = false
                }
            }
        }
    }

    private var boundlessRouteBadge: (text: String, tone: Tone)? {
        if chat.wallet.readStop != nil && chat.wallet.look == nil { return ("Check failed", .attention) }
        if let d = chat.wallet.look?.deposit, d.gone != true, d.left.units > 0 { return (d.left.text, .ready) }
        if chat.wallet.rootKeyRetired { return ("Key retired", .attention) }
        if let b = chat.wallet.look?.balance, b.units > 0 { return (b.text, chat.wallet.lacksFunds ? .attention : .ready) }
        return chat.wallet.presence == .absent ? ("Add wallet", .off) : (chat.wallet.lacksFunds ? ("Not funded", .attention) : nil)
    }

    private var nearRouteBadge: (text: String, tone: Tone)? {
        if chat.nearMode.hasKey == false { return ("Add key", .attention) }
        switch chat.nearMode.keyVerification {
        case .rejected: return ("Key rejected", .blocked)
        case .verified: return ("Ready", .ready)
        case .unchecked: return chat.nearMode.hasKey == true ? ("Key saved", .off) : nil
        }
    }

    private var surplusRouteBadge: (text: String, tone: Tone)? {
        switch chat.settings.surplusPays {
        case .key:
            if chat.surplusMode.hasKey == false { return ("Add key", .off) }
            if let usd = chat.surplusMode.keyAccount?.usd { return (usd.formatted(.currency(code: "USD")), usd > 0 ? .ready : .attention) }
            return chat.surplusMode.hasKey == true ? ("Key saved", .off) : nil
        case .wallet:
            if let f = chat.surplusMode.funds, f.units > 0 { return (f.text, .ready) }
            return chat.surplusMode.presence == .absent ? ("Add wallet", .off) : nil
        }
    }

    private var veniceRouteBadge: (text: String, tone: Tone)? {
        switch chat.settings.venicePays {
        case .key:
            switch chat.veniceMode.accountReadiness(at: .now) {
            case .ready(let a):
                if let d = a.diem { return ("\(VeniceAccountCreditSection.formatDIEM(d)) DIEM", .ready) }
                if let u = a.usd { return (u.formatted(.currency(code: "USD")), .ready) }
                return ("Ready", .ready)
            case .zeroCredit: return ("0 credits", .attention); case .expired: return ("Key expired", .blocked)
            case .accessDenied: return ("Denied", .blocked); case .checkFailed: return ("Check failed", .attention)
            case .uncheckedSaved: return ("Key saved", .off); case .noKey: return ("Add key", .off); case .keychainUnreadable: return ("Keychain", .attention)
            }
        case .wallet:
            if let u = chat.veniceMode.credit?.usd, u > 0 { return (u.formatted(.currency(code: "USD")), .ready) }
            if let f = chat.veniceMode.funds, f.units > 0 { return ("\(f.text) Base", .off) }
            return chat.veniceMode.presence == .absent ? ("Add wallet", .off) : nil
        }
    }

    private var zkapiRouteBadge: (text: String, tone: Tone)? {
        let now = Date.now
        if chat.payer.closed { return ("Closed", .blocked) }
        if let band = chat.payer.band(at: now) {
            if band == .due { return ("Expired", .blocked) }
            if band == .near { return (chat.payer.expiryCountdownText(now: now) ?? "Expiring", .attention) }
        }
        if let gwei = chat.payer.withdrawal?.privateBalance ?? chat.payer.funding?.amount, gwei > 0 { return (UnifiedBalanceSummary.formatETH(gwei: gwei), .ready) }
        return chat.payer.state == .none ? ("Deposit", .off) : nil
    }
}

struct RoutePickerRow: View {
    let symbol: String; let tint: Color; var providerLogo: SettingsView.CloudProviderTab? = nil; let title, subtitle: String; let selected: Bool
    var state: (text: String, tone: Tone)?; let action: () -> Void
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
                    Text(title).font(.callout.weight(selected ? .semibold : .medium)).foregroundStyle(.primary).lineLimit(1).minimumScaleFactor(0.8)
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
