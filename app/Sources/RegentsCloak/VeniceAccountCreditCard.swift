import CloakChat
import SwiftUI

/// Official production links for Venice account staking, API key management,
/// and the live DIEM calculator. Launch parameters are never hardcoded in Cloak.
enum VeniceAccountLinks {
    static let staking = URL(string: "https://venice.ai/token")!
    static let apiKeys = URL(string: "https://venice.ai/settings/api")!
    static let diemCalculator = URL(string: "https://diem-calculator.venice.ai/")!
}

/// Shared grouped `Form` section displaying Venice account recurring DIEM
/// credits, next daily refresh countdown, USD / bundled credits, key expiry,
/// and honest status/freshness. Kept strictly separate from on-chain Base USDC
/// wallet totals.
struct VeniceAccountCreditSection: View {
    let venice: VeniceMode
    let running: Bool
    /// Compact mode hides the detailed footer when embedded on high-level
    /// overview screens (`Funds → Overview`, `Settings → Wallets`).
    var compact: Bool = false
    /// Active Venice model ID, used to surface its live per-model rate limits inline.
    var activeModelID: String? = nil
    /// Optional action to jump straight into the detailed Venice tab.
    var onManage: (() -> Void)? = nil
    @State private var showAllRateLimits = false
    @State private var showOnChainHoldings = false
    @State private var watchAddressInput = ""

