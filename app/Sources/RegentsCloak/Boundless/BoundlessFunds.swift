import CloakChat
import CloakDoor
import CloakSupervisor
import SwiftUI

extension BoundlessMode {
    var draftModels: [Model] {
        guard rail == .base else { return [] }
        let counts = Dictionary(grouping: models, by: \.id)
        return models.filter { !$0.id.isEmpty && counts[$0.id]?.count == 1 }
    }

    // Titles are for display only. Search, review, routing and receipts keep the full provider ID.
    static func modelTitle(_ id: String) -> String {
        let brands = ["deepseek": "DeepSeek", "mimo": "MiMo", "gpt": "GPT", "glm": "GLM", "a3b": "A3B"]
        return Chat.shortModelName(id).split(separator: "-").map { part in
            let word = String(part)
            return brands[word] ?? (word.first?.isNumber == true ? word.uppercased() : word.prefix(1).uppercased() + word.dropFirst())
        }.joined(separator: " ")
    }
}

@MainActor extension BoundlessMode.Model {
    func draftEstimate(for text: String) -> (low: UInt64, high: UInt64, tokens: Int)? {
        let message = CloudWireMessage(index: 0, role: "user", content: text)
        let cost = CloudCostEstimate.estimate(wireMessages: [message], inputPerMillionUSD: pricing?.input,
                                              outputPerMillionUSD: pricing?.output, fundingKind: .walletPayment)
        guard let short = cost.estimatedReplyLowMicroUSD, let long = cost.estimatedReplyHighMicroUSD else { return nil }
        let low = max(short, 1_000)
        return (low, max(long, low), cost.estimatedInputTokens)
    }

    var name: String { BoundlessMode.modelTitle(id) }
    var rate: String? { pricing.map { CloudPickerProvider.boundlessRate($0.input, $0.output) } }
}

struct BoundlessModelMenu: View {
    let model: String
    var catalog: [BoundlessMode.Model]? = nil
    var emptyLabel: String = "Select a model"
    let select: (String) -> Void

    var body: some View {
        let models = catalog ?? AppDelegate.current?.boundless.models ?? []
        let names = Dictionary(grouping: models, by: \.name)
        let title = BoundlessMode.modelTitle(model)
        Menu {
            Picker("Model", selection: Binding(get: { model }, set: { if $0 != model { select($0) } })) {
                if !models.contains(where: { $0.id == model }) {
                    Text(model.isEmpty ? emptyLabel : "Unavailable").tag(model)
                }
                ForEach(models) { item in
                    let name = names[item.name]?.count == 1 ? item.name : item.id
                    Text(verbatim: [name, item.rate].compactMap { $0 }.joined(separator: "   ")).tag(item.id)
                }
            }.pickerStyle(.inline).labelsHidden()
            if !model.isEmpty {
                Divider()
                Text(verbatim: model)
                Button("Copy Model ID") { Clipboard.copy(model) }
            }
        } label: {
            Text(verbatim: model.isEmpty ? emptyLabel : (names[title]?.count == 1 ? title : model))
                .lineLimit(1).truncationMode(.middle)
        }
        .menuStyle(.borderlessButton).fixedSize(horizontal: false, vertical: true)
        .contextMenu { if !model.isEmpty { Button("Copy Model ID") { Clipboard.copy(model) } } }
        .accessibilityLabel("Model").accessibilityValue(model).help(model)
    }
}

struct BoundlessModelRow: View {
    let payments: BoundlessMode
    var body: some View {
        if let error = payments.modelError { InlineNoticeBanner(error, tone: .attention) }
        LabeledContent("Model") {
            if !payments.models.isEmpty {
                BoundlessModelMenu(model: payments.model) { payments.model = $0 }.disabled(payments.busy)
            } else if payments.loadingModels { ProgressView().controlSize(.small) }
            else {
                Button("Show Models") { Task { await payments.refreshModels() } }
                    .disabled(payments.catalogRefusal != nil || payments.busy)
            }
        }
    }
}

