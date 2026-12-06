import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

/// Tor's symbol, shared by the toolbar Tor button, NEAR's Tor switch, Menu bar, and the Routed light.
let torSymbol = "point.3.connected.trianglepath.dotted"

/// Compact per-conversation "Run on" route & model selector in Chat's native titlebar.
/// Shows the actual selection (`Local · Inkling 2 Mini`, `NEAR AI · ...`, `Venice · ...`,
/// `Boundless · ...`, `Anon Inference · ...`) in the mode's colour and groups This Mac, Cloud
/// providers, and optional task suggestions cleanly inside one popover.
struct TitlebarModePill: View {
    @Bindable var chat: Chat
    let kind: Chat.Kind
    let showLlamaSettings: () -> Void
    let showNearSettings: () -> Void
    @State private var localServerModels: [DiscoveredLocalModel]?
    @Environment(\.colorSchemeContrast) private var contrast
    /// The chevron, which grows with the model's name beside it.
    @ScaledMetric(relativeTo: .body) private var chevronSize: CGFloat = 9

    private var primaryPlaceLabel: String {
        switch kind {
        case .token:
            chat.activeProviderName(for: kind, conversation: chat.selected) ?? "Boundless"
        case .llama, .near, .v:
            kind.name
        }
    }

    private var modelLabel: String {
        if let ext = chat.settings.externalLocalSelection, kind == .llama {
            return ext.displayName
        }
        return chat.activeModelName(for: kind, conversation: chat.selected)
    }

    private var hasTurnsLocked: Bool {
        chat.selected?.turns.isEmpty == false
    }