    var body: some View {
        TimelineView(.everyMinute) { context in
            let now = context.date
            let readiness = venice.accountReadiness(at: now)
            let account = venice.keyAccount

            Section {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    statusPill(for: readiness)
                    if venice.checkingKeyAccount {
                        ProgressView()
                            .controlSize(.mini)
                        Text("Checking…")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else if let checkedAt = account?.checkedAt {
                        Text(Self.freshnessText(checkedAt: checkedAt, now: now))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else if case .uncheckedSaved = readiness {
                        Text(running ? "Not checked yet" : "Start Cloak or turn Tor off to check")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 8)
                    if let onManage {
                        Button("Manage…", action: onManage)
                            .controlSize(.small)
                    }
                    if running {
                        Button {
                            Task { await venice.refreshKeyAccount() }
                        } label: {
                            Label("Refresh", systemImage: "arrow.clockwise")
                        }
                        .controlSize(.small)
                        .disabled(venice.checkingKeyAccount)
                    }
                }
                .padding(.vertical, 1)

                LabeledContent("DIEM credits available") {
                    if let diem = account?.diem {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Text("\(Self.formatDIEM(diem)) DIEM")
                                .font(.title3.weight(.semibold))
                                .monospacedDigit()
                            if diem > 0 {
                                Text("(\(diem.formatted(.currency(code: "USD"))) daily credit)")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .monospacedDigit()
                            }
                        }
                    } else {
                        Text("—")
                            .foregroundStyle(.secondary)
                    }
                }

                if let epoch = account?.nextEpochBegins,
                   let refreshText = account?.nextRefreshText(now: now)
                {
                    LabeledContent("Next refresh") {
                        Text(refreshText)
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                            .help("Next daily credit epoch: \(epoch.formatted(date: .abbreviated, time: .shortened))")
                    }
                }

                LabeledContent("USD credits") {
                    if let usd = account?.usd {
                        Text(usd.formatted(.currency(code: "USD")))
                            .monospacedDigit()
                    } else {
                        Text("—")
                            .foregroundStyle(.secondary)
                    }
                }

                if let bundled = account?.bundledCredits {
                    LabeledContent("Bundled credits") {
                        Text(bundled.formatted(.currency(code: "USD")))
                            .monospacedDigit()
                    }
                }

                if let expiry = account?.keyExpiration {
                    let expired = expiry <= now
                    let expiringSoon = !expired && expiry.timeIntervalSince(now) <= 7 * 86_400
                    LabeledContent("Key expiry") {
                        HStack(spacing: 6) {
                            Text(expiry.formatted(date: .abbreviated, time: .shortened))
                                .monospacedDigit()
                                .foregroundStyle(expired ? .red : (expiringSoon ? .orange : .secondary))
                            if expired {
                                StatusPill("Expired", .blocked)
                            } else if expiringSoon {
                                StatusPill("Soon", .attention)
                            }
                        }
                    }
                }

                if let activeID = activeModelID,
                   let match = account?.rateLimits.first(where: { $0.model == activeID }),
                   let summary = Self.formatRateLimit(match)
                {
                    LabeledContent("Model rate limit") {
                        Text(summary)
                            .font(.callout)
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                    }
                }

                if !compact, let limits = account?.rateLimits, !limits.isEmpty {
                    DisclosureGroup(
                        "Model rate limits (\(limits.count))",
                        isExpanded: $showAllRateLimits
                    ) {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(limits.sorted(by: { $0.model < $1.model }), id: \.model) { entry in
                                if let text = Self.formatRateLimit(entry) {
                                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                                        Text(entry.model)
                                            .font(.caption.monospaced())
                                            .lineLimit(1)
                                            .truncationMode(.middle)
                                        Spacer(minLength: 8)
                                        Text(text)
                                            .font(.caption.monospacedDigit())
                                            .foregroundStyle(.secondary)
                                    }
                                }
                            }
                        }
                        .padding(.top, 4)
                    }
                    .font(.callout)
                }

                if let stop = venice.keyAccountStop {
                    Label(
                        account != nil
                            ? "\(stop.kind.title): \(stop.kind.words) Showing last checked values."
                            : "\(stop.kind.title): \(stop.kind.words)",
                        systemImage: "exclamationmark.triangle.fill"
                    )
                    .symbolRenderingMode(.multicolor)
                    .font(.callout)
                    .fixedSize(horizontal: false, vertical: true)
                }

                if !compact {
                    DisclosureGroup(
                        "On-chain Base holdings (VVV · sVVV · DIEM)",
                        isExpanded: $showOnChainHoldings
                    ) {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("Read-only Base Mainnet balances for any staking address — separate from Venice API daily DIEM credits and Base USDC x402 credit.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)

                            HStack(spacing: 6) {
                                TextField("Base address (0x…)", text: $watchAddressInput)
                                    .font(.caption.monospaced())
                                    .textFieldStyle(.roundedBorder)
                                    .accessibilityLabel("Base staking watch address")
                                Button("Check") {
                                    let trimmed = watchAddressInput.trimmingCharacters(in: .whitespacesAndNewlines)
                                    venice.settings.veniceStakingWatchAddress = trimmed
                                    Task { await venice.refreshOnChainHoldings(address: trimmed) }
                                }
                                .controlSize(.small)
                                .disabled(venice.checkingHoldings || watchAddressInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                            }

                            if let localWallet = venice.presence.address,
                               watchAddressInput.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() != localWallet.lowercased()
                            {
                                Button("Use Cloak Venice Base wallet") {
                                    watchAddressInput = localWallet
                                    venice.settings.veniceStakingWatchAddress = localWallet
                                    Task { await venice.refreshOnChainHoldings(address: localWallet) }
                                }
                                .buttonStyle(.link)
                                .font(.caption)
                            }

                            if venice.checkingHoldings {
                                HStack(spacing: 6) {
                                    ProgressView().controlSize(.mini)
                                    Text(venice.settings.tokenTor ? "Reading Base balances over Tor…" : "Reading Base balances…")
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                            } else if let holdings = venice.onChainHoldings {
                                VStack(alignment: .leading, spacing: 4) {
                                    HStack {
                                        Text("VVV (liquid)")
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                        Spacer()
                                        Text("\(holdings.formattedVVV) VVV")
                                            .font(.caption.weight(.medium))
                                            .monospacedDigit()
                                    }
                                    HStack {
                                        Text("sVVV (staked VVV)")
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                        Spacer()
                                        Text("\(holdings.formattedSVVV) sVVV")
                                            .font(.caption.weight(.medium))
                                            .monospacedDigit()
                                    }
                                    HStack {
                                        Text("DIEM (liquid token)")
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                        Spacer()
                                        Text("\(holdings.formattedDIEM) DIEM")
                                            .font(.caption.weight(.medium))
                                            .monospacedDigit()
                                    }
                                    Text("Base Mainnet · \(holdings.viaTor ? "Tor" : "Direct") · \(Self.freshnessText(checkedAt: holdings.checkedAt, now: now))")
                                        .font(.caption2)
                                        .foregroundStyle(.tertiary)
                                }
                                .padding(.top, 2)
                            }

                            if let err = venice.holdingsError {
                                Label(err, systemImage: "exclamationmark.triangle.fill")
                                    .symbolRenderingMode(.multicolor)
                                    .font(.caption)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        .padding(.top, 4)
                    }
                    .font(.callout)
                    .onAppear {
                        if watchAddressInput.isEmpty {
                            watchAddressInput = venice.settings.veniceStakingWatchAddress
                        }
                    }
                }

                HStack(spacing: 14) {
                    Link("Manage staking", destination: VeniceAccountLinks.staking)
                    Link("Manage API key", destination: VeniceAccountLinks.apiKeys)
                    Link("DIEM calculator", destination: VeniceAccountLinks.diemCalculator)
                    Spacer(minLength: 0)
                }
                .font(.caption)
            } header: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Venice account")
                    Text("Daily inference credit from staked DIEM (separate from on-chain wallets).")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .textCase(nil)
                }
            } footer: {
                if !compact {
                    Text("Staked DIEM refreshes daily credit on your Venice account. To restrict spending to DIEM only, set a $0 USD spending limit on your key at venice.ai/settings/api — Cloak cannot determine from balance checks alone which balance Venice will charge next.")
                        .foregroundStyle(.secondary)
                }
            }
        }
    }