struct BoundlessStartButtons: View {
    let rail: BoundlessRail
    let model: String
    @State private var opening = false
    @State private var problem: String?

    var body: some View {
        VStack(alignment: .trailing, spacing: 5) {
            HStack {
                Button("Agent", systemImage: "bolt") { start(agent: true) }.fixedSize()
                Button("New Chat", systemImage: "square.and.pencil") { start(agent: false) }
                    .buttonStyle(.cloakProminent)
                    .fixedSize()
            }
            .disabled(opening || model.isEmpty)
            if let problem { Text(problem).font(.caption).foregroundStyle(.secondary) }
        }
    }

    private func start(agent: Bool) {
        guard let app = AppDelegate.current, !opening else { return }
        let chat = app.conversations
        opening = true
        problem = nil
        Task { @MainActor in
            defer { opening = false }
            if !chat.isOpen { await chat.open() }
            guard chat.isOpen, chat.isModeAllowed(.token) else {
                problem = "Unlock Chat and check your security level."
                return
            }
            guard chat.settings.boundlessRail == rail,
                  chat.resolvedTokenModel(for: rail.provider, conversation: nil, preferSettingsFallback: true).id == model else {
                problem = "The model changed. Choose it again."
                return
            }
            chat.showingWallet = false
            chat.newConversation()
            chat.selectPayProvider(rail.provider)
            chat.kind = .token
            chat.agentOn = agent
            app.showChat()
        }
    }
}

struct BoundlessKeySection: View {
    let settings: AppSettings
    let running: Bool
    @State private var keyProbeGen: UInt64 = 0

