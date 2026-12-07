import AppKit
import CloakChat
import CloakControl
import SwiftUI

/// Grouped Form sections for configuring Surplus Intelligence in both
/// `Settings → Cloud → Surplus` and the Funds sheet (`WalletView`).
struct SurplusFundsSections: View {
    let surplus: SurplusMode
    @Bindable var settings: AppSettings
    let running: Bool

    @State private var keyInput = ""
    @State private var editingKey = false
    @State private var savingKey = false
    @State private var keyError: String?
    @State private var copiedAddress = false
    @State private var copiedMismatch = false
    @State private var permit2CapMicroUSD: UInt64 = 25_000_000 // $25 bounded default

    private static let turnCapPresets: [(label: String, microUSD: UInt64)] = [
        ("$0.05 / turn", 50_000),
        ("$0.25 / turn", 250_000),
        ("$1.00 / turn", 1_000_000),
        ("$5.00 / turn", 5_000_000),
    ]

    private static let permit2CapPresets: [(label: String, microUSD: UInt64)] = [
        ("$10 allowance", 10_000_000),
        ("$25 allowance", 25_000_000),
        ("$100 allowance", 100_000_000),
    ]

    var body: some View {
        // 1. Payment mode (Keyless Base USDC x402 vs Buyer API Key)
        Section {
            Picker("Pay with", selection: $settings.surplusPays) {
                Text("Base USDC wallet (x402)").tag(SurplusChat.Pays.wallet)
                Text("Surplus API key").tag(SurplusChat.Pays.key)
            }
            .pickerStyle(.segmented)

            if settings.surplusPays == .wallet {
                walletSectionRows
            } else {
                apiKeySectionRows
            }
        } header: {
            Text("Payment")
        } footer: {
            if settings.surplusPays == .wallet {
                Text("Gasless x402 v2 (`exact` EIP-3009 Base USDC, zero Base ETH needed) works out of the box. Enable optional Permit2 `upto` below to pay only actual token cost instead of the quoted turn ceiling. Dedicated wallet isolated from Venice and Tempo.")
                    .foregroundStyle(.secondary)
            } else {
                Text("Uses your Surplus buyer API key (`inf_…`) stored in macOS Keychain. Get one at [surplusintelligence.ai](https://surplusintelligence.ai).")
                    .foregroundStyle(.secondary)
            }
        }

        // 2. Model, Routing & Privacy Posture (honest, fail-closed)
        Section {
            HStack(spacing: 6) {
                LabeledContent("Model") {
                    Text(surplus.effectiveChoice?.name ?? Surplus.defaultModelID)
                        .foregroundStyle(.secondary)
                }
                if let count = surplus.models?.count, count > 0 {
                    StatusPill("\(count) live", .ready)
                }
                if running {
                    Button {
                        Task { await surplus.refreshModels(force: true) }
                    } label: {
                        Label("Refresh", systemImage: "arrow.clockwise")
                            .labelStyle(.iconOnly)
                    }
                    .controlSize(.small)
                    .disabled(surplus.reading > 0)
                }
            }

            Picker("Routing goal", selection: $settings.surplusRouteObjective) {
                ForEach(SurplusRouteObjective.allCases) { objective in
                    Text(objective.name).tag(objective)
                }
            }

            Toggle(isOn: $settings.surplusTrustedOnly) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Trusted providers only")
                    Text("Restricts order-book matches to Surplus's curated trusted upstream provider list.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }

            Picker("Upstream privacy", selection: $settings.surplusPrivacyLevel) {
                ForEach(SurplusPrivacyLevel.allCases) { level in
                    Text(level.name).tag(level)
                }
            }

            Toggle(isOn: $settings.surplusRequireZDR) {
                HStack(spacing: 6) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Require Zero Data Retention (ZDR)")
                        Text("Sends `/zdr` + `X-SI-Require: data.zdr` and fails closed if Surplus reports ZDR unavailable.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    if let catalog = surplus.providerCatalog {
                        StatusPill(catalog.zdrRoutingAvailable ? "ZDR Live" : "ZDR Off Upstream", catalog.zdrRoutingAvailable ? .ready : .attention)
                    }
                }
            }

            if settings.surplusRequireZDR, let catalog = surplus.providerCatalog, !catalog.zdrRoutingAvailable {
                Label(
                    "Surplus currently reports `zdr_routing_available = false`. Cloak will refuse sending while ZDR is required rather than silently downgrading.",
                    systemImage: "hand.raised.fill"
                )
                .font(.caption)
                .foregroundStyle(.orange)
            }
            if settings.surplusPrivacyLevel != .default, let catalog = surplus.providerCatalog, !catalog.minPrivacyAvailable {
                Label(
                    "Surplus currently reports `min_privacy_available = false`. Cloak will refuse sending at \(settings.surplusPrivacyLevel.shortName) rather than silently downgrading.",
                    systemImage: "hand.raised.fill"
                )
                .font(.caption)
                .foregroundStyle(.orange)
            }
        } header: {
            Text("Routing & Privacy")
        } footer: {
            Text("Surplus runs listing gates, spot checks, tokenizer anomaly checks, and divergence probes on sellers, but Cloak cannot cryptographically verify remote weights or hardware. Cloak's local Privacy Shield strips secrets and PII on this Mac before sending.")
                .foregroundStyle(.secondary)
        }

        // 3. Opt-in Zero-PII Route & Model Integrity Check
        Section {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Test route & model integrity")
                        .fontWeight(.medium)
                    Text("Sends a tiny zero-PII prompt (`max_tokens: 24`, capped at $0.05) to inspect serving provider, privacy level, latency, and echoed model ID.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer(minLength: 8)
                Button(surplus.probing ? "Testing…" : "Run Check") {
                    Task { await surplus.runRouteProbe() }
                }
                .controlSize(.small)
                .disabled(!running || surplus.probing)
            }

            if let stop = surplus.probeStop {
                Label(stop.message, systemImage: "exclamationmark.triangle.fill")
                    .font(.caption)
                    .foregroundStyle(.orange)
            }

            if let result = surplus.probeResult {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        StatusPill(result.modelMatched ? "Model ID Matched" : "Model ID Mismatch", result.modelMatched ? .ready : .attention)
                        if let family = result.receipt.providerFamily {
                            StatusPill(family, .ready)
                        }
                        if let ms = result.receipt.routingDecisionMs {
                            Text("\(ms) ms")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        Button(copiedMismatch ? "Copied" : "Copy Report") {
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString(result.receipt.mismatchReportText(), forType: .string)
                            copiedMismatch = true
                            Task {
                                try? await Task.sleep(for: .seconds(2))
                                copiedMismatch = false
                            }
                        }
                        .controlSize(.mini)
                    }
                    if let buyer = result.receipt.buyerCostMicro {
                        let savings = result.receipt.savingsPercent.map { " (-\($0)% vs list)" } ?? ""
                        let reqSuffix: String = {
                            guard let reqID = result.receipt.requestID?.trimmingCharacters(in: .whitespacesAndNewlines),
                                !reqID.isEmpty
                            else { return "" }
                            return " · Request ID: \(reqID)"
                        }()
                        Text("Cost: \(Money.dollars(microUSD: buyer))\(savings)\(reqSuffix)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.vertical, 2)
            }
        } header: {
            Text("Diagnostics")
        }
    }

    @ViewBuilder
    private var walletSectionRows: some View {
        switch surplus.presence {
        case .looking:
            LabeledContent("Base USDC Wallet") {
                StatusPill("Checking", .working)
            }
        case .unreadable:
            LabeledContent("Base USDC Wallet") {
                StatusPill("Keychain unavailable", .attention)
            }
        case .absent:
            LabeledContent("Base USDC Wallet") {
                Button("Create Wallet") {
                    Task { await surplus.createWallet() }
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .disabled(!running)
            }
        case .creating:
            LabeledContent("Base USDC Wallet") {
                StatusPill("Creating…", .working)
            }
        case .held(let address):
            LabeledContent("Address (Base)") {
                HStack(spacing: 6) {
                    Text(shortAddress(address))
                        .font(.system(.callout, design: .monospaced))
                        .foregroundStyle(.secondary)
                    Button(copiedAddress ? "Copied" : "Copy") {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(address, forType: .string)
                        copiedAddress = true
                        Task {
                            try? await Task.sleep(for: .seconds(2))
                            copiedAddress = false
                        }
                    }
                    .controlSize(.small)
                }
            }
            LabeledContent("Base USDC Balance") {
                HStack(spacing: 8) {
                    if let funds = surplus.funds {
                        Text(funds.text)
                            .monospacedDigit()
                    } else if surplus.fundsFailed {
                        StatusPill("Read failed", .attention)
                    } else {
                        Text("—")
                            .foregroundStyle(.secondary)
                    }
                    if running {
                        Button("Refresh") {
                            Task { await surplus.refreshBalances() }
                        }
                        .controlSize(.small)
                        .disabled(surplus.reading > 0)
                    }
                }
            }
            Picker("Max spend per turn", selection: $settings.surplusMaxTurnMicroUSD) {
                ForEach(Self.turnCapPresets, id: \.microUSD) { preset in
                    Text(preset.label).tag(preset.microUSD)
                }
            }
            permit2BillingRows
            if let notice = surplus.paymentSettledNotice {
                Label(notice, systemImage: "checkmark.circle.fill")
                    .font(.caption)
                    .foregroundStyle(.green)
            }
            if surplus.paymentUncertain {
                Label("A signed Base USDC payment is pending confirmation; new sends are locked until it settles or expires.", systemImage: "clock.badge.exclamationmark")
                    .font(.caption)
                    .foregroundStyle(.orange)
            }
        }
        if let stop = surplus.walletStop {
            Label(stop.detail, systemImage: "exclamationmark.triangle.fill")
                .font(.caption)
                .foregroundStyle(.orange)
        }
    }

    @ViewBuilder
    private var permit2BillingRows: some View {
        let allowanceUnits = surplus.permit2Allowance?.units ?? 0
        let hasAllowance = allowanceUnits > 0
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text("Exact-Usage Billing (Permit2)")
                    .font(.callout.weight(.medium))
                Spacer(minLength: 6)
                if hasAllowance {
                    StatusPill(
                        surplus.exactUsageActive ? "upto · \(UnifiedBalanceSummary.formatUSD(allowanceUnits))" : "Approved · \(UnifiedBalanceSummary.formatUSD(allowanceUnits))",
                        surplus.exactUsageActive ? .ready : .attention
                    )
                } else {
                    StatusPill("Gasless exact", .ready)
                }
            }

            if hasAllowance {
                Toggle("Prefer exact-usage settlement (`upto`)", isOn: $settings.surplusPreferExactUsage)
                    .font(.caption)
            } else {
                Text("Optional one-time bounded Base USDC approval to Permit2 (`0x0000…8BA3`) so turns settle actual token cost instead of the quoted max. Requires ~$0.01 Base ETH for approval gas.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            HStack(spacing: 8) {
                Picker("Permit2 cap", selection: $permit2CapMicroUSD) {
                    ForEach(Self.permit2CapPresets, id: \.microUSD) { preset in
                        Text(preset.label).tag(preset.microUSD)
                    }
                }
                .labelsHidden()
                .controlSize(.small)

                Button(surplus.approvingPermit2 ? "Approving…" : (hasAllowance ? "Update Cap" : "Enable Exact-Usage")) {
                    Task { await surplus.approvePermit2(capMicroUSD: permit2CapMicroUSD) }
                }
                .controlSize(.small)
                .disabled(!running || surplus.approvingPermit2 || surplus.paymentUncertain || !surplus.hasPermit2Gas)

                if hasAllowance {
                    Button("Revoke", role: .destructive) {
                        Task { await surplus.approvePermit2(capMicroUSD: 0) }
                    }
                    .controlSize(.small)
                    .disabled(!running || surplus.approvingPermit2 || surplus.paymentUncertain || !surplus.hasPermit2Gas)
                }
            }

            if !surplus.hasPermit2Gas, surplus.baseEthBalanceWei != nil {
                Label("Add ~$0.01 of ETH on Base to this address to pay one-time Permit2 approval gas (gasless `exact` works now without ETH).", systemImage: "fuelpump")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
            if let tx = surplus.permit2ApprovalTx {
                Label("Permit2 approval confirmed (\(shortAddress(tx))).", systemImage: "checkmark.circle.fill")
                    .font(.caption2)
                    .foregroundStyle(.green)
            }
            if let stop = surplus.permit2Stop {
                Label(stop.detail, systemImage: "exclamationmark.triangle.fill")
                    .font(.caption2)
                    .foregroundStyle(.orange)
            }
        }
        .padding(.vertical, 2)
    }

    @ViewBuilder
    private var apiKeySectionRows: some View {
        if surplus.hasKey == true && !editingKey {
            LabeledContent("Surplus API Key") {
                HStack(spacing: 8) {
                    if let usd = surplus.keyAccount?.usd {
                        Text(usd.formatted(.currency(code: "USD")))
                            .monospacedDigit()
                    } else {
                        StatusPill("Saved", .ready)
                    }
                    Button("Replace") {
                        keyInput = ""
                        keyError = nil
                        editingKey = true
                    }
                    .controlSize(.small)
                    Button("Remove", role: .destructive) {
                        Task { await surplus.removeKey() }
                    }
                    .controlSize(.small)
                }
            }
        } else {
            HStack(spacing: 8) {
                SecureField("inf_…", text: $keyInput)
                    .textFieldStyle(.roundedBorder)
                Button(savingKey ? "Saving…" : "Save") {
                    savingKey = true
                    keyError = nil
                    let raw = keyInput
                    Task {
                        let ok = await surplus.saveKey(raw)
                        savingKey = false
                        if ok {
                            keyInput = ""
                            editingKey = false
                        } else {
                            keyError = "Could not save API key to macOS Keychain."
                        }
                    }
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .disabled(savingKey || keyInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                if editingKey {
                    Button("Cancel") {
                        editingKey = false
                        keyInput = ""
                    }
                    .controlSize(.small)
                }
            }
        }
        if let keyError {
            Label(keyError, systemImage: "exclamationmark.triangle.fill")
                .font(.caption)
                .foregroundStyle(.orange)
        }
        if let stop = surplus.keyAccountStop {
            Label(stop.message, systemImage: "exclamationmark.triangle.fill")
                .font(.caption)
                .foregroundStyle(.orange)
        }
    }

    private func shortAddress(_ address: String) -> String {
        guard address.count > 12 else { return address }
        return "\(address.prefix(6))…\(address.suffix(4))"
    }
}