    private func statusPill(for readiness: VeniceMode.AccountReadiness) -> StatusPill {
        switch readiness {
        case .ready:
            StatusPill("Ready", .ready)
        case .zeroCredit:
            StatusPill("No credit", .attention)
        case .expired:
            StatusPill("Key expired", .blocked)
        case .accessDenied:
            StatusPill("Access denied", .blocked)
        case .checkFailed:
            StatusPill("Check failed", .attention)
        case .uncheckedSaved:
            StatusPill("Key saved", .off)
        case .noKey:
            StatusPill("Key missing", .attention)
        case .keychainUnreadable:
            StatusPill("Keychain error", .attention)
        }
    }

    static func formatDIEM(_ value: Decimal) -> String {
        value.formatted(.number.precision(.fractionLength(2...4)))
    }

    static func formatRateLimit(_ limit: VeniceAccount.ModelRateLimit) -> String? {
        var parts: [String] = []
        if let rpm = limit.requestsPerMinute { parts.append("\(formatCompactCount(rpm)) RPM") }
        if let rpd = limit.requestsPerDay { parts.append("\(formatCompactCount(rpd)) RPD") }
        if let tpm = limit.tokensPerMinute { parts.append("\(formatCompactCount(tpm)) TPM") }
        if let tpd = limit.tokensPerDay { parts.append("\(formatCompactCount(tpd)) TPD") }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    static func formatCompactCount(_ n: Int) -> String {
        if n >= 999_950 {
            let m = Double(n) / 1_000_000.0
            let roundedTenths = (m * 10.0).rounded() / 10.0
            return roundedTenths.truncatingRemainder(dividingBy: 1.0) == 0
                ? "\(Int(roundedTenths))M"
                : String(format: "%.1fM", roundedTenths)
        }
        if n >= 1_000 {
            let k = Double(n) / 1_000.0
            let roundedTenths = (k * 10.0).rounded() / 10.0
            return roundedTenths.truncatingRemainder(dividingBy: 1.0) == 0
                ? "\(Int(roundedTenths))K"
                : String(format: "%.1fK", roundedTenths)
        }
        return "\(n)"
    }

    static func freshnessText(checkedAt: Date, now: Date) -> String {
        let elapsed = Int(now.timeIntervalSince(checkedAt))
        if elapsed < 45 {
            return "checked just now"
        }
        if elapsed < 3600 {
            let mins = max(1, elapsed / 60)
            return "checked \(mins)m ago"
        }
        let hours = elapsed / 3600
        if hours < 24 {
            return "checked \(hours)h ago"
        }
        return "checked \(checkedAt.formatted(date: .abbreviated, time: .shortened))"
    }
}