    var body: some View {
        let allowed = settings.effectiveSecurityProfile.allowsTokenInference && !settings.offlineSessionEnforced
        Section {
            CloudAPIKeyRow(ops: .forCompat(
                id: "boundless_key", keychain: .boundless, route: .boundlessKey, label: "Boundless",
                allowNetwork: allowed, torBlocked: !running, chutesE2EE: false))
            BoundlessPlansPromoRow(settings: settings)
        } footer: {
            HStack(spacing: 4) {
                Text("Uses prepaid")
                CloakExternalLink("Boundless credits", url: URL(string: "https://inference.boundless.network")!)
                    .buttonStyle(.link)
                Text("·")
                CloakExternalLink("Guide", url: URL(string: IntegrationCardSpec.boundlessGuide)!)
                    .buttonStyle(.link)
            }
        }
        .task(id: "\(allowed)-\(running)-\(AppDelegate.current?.conversations.boundlessKeyID.uuidString ?? "")") {
            guard allowed, running, let chat = AppDelegate.current?.conversations else { return }
            keyProbeGen &+= 1
            let gen = keyProbeGen
            let saved = (try? await ProviderKeychain.boundless.has()) == true
            guard !Task.isCancelled, keyProbeGen == gen,
                  settings.effectiveSecurityProfile.allowsTokenInference,
                  !settings.offlineSessionEnforced else { return }
            chat.compatKeyPresent[.boundlessKey] = saved
            if saved, keyProbeGen == gen {
                await chat.loadCompatModels(for: .boundlessKey)
            }
        }
        if let chat = AppDelegate.current?.conversations {
            let id = settings.compatModel(for: .boundlessKey)
            let models = chat.compatModels[.boundlessKey] ?? []
            let keySaved = chat.compatKeyPresent[.boundlessKey] == true
            let hasContent = chat.compatLoading.contains(.boundlessKey)
                || chat.compatErrors[.boundlessKey] != nil
                || (!models.isEmpty && chat.compatIsReady(.boundlessKey))
                || (keySaved && !running)
            if hasContent {
                Section {
                    if chat.compatLoading.contains(.boundlessKey) {
                        LabeledContent("Models") { ProgressView().controlSize(.small) }
                    } else if let error = chat.compatErrors[.boundlessKey] {
                        Text(verbatim: error).foregroundStyle(.secondary)
                        Button("Retry", systemImage: "arrow.clockwise") {
                            Task { await chat.loadCompatModels(for: .boundlessKey, force: true) }
                        }.disabled(!allowed || !running)
                    } else if keySaved && !running {
                        Text("Start Tor above or switch to Direct HTTPS to load Boundless models.")
                            .font(.callout).foregroundStyle(.secondary)
                    } else if !models.isEmpty && chat.compatIsReady(.boundlessKey) {
                        let names = Dictionary(grouping: models, by: { BoundlessMode.modelTitle($0.id) })
                        Picker("Model", selection: Binding(
                            get: { id }, set: { settings.setCompatModel($0, for: .boundlessKey) }
                        )) {
                            if !models.contains(where: { $0.id == id }) { Text("Choose Model").tag(id) }
                            ForEach(models) { model in
                                let title = BoundlessMode.modelTitle(model.id)
                                Text(verbatim: names[title]?.count == 1 ? title : model.id).tag(model.id)
                            }
                        }
                        if let model = models.first(where: { $0.id == id }) {
                            AdaptiveSplitRow {
                                if let input = model.inputPerMillion, let output = model.outputPerMillion {
                                    Text(CloudPickerProvider.boundlessRate(input, output)).font(.callout).foregroundStyle(.secondary)
                                }
                            } trailing: {
                                TMFlowLayout(spacing: 6) {
                                    Button("Connected Apps", systemImage: "app.connected.to.app.below.fill") {
                                        AppDelegate.current?.conversations.showingWallet = false
                                        AppDelegate.current?.showAgents()
                                    }
                                    .controlSize(.small)
                                    .fixedSize()
                                    BoundlessStartButtons(rail: .key, model: id)
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

private let boundlessPlansPromoURL = URL(string: "https://inference.boundless.network/plans?promo=CLOAK")!

struct BoundlessPlansPromoRow: View {
    @Bindable var settings: AppSettings
    @State private var showingWebModal = false

    private var offlineBlocked: Bool { settings.offlineSessionEnforced }
    private var localOnlyBlocked: Bool { settings.effectiveSecurityProfile == .localOnly }
    private var torOnlyProfile: Bool { settings.effectiveSecurityProfile == .anonCloud }
    private var torRestricted: Bool {
        torOnlyProfile || settings.tokenTor || settings.paranoidModeEnabled
    }
    private var linkBlocked: Bool { offlineBlocked || localOnlyBlocked }

    private var subtitle: String {
        if offlineBlocked {
            return "Blocked in Strict Offline Session — copy link or adjust connections."
        }
        if localOnlyBlocked {
            return "Paused in Local only mode — switch to Private Cloud to open in browser."
        }
        if torOnlyProfile {
            return "Tor-only mode is active — browser links connect directly outside Tor."
        }
        if torRestricted {
            return "Tor routing is on — opening in your default browser uses your direct IP."
        }
        return "Use promo code CLOAK on inference.boundless.network."
    }

    private var badgeText: String {
        if linkBlocked { return "Paused" }
        if torRestricted { return "Tor On" }
        return "20% OFF"
    }

    private var badgeTone: Tone {
        if linkBlocked { return .off }
        if torRestricted { return .attention }
        return .ready
    }

    var body: some View {
        AdaptiveSplitRow(spacing: 10, verticalSpacing: 8, minSpacer: 8, trailingWrap: .trailing) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: linkBlocked ? "lock.shield" : (torRestricted ? "network.badge.shield.half.filled" : "sparkles"))
                    .font(.callout.weight(.semibold))
                    .foregroundStyle(linkBlocked ? Color.orange : (torRestricted ? Color.orange : Color.accentColor))
                    .frame(width: 24, height: 24)
                    .background(
                        (linkBlocked || torRestricted ? Color.orange : Color.accentColor).opacity(0.12),
                        in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                    )
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text("20% Discount on Boundless LLM Plans")
                            .font(.callout.weight(.semibold))
                            .fixedSize(horizontal: false, vertical: true)
                        CalmStatusLabel(badgeText, badgeTone, truncatable: false)
                    }
                    Text(subtitle)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .frame(minWidth: 0, alignment: .leading)
            }
        } trailing: {
            Button {
                showingWebModal = true
            } label: {
                Label(
                    "Open Web",
                    systemImage: linkBlocked ? "lock.fill" : (torRestricted ? "shield.lefthalf.filled" : "arrow.up.right.square")
                )
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .fixedSize()
            .accessibilityIdentifier("cloak.boundless.plansPromo.openWeb")
        }
        .padding(10)
        .background(
            Color(nsColor: .controlBackgroundColor),
            in: RoundedRectangle(cornerRadius: 10, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(
                    (linkBlocked || torRestricted ? Color.orange : Color.accentColor).opacity(0.28),
                    lineWidth: 1
                )
        )
        .sheet(isPresented: $showingWebModal) {
            BoundlessPlansWebSheet(settings: settings) {
                showingWebModal = false
            }
        }
    }
}

private struct BoundlessPlansWebSheet: View {
    @Bindable var settings: AppSettings
    let onClose: () -> Void
    @State private var copied = false

    private var offlineBlocked: Bool { settings.offlineSessionEnforced }
    private var localOnlyBlocked: Bool { settings.effectiveSecurityProfile == .localOnly }
    private var torOnlyProfile: Bool { settings.effectiveSecurityProfile == .anonCloud }
    private var torRestricted: Bool {
        torOnlyProfile || settings.tokenTor || settings.paranoidModeEnabled
    }
    private var canOpenBrowser: Bool { !offlineBlocked && !localOnlyBlocked }
    private var supervisor: Supervisor { Launch.supervisor }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .top, spacing: 12) {
                Image(
                    systemName: !canOpenBrowser
                        ? "wifi.slash"
                        : (torRestricted
                            ? "network.badge.shield.half.filled"
                            : "arrow.up.right.square")
                )
                    .font(.title2)
                    .foregroundStyle(!canOpenBrowser || torRestricted ? Color.orange : Color.accentColor)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    Text(
                        offlineBlocked
                            ? "External link blocked during Offline Session"
                            : localOnlyBlocked
                                ? "External link paused in Local only mode"
                                : torRestricted
                                    ? "Tor mode is active — browser connects directly"
                                    : "20% Discount on Boundless LLM Plans"
                    )
                    .font(.headline)
                    .fixedSize(horizontal: false, vertical: true)
                    Text(
                        offlineBlocked
                            ? "Strict Offline Session is active. Copy the URL below or end Offline Session in Settings → General."
                            : localOnlyBlocked
                                ? "Switch Connections to Private Cloud below to open inference.boundless.network in your default browser."
                                : torRestricted
                                    ? "Your default browser connects outside Cloak's Tor circuit and reveals your IP. "
                                      + "Copy the link for Tor Browser, or adjust your connection settings below."
                                    : "Open inference.boundless.network in your default browser "
                                      + "with promo code CLOAK applied."
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                }
                .frame(minWidth: 0, alignment: .leading)
                Spacer(minLength: 8)
                Button(action: onClose) {
                    Image(systemName: "xmark")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .frame(width: 24, height: 24)
                }
                .buttonStyle(.plain)
                .keyboardShortcut(.cancelAction)
            }

            Text(verbatim: boundlessPlansPromoURL.absoluteString)
                .font(.caption.monospaced())
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(10)
                .cloakTextWell(cornerRadius: 8)

            VStack(alignment: .leading, spacing: 10) {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: 8, trailingWrap: .trailing) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Connections mode")
                            .font(.callout.weight(.medium))
                        Text("Currently: \(settings.effectiveSecurityProfile.title)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                } trailing: {
                    if !offlineBlocked && settings.securityProfile != .privateCloud {
                        Button("Switch to Cloud Mode") {
                            settings.securityProfile = .privateCloud
                        }
                        .buttonStyle(.cloakProminent)
                        .controlSize(.small)
                        .fixedSize()
                    } else if !offlineBlocked {
                        CalmStatusLabel("Cloud Mode On", .ready, truncatable: false)
                    }
                }

                Divider()

                TokenTorToggleRow(settings: settings)
                let torStopped = settings.tokenTor && supervisor.phase != .running
                if torStopped && !offlineBlocked && settings.effectiveSecurityProfile.allowsAnyCloud {
                    InlineStartTorBanner(
                        message: "Tor is toggled on for Boundless but the local Tor daemon is not running yet.",
                        supervisor: supervisor,
                        settings: settings
                    )
                }
            }
            .padding(12)
            .background(
                Color(nsColor: .controlBackgroundColor),
                in: RoundedRectangle(cornerRadius: 10, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(.separator)
            )

            HStack(spacing: 10) {
                Button(copied ? "Copied" : (torRestricted ? "Copy Link for Tor Browser" : "Copy Link")) {
                    Clipboard.copy(boundlessPlansPromoURL.absoluteString)
                    copied = true
                }
                .fixedSize()
                Spacer(minLength: 0)
                Button("Close", action: onClose).fixedSize()
                Button(torRestricted ? "Open in Browser (Direct)" : "Open Web") {
                    guard !settings.offlineSessionEnforced,
                          settings.effectiveSecurityProfile != .localOnly,
                          boundlessPlansPromoURL.scheme == "https" else { return }
                    NSWorkspace.shared.open(boundlessPlansPromoURL)
                    onClose()
                }
                .buttonStyle(.borderedProminent)
                .disabled(!canOpenBrowser)
                .fixedSize()
            }
        }
        .padding(20)
        .frame(minWidth: 340, idealWidth: 480, maxWidth: 520)
        .onExitCommand { onClose() }
    }
}

struct BoundlessFunds: View {
    let payments: BoundlessMode
    @State private var activityQuery = ""

    private var rail: BoundlessRail { payments.rail }
    private var choice: BoundlessMode.Model? { payments.models.first { $0.id == payments.model } }
    private var ready: Bool { payments.setupHint == nil }
    private var dailyCapSummary: String {
        let policy = AppSettings.spendPolicy(in: .standard)
        guard policy.enabled else { return "Daily cap off" }
        guard let snap = AppDelegate.current?.door.spendSnapshot else {
            return "\(rail.money(policy.dailyLimitMicroUSD)) daily cap"
        }
        let rem = snap.remainingTodayMicroUSD(limit: policy.dailyLimitMicroUSD)
        return "\(rail.money(rem)) of \(rail.money(policy.dailyLimitMicroUSD)) left today"
    }

    var body: some View {
        let receipts = payments.receipts
        let query = activityQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        let filteredReceipts = query.isEmpty ? receipts : receipts.filter { entry in
            entry.model.localizedCaseInsensitiveContains(query)
                || entry.summary.localizedCaseInsensitiveContains(query)
                || (entry.debit?.transaction.localizedCaseInsensitiveContains(query) == true)
                || (entry.reportedTransaction?.localizedCaseInsensitiveContains(query) == true)
        }
        if let refusal = payments.catalogRefusal {
            Section {
                InlineNoticeBanner(refusal, tone: .attention)
            }
        } else if payments.walletMissing, payments.refusal == nil { Section { BoundlessModelRow(payments: payments) } }
        else { account }
        Section {
            VStack(alignment: .leading, spacing: 8) {
                let hasSealedHistory = FileManager.default.fileExists(
                    atPath: payments.folder.appending(path: "boundless-payments.sealed").path
                )
                if receipts.isEmpty && payments.payer == nil && hasSealedHistory {
                    Text("Start Tor or refresh your wallet above to view saved \(rail.label) payment activity.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                } else if receipts.isEmpty {
                    Text(
                        "No \(rail.label) payments yet. Send a chat turn or route a connected app — "
                            + "every upfront hold and automatic refund appears here with its BaseScan receipt."
                    )
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                } else {
                    let today = receipts.filter { $0.dispatched && $0.state != .unused && Calendar.current.isDateInToday($0.date) }
                    if !today.isEmpty {
                        let pending = today.filter { $0.net == nil }.count
                        let refunded = today.compactMap(\.returned).reduce(0, +)
                        let cost = today.compactMap(\.net)
                        AdaptiveSplitRow {
                            HStack(spacing: 6) {
                                Text("Today").fontWeight(.medium)
                                if pending > 0 { Text("\(pending) pending").font(.caption).foregroundStyle(.secondary) }
                            }
                        } trailing: {
                            VStack(alignment: .trailing, spacing: 2) {
                                if !cost.isEmpty { Text("\(rail.money(cost.reduce(0, +))) confirmed").monospacedDigit() }
                                if refunded > 0 {
                                    Text("\(rail.money(refunded)) refunded").font(.caption).monospacedDigit().foregroundStyle(.secondary)
                                }
                            }
                        }
                    }
                    if receipts.count > 5 || !query.isEmpty {
                        TextField("Filter payments by model, status, or tx…", text: $activityQuery)
                            .textFieldStyle(.roundedBorder)
                            .controlSize(.small)
                    }
                    if filteredReceipts.isEmpty {
                        Text("No payments match \"\(query)\".").font(.callout).foregroundStyle(.secondary)
                    } else if filteredReceipts.count > 6 {
                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: 8) {
                                ForEach(filteredReceipts) { entry in
                                    BoundlessReceiptRow(entry: entry)
                                    Divider()
                                }
                            }
                        }
                        .frame(maxHeight: 300)
                    } else {
                        ForEach(filteredReceipts) { entry in BoundlessReceiptRow(entry: entry) }
                    }
                }
            }
            .boundlessTourAnchor(.boundlessActivity)
        } header: {
            Text("Activity").help("Deleting a chat keeps its payments. Refresh never pays again.")
        }
    }

    @ViewBuilder private var account: some View {
        Section {
            BoundlessTaskRow(payments: payments)
            AdaptiveSplitRow(spacing: 14) {
                VStack(alignment: .leading, spacing: 3) {
                    Label(rail == .sepolia ? "Base Sepolia · Test funds" : "Base mainnet · Real funds",
                          systemImage: rail == .sepolia ? "testtube.2" : "wallet.bifold")
                        .font(.callout.weight(.medium)).foregroundStyle(rail == .sepolia ? Color.orange : .secondary)
                    Text(
                        payments.balance.map(rail.money)
                            ?? (payments.refreshing ? "Checking…" : "Balance unavailable")
                    )
                        .font(.title2.weight(.semibold)).monospacedDigit()
                        .lineLimit(1).minimumScaleFactor(0.7).textSelection(.enabled)
                }
            } trailing: {
                if payments.refreshing { ProgressView().controlSize(.small) }
                Button("Refresh", systemImage: "arrow.clockwise") { Task { await payments.refresh() } }
                    .labelStyle(.iconOnly).help("Refresh balance and payments")
                    .disabled(payments.busy || payments.refreshing || payments.refusal != nil)
            }.padding(.vertical, 4)
            .boundlessTourAnchor(.boundlessWalletCap)
            if let address = payments.payer {
                HStack(spacing: 4) {
                    CopyableAddressRow("Address", value: address, wrap: true)
                    CodeButton(address: address, only: "Only send native \(rail.token) on \(rail.label).")
                }
                Text("Only send native \(rail.token) on \(rail.label).")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                ExportPrivateKeyButton(title: "Boundless Wallet", address: address, loadKey: { try WalletKeychain.key() })
            }
            if let refusal = payments.refusal, payments.catalogRefusal == nil {
                InlineNoticeBanner(refusal, tone: .attention)
            } else if let problem = payments.message {
                InlineNoticeBanner(problem, tone: .attention)
            }
        }
        Section {
            BoundlessModelRow(payments: payments)
            AdaptiveSplitRow {
                if let hint = payments.setupHint, payments.message == nil || payments.refusal != nil {
                    Text(hint).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else {
                    Text(choice?.rate ?? "Price unavailable").font(.callout).foregroundStyle(.secondary).monospacedDigit()
                }
            } trailing: {
                BoundlessStartButtons(rail: rail, model: payments.model)
                    .disabled(!ready).help("\(rail.money(payments.cap)) max per request")
            }
            DesktopWorkflowStrip(title: "Desktop Wallet & Local Agents", summary: dailyCapSummary) {
                Button("Connected Apps", systemImage: "app.connected.to.app.below.fill") {
                    AppDelegate.current?.conversations.showingWallet = false
                    AppDelegate.current?.showAgents()
                }
                Button("Spend Guardrails", systemImage: "shield.lefthalf.filled") {
                    AppDelegate.current?.conversations.showingWallet = false
                    AppDelegate.current?.showFirewallRules()
                }
                Button("Cloud Overview", systemImage: "wallet.bifold") {
                    AppDelegate.current?.conversations.showingWallet = false
                    AppDelegate.current?.showCloudAndFunds()
                }
            }
        }
    }

}

struct BoundlessReceiptRow: View {
    let entry: BoundlessReceipt

    var body: some View {
        DisclosureGroup {
            BoundlessPaymentDetails(entry: entry)
        } label: {
            AdaptiveSplitRow(verticalSpacing: 3) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: BoundlessMode.modelTitle(entry.model)).fontWeight(.medium)
                        .lineLimit(2).truncationMode(.middle).help(entry.model)
                    let source = entry.appID.map { id in
                        AppDelegate.current?.door.apps.first { $0.id == id }?.name ?? "Connected App"
                    } ?? "Chat"
                    Text("\(source) · \(entry.date.formatted(date: .abbreviated, time: .shortened))")
                        .font(.caption).foregroundStyle(.secondary).lineLimit(2).truncationMode(.middle)
                }
            } trailing: {
                Text(entry.state == .debited ? entry.badge : entry.summary)
                    .monospacedDigit().foregroundStyle(entry.needsCheck ? Color.orange : .primary)
            }
        }
    }
}

struct BoundlessPaymentButton: View {
    let entry: BoundlessReceipt
    let payments: BoundlessMode
    @State private var showing = false