    @ViewBuilder
    private var localServerChoices: some View {
        let saved = chat.settings.externalLocalSelection
        let models = localServerModels ?? []
        if localServerModels == nil {
            Text("Looking for local servers…")
                .font(.caption)
                .foregroundStyle(.secondary)
                .padding(.horizontal, 6)
        }
        if let saved, !models.contains(where: { $0.baseURL == saved.baseURL && $0.modelID == saved.modelID }) {
            RoutePickerRow(
                symbol: "server.rack",
                tint: Chat.Kind.llama.tint,
                title: saved.displayName,
                subtitle: saved.serverName,
                selected: kind == .llama,
                state: localServerModels == nil ? nil : ("Not found", .attention)
            ) {
                if kind != .llama { chat.selectMode(.llama) }
                chat.showingModelPicker = false
            }
            .help(saved.displayName)
        }
        ForEach(models) { model in
            RoutePickerRow(
                symbol: "server.rack",
                tint: Chat.Kind.llama.tint,
                title: model.displayName,
                subtitle: "\(model.server.rawValue) · another app",
                selected: kind == .llama && saved?.baseURL == model.baseURL && saved?.modelID == model.modelID
            ) {
                chat.settings.selectExternalLocal(model)
                if kind != .llama { chat.selectMode(.llama) }
                chat.showingModelPicker = false
            }
            .help(model.displayName)
        }
        if saved != nil || !models.isEmpty {
            Text("Cloak connects to these servers on this Mac. The server controls where requests go next.")
                .font(.caption2)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 6)
        }
    }

    var body: some View {
        Button {
            chat.showingModelPicker.toggle()
        } label: {
            HStack(spacing: 5) {
                Image(systemName: kind.symbol)
                    .imageScale(.small)
                    .foregroundStyle(kind.tint)
                    .accessibilityHidden(true)
                Text(primaryPlaceLabel)
                    .fontWeight(.medium)
                Text("·")
                    .foregroundStyle(.tertiary)
                    .accessibilityHidden(true)
                Text(modelLabel)
                    .foregroundStyle(contrast == .increased ? Color.primary : Color.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .minimumScaleFactor(0.8)
                Image(systemName: "chevron.down")
                    .font(.system(size: chevronSize, weight: .semibold))
                    .foregroundStyle(.tertiary)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 4)
        }
        .popover(isPresented: $chat.showingModelPicker, arrowEdge: .bottom) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if hasTurnsLocked {
                        Text("Switching between local and cloud opens a new chat so history stays isolated.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }

                    // Group 1: This Mac (built-in verified offline models + external local server clearly distinguished)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(Chat.Kind.llama.name)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 6)

                        let pickerDownloads: [ModelDownload] = {
                            let chatDownloads = chat.downloads.filter { !$0.rewords && $0.fits }
                            let hardware = MacHardwareProfile.current
                            let chipTier: LocalChipTier = switch hardware.tier {
                            case .base: .base
                            case .pro: .pro
                            case .max: .max
                            case .ultra: .ultra
                            }
                            let activeName = chat.answerDownload?.model.name
                            var ordered: [ModelDownload] = []
                            var seen: Set<String> = []
                            for role in [LocalModelRole.everyday, .fastSmall, .codingTools] {
                                if let rec = LocalModelCatalog.recommended(
                                    for: role,
                                    memoryGiB: hardware.memoryGiB,
                                    chipTier: chipTier,
                                    chipGeneration: hardware.generation
                                ),
                                    let id = rec.builtInModelName,
                                    let dl = chatDownloads.first(where: { $0.model.name == id }),
                                    seen.insert(id).inserted
                                {
                                    ordered.append(dl)
                                }
                            }
                            for dl in chatDownloads {
                                let keep = dl.state == .installed || dl.isUnderWay || dl.model.name == activeName
                                if keep, seen.insert(dl.model.name).inserted {
                                    ordered.append(dl)
                                }
                            }
                            return ordered.isEmpty ? chatDownloads : ordered
                        }()

                        ForEach(pickerDownloads, id: \.model.name) { dl in
                            let selected = kind == .llama && chat.settings.externalLocalSelection == nil
                                && chat.answerDownload?.model.name == dl.model.name
                            let rec = LocalModelCatalog.builtInRecord(for: dl.model.name)
                            let caps = rec?.capabilities
                            let capsNote: String = {
                                var tags: [String] = []
                                if let highlight = rec?.highlightBadge {
                                    tags.append(highlight)
                                }
                                if caps?.images == true { tags.append("Vision") }
                                if caps?.tools == true { tags.append("Tools") }
                                return tags.joined(separator: " · ")
                            }()
                            RoutePickerRow(
                                symbol: "laptopcomputer",
                                tint: Chat.Kind.llama.tint,
                                title: dl.model.label,
                                subtitle: capsNote,
                                selected: selected,
                                state: dl.stateWord
                            ) {
                                chat.settings.selectExternalLocal(nil)
                                chat.settings.answerModel = dl.model.name
                                if kind != .llama {
                                    chat.selectMode(.llama)
                                }
                                chat.showingModelPicker = false
                                if dl.state != .installed {
                                    showLlamaSettings()
                                }
                            }
                        }

                        localServerChoices
                    }

                    Divider()

                    // Group 2: Cloud providers (names & distinct protections retained)
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Cloud")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 6)

                        let profile = chat.settings.securityProfile
                        if !profile.allowsAnyCloud {
                            HStack(spacing: 6) {
                                Image(systemName: "lock.laptopcomputer")
                                    .foregroundStyle(.secondary)
                                Text("Cloud routes are off with the Local only profile.")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            .padding(.horizontal, 6)
                            .padding(.vertical, 4)
                        } else {
                            // Equal alphabetical peer rows for all Private Cloud partners with live balance/readiness pills
                            let activeProvider = chat.activeProviderName(for: kind, conversation: chat.selected)
                            if profile.allowsTokenInference {
                                RoutePickerRow(
                                    symbol: "arrow.triangle.branch",
                                    tint: Chat.Kind.token.tint,
                                    title: "Boundless · \(Chat.shortModelName(chat.wallet.model))",
                                    subtitle: "Local rewrite · Tempo USDC.e\(chat.settings.tokenTor ? " · Tor" : "")",
                                    selected: activeProvider == "Boundless",
                                    state: boundlessRouteBadge
                                ) {
                                    chat.agentOn = false
                                    chat.selectMode(.token)
                                    chat.selectPayProvider(.boundless)
                                    chat.showingModelPicker = false
                                }
                            }
                            if profile.allowsNear {
                                let activeNearModel = chat.nearMode.selectedModel
                                RoutePickerRow(
                                    symbol: Chat.Kind.near.symbol,
                                    tint: Chat.Kind.near.tint,
                                    title: "\(Chat.Kind.near.name) · \(activeNearModel.name)",
                                    subtitle: "Sealed hardware · NEAR key\(chat.settings.nearTor ? " · Tor" : "")",
                                    selected: kind == .near,
                                    state: nearRouteBadge
                                ) {
                                    chat.agentOn = false
                                    chat.selectMode(.near)
                                    chat.showingModelPicker = false
                                }
                            }
                            if profile.allowsTokenInference {
                                let surplusModelLabel = chat.surplusMode.effectiveChoice?.name ?? "Claude Sonnet 4.5"
                                RoutePickerRow(
                                    symbol: "chart.line.downtrend.xyaxis",
                                    tint: Chat.Kind.token.tint,
                                    title: "Surplus · \(surplusModelLabel)",
                                    subtitle: "Order-book · \(chat.settings.surplusPays == .key ? "Surplus API key" : "Base USDC x402")\(chat.settings.tokenTor ? " · Tor" : "")",
                                    selected: activeProvider == "Surplus",
                                    state: surplusRouteBadge
                                ) {
                                    chat.agentOn = false
                                    chat.selectMode(.token)
                                    chat.selectPayProvider(.surplus)
                                    chat.showingModelPicker = false
                                }
                            }
                            if profile.allowsTokenInference {
                                RoutePickerRow(
                                    symbol: "bolt.shield",
                                    tint: Chat.Kind.token.tint,
                                    title: "Venice · \(chat.veniceMode.effectiveChoice?.name ?? "Private Model")",
                                    subtitle: "Zero-retention · \(chat.settings.venicePays == .key ? "Venice account (DIEM / credits)" : "Base USDC")\(chat.settings.tokenTor ? " · Tor" : "")",
                                    selected: activeProvider == "Venice",
                                    state: veniceRouteBadge
                                ) {
                                    chat.agentOn = false
                                    chat.selectMode(.token)
                                    chat.selectPayProvider(.venice)
                                    chat.showingModelPicker = false
                                }
                            }
                            if profile.allowsZkAPI {
                                RoutePickerRow(
                                    symbol: Chat.Kind.v.symbol,
                                    tint: Chat.Kind.v.tint,
                                    title: "\(Chat.Kind.v.name) · \(chat.activeModelName(for: .v, conversation: chat.selected))",
                                    subtitle: "Unlinkable payments · Tor + local rewrite · ETH deposit",
                                    selected: kind == .v,
                                    state: zkapiRouteBadge
                                ) {
                                    chat.agentOn = false
                                    chat.selectMode(.v)
                                    chat.showingModelPicker = false
                                }
                            }
                        }
                    }

                    // Group 3: Optional task suggestions inside model selection
                    if chat.settings.securityProfile == .privateCloud {
                        Divider()
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Suggestions")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.secondary)
                                .padding(.horizontal, 6)
                            ForEach([SmartPrivatePreset.coding, .reasoning, .fast]) { preset in
                                let decision = chat.smartPrivateDecision(for: preset)
                                RoutePickerRow(
                                    symbol: preset == .coding ? "chevron.left.forwardslash.chevron.right" : (preset == .reasoning ? "brain.head.profile" : "bolt"),
                                    tint: .secondary,
                                    title: preset.title,
                                    subtitle: decision.ready ? "\(decision.rail.title) · \(decision.rail.privacyBadge)" : decision.summary,
                                    selected: false
                                ) {
                                    chat.applySmartPrivate(preset)
                                    chat.showingModelPicker = false
                                }
                            }
                        }
                    }

                    Divider()
                    HStack(spacing: 12) {
                        Button("Local Models…") {
                            chat.showingModelPicker = false
                            showLlamaSettings()
                        }
                        .buttonStyle(.link)
                        if chat.settings.securityProfile.allowsAnyCloud {
                            if kind == .near {
                                Button("NEAR Settings…") {
                                    chat.showingModelPicker = false
                                    showNearSettings()
                                }
                                .buttonStyle(.link)
                            } else if kind != .llama {
                                Button("Funds…") {
                                    chat.showingModelPicker = false
                                    chat.showingWallet = true
                                }
                                .buttonStyle(.link)
                            }
                        }
                        Spacer()
                        Button("Welcome") {
                            chat.showingModelPicker = false
                            chat.showingTour = true
                        }
                        .buttonStyle(.link)
                    }
                    .font(.caption)
                    .padding(.horizontal, 4)
                }
                .padding(12)
            }
            .frame(width: 348)
            .frame(maxHeight: 620)
            .task {
                localServerModels = nil
                let models = await LocalServerDiscovery.discover()
                if !Task.isCancelled { localServerModels = models }
            }
        }
        .tip("Run on \(primaryPlaceLabel) · \(chat.activeModelFullName(for: kind, conversation: chat.selected)). Click to choose where this chat runs.")
    }

    // MARK: - Live Zero-Network Route Readiness & Balance Badges

    private var boundlessRouteBadge: (text: String, tone: Tone)? {
        if chat.wallet.readStop != nil && chat.wallet.look == nil {
            return ("Check failed", .attention)
        }
        if let deposit = chat.wallet.look?.deposit, deposit.gone != true, deposit.left.units > 0 {
            return (deposit.left.text, .ready)
        }
        if let balance = chat.wallet.look?.balance, balance.units > 0 {
            return (balance.text, chat.wallet.lacksFunds ? .attention : .ready)
        }
        if chat.wallet.presence == .absent {
            return ("Add wallet", .off)
        }
        if chat.wallet.lacksFunds {
            return ("Not funded", .attention)
        }
        return nil
    }

    private var nearRouteBadge: (text: String, tone: Tone)? {
        if chat.nearMode.hasKey == false {
            return ("Add key", .attention)
        }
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
            if let usd = chat.surplusMode.keyAccount?.usd {
                return (usd.formatted(.currency(code: "USD")), usd > 0 ? .ready : .attention)
            }
            return chat.surplusMode.hasKey == true ? ("Key saved", .off) : nil
        case .wallet:
            if let funds = chat.surplusMode.funds, funds.units > 0 {
                return (funds.text, .ready)
            }
            return chat.surplusMode.presence == .absent ? ("Add wallet", .off) : nil
        }
    }

    private var veniceRouteBadge: (text: String, tone: Tone)? {
        let now = Date.now
        switch chat.settings.venicePays {
        case .key:
            switch chat.veniceMode.accountReadiness(at: now) {
            case .ready(let account):
                if let diem = account.diem {
                    return ("\(VeniceAccountCreditSection.formatDIEM(diem)) DIEM", .ready)
                }
                if let usd = account.usd {
                    return (usd.formatted(.currency(code: "USD")), .ready)
                }
                return ("Ready", .ready)
            case .zeroCredit: return ("0 credits", .attention)
            case .expired: return ("Key expired", .blocked)
            case .accessDenied: return ("Denied", .blocked)
            case .checkFailed: return ("Check failed", .attention)
            case .uncheckedSaved: return ("Key saved", .off)
            case .noKey: return ("Add key", .off)
            case .keychainUnreadable: return ("Keychain", .attention)
            }
        case .wallet:
            if let usd = chat.veniceMode.credit?.usd, usd > 0 {
                return (usd.formatted(.currency(code: "USD")), .ready)
            }
            if let onChain = chat.veniceMode.funds, onChain.units > 0 {
                return ("\(onChain.text) Base", .off)
            }
            return chat.veniceMode.presence == .absent ? ("Add wallet", .off) : nil
        }
    }

    private var zkapiRouteBadge: (text: String, tone: Tone)? {
        let now = Date.now
        if chat.payer.closed {
            return ("Closed", .blocked)
        }
        if let band = chat.payer.band(at: now) {
            if band == .due { return ("Expired", .blocked) }
            if band == .near {
                return (chat.payer.expiryCountdownText(now: now) ?? "Expiring", .attention)
            }
        }
        if let gwei = chat.payer.withdrawal?.privateBalance ?? chat.payer.funding?.amount, gwei > 0 {
            return (UnifiedBalanceSummary.formatETH(gwei: gwei), .ready)
        }
        if chat.payer.state == .none {
            return ("Deposit", .off)
        }
        return nil
    }
}

struct RoutePickerRow: View {
    let symbol: String
    let tint: Color
    let title: String
    let subtitle: String
    let selected: Bool
    /// The model's state, as a pill beside its name.
    var state: (text: String, tone: Tone)?
    let action: () -> Void
    @State private var hovering = false
    /// The symbol's square, which grows with the caption-sized symbol.
    @ScaledMetric(relativeTo: .caption) private var symbolSide: CGFloat = 16

    var body: some View {
        Button(action: action) {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: symbol)
                    .font(.caption)
                    .foregroundStyle(tint)
                    .frame(width: symbolSide, height: symbolSide)
                    .padding(.top, 2)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .font(.callout.weight(selected ? .semibold : .medium))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                        .minimumScaleFactor(0.8)
                    if !subtitle.isEmpty {
                        Text(subtitle)
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 4)
                if let state {
                    StatusPill(state.text, state.tone)
                }
                if selected {
                    Image(systemName: "checkmark")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(Color.accentColor)
                        .padding(.top, 2)
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 6)
            .background(
                selected
                    ? Color.accentColor.opacity(0.10)
                    : (hovering ? Color.primary.opacity(0.06) : Color.clear),
                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
            )
            .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .onHover { hovering = $0 }
    }
}
