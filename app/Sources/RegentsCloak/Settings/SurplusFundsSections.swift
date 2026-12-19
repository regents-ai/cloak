import AppKit
import CloakChat
import CloakControl
import SwiftUI

struct SurplusFundsSections: View {
    let surplus: SurplusMode; @Bindable var settings: AppSettings; let running: Bool
    @State private var keyInput = ""
    @FocusState private var keyFocused: Bool; @State private var editingKey = false; @State private var savingKey = false
    @State private var keyError: String?
    @State private var permit2CapMicroUSD: UInt64 = 25_000_000
    @State private var confirmingRemoveKey = false; @State private var balanceUpdatedAt: Date?; @State private var showExistingWallet = false

    private static let turnCapPresets: [(label: String, microUSD: UInt64)] = [("$0.05 / turn", 50_000), ("$0.25 / turn", 250_000), ("$1.00 / turn", 1_000_000), ("$5.00 / turn", 5_000_000)]
    private static let permit2CapPresets: [(label: String, microUSD: UInt64)] = [("$10 allowance", 10_000_000), ("$25 allowance", 25_000_000), ("$100 allowance", 100_000_000)]

    var body: some View {
        Section {
            AdaptiveSegmentedPicker(title: "Pay with", selection: $settings.surplusPays, labelsHidden: false, fixedSegmented: false) {
                Text("Base USDC wallet (x402)").tag(SurplusChat.Pays.wallet)
                Text("Surplus API key").tag(SurplusChat.Pays.key)
            }
            if settings.surplusPays == .wallet {
                if settings.walletTermsAccepted { walletSectionRows } else {
                    Text("Accept Beta Wallet Terms in Cloud AI → Overview to create or spend from a Base USDC wallet.").font(.callout).foregroundStyle(.secondary)
                }
            } else { apiKeySectionRows }
        } header: { Text("Payment") } footer: {
            Text(settings.surplusPays == .wallet
                ? "Gasless x402 v2 (`exact` EIP-3009 Base USDC, zero Base ETH needed) works out of the box. Enable optional Permit2 `upto` below to pay only actual token cost instead of the quoted turn ceiling. Dedicated wallet isolated from Venice and Tempo."
                : "Uses your Surplus buyer API key (`inf_…`) stored in macOS Keychain. Get one at [surplusintelligence.ai](https://surplusintelligence.ai).").foregroundStyle(.secondary)
        }

        Section {
            HStack(spacing: 6) {
                let activeID = surplus.effectiveChoice?.id ?? Surplus.defaultModelID
                let activeName = surplus.effectiveChoice?.name ?? Surplus.defaultModelID
                let activeModel = surplus.models?.first { $0.id == activeID }
                let freshness = CloudModelFreshnessStore.shared.badge(provider: "surplus", modelID: activeID, inlineCreatedAt: activeModel?.createdAt)
                let matches = CloudModelServingPlanner.findPrivateMatches(
                    for: activeID,
                    excludingProviderID: "surplus",
                    candidates: CloudPickerProvider.privateRoutePoolForCurrentApp()
                )
                let privacy = CloudModelServingPlanner.privacyBadge(for: CloudModelServingPlanner.Context(
                    providerID: "surplus",
                    providerTitle: "Surplus",
                    modelID: activeID,
                    modelName: activeName,
                    torEnabled: settings.tokenTor,
                    zdrEnabled: settings.surplusRequireZDR,
                    surplusZDRAvailable: surplus.providerCatalog?.zdrRoutingAvailable == true,
                    privateMatches: matches
                ))
                LabeledContent("Model") {
                    HStack(spacing: 5) {
                        Text(verbatim: activeName).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).help(activeName)
                        if let freshness { CloudModelNewBadge(badge: freshness, compact: true) }
                        if let privacy { CloudModelPrivacyPill(badge: privacy, compact: true) }
                    }
                }
                if let count = surplus.models?.count, count > 0 { CalmStatusLabel("\(count.formatted()) live", .ready).fixedSize() }
                if running {
                    if surplus.reading > 0 { ProgressView().controlSize(.mini) }
                    Button { Task { await surplus.refreshModels(force: true) } } label: { Label("Refresh", systemImage: "arrow.clockwise").labelStyle(.iconOnly) }
                        .controlSize(.small).fixedSize().disabled(surplus.reading > 0).tip("Refresh live Surplus model catalog and ZDR availability.")
                }
            }
            Picker("Routing goal", selection: $settings.surplusRouteObjective) { ForEach(SurplusRouteObjective.allCases) { Text($0.name).tag($0) } }
            SubtitledSwitchRow(
                title: "Trusted providers only",
                subtitle: "Restricts order-book matches to Surplus's curated trusted upstream provider list.",
                isOn: $settings.surplusTrustedOnly
            )
            Picker("Upstream privacy", selection: $settings.surplusPrivacyLevel) { ForEach(SurplusPrivacyLevel.allCases) { Text($0.shortName).tag($0) } }
            Text(settings.surplusPrivacyLevel.about).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            Toggle(isOn: $settings.surplusRequireZDR) {
                let textBlock = VStack(alignment: .leading, spacing: 2) {
                    Text("Require Zero Data Retention (ZDR)")
                    Text("Sends `/zdr` + `X-SI-Require: data.zdr` and stops if Surplus reports ZDR unavailable.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                if let c = surplus.providerCatalog {
                    let pill = CalmStatusLabel(c.zdrRoutingAvailable ? "ZDR Live" : "ZDR Off Upstream", c.zdrRoutingAvailable ? .ready : .attention).fixedSize()
                    AdaptiveSplitRow(alignment: .top, spacing: 6, verticalSpacing: 4, minSpacer: nil, leadingMinWidth: 140) { textBlock } trailing: { pill }
                } else { textBlock }
            }
            if settings.surplusRequireZDR, let c = surplus.providerCatalog, !c.zdrRoutingAvailable {
                Label("Zero Data Retention routing is currently reported unavailable upstream. Cloak will refuse sending while ZDR is required rather than silently downgrading.", systemImage: "hand.raised.fill").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
            if settings.surplusPrivacyLevel != .default, let c = surplus.providerCatalog, !c.minPrivacyAvailable {
                Label("Upstream privacy-level enforcement is currently reported unavailable. Cloak will refuse sending at \(settings.surplusPrivacyLevel.shortName) rather than silently downgrading.", systemImage: "hand.raised.fill").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
        } header: { Text("Routing & Privacy") } footer: {
            Text("Surplus runs listing gates, spot checks, tokenizer anomaly checks, and divergence probes on sellers, but Cloak cannot cryptographically verify remote weights or hardware. Cloak's local Privacy Shield strips secrets and PII on this Mac before sending.").foregroundStyle(.secondary)
        }

        Section("Diagnostics") {
            let probeInfo = VStack(alignment: .leading, spacing: 2) {
                Text("Test route & model integrity").fontWeight(.medium)
                Text("Sends a tiny zero-PII prompt (`max_tokens: 24`, capped at $0.05) to inspect serving provider, privacy level, latency, and echoed model ID.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            let probeBlocked: String? = !running ? "Start Tor (or switch off Tor) and accept wallet terms first."
                : (settings.surplusRequireZDR && surplus.providerCatalog?.zdrRoutingAvailable == false ? "Surplus Zero Data Retention is currently unavailable upstream."
                    : (settings.surplusPays == .key ? (surplus.hasKey != true ? "Add your Surplus API key first." : nil)
                        : (surplus.isBaseNetworkBlocked ? "Base is disabled in Spend Guardrails." : (surplus.presence.address == nil ? "Create a Surplus Base USDC wallet first." : (surplus.paymentUncertain ? "Waiting for an earlier signed payment to settle." : nil)))))
            let probeBtn = Button(surplus.probing ? "Testing…" : "Run Check") { Task { await surplus.runRouteProbe() } }.controlSize(.small).fixedSize().disabled(probeBlocked != nil || surplus.probing).tip(probeBlocked ?? "Send a tiny zero-PII probe prompt (capped at $0.05).")
            AdaptiveSplitRow(spacing: 10, verticalSpacing: 6, minSpacer: 8, leadingMinWidth: 160, trailingWrap: .trailing) { probeInfo } trailing: { probeBtn }
            if let stop = surplus.probeStop { Label { Text(verbatim: stop.message) } icon: { Image(systemName: "exclamationmark.triangle.fill") }.font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
            if let r = surplus.probeResult {
                VStack(alignment: .leading, spacing: 4) {
                    TMFlowLayout(spacing: 6) {
                        CalmStatusLabel(r.modelMatched ? "Model ID Matched" : "Model ID Mismatch", r.modelMatched ? .ready : .attention)
                        if let fam = r.receipt.providerFamily { CalmStatusLabel(fam, .ready) }
                        if let ms = r.receipt.routingDecisionMs { Text(verbatim: "\(ms.formatted()) ms").font(.caption).foregroundStyle(.secondary).monospacedDigit() }
                        CopyActionButton("Copy Report", text: r.receipt.mismatchReportText()).controlSize(.mini).fixedSize()
                    }
                    if let buyer = r.receipt.buyerCostMicro {
                        let savings = r.receipt.savingsPercent.flatMap { $0 > 0 ? " (-\($0.formatted())% vs list)" : nil } ?? ""
                        let reqID = r.receipt.requestID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                        Text(verbatim: "Cost: \(Money.dollars(microUSD: buyer))\(savings)\(reqID.isEmpty ? "" : " · Request ID: \(reqID)")").font(.caption).monospacedDigit().foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }.padding(.vertical, 2)
            }
        }
    }

    @ViewBuilder private var walletSectionRows: some View {
        switch surplus.presence {
        case .looking: LabeledContent("Base USDC Wallet") { CalmStatusLabel("Checking", .working).fixedSize() }
        case .unreadable:
            LabeledContent("Base USDC Wallet") {
                HStack(spacing: 8) {
                    CalmStatusLabel("Keychain unavailable", .attention).fixedSize()
                    Button("Try Again") { Task { await surplus.findWallet() } }.controlSize(.small).fixedSize()
                }
            }
        case .absent:
            LabeledContent("Base USDC Wallet") {
                HStack(spacing: 8) {
                    Button("Use Existing…") { showExistingWallet = true }.controlSize(.small).fixedSize()
                    Button("Create Wallet") { Task { await surplus.createWallet() } }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                }
            }
            .sheet(isPresented: $showExistingWallet) {
                ExistingWalletSheet(targetName: "Surplus", excludeSlot: "Surplus", onImportHex: { try await surplus.importWallet(privateKeyHex: $0) }, onImportData: { try await surplus.importWallet(keyData: $0) })
            }
        case .creating: LabeledContent("Base USDC Wallet") { CalmStatusLabel("Creating…", .working).fixedSize() }
        case .held(let address):
            WalletAddressRow(address: address, qrWarning: "Send USDC on Base only — other assets can't be recovered.")
            HStack(spacing: 8) { ExportPrivateKeyButton(title: "Surplus Wallet", address: address, loadKey: { try SurplusWalletKeychain.key() }); Spacer(minLength: 0) }
            LabeledContent("Base USDC Balance") {
                HStack(spacing: 8) {
                    if let f = surplus.funds { Text(f.usdcText).monospacedDigit() }
                    else if surplus.fundsFailed { CalmStatusLabel("Read failed", .attention).fixedSize() }
                    else { Text("—").foregroundStyle(.secondary) }
                    if running {
                        if let balanceUpdatedAt, surplus.reading == 0 {
                            Text(balanceUpdatedAt.formatted(date: .omitted, time: .standard)).font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                        }
                        if surplus.reading > 0 { ProgressView().controlSize(.mini) }
                        Button("Refresh") { Task { await surplus.refreshBalances(); if !surplus.fundsFailed && surplus.keyAccountStop == nil { balanceUpdatedAt = .now } } }
                            .controlSize(.small).fixedSize().disabled(surplus.reading > 0).tip("Refresh Base USDC balance and Permit2 allowance.")
                    }
                }
            }
            Picker("Max spend per turn", selection: $settings.surplusMaxTurnMicroUSD) { ForEach(Self.turnCapPresets, id: \.microUSD) { Text($0.label).tag($0.microUSD) } }
            permit2BillingRows
            if let notice = surplus.paymentSettledNotice {
                Label {
                    Text(verbatim: notice)
                } icon: {
                    Image(systemName: "info.circle")
                }.font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if surplus.paymentUncertain { Label("A signed Base USDC payment is pending confirmation; new sends are locked until it settles or expires.", systemImage: "clock.badge.exclamationmark").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
        }
        if let stop = surplus.walletStop { Label { Text(verbatim: stop.detail) } icon: { Image(systemName: "exclamationmark.triangle.fill") }.font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
    }

    @ViewBuilder private var permit2BillingRows: some View {
        let units = surplus.permit2Allowance?.units ?? 0, hasAllowance = units > 0
        let statusBadge = Group {
            if hasAllowance { CalmStatusLabel(surplus.exactUsageActive ? "upto · \(UnifiedBalanceSummary.formatUSD(units))" : "Approved · \(UnifiedBalanceSummary.formatUSD(units))", surplus.exactUsageActive ? .ready : .attention).fixedSize() }
            else { CalmStatusLabel("Gasless exact", .ready).fixedSize() }
        }
        VStack(alignment: .leading, spacing: 6) {
            AdaptiveSplitRow(spacing: 6, verticalSpacing: 4, minSpacer: 6) {
                Text("Exact-Usage Billing (Permit2)").font(.callout.weight(.medium)).fixedSize(horizontal: false, vertical: true)
            } trailing: { statusBadge }
            if hasAllowance { Toggle("Prefer exact-usage settlement (`upto`)", isOn: $settings.surplusPreferExactUsage).font(.caption) }
            else { Text("Optional one-time bounded Base USDC approval to Permit2 (`0x0000…8BA3`) so turns settle actual token cost instead of the quoted max. Requires ~$0.01 Base ETH for approval gas.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            TMFlowLayout(spacing: 8) {
                Picker("Permit2 cap", selection: $permit2CapMicroUSD) { ForEach(Self.permit2CapPresets, id: \.microUSD) { Text($0.label).tag($0.microUSD) } }.labelsHidden().controlSize(.small).fixedSize()
                let permit2DisabledTip: String? = !running ? "Start Tor (or turn off Tor) first." : (surplus.isBaseNetworkBlocked ? "Base is disabled in Spend Guardrails." : (surplus.paymentUncertain ? "Waiting for an earlier signed payment to settle." : (!surplus.hasPermit2Gas ? "Add ~$0.01 of ETH on Base to this address for one-time Permit2 approval gas." : nil)))
                Button(surplus.approvingPermit2 ? "Approving…" : (hasAllowance ? "Update Cap" : "Enable Exact-Usage")) { Task { await surplus.approvePermit2(capMicroUSD: permit2CapMicroUSD) } }
                    .controlSize(.small).fixedSize().disabled(!running || surplus.isBaseNetworkBlocked || surplus.approvingPermit2 || surplus.paymentUncertain || !surplus.hasPermit2Gas)
                    .tip(permit2DisabledTip ?? "Approve a bounded Base USDC allowance to Permit2 for exact-usage billing.")
                if hasAllowance {
                    Button("Revoke", role: .destructive) { Task { await surplus.approvePermit2(capMicroUSD: 0) } }
                        .controlSize(.small).fixedSize().disabled(!running || surplus.isBaseNetworkBlocked || surplus.approvingPermit2 || surplus.paymentUncertain || !surplus.hasPermit2Gas)
                        .tip(permit2DisabledTip ?? "Set Permit2 allowance back to $0.")
                }
            }
            if !surplus.hasPermit2Gas, surplus.baseEthBalanceWei != nil { Label("Add ~$0.01 of ETH on Base to this address to pay one-time Permit2 approval gas (gasless `exact` works now without ETH).", systemImage: "fuelpump").font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            if let tx = surplus.permit2ApprovalTx {
                HStack(spacing: 6) {
                    Label("Permit2 approval confirmed (\(cloakShortMiddle(tx, head: 6, tail: 4))).", systemImage: "checkmark.circle.fill")
                        .font(.caption2).foregroundStyle(.green).fixedSize(horizontal: false, vertical: true).help(tx)
                    CopyButton("Copy Permit2 approval transaction hash", side: 20, text: tx)
                }
            }
            if let stop = surplus.permit2Stop { Label { Text(verbatim: stop.detail) } icon: { Image(systemName: "exclamationmark.triangle.fill") }.font(.caption2).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
        }.padding(.vertical, 2)
    }

    @ViewBuilder private var apiKeySectionRows: some View {
        if surplus.hasKey == true && !editingKey {
            LabeledContent("Surplus API Key") {
                HStack(spacing: 8) {
                    if let usd = surplus.keyAccount?.usd { Text(usd.formatted(.currency(code: "USD"))).monospacedDigit() } else { CalmStatusLabel("Saved", .ready).fixedSize() }
                    Button("Replace") { keyInput = ""; keyError = nil; editingKey = true }.controlSize(.small).fixedSize()
                    Button("Remove", role: .destructive) { confirmingRemoveKey = true }.controlSize(.small).fixedSize()
                }
            }
            .confirmationDialog("Remove Surplus API Key?", isPresented: $confirmingRemoveKey) {
                Button("Remove", role: .destructive) { Task { await surplus.removeKey() } }
                Button("Cancel", role: .cancel) {}
            } message: { Text("Surplus API key billing stops until you save a key again or switch to Base USDC wallet.") }
        } else {
            let keyField = SecureField("Surplus API Key", text: $keyInput, prompt: Text("Paste key (inf_…)")).labelsHidden().textFieldStyle(.roundedBorder).multilineTextAlignment(.leading).focused($keyFocused)
            let saveBtn = Button(savingKey ? "Saving…" : "Save") {
                savingKey = true; keyError = nil; let raw = keyInput
                Task {
                    let ok = await surplus.saveKey(raw); savingKey = false
                    if ok { keyInput = ""; editingKey = false } else { keyError = "Could not save API key to macOS Keychain." }
                }
            }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(savingKey || keyInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, minSpacer: 8) {
                Text("Surplus API Key").fixedSize().onTapGesture { keyFocused = true }
            } trailing: {
                HStack(spacing: 8) {
                    keyField.frame(minWidth: 120, maxWidth: 200)
                    saveBtn
                    if editingKey {
                        Button("Cancel") { editingKey = false; keyInput = "" }.controlSize(.small).fixedSize()
                    }
                }
            }
        }
        if let keyError { Label { Text(verbatim: keyError) } icon: { Image(systemName: "exclamationmark.triangle.fill") }.font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
        if let stop = surplus.keyAccountStop { Label { Text(verbatim: stop.message) } icon: { Image(systemName: "exclamationmark.triangle.fill") }.font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
    }
}
