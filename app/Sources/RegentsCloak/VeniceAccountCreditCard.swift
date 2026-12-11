import CloakChat
import SwiftUI

enum VeniceAccountLinks {
    static let staking = URL(string: "https://venice.ai/token")!
    static let apiKeys = URL(string: "https://venice.ai/settings/api")!
    static let diemCalculator = URL(string: "https://diem-calculator.venice.ai/")!
}

struct VeniceAccountCreditSection: View {
    let venice: VeniceMode; let running: Bool; var compact = false; var activeModelID: String? = nil; var onManage: (() -> Void)? = nil; var embeddedInForm = true
    @State private var showAllRateLimits = false; @State private var showOnChainHoldings = false; @State private var watchAddressInput = ""
    @State private var rateLimitsLimit = 50

    var body: some View {
        TimelineView(.everyMinute) { ctx in
            if embeddedInForm {
                Section { creditBody(now: ctx.date) } header: { sectionHeader } footer: { sectionFooter }
            } else {
                VStack(alignment: .leading, spacing: 8) {
                    sectionHeader.font(.subheadline.weight(.semibold))
                    creditBody(now: ctx.date)
                    sectionFooter.font(.caption).foregroundStyle(.secondary)
                }
                .padding(14)
                .background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75))
            }
        }
    }

    @ViewBuilder private var sectionHeader: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text("Venice account")
            Text("Daily inference credit from staked DIEM (separate from on-chain wallets).").font(.caption).foregroundStyle(.secondary).textCase(nil)
        }
    }
    @ViewBuilder private var sectionFooter: some View {
        if !compact { Text("Staked DIEM refreshes daily credit on your Venice account. To restrict spending to DIEM only, set a $0 USD spending limit on your key at venice.ai/settings/api — Cloak cannot determine from balance checks alone which balance Venice will charge next.").foregroundStyle(.secondary) }
    }

    @ViewBuilder private func infoRow<V: View>(_ title: String, @ViewBuilder value: () -> V) -> some View {
        if embeddedInForm {
            LabeledContent(title, content: value)
        } else {
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    Text(title).foregroundStyle(.secondary).fixedSize(horizontal: true, vertical: false)
                    Spacer(minLength: 8); value().fixedSize(horizontal: true, vertical: false)
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.caption).foregroundStyle(.secondary)
                    value()
                }
            }
        }
    }

    @ViewBuilder private func creditBody(now: Date) -> some View {
        let readiness = venice.accountReadiness(at: now), account = venice.keyAccount
                let statusSide = HStack(alignment: .firstTextBaseline, spacing: 8) {
                    statusPill(for: readiness).fixedSize()
                    if venice.checkingKeyAccount { ProgressView().controlSize(.mini); Text("Checking…").font(.caption).foregroundStyle(.secondary).lineLimit(1) }
                    else if let checkedAt = account?.checkedAt { Text(Self.freshnessText(checkedAt: checkedAt, now: now)).font(.caption).foregroundStyle(.secondary).lineLimit(1) }
                    else if case .uncheckedSaved = readiness { Text(running ? "Not checked yet" : "Start Tor or turn Tor off to check").font(.caption).foregroundStyle(.secondary).lineLimit(1) }
                }
                let actionSide = HStack(spacing: 6) {
                    if !running { TorControlButton() }
                    if let onManage { Button("Manage…", action: onManage).controlSize(.small).fixedSize() }
                    if running { Button { Task { await venice.refreshKeyAccount() } } label: { Label("Refresh", systemImage: "arrow.clockwise") }.controlSize(.small).fixedSize().disabled(venice.checkingKeyAccount) }
                }
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) { statusSide.fixedSize(horizontal: true, vertical: false); Spacer(minLength: 8); actionSide.fixedSize(horizontal: true, vertical: false) }
                    VStack(alignment: .leading, spacing: 6) { statusSide; HStack { Spacer(minLength: 0); actionSide } }
                }.padding(.vertical, 1)

                infoRow("DIEM credits available") {
                    if let diem = account?.diem {
                        let main = Text("\(Self.formatDIEM(diem)) DIEM").font(.title3.weight(.semibold)).monospacedDigit().lineLimit(1).minimumScaleFactor(0.8)
                        let sub = diem > 0 ? Text("(\(diem.formatted(.currency(code: "USD"))) daily credit)").font(.caption).foregroundStyle(.secondary).monospacedDigit().lineLimit(1) : nil
                        ViewThatFits(in: .horizontal) {
                            HStack(alignment: .firstTextBaseline, spacing: 6) { main.fixedSize(horizontal: true, vertical: false); if let sub { sub.fixedSize(horizontal: true, vertical: false) } }
                            VStack(alignment: .trailing, spacing: 2) { main; if let sub { sub } }
                        }
                    } else { Text("—").foregroundStyle(.secondary) }
                }
                if let epoch = account?.nextEpochBegins, let txt = account?.nextRefreshText(now: now) {
                    infoRow("Next refresh") { Text(txt).monospacedDigit().foregroundStyle(.secondary).help("Next daily credit epoch: \(epoch.formatted(date: .abbreviated, time: .shortened))") }
                }
                infoRow("USD credits") {
                    if let usd = account?.usd { Text(usd.formatted(.currency(code: "USD"))).monospacedDigit().lineLimit(1) } else { Text("—").foregroundStyle(.secondary) }
                }
                if let b = account?.bundledCredits { infoRow("Bundled credits") { Text(b.formatted(.currency(code: "USD"))).monospacedDigit().lineLimit(1) } }
                if let exp = account?.keyExpiration {
                    let expired = exp <= now, soon = !expired && exp.timeIntervalSince(now) <= 7 * 86_400
                    infoRow("Key expiry") {
                        HStack(spacing: 6) {
                            Text(exp.formatted(date: .abbreviated, time: .shortened)).monospacedDigit().foregroundStyle(expired ? .red : (soon ? .orange : .secondary)).lineLimit(1)
                            if expired { StatusPill("Expired", .blocked).fixedSize() } else if soon { StatusPill("Soon", .attention).fixedSize() }
                        }
                    }
                }
                if let activeID = activeModelID, let m = account?.rateLimits.first(where: { $0.model == activeID }), let s = Self.formatRateLimit(m) {
                    infoRow("Model rate limit") { Text(s).font(.callout).monospacedDigit().foregroundStyle(.secondary) }
                }
                if !compact, let limits = account?.rateLimits, !limits.isEmpty {
                    let sortedLimits = limits.sorted { $0.model < $1.model }
                    let shown = Array(sortedLimits.prefix(rateLimitsLimit)), rem = sortedLimits.count - shown.count
                    DisclosureGroup("Model rate limits (\(limits.count.formatted()))", isExpanded: $showAllRateLimits) {
                        LazyVStack(alignment: .leading, spacing: 6) {
                            ForEach(shown, id: \.model) { e in
                                if let t = Self.formatRateLimit(e) {
                                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                                        Text(e.model).font(.caption.monospaced()).lineLimit(1).truncationMode(.middle).help(e.model)
                                        Spacer(minLength: 8)
                                        Text(t).font(.caption.monospacedDigit()).foregroundStyle(.secondary).fixedSize(horizontal: true, vertical: false)
                                    }
                                }
                            }
                            if rem > 0 {
                                Button("Show \(min(50, rem)) more (\(rem.formatted()) remaining)") { rateLimitsLimit += 50 }
                                    .buttonStyle(.cloakPush).controlSize(.small).frame(maxWidth: .infinity)
                            }
                        }.padding(.top, 4)
                    }.font(.callout)
                }
                if let stop = venice.keyAccountStop {
                    Label("\(stop.kind.title): \(stop.kind.words)\(account != nil ? " Showing last checked values." : "")", systemImage: "exclamationmark.triangle.fill")
                        .symbolRenderingMode(.multicolor).font(.callout).fixedSize(horizontal: false, vertical: true)
                }
                if !compact { onChainHoldingsDisclosure(now: now) }
                TMFlowLayout(spacing: 12) {
                    Link("Manage staking", destination: VeniceAccountLinks.staking)
                    Link("Manage API key", destination: VeniceAccountLinks.apiKeys)
                    Link("DIEM calculator", destination: VeniceAccountLinks.diemCalculator)
                }.font(.caption)
    }

    private func onChainHoldingsDisclosure(now: Date) -> some View {
        DisclosureGroup("On-chain Base holdings (VVV · sVVV · DIEM)", isExpanded: $showOnChainHoldings) {
            VStack(alignment: .leading, spacing: 8) {
                Text("Read-only Base Mainnet balances for any staking address — separate from Venice API daily DIEM credits and Base USDC x402 credit.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 6) {
                    TextField("Base address (0x…)", text: $watchAddressInput, prompt: Text("Base address (0x…)")).labelsHidden().font(.caption.monospaced()).textFieldStyle(.roundedBorder).accessibilityLabel("Base staking watch address")
                    Button("Check") {
                        let t = watchAddressInput.trimmingCharacters(in: .whitespacesAndNewlines)
                        venice.settings.veniceStakingWatchAddress = t; Task { await venice.refreshOnChainHoldings(address: t) }
                    }.controlSize(.small).fixedSize().disabled(venice.checkingHoldings || watchAddressInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                if let local = venice.presence.address, watchAddressInput.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() != local.lowercased() {
                    Button("Use Cloak Venice Base wallet") {
                        watchAddressInput = local; venice.settings.veniceStakingWatchAddress = local; Task { await venice.refreshOnChainHoldings(address: local) }
                    }.buttonStyle(.link).font(.caption)
                }
                if venice.checkingHoldings {
                    HStack(spacing: 6) { ProgressView().controlSize(.mini); Text(venice.settings.tokenTor ? "Reading Base balances over Tor…" : "Reading Base balances…").font(.caption).foregroundStyle(.secondary) }
                } else if let h = venice.onChainHoldings {
                    VStack(alignment: .leading, spacing: 4) {
                        KeyValueRow("VVV (liquid)", value: "\(h.formattedVVV) VVV").monospacedDigit()
                        KeyValueRow("sVVV (staked VVV)", value: "\(h.formattedSVVV) sVVV").monospacedDigit()
                        KeyValueRow("DIEM (liquid token)", value: "\(h.formattedDIEM) DIEM").monospacedDigit()
                        Text("Base Mainnet · \(h.viaTor ? "Tor" : "Direct") · \(Self.freshnessText(checkedAt: h.checkedAt, now: now))").font(.caption2).foregroundStyle(.tertiary)
                    }.padding(.top, 2)
                }
                if let err = venice.holdingsError { Label(err, systemImage: "exclamationmark.triangle.fill").symbolRenderingMode(.multicolor).font(.caption).fixedSize(horizontal: false, vertical: true) }
            }.padding(.top, 4)
        }.font(.callout).onAppear { if watchAddressInput.isEmpty { watchAddressInput = venice.settings.veniceStakingWatchAddress } }
    }

    private func statusPill(for r: VeniceMode.AccountReadiness) -> StatusPill {
        switch r {
        case .ready: StatusPill("Ready", .ready); case .zeroCredit: StatusPill("No credit", .attention)
        case .expired: StatusPill("Key expired", .blocked); case .accessDenied: StatusPill("Access denied", .blocked)
        case .checkFailed: StatusPill("Check failed", .attention); case .uncheckedSaved: StatusPill("Key saved", .off)
        case .noKey: StatusPill("Key missing", .attention); case .keychainUnreadable: StatusPill("Keychain error", .attention)
        }
    }

    static func formatDIEM(_ value: Decimal) -> String { value.formatted(.number.precision(.fractionLength(2...4))) }
    static func formatRateLimit(_ limit: VeniceAccount.ModelRateLimit) -> String? {
        let p = [limit.requestsPerMinute.map { "\(formatCompactCount($0)) RPM" }, limit.requestsPerDay.map { "\(formatCompactCount($0)) RPD" },
                 limit.tokensPerMinute.map { "\(formatCompactCount($0)) TPM" }, limit.tokensPerDay.map { "\(formatCompactCount($0)) TPD" }].compactMap { $0 }
        return p.isEmpty ? nil : p.joined(separator: " · ")
    }
    static func formatCompactCount(_ n: Int) -> String {
        func fmt(_ v: Double, _ suffix: String) -> String { let r = (v * 10).rounded() / 10; return r.truncatingRemainder(dividingBy: 1) == 0 ? "\(Int(r))\(suffix)" : String(format: "%.1f\(suffix)", r) }
        if n >= 999_950 { return fmt(Double(n) / 1_000_000, "M") }
        return n >= 1_000 ? fmt(Double(n) / 1_000, "K") : "\(n)"
    }
    static func freshnessText(checkedAt: Date, now: Date) -> String {
        let e = Int(now.timeIntervalSince(checkedAt))
        if e < 45 { return "checked just now" }
        if e < 3600 { return "checked \(max(1, e / 60))m ago" }
        return e / 3600 < 24 ? "checked \(e / 3600)h ago" : "checked \(checkedAt.formatted(date: .abbreviated, time: .shortened))"
    }
}