    var body: some View {
        Button { showing.toggle() } label: {
            HStack(spacing: 5) {
                if entry.needsCheck && (payments.reconciling || payments.refreshing) {
                    ProgressView().controlSize(.mini).accessibilityHidden(true)
                }
                Label(entry.badge, systemImage: "receipt")
            }
            .font(.caption.monospacedDigit()).foregroundStyle(entry.needsCheck ? Color.orange : .secondary)
            .padding(.horizontal, 7).padding(.vertical, 3).background(Color.primary.opacity(0.05), in: Capsule())
        }
        .buttonStyle(.tactile(Capsule())).help("Payment details")
        .popover(isPresented: $showing) {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    BrandLogoView(asset: .boundless, size: 18)
                    Text("Boundless · \(entry.rail.label)").font(.headline)
                    Spacer()
                    if entry.needsCheck, entry.rail == payments.rail, payments.refusal == nil {
                        if payments.refreshing || payments.reconciling { ProgressView().controlSize(.small) }
                        Button("Check payment", systemImage: "arrow.clockwise") { Task { await payments.refresh() } }
                            .labelStyle(.iconOnly).disabled(payments.busy || payments.refreshing)
                            .help("Check payment and refund without sending again")
                    }
                }
                Text(verbatim: entry.model).font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
                Divider()
                BoundlessPaymentDetails(entry: entry)
            }.padding(16).frame(width: 344)
        }
    }
}

private struct BoundlessPaymentDetails: View {
    let entry: BoundlessReceipt
    @State private var manualTxHash = ""
    @State private var showTransactions = false

    private var payments: BoundlessMode? { AppDelegate.current?.boundless }
    private var showManualRecovery: Bool {
        guard entry.state == .submitting, let payments, entry.rail == payments.rail else { return false }
        return payments.needsManualTxIDs.contains(entry.id)
            || (entry.debit == nil && entry.reportedTransaction == nil)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            LabeledContent(entry.paid == nil ? "Requested" : "Paid upfront", value: entry.rail.money(entry.amount))
            if let net = entry.net {
                if let returned = entry.returned, returned > 0 {
                    LabeledContent("Refunded", value: entry.rail.money(returned))
                } else if let retained = entry.belowRefundMinimum {
                    LabeledContent("Below refund minimum", value: entry.rail.money(retained))
                }
                LabeledContent("Net cost", value: entry.rail.money(net)).fontWeight(.semibold)
            } else {
                LabeledContent("Status", value: entry.dispatched ? entry.badge : entry.summary)
                if let report = entry.reportedRefund, report.amountMicroUsd > 0 {
                    LabeledContent("Refund reported", value: entry.rail.money(report.amountMicroUsd))
                }
            }
            if let job = entry.jobID { CopyableAddressRow("Task", value: job.uuidString) }
            if entry.dispatched {
                DisclosureGroup(
                    showManualRecovery ? "Transactions · Needs hash" : "Transactions",
                    isExpanded: Binding(
                        get: { showTransactions || showManualRecovery },
                        set: { showTransactions = $0 }
                    )
                ) {
                    CopyableAddressRow("Recipient", value: entry.payee, wrap: true)
                    if let tx = entry.debit?.transaction ?? entry.reportedTransaction { transaction("Payment", tx) }
                    if let tx = entry.refund?.transaction ?? entry.reportedRefund?.transaction { transaction("Refund", tx) }
                    if showManualRecovery, let payments {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("Verify with Base transaction hash")
                                .font(.caption.weight(.medium))
                                .foregroundStyle(.secondary)
                            HStack(spacing: 6) {
                                TextField("0x…", text: $manualTxHash)
                                    .textFieldStyle(.roundedBorder)
                                    .font(.caption.monospaced())
                                    .environment(\.layoutDirection, .leftToRight)
                                if payments.refreshing {
                                    ProgressView().controlSize(.small)
                                }
                                Button("Verify") {
                                    let candidate = manualTxHash
                                    Task { await payments.verifyPaymentByHash(entry, txHash: candidate) }
                                }
                                .controlSize(.small)
                                .disabled(
                                    payments.busy
                                        || payments.refreshing
                                        || BoundlessMode.normalizedTxHash(manualTxHash) == nil
                                )
                            }
                            if !manualTxHash.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                               BoundlessMode.normalizedTxHash(manualTxHash) == nil {
                                Text("Enter a 66-character 0x Base transaction hash.")
                                    .font(.caption2)
                                    .foregroundStyle(.orange)
                            }
                            if let msg = payments.message {
                                Text(msg).font(.caption2).foregroundStyle(.orange)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        .padding(.top, 4)
                    }
                }
            }
        }.font(.callout).monospacedDigit().padding(.vertical, 5)
    }

    @ViewBuilder private func transaction(_ label: String, _ tx: String) -> some View {
        HStack {
            CopyableAddressRow(label, value: tx)
            if let url = entry.rail.explorer(tx) {
                CloakExternalLink(url: url) {
                    Image(systemName: "arrow.up.right.square")
                }
                .buttonStyle(.borderless)
                .accessibilityLabel("Open in BaseScan")
                .help("Open in BaseScan (confirms before leaving Cloak)")
            }
        }
    }
}
