import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

private struct ZcashFlow: SwiftUI.Layout {
    var spacing: CGFloat = 8; var rowSpacing: CGFloat = 6
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxW = proposal.width ?? .infinity; var x: CGFloat = 0, y: CGFloat = 0, rowH: CGFloat = 0, usedW: CGFloat = 0
        for v in subviews {
            let s = v.sizeThatFits(.init(width: maxW.isFinite ? maxW : nil, height: nil)), w = maxW.isFinite ? min(s.width, maxW) : s.width
            if x > 0 && x + spacing + w > maxW { y += rowH + rowSpacing; x = 0; rowH = 0 }
            x += (x == 0 ? 0 : spacing) + w; usedW = max(usedW, x); rowH = max(rowH, s.height)
        }
        return CGSize(width: maxW.isFinite ? min(usedW, maxW) : usedW, height: y + rowH)
    }
    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let maxW = bounds.width; var x: CGFloat = 0, y: CGFloat = 0, rowH: CGFloat = 0
        for v in subviews {
            let s = v.sizeThatFits(.init(width: maxW, height: nil)), w = min(s.width, maxW)
            if x > 0 && x + spacing + w > maxW { y += rowH + rowSpacing; x = 0; rowH = 0 }
            let dx = x == 0 ? 0 : spacing; v.place(at: CGPoint(x: bounds.minX + x + dx, y: bounds.minY + y), proposal: .init(width: w, height: s.height)); x += dx + w; rowH = max(rowH, s.height)
        }
    }
}
private func zcashEndpointText(_ ep: ShieldedWalletEndpoint) -> String { "\(ep.host):\(String(ep.port))" }
private func zcashHumanToken(_ raw: String) -> String {
    let l = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    switch l {
    case "confirmed": return "Confirmed"; case "pending": return "Pending"; case "pending_confirmation": return "Pending confirmation"; case "expired": return "Expired"; case "orchard": return "Orchard"; case "sapling": return "Sapling"; case "p2sh": return "P2SH"
    default: return l.replacingOccurrences(of: "_", with: " ").replacingOccurrences(of: "-", with: " ").split(separator: " ").enumerated().map { i, w in w == "p2sh" ? "P2SH" : (w == "nu7" ? "NU7" : (i == 0 ? w.prefix(1).uppercased() + w.dropFirst() : String(w))) }.joined(separator: " ")
    }
}
private enum ZcashBirthdayInput { case valid(UInt64?), invalid(String) }
private func zcashParseBirthday(_ raw: String) -> ZcashBirthdayInput {
    let c = raw.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: ",", with: "").replacingOccurrences(of: " ", with: "")
    if c.isEmpty { return .valid(nil) }
    guard c.utf8.allSatisfy({ (48...57).contains($0) }), let v = UInt64(c) else { return .invalid("Birthday height must be a whole non-negative block number (digits only).") }
    return .valid(v)
}

private let zcashReleasesFallbackURL = URL(string: "https://github.com/regents-ai/cloak/releases")!

private struct ZcashRuntimePackInstallView: View {
    @Bindable var wallet: ZcashWallet
    var purpose: String = "creating, restoring, or unlocking a Zcash wallet"
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    var previewPack: Manifest.RuntimePack? = nil
    var previewState: RuntimePackManager.PackState? = nil
    #endif

    var body: some View {
        let pack: Manifest.RuntimePack? = {
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            if let previewPack { return previewPack }
            #endif
            return Launch.supervisor.manifest.pack(.zcash)
        }()
        let packState: RuntimePackManager.PackState = {
            #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
            if let previewState { return previewState }
            #endif
            return Launch.supervisor.runtimePacks.state(for: .zcash)
        }()
        let sourceURL = pack?.archiveURL ?? zcashReleasesFallbackURL
        let routeLabel = wallet.transportDecision == .directClearnetOptIn ? "Direct (no Tor)" : "over Tor"

        VStack(alignment: .leading, spacing: 10) {
            if let pack {
                let sizeText = CloakByteFormat.string(pack.archiveSize)
                Text("Download the SHA-256-verified Zcash runtime pack (\(pack.id.rawValue), \(sizeText)) before \(purpose).")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                DownloadSourceLink(url: sourceURL)
                if case .downloading(let done, let total) = packState, total > 0 {
                    let clampedDone = min(max(Int64(0), done), total)
                    let pct = Int((Double(clampedDone) / Double(total) * 100).rounded())
                    let progressLabel = Text("Downloading \(CloakByteFormat.string(clampedDone)) / \(CloakByteFormat.string(total)) (\(pct)%) \(routeLabel)…").font(.caption).monospacedDigit().foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    let cancelBtn = Button("Cancel Download") { Launch.supervisor.runtimePacks.cancel(.zcash) }.controlSize(.small).fixedSize()
                    VStack(alignment: .leading, spacing: 4) {
                        ProgressView(value: Double(clampedDone), total: Double(total)).controlSize(.small).accessibilityLabel("Zcash runtime pack download")
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 8) { progressLabel.frame(minWidth: 140, idealWidth: 200, maxWidth: .infinity, alignment: .leading); cancelBtn }
                            VStack(alignment: .leading, spacing: 6) { progressLabel; HStack { Spacer(minLength: 0); cancelBtn } }
                        }
                    }
                } else if case .extracting = packState {
                    let extractLabel = HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Verifying SHA-256 and unpacking Zcash runtime…").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                    let cancelBtn = Button("Cancel Download") { Launch.supervisor.runtimePacks.cancel(.zcash) }.controlSize(.small).fixedSize()
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 8) { extractLabel.frame(minWidth: 140, idealWidth: 200, maxWidth: .infinity, alignment: .leading); cancelBtn }
                        VStack(alignment: .leading, spacing: 6) { extractLabel; HStack { Spacer(minLength: 0); cancelBtn } }
                    }
                } else if wallet.busy {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text(wallet.torBootstrapping ? "Starting isolated Tor circuit before download…" : "Preparing verified download \(routeLabel)…").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                } else {
                    if case .failed(let msg) = packState {
                        Text(msg).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                    } else if let err = wallet.lastError {
                        Text(err).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                    }
                    if !wallet.online {
                        InlineNoticeBanner("Local only blocks downloading the Zcash runtime pack. Switch Connections to Anon only or All modes to download over Tor.", title: "Offline (Local Only)", tone: .off, symbol: "lock.fill")
                    }
                    let dlLabel: String = {
                        if case .stalePin = packState { return "Update \(sizeText) \(routeLabel)" }
                        if case .failed = packState { return "Retry Download (\(sizeText))" }
                        return "Download \(sizeText) \(routeLabel)"
                    }()
                    ZcashFlow(spacing: 8, rowSpacing: 6) {
                        Button(dlLabel) {
                            Task { await wallet.installRuntimePack() }
                        }
                        .buttonStyle(.cloakProminent).controlSize(.regular).disabled(!wallet.online || wallet.busy)
                    }
                }
            } else {
                InlineNoticeBanner(
                    "This Cloak build does not include a downloadable Zcash runtime pack (anon_funds_zcash) in its manifest yet. Install a release with the Zcash runtime pack from GitHub before \(purpose).",
                    title: "Zcash Runtime Pack Unavailable in This Build",
                    tone: .attention,
                    symbol: "exclamationmark.triangle.fill"
                )
                DownloadSourceLink(url: sourceURL)
            }
        }
    }
}

struct ZcashWalletView: View {
    private enum ActiveSheet: Identifiable {
        case create, restore, send, endpoints, recovery, guide, revealedSeed(ZcashSeedRecord)
        var id: String { switch self { case .create: "create"; case .restore: "restore"; case .send: "send"; case .endpoints: "endpoints"; case .recovery: "recovery"; case .guide: "guide"; case .revealedSeed: "revealedSeed" } }
    }
    @Bindable var wallet: ZcashWallet = .shared
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    var previewWallet: ZcashWallet? = nil
    private var activeWallet: ZcashWallet { previewWallet ?? (wallet === ZcashWallet.shared ? (BreakUIStore.shared.zcashWallet ?? wallet) : wallet) }
    #else
    private var activeWallet: ZcashWallet { wallet }
    #endif
    @State private var activeSheet: ActiveSheet?; @State private var expandedMemos: Set<String> = []; @State private var historyLimit = 50
    @State private var showAllPendingTxids = false; @State private var confirmForget = false; @State private var confirmDisableTor = false; @State private var confirmTestnetFaucet = false

    var body: some View {
        let wallet = activeWallet, pack = Launch.supervisor.manifest.pack(.zcash), packState = Launch.supervisor.runtimePacks.state(for: .zcash), helperMissing = !wallet.hasLocalHelperBinary, packUnavailable = helperMissing && pack == nil
        Form {
            Section {
                ViewThatFits(in: .horizontal) { HStack(spacing: 8) { statusPills(wallet); Spacer(minLength: 8); headerActions(wallet) }; ZcashFlow(spacing: 6, rowSpacing: 6) { statusPills(wallet); headerActions(wallet) } }
                Text("Shielded-only Zcash on Testnet Beta with isolated 24-word custody and Tor-first routing. Mainnet stays locked until Phase 4 audit.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if !wallet.online { Section { InlineNoticeBanner("Local only blocks Zcash network access. Saved SQLCipher balances stay readable offline; switch Connections to Anon only or All modes to sync or send.", title: "Offline (Local Only)", tone: .off, symbol: "lock.fill") } }
            if helperMissing || packState.isBusy {
                Section("Step 1 · Zcash Runtime Pack (anon_funds_zcash)") {
                    ZcashRuntimePackInstallView(wallet: wallet)
                }
            }
            if let err = wallet.lastError { Section { ShieldedWalletProblemText(message: err) } }
            if let notice = wallet.lastBroadcastNotice { Section { InlineNoticeBanner(notice, tone: .ready, onDismiss: { wallet.clearBroadcastNotice() }) } }
            if case .networkDisagreement(let detail) = wallet.state { Section { InlineNoticeBanner("The configured Zcash server disagreed with expected chain state (\(detail)). Verify your endpoint in Transport & Server before retrying.", title: "Network Disagreement", tone: .attention, symbol: "exclamationmark.triangle.fill") } }
            if case .migrationRequired(let detail) = wallet.state { Section { InlineNoticeBanner("Local Zcash vault requires migration before continuing: \(detail)", title: "Migration Required", tone: .attention, symbol: "arrow.triangle.2.circlepath.circle.fill") } }
            if case .outcomeUnknown(let txids) = wallet.state {
                let n = txids.count, visible = showAllPendingTxids ? txids : Array(txids.prefix(3))
                Section("Post-Broadcast Reconciliation Required") {
                    InlineNoticeBanner("\(n == 1 ? "1 signed transaction was" : "\(n.formatted()) signed transactions were") persisted locally, but chain confirmation is unknown. Reconcile before sending again to prevent accidental double-spends.", title: n == 1 ? "Check pending transaction before retrying" : "Check \(n.formatted()) pending transactions before retrying", tone: .attention, symbol: "exclamationmark.triangle.fill")
                    Button(wallet.busy ? "Reconciling…" : "Reconcile Pending (\(n.formatted()))") { Task { await wallet.reconcilePending() } }.buttonStyle(.cloakProminent).disabled(!wallet.online || wallet.busy)
                    ForEach(visible, id: \.self) { txid in HStack(spacing: 8) { Text(verbatim: txid).font(.caption2.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle); Spacer(minLength: 4); ShieldedCopyButton(text: txid, sensitive: false, accessibilityCopyLabel: "Copy pending transaction ID") } }
                    if n > 3 { Button(showAllPendingTxids ? "Show fewer pending IDs" : "Show all \(n.formatted()) pending IDs") { showAllPendingTxids.toggle() }.buttonStyle(.borderless).font(.caption) }
                }
            }
            if !wallet.hasWallet { onboardingSection(packUnavailable: packUnavailable, helperMissing: helperMissing) } else if wallet.opened == nil { lockedSection(packUnavailable: packUnavailable, helperMissing: helperMissing) } else { balanceSection; receiveSection; historySection; privacySection; recoverySection }
        }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
        .task { Launch.supervisor.runtimePacks.refreshAsync() }
        .onChange(of: wallet.opened?.walletId) { _, _ in historyLimit = 50; showAllPendingTxids = false }
        .sheet(item: $activeSheet) { sheet in
            switch sheet {
            case .create: ZcashCreateSheet(wallet: wallet); case .restore: ZcashRestoreSheet(wallet: wallet); case .send: ZcashSendSheet(wallet: wallet)
            case .endpoints: ZcashEndpointSheet(wallet: wallet); case .recovery: ZcashRecoveryExportSheet(wallet: wallet); case .guide: ZcashGuideSheet()
            case .revealedSeed(let record): ZcashRevealedSeedSheet(record: record) { activeSheet = nil }
            }
        }
    }

    private var stateColor: Color { switch activeWallet.state { case .ready: .green; case .synchronizing, .pendingIncoming, .pendingOutgoing: .blue; case .outcomeUnknown, .migrationRequired, .networkDisagreement: .orange; case .locked, .offline: .gray } }
    private var hasUnknownOutcome: Bool { if case .outcomeUnknown = activeWallet.state { return true }; return false }
    @ViewBuilder private func statusPills(_ wallet: ZcashWallet) -> some View {
        ShieldedWalletPill(words: "Zcash Testnet Beta", color: .purple, flexible: true); ShieldedWalletPill(words: wallet.state.label, color: stateColor, flexible: true)
        if !(wallet.state == .offline && wallet.transportDecision == .offline) { transportPill }
    }
    @ViewBuilder private func headerActions(_ wallet: ZcashWallet) -> some View {
        Button("How it works…") { activeSheet = .guide }.controlSize(.small)
        if wallet.hasWallet && wallet.opened != nil { Button("Lock") { wallet.lock() }.controlSize(.small) }
    }
    @ViewBuilder private var transportPill: some View {
        switch activeWallet.transportDecision { case .offline: ShieldedWalletPill(words: "Offline", color: .gray, flexible: true); case .directClearnetOptIn: ShieldedWalletPill(words: "Direct · no Tor", color: .orange, flexible: true); case .torRequired: ShieldedWalletPill(words: activeWallet.torBootstrapping ? "Tor connecting…" : "Tor", color: .blue, flexible: true) }
    }
    @ViewBuilder private func onboardingSection(packUnavailable: Bool, helperMissing: Bool) -> some View {
        let wallet = activeWallet, blocked = packUnavailable || (helperMissing && !wallet.online)
        Section {
            VStack(spacing: 14) {
                Image(systemName: "shield.lefthalf.filled").font(.system(size: 32)).foregroundStyle(.tint).accessibilityHidden(true)
                VStack(spacing: 4) { Text("Shielded Zcash (ZEC) Wallet").font(.headline); Text("Hold and send Zcash privately over Tor using shielded-only Unified Addresses.").font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center) }
                VStack(alignment: .leading, spacing: 6) {
                    Label("Shielded-only Unified Addresses (Orchard) — never exposes a transparent t-address.", systemImage: "checkmark.shield")
                    Label("Dedicated 24-word ZIP-32 seed & encrypted SQLCipher database — isolated from 12-word EVM phrases and .cloakvault v1.", systemImage: "key.fill")
                    Label("Tor-first single-endpoint routing with inert plain-text memos never sent to Chat or MCP.", systemImage: "network.badge.shield.half.filled")
                }.font(.caption).foregroundStyle(.secondary).padding(12).frame(maxWidth: 460, alignment: .leading).background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                ZcashFlow(spacing: 10, rowSpacing: 8) {
                    Button("Create 24-word Wallet") { activeSheet = .create }.buttonStyle(.cloakProminent)
                    Button("Restore 24-word Seed…") { activeSheet = .restore }.buttonStyle(.cloakPush)
                }.controlSize(.large).disabled(blocked).tip(packUnavailable ? "Zcash runtime pack (anon_funds_zcash) is not available in this build's manifest." : (blocked ? "Switch Connections out of Local only to download the Zcash runtime pack first." : (helperMissing ? "Downloads and verifies the Zcash runtime pack before generating your 24-word seed." : "")))
            }.frame(maxWidth: .infinity).padding(.vertical, 18)
        }
    }
    @ViewBuilder private func lockedSection(packUnavailable: Bool, helperMissing: Bool) -> some View {
        let wallet = activeWallet, blocked = wallet.busy || packUnavailable || (helperMissing && !wallet.online)
        Section {
            VStack(spacing: 12) {
                Image(systemName: "lock.fill").font(.system(size: 28)).foregroundStyle(.tint).accessibilityHidden(true); Text("Zcash Wallet Locked").font(.headline)
                Text("Unlock your local SQLCipher vault to view shielded balances, receive addresses, and activity.").font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center)
                Button(wallet.busy ? (helperMissing ? "Downloading Runtime…" : "Unlocking…") : (helperMissing ? "Download Runtime & Unlock" : "Unlock Wallet")) {
                    Task {
                        do {
                            if !wallet.hasLocalHelperBinary { await wallet.installRuntimePack() }
                            guard wallet.hasLocalHelperBinary else { return }
                            try await wallet.unlock()
                        } catch { wallet.lastError = error.localizedDescription }
                    }
                }.buttonStyle(.cloakProminent).controlSize(.large).disabled(blocked)
                    .tip(packUnavailable ? "Zcash runtime pack (anon_funds_zcash) is not available in this build's manifest." : ((helperMissing && !wallet.online) ? "Switch Connections out of Local only to download the Zcash runtime pack." : ""))
            }.frame(maxWidth: .infinity).padding(.vertical, 18)
        }
    }
    @ViewBuilder private var balanceSection: some View {
        let wallet = activeWallet, b = wallet.balances, avail = b?.availableZatoshis ?? 0, total = b?.totalZatoshis ?? 0, pend = b?.pendingZatoshis ?? 0, locked = b?.lockedZatoshis ?? 0
        Section("Shielded Balance") {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) { Text("Spendable").font(.caption.weight(.medium)).foregroundStyle(.secondary); InfoButton("Exact zatoshis", note: "All Zcash balances, sends, and fees use exact integer zatoshis (1 ZEC = 100,000,000 zatoshis) with zero floating-point rounding.") }
                Text(ZcashZatoshis.format(avail)).font(.largeTitle.weight(.semibold)).fontDesign(.rounded).monospacedDigit().lineLimit(1).minimumScaleFactor(0.55).privacySensitive()
                ZcashFlow(spacing: 12, rowSpacing: 4) {
                    Text("Total \(ZcashZatoshis.format(total))").foregroundStyle(.secondary)
                    if pend > 0 { HStack(spacing: 4) { Circle().fill(.orange).frame(width: 6, height: 6); Text("Pending \(ZcashZatoshis.format(pend))") }.foregroundStyle(.orange) }
                    if locked > 0 { Text("Locked \(ZcashZatoshis.format(locked))").foregroundStyle(.secondary) }
                }.font(.caption).monospacedDigit()
                if let s = wallet.syncState, s.chainTipHeight > 0 {
                    let tip = max(s.syncedHeight, s.chainTipHeight), pct = min(1.0, max(0.0, Double(s.syncedHeight) / Double(tip)))
                    VStack(alignment: .leading, spacing: 3) { if case .synchronizing = wallet.state { ProgressView(value: pct).progressViewStyle(.linear) }; Text("Synced height \(s.syncedHeight.formatted()) / \(tip.formatted()) (\(Int((pct * 100).rounded()))%)").font(.caption2).monospacedDigit().foregroundStyle(.secondary) }
                } else { Text("Not synced yet — click Sync to scan shielded blocks over Tor.").font(.caption2).foregroundStyle(.secondary) }
            }.padding(.vertical, 2)
            ZcashFlow(spacing: 10, rowSpacing: 8) {
                Button { activeSheet = .send } label: { Label("Send ZEC", systemImage: "paperplane.fill") }.buttonStyle(.cloakProminent).disabled(!wallet.online || hasUnknownOutcome).tip(hasUnknownOutcome ? "Reconcile pending broadcast before sending again." : (!wallet.online ? "Switch Connections out of Local only to send." : ""))
                if case .synchronizing = wallet.state { HStack(spacing: 6) { ProgressView().controlSize(.small); Button("Pause Sync") { Task { await wallet.pauseSync() } } } }
                else { Button { Task { await wallet.startSync() } } label: { Label("Sync", systemImage: "arrow.clockwise") }.disabled(!wallet.online) }
                if wallet.network == .testnet && total == 0 && pend == 0 && (wallet.receiveAddress?.unifiedAddress ?? wallet.opened?.unifiedAddress) != nil {
                    Button { confirmTestnetFaucet = true } label: { Label("Get Testnet ZEC", systemImage: "drop.fill") }.controlSize(.small)
                        .tip("Copies your shielded Unified Address and opens the public Zcash Testnet faucet in your browser.")
                }
            }
            .alert("Open Zcash Testnet Faucet?", isPresented: $confirmTestnetFaucet) {
                Button("Copy Address & Open Faucet") {
                    if let ua = wallet.receiveAddress?.unifiedAddress ?? wallet.opened?.unifiedAddress { ShieldedWalletClipboard.shared.copy(ua, sensitive: false) }
                    if let url = URL(string: "https://faucet.testnet.z.cash") { NSWorkspace.shared.open(url) }
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("Cloak will copy your shielded Testnet Unified Address and open https://faucet.testnet.z.cash in your browser. External faucets can observe your IP unless opened over Tor Browser.")
            }
        }
    }
    @ViewBuilder private var receiveSection: some View {
        let wallet = activeWallet
        if let ua = wallet.receiveAddress?.unifiedAddress ?? wallet.opened?.unifiedAddress {
            let rs = wallet.receiveAddress?.receivers ?? [], rLabel = rs.isEmpty ? "Shielded Unified Address" : rs.map(zcashHumanToken).joined(separator: " · ")
            let qr = Group { if let cg = QRCode.image(for: ua) { Image(decorative: cg, scale: 1).interpolation(.none).resizable().frame(width: 104, height: 104).padding(8).background(Color.white, in: RoundedRectangle(cornerRadius: 10, style: .continuous)).overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75)) } }
            let detail = VStack(alignment: .leading, spacing: 7) {
                HStack(spacing: 6) { ShieldedWalletPill(words: rLabel, color: .purple, flexible: true); InfoButton("Shielded-only address", note: "Unified Addresses issued by Cloak contain shielded receivers only and never include a transparent t-address.") }
                Text(verbatim: ua).font(.caption.monospaced()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                ZcashFlow(spacing: 8, rowSpacing: 6) { ShieldedCopyButton(text: ua, sensitive: false, label: "Copy address"); Button { Task { await wallet.generateFreshReceiveAddress() } } label: { Label("New address", systemImage: "arrow.triangle.2.circlepath") }.controlSize(.small).tip("Derive a fresh diversified shielded Unified Address from your Zcash account.") }
            }
            Section("Receive (Shielded-Only)") { ViewThatFits(in: .horizontal) { HStack(alignment: .top, spacing: 14) { qr; detail.frame(minWidth: 260, maxWidth: .infinity, alignment: .leading) }; VStack(alignment: .leading, spacing: 10) { qr; detail } }.padding(.vertical, 2) }
        }
    }
    @ViewBuilder private var historySection: some View {
        let wallet = activeWallet
        Section("Shielded Activity") {
            if wallet.history.isEmpty {
                VStack(alignment: .leading, spacing: 4) { Text("No shielded Zcash transactions synced yet.").font(.callout).foregroundStyle(.secondary); Text("Share your shielded Unified Address above to receive Testnet ZEC, then click Sync.").font(.caption).foregroundStyle(.tertiary) }.padding(.vertical, 4)
            } else {
                let shown = Array(wallet.history.prefix(historyLimit)), rem = wallet.history.count - shown.count
                ForEach(shown) { item in
                    let isIn = item.direction.lowercased() == "incoming" || item.direction.lowercased() == "received", expanded = expandedMemos.contains(item.id)
                    let trimmedMemo = item.memoUntrusted?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "", longMemo = trimmedMemo.count > 55 || (item.memoUntrusted?.contains("\n") ?? false)
                    let amt = Text("\(isIn ? "+" : "−")\(ZcashZatoshis.format(item.amountZatoshis))").monospacedDigit().fontWeight(.semibold).privacySensitive()
                    let dir = HStack(spacing: 5) { Image(systemName: isIn ? "arrow.down.left.circle.fill" : "arrow.up.right.circle.fill").foregroundStyle(isIn ? .green : .secondary).accessibilityHidden(true); Text(item.direction.capitalized).fontWeight(.medium) }
                    let stPill = ShieldedWalletPill(words: zcashHumanToken(item.status), color: item.status == "confirmed" ? .green : .orange, flexible: true)
                    let pPill = item.pool.flatMap { $0.isEmpty ? nil : ShieldedWalletPill(words: zcashHumanToken($0), color: .secondary, flexible: true) }
                    let txRow = HStack(spacing: 6) { Text(verbatim: item.txid).font(.caption2.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle); ShieldedCopyButton(text: item.txid, sensitive: false, accessibilityCopyLabel: "Copy transaction ID") }
                    VStack(alignment: .leading, spacing: 5) {
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 8) { dir; stPill; pPill; Spacer(minLength: 8); amt }
                            VStack(alignment: .leading, spacing: 4) { ZcashFlow(spacing: 6, rowSpacing: 4) { dir; stPill; pPill }; amt }
                        }
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 8) { txRow; Spacer(minLength: 8); if let h = item.height { Text("Block \(h.formatted())").font(.caption2).monospacedDigit().foregroundStyle(.tertiary) }; if let fee = item.feeZatoshis, fee > 0 { Text("Fee \(ZcashZatoshis.format(fee))").font(.caption2).monospacedDigit().foregroundStyle(.tertiary) } }
                            VStack(alignment: .leading, spacing: 3) { txRow; ZcashFlow(spacing: 10, rowSpacing: 2) { if let h = item.height { Text("Block \(h.formatted())").font(.caption2).monospacedDigit().foregroundStyle(.tertiary) }; if let fee = item.feeZatoshis, fee > 0 { Text("Fee \(ZcashZatoshis.format(fee))").font(.caption2).monospacedDigit().foregroundStyle(.tertiary) } } }
                        }
                        if let memo = item.memoUntrusted, !trimmedMemo.isEmpty {
                            VStack(alignment: .leading, spacing: 3) {
                                Text("Untrusted memo · plain text only · never sent to Chat or MCP").font(.caption2).foregroundStyle(.secondary)
                                Text(verbatim: memo).font(.caption.monospaced()).lineLimit(expanded ? nil : 3).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                                if longMemo { Button(expanded ? "Show less" : "Show full memo") { if expanded { expandedMemos.remove(item.id) } else { expandedMemos.insert(item.id) } }.buttonStyle(.borderless).font(.caption2) }
                            }.padding(7).frame(maxWidth: .infinity, alignment: .leading).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                        }
                    }.padding(.vertical, 3)
                }
                if rem > 0 { Button("Show \(min(50, rem)) more (\(rem.formatted()) remaining)") { historyLimit += 50 }.buttonStyle(.cloakPush).controlSize(.small).frame(maxWidth: .infinity) }
            }
        }
    }
    @ViewBuilder private var privacySection: some View {
        let wallet = activeWallet, epText = wallet.activeEndpoint.map(zcashEndpointText) ?? "Invalid"
        let torOn = Binding(get: { !wallet.allowDirectWithoutTor }, set: { on in if on { wallet.allowDirectWithoutTor = false } else { confirmDisableTor = true } })
        let epCtl = HStack(spacing: 8) { Text(verbatim: epText).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).help(epText); Button("Configure…") { activeSheet = .endpoints }.controlSize(.small) }
        Section {
            ViewThatFits(in: .horizontal) { LabeledContent("lightwalletd / Zaino") { epCtl }; VStack(alignment: .leading, spacing: 5) { Text("lightwalletd / Zaino"); epCtl } }
            if wallet.online && !wallet.isTorLocked {
                Toggle("Require Tor for Zcash", isOn: torOn).alert("Disable Tor for Zcash?", isPresented: $confirmDisableTor) { Button("Disable Tor", role: .destructive) { wallet.allowDirectWithoutTor = true }; Button("Keep Tor On", role: .cancel) {} } message: { Text("Direct mode exposes your IP address to the Zcash lightwalletd/Zaino server. Only disable Tor for troubleshooting.") }
            }
        } header: { Text("Transport & Server") } footer: {
            Text(wallet.isTorLocked ? "Tor is locked on by your Anon only profile." : (wallet.transportDecision == .directClearnetOptIn ? "Direct mode is active — your IP is visible to the configured server. Turn Tor back on to protect privacy." : (wallet.transportDecision == .offline ? "Local only blocks Zcash network connections." : "Traffic is confined to your single configured TLS server over Tor.")))
        }
    }
    @ViewBuilder private var recoverySection: some View {
        let wallet = activeWallet
        Section {
            if let o = wallet.opened {
                let metaText = "Birthday \(o.birthdayHeight.formatted()) · QSK \((o.useQsk ?? true) ? "Enabled" : "Off")", info = InfoButton("Birthday height & QSK", note: "Save your birthday height alongside your 24 words so future restores scan from creation instead of network activation. QSK marks ZIP-32 quantum-safe key derivation.")
                ViewThatFits(in: .horizontal) { LabeledContent("Account Metadata") { HStack(spacing: 6) { Text(metaText).font(.caption).monospacedDigit().foregroundStyle(.secondary); info } }; VStack(alignment: .leading, spacing: 4) { HStack(spacing: 6) { Text("Account Metadata"); info }; Text(metaText).font(.caption).monospacedDigit().foregroundStyle(.secondary) } }
            }
            let revealBtn = Button("Reveal 24-word Seed") { Task { do { activeSheet = .revealedSeed(try await wallet.revealRecoveryPhrase()) } catch { wallet.lastError = error.localizedDescription } } }
            let exportBtn = Button("Export .cloakzcash…") { activeSheet = .recovery }.tip("Save a password-encrypted Zcash recovery file (separate from EVM .cloakvault v1 backups).")
            let forgetBtn = Button(role: .destructive) { confirmForget = true } label: { Text("Forget Zcash Wallet").foregroundStyle(.red) }.alert("Forget Zcash wallet?", isPresented: $confirmForget) { Button("Forget Wallet", role: .destructive) { wallet.forgetWallet() }; Button("Cancel", role: .cancel) {} } message: { Text("Removes local SQLCipher state and Keychain items for \(wallet.network.title). EVM wallets are unaffected. You need your 24-word Zcash seed to restore.") }
            ViewThatFits(in: .horizontal) { HStack(spacing: 10) { revealBtn; exportBtn; Spacer(minLength: 8); forgetBtn }; ZcashFlow(spacing: 8, rowSpacing: 8) { revealBtn; exportBtn; forgetBtn } }
        } header: { Text("Isolated Zcash Recovery") } footer: { Text("Zcash keys live in a dedicated Keychain namespace and are never included in EVM .cloakvault v1 exports.") }
    }
}

private struct ZcashPhraseGrid: View {
    let words: [String]
    @ScaledMetric(relativeTo: .caption) private var indexWidth: CGFloat = 24
    private var columns: [GridItem] { [GridItem(.adaptive(minimum: 120), spacing: 8, alignment: .leading)] }
    var body: some View {
        LazyVGrid(columns: columns, alignment: .leading, spacing: 6) {
            ForEach(Array(words.enumerated()), id: \.offset) { i, word in
                HStack(spacing: 4) {
                    Text("\(i + 1).").font(.caption).monospacedDigit().foregroundStyle(.secondary).frame(width: indexWidth, alignment: .trailing)
                    Text(verbatim: word).font(.caption.monospaced().weight(.medium)).lineLimit(1).minimumScaleFactor(0.85)
                }
                .padding(.horizontal, 6).padding(.vertical, 3)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
            }
        }.privacySensitive()
    }
}

private struct ZcashRevealedSeedSheet: View {
    let record: ZcashSeedRecord; let onDone: () -> Void
    var body: some View {
        let copyBtn = ShieldedCopyButton(text: record.mnemonic24, sensitive: true, label: "Copy 24-word seed").fixedSize()
        let doneBtn = Button("Done") { ShieldedWalletClipboard.shared.clearNowIfOwned(); onDone() }.keyboardShortcut(.defaultAction).fixedSize()
        ActionSheetChrome(
            title: "Zcash 24-Word Recovery Seed", subtitle: "Stored on this Mac only · never covered by EVM .cloakvault v1 exports.",
            symbol: "key.fill", width: 560,
            onDismissRequest: { ShieldedWalletClipboard.shared.clearNowIfOwned(); onDone() }
        ) {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    ZcashPhraseGrid(words: record.mnemonic24.split(separator: " ").map(String.init))
                    Text("Network: \(record.metadata.network.title) · Birthday height: \(record.metadata.birthdayHeight.formatted()) · Quantum-safe key (QSK): \(record.metadata.useQsk ? "Enabled" : "Off")")
                        .font(.caption).monospacedDigit().foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    Text("Write down all 24 words and your birthday height offline. Copied secrets clear automatically after 30 seconds.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }.padding(20)
            }.frame(maxHeight: 480)
        } footer: {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) { copyBtn; Spacer(minLength: 8); doneBtn }
                VStack(alignment: .trailing, spacing: 8) { copyBtn; doneBtn }.frame(maxWidth: .infinity, alignment: .trailing)
            }
        }
        .onDisappear { ShieldedWalletClipboard.shared.clearNowIfOwned() }
    }
}

private struct ZcashCreateSheet: View {
    @Bindable var wallet: ZcashWallet; @Environment(\.dismiss) private var dismiss
    @State private var created: ZcashCreatedWallet?; @State private var error: String?; @State private var generating = false; @State private var checkIndices = [1, 12, 24]; @State private var answers = ["", "", ""]; @State private var saving = false; @State private var hideWords = false
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    var previewPack: Manifest.RuntimePack? = nil; var previewPackState: RuntimePackManager.PackState? = nil
    init(wallet: ZcashWallet, previewCreated: ZcashCreatedWallet? = nil, previewAnswers: [String] = ["", "", ""], previewError: String? = nil, previewPack: Manifest.RuntimePack? = nil, previewPackState: RuntimePackManager.PackState? = nil) {
        self.wallet = wallet; _created = State(initialValue: previewCreated); _answers = State(initialValue: previewAnswers); _error = State(initialValue: previewError); self.previewPack = previewPack; self.previewPackState = previewPackState
    }
    #endif
    private func wordMatches(_ slot: Int) -> Bool { guard let w = created?.mnemonic24.split(separator: " ").map(String.init), w.count == 24 else { return false }; return w[checkIndices[slot] - 1] == answers[slot].trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
    private var verified: Bool { (0..<3).allSatisfy(wordMatches) }
    private func generateSeedIfReady() async {
        guard created == nil, !generating, wallet.hasLocalHelperBinary else { return }
        generating = true; error = nil; defer { generating = false }
        do { created = try await wallet.generateNewSeedForBackup() } catch { self.error = error.localizedDescription }
    }
    private func confirmField(_ i: Int) -> some View {
        let typed = !answers[i].trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, ok = wordMatches(i)
        return VStack(alignment: .leading, spacing: 3) {
            Text("Word #\(checkIndices[i])").font(.caption2.weight(.medium)).monospacedDigit().foregroundStyle(.secondary)
            HStack(spacing: 4) {
                TextField("Word #\(checkIndices[i])", text: $answers[i], prompt: Text("Word #\(checkIndices[i])")).labelsHidden().textFieldStyle(.roundedBorder).accessibilityLabel("Confirm word \(checkIndices[i])")
                Image(systemName: ok ? "checkmark.circle.fill" : (typed ? "xmark.circle.fill" : "circle")).font(.caption).foregroundStyle(ok ? .green : (typed ? .red : .secondary.opacity(0.4))).accessibilityLabel(ok ? "Matches" : (typed ? "Does not match" : "Pending"))
            }
        }
    }
    var body: some View {
        let packState = Launch.supervisor.runtimePacks.state(for: .zcash), needsPack = created == nil && !wallet.hasLocalHelperBinary
        let busyNow = saving || generating || wallet.busy || packState.isBusy
        ActionSheetChrome(
            title: "Create Zcash 24-Word Wallet",
            subtitle: needsPack ? "Install the verified Zcash runtime pack first — seed generation starts automatically once verified." : "Write down all 24 words and your birthday height. Make sure nobody can see your screen.",
            symbol: "shield.lefthalf.filled", width: 580,
            onDismissRequest: { if !(busyNow || created != nil) { ShieldedWalletClipboard.shared.clearNowIfOwned(); dismiss() } }
        ) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if needsPack {
                        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                        ZcashRuntimePackInstallView(wallet: wallet, purpose: "generating your isolated 24-word Zcash seed", previewPack: previewPack, previewState: previewPackState)
                        #else
                        ZcashRuntimePackInstallView(wallet: wallet, purpose: "generating your isolated 24-word Zcash seed")
                        #endif
                    } else if let created {
                        if hideWords { HStack { Text("24-word seed hidden.").font(.callout).foregroundStyle(.secondary); Spacer(); Button("Show Words") { hideWords = false }.controlSize(.small).fixedSize() }.padding(14).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8)) }
                        else { ZcashPhraseGrid(words: created.mnemonic24.split(separator: " ").map(String.init)) }
                        let metaText = Text("Birthday height: \(created.birthdayHeight.formatted()) · QSK: \(created.useQsk ? "Enabled" : "Off")").font(.caption).monospacedDigit().foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        let metaControls = HStack(spacing: 8) {
                            Button(hideWords ? "Show" : "Hide") { hideWords.toggle() }.controlSize(.small).fixedSize()
                            ShieldedCopyButton(text: created.mnemonic24, sensitive: true, label: "Copy (30s)").fixedSize()
                        }
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 8) { metaText.frame(minWidth: 160, idealWidth: 220, maxWidth: .infinity, alignment: .leading); metaControls }
                            VStack(alignment: .leading, spacing: 6) { metaText; HStack { Spacer(minLength: 0); metaControls } }
                        }
                        Divider(); Text("Confirm 3 words before saving to Keychain:").font(.caption.weight(.semibold))
                        ViewThatFits(in: .horizontal) {
                            HStack(alignment: .top, spacing: 10) { ForEach(0..<3, id: \.self) { i in confirmField(i).frame(minWidth: 110, maxWidth: .infinity) } }
                            VStack(alignment: .leading, spacing: 8) { ForEach(0..<3, id: \.self) { i in confirmField(i) } }
                        }
                    } else if error == nil { ProgressView("Generating isolated 256-bit ZIP-32 seed…").frame(maxWidth: .infinity).padding(.vertical, 20) }
                    if let error, !needsPack { ShieldedWalletProblemText(message: error) }
                }.padding(20)
            }.frame(maxHeight: 500)
        } footer: {
            Spacer()
            Button(needsPack ? "Close" : "Cancel") { ShieldedWalletClipboard.shared.clearNowIfOwned(); dismiss() }.keyboardShortcut(.cancelAction).fixedSize().disabled(busyNow)
            if !needsPack {
                Button(saving ? "Saving…" : "Save Wallet") { guard let c = created else { return }; saving = true; Task { defer { saving = false }; do { try await wallet.saveVerifiedNewWallet(mnemonic24: c.mnemonic24, birthdayHeight: c.birthdayHeight, useQsk: c.useQsk); dismiss() } catch { self.error = error.localizedDescription } } }.buttonStyle(.cloakProminent).fixedSize().disabled(!verified || busyNow)
            }
        }
        .modalEditingGuard(busyNow || created != nil)
        .onDisappear { ShieldedWalletClipboard.shared.clearNowIfOwned() }
        .task { await generateSeedIfReady() }
        .onChange(of: packState.isReady) { _, ready in if ready { Task { await generateSeedIfReady() } } }
    }
}

private struct ZcashRestoreSheet: View {
    @Bindable var wallet: ZcashWallet; @Environment(\.dismiss) private var dismiss
    @State private var phrase = ""; @State private var birthday = ""; @State private var passphrase = ""; @State private var showPhrase = false; @State private var busy = false; @State private var error: String?
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    init(wallet: ZcashWallet, previewPhrase: String = "", previewBirthday: String = "", previewError: String? = nil) { self.wallet = wallet; _phrase = State(initialValue: previewPhrase); _birthday = State(initialValue: previewBirthday); _error = State(initialValue: previewError) }
    #endif
    private var wordCount: Int { phrase.split(whereSeparator: \.isWhitespace).count }
    private var birthdayCheck: ZcashBirthdayInput { zcashParseBirthday(birthday) }
    private var birthdayInvalid: Bool { if case .invalid = birthdayCheck { return true }; return false }
    var body: some View {
        let packState = Launch.supervisor.runtimePacks.state(for: .zcash), needsPack = !wallet.hasLocalHelperBinary
        let busyNow = busy || wallet.busy || packState.isBusy
        let hasInput = !phrase.isEmpty || !birthday.isEmpty || !passphrase.isEmpty
        ActionSheetChrome(
            title: "Restore 24-Word Zcash Wallet",
            subtitle: needsPack ? "Install the verified Zcash runtime pack first before restoring your 24-word seed." : "12-word EVM Private Funds Wallet phrases are never valid for Zcash.",
            symbol: "arrow.counterclockwise.circle", width: 520,
            onDismissRequest: { if !(busyNow || hasInput) { dismiss() } }
        ) {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if needsPack {
                        ZcashRuntimePackInstallView(wallet: wallet, purpose: "restoring your 24-word Zcash wallet")
                    } else {
                        VStack(alignment: .leading, spacing: 4) {
                            let phraseTitle = Text("24-word Zcash BIP-39 phrase").font(.caption).foregroundStyle(.secondary)
                            let phraseMeta = HStack(spacing: 8) {
                                Text("\(wordCount.formatted()) / 24 words").font(.caption2.weight(.medium)).monospacedDigit().foregroundStyle(wordCount == 24 ? .green : (wordCount == 12 ? .orange : .secondary)).fixedSize()
                                Button(showPhrase ? "Hide" : "Show") { showPhrase.toggle() }.buttonStyle(.borderless).font(.caption2).fixedSize()
                            }
                            ViewThatFits(in: .horizontal) {
                                HStack(spacing: 8) { phraseTitle; Spacer(minLength: 8); phraseMeta }
                                VStack(alignment: .leading, spacing: 4) { phraseTitle; HStack { Spacer(minLength: 0); phraseMeta } }
                            }
                            if showPhrase {
                                TextField("24-word Zcash BIP-39 phrase", text: $phrase, prompt: Text("word1 word2 … word24"), axis: .vertical)
                                    .labelsHidden().accessibilityLabel("24-word Zcash BIP-39 phrase").lineLimit(2...4).font(.callout.monospaced()).textFieldStyle(.roundedBorder).privacySensitive()
                            } else {
                                SecureField("24-word Zcash BIP-39 phrase", text: $phrase, prompt: Text("word1 word2 … word24"))
                                    .labelsHidden().accessibilityLabel("24-word Zcash BIP-39 phrase").textFieldStyle(.roundedBorder).privacySensitive()
                            }
                            if wordCount == 12 { Text("That looks like a 12-word EVM phrase. Zcash requires its own 24-word seed.").font(.caption2).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Birthday height (optional — speeds up initial scan)").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            TextField("Birthday height", text: $birthday, prompt: Text("e.g. 2800000")).labelsHidden().accessibilityLabel("Zcash wallet birthday height").monospacedDigit().textFieldStyle(.roundedBorder)
                            if case .invalid(let msg) = birthdayCheck { Text(msg).font(.caption2).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            Text("BIP-39 passphrase (unsupported in Beta v1 — leave blank)").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            SecureField("BIP-39 passphrase", text: $passphrase, prompt: Text("Leave blank")).labelsHidden().accessibilityLabel("BIP-39 passphrase").textFieldStyle(.roundedBorder)
                        }
                        if let error { ShieldedWalletProblemText(message: error) }
                    }
                }.padding(20)
            }.frame(maxHeight: 500)
        } footer: {
            Spacer()
            Button(needsPack ? "Close" : "Cancel") { dismiss() }.keyboardShortcut(.cancelAction).fixedSize().disabled(busyNow)
            if !needsPack {
                Button(busy ? "Restoring…" : "Restore Wallet") { guard case .valid(let b) = birthdayCheck else { return }; busy = true; error = nil; Task { defer { busy = false }; do { try await wallet.restoreWallet(mnemonic24: phrase, birthdayHeight: b, passphrase: passphrase.isEmpty ? nil : passphrase); phrase = ""; birthday = ""; passphrase = ""; dismiss() } catch { self.error = error.localizedDescription } } }.buttonStyle(.cloakProminent).fixedSize().disabled(wordCount != 24 || busyNow || birthdayInvalid)
            }
        }
        .modalEditingGuard(busyNow || hasInput)
        .onDisappear { phrase = ""; birthday = ""; passphrase = "" }
    }
}

private struct ZcashSendSheet: View {
    let wallet: ZcashWallet; @Environment(\.dismiss) private var dismiss
    @State private var recipient = ""; @State private var amount = ""; @State private var memo = ""; @State private var prepared: ZcashPreparedPayment?; @State private var busy = false; @State private var error: String?; @State private var didSend = false
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    init(wallet: ZcashWallet, previewRecipient: String = "", previewAmount: String = "", previewMemo: String = "", previewPrepared: ZcashPreparedPayment? = nil, previewError: String? = nil) { self.wallet = wallet; _recipient = State(initialValue: previewRecipient); _amount = State(initialValue: previewAmount); _memo = State(initialValue: previewMemo); _prepared = State(initialValue: previewPrepared); _error = State(initialValue: previewError) }
    #endif
    private var memoBytes: Int { memo.trimmingCharacters(in: .whitespacesAndNewlines).utf8.count }
    private var routeLabel: String { switch wallet.transportDecision { case .torRequired: "Isolated Tor circuit"; case .directClearnetOptIn: "Direct clearnet (no Tor)"; case .offline: "Offline" } }
    private func reviewPair(_ label: String, _ value: String, color: Color = .primary, weight: Font.Weight = .regular) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label).font(.caption).foregroundStyle(.secondary)
            Text(value).font(.callout.weight(weight)).monospacedDigit().foregroundStyle(color).fixedSize(horizontal: false, vertical: true)
        }
    }
    var body: some View {
        let cancelBtn = Button(wallet.proving ? "Cancel Send" : "Cancel") { wallet.cancelPreparedOrProving(); dismiss() }.keyboardShortcut(.cancelAction).fixedSize()
        let backBtn = Group { if prepared != nil && !wallet.proving { Button("Back") { prepared = nil; error = nil }.fixedSize().disabled(busy) } }
        let primaryBtn = Group {
            if let r = prepared {
                Button(wallet.proving ? "Proving…" : "Approve & Send") {
                    busy = true; error = nil
                    Task { defer { busy = false }; do { _ = try await wallet.authorizeAndSend(reviewId: r.reviewId); didSend = true; dismiss() } catch { self.error = error.localizedDescription } }
                }.buttonStyle(.cloakProminent).fixedSize().disabled(busy || wallet.proving)
            } else {
                Button(busy ? "Validating…" : "Review Send") {
                    busy = true; error = nil
                    Task { defer { busy = false }; do { prepared = try await wallet.prepareSend(recipient: recipient, amountText: amount, memo: memo) } catch { self.error = error.localizedDescription } }
                }.buttonStyle(.cloakProminent).fixedSize().disabled(recipient.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || amount.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || memoBytes > 512 || busy)
            }
        }
        ActionSheetChrome(
            title: prepared == nil ? "Send Zcash (ZEC)" : "Review Exact Zcash Send",
            subtitle: prepared == nil ? "Available: \(ZcashZatoshis.format(wallet.balances?.availableZatoshis ?? 0)) · \(routeLabel)" : "Verify every field before signing with Touch ID.",
            symbol: "paperplane.fill", width: 540,
            onDismissRequest: { if !(busy || wallet.proving || prepared != nil) { dismiss() } }
        ) {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if let r = prepared {
                        let expiryText = "\(r.expiryHeight.formatted()) · ~\(r.expectedConfirmations.formatted()) \(r.expectedConfirmations == 1 ? "confirmation" : "confirmations")"
                        VStack(alignment: .leading, spacing: 3) { Text("Recipient (full shielded address)").font(.caption.weight(.medium)).foregroundStyle(.secondary); Text(verbatim: r.recipient).font(.caption.monospaced()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true).padding(8).frame(maxWidth: .infinity, alignment: .leading).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6, style: .continuous)) }
                        VStack(alignment: .leading, spacing: 2) { Text("Pool / Privacy").font(.caption.weight(.medium)).foregroundStyle(.secondary); Text(verbatim: r.poolEffect).font(.caption).fixedSize(horizontal: false, vertical: true) }
                        Divider()
                        ViewThatFits(in: .horizontal) {
                            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 16, verticalSpacing: 6) {
                                GridRow { Text("Route").foregroundStyle(.secondary).fixedSize(); Text(routeLabel).foregroundStyle(wallet.transportDecision == .directClearnetOptIn ? .orange : .primary).lineLimit(1) }
                                GridRow { Text("Amount").foregroundStyle(.secondary).fixedSize(); Text(ZcashZatoshis.format(r.amountZatoshis)).monospacedDigit().lineLimit(1).minimumScaleFactor(0.8) }
                                GridRow { Text("Network Fee").foregroundStyle(.secondary).fixedSize(); Text(ZcashZatoshis.format(r.feeZatoshis)).monospacedDigit().lineLimit(1).minimumScaleFactor(0.8) }
                                GridRow { Text("Exact Total").foregroundStyle(.secondary).fixedSize(); Text(ZcashZatoshis.format(r.totalZatoshis)).monospacedDigit().fontWeight(.semibold).lineLimit(1).minimumScaleFactor(0.8) }
                                GridRow { Text("Expiry Height").foregroundStyle(.secondary).fixedSize(); Text(expiryText).monospacedDigit().foregroundStyle(.secondary).lineLimit(1) }
                            }.font(.callout)
                            VStack(alignment: .leading, spacing: 6) {
                                reviewPair("Route", routeLabel, color: wallet.transportDecision == .directClearnetOptIn ? .orange : .primary)
                                reviewPair("Amount", ZcashZatoshis.format(r.amountZatoshis))
                                reviewPair("Network Fee", ZcashZatoshis.format(r.feeZatoshis))
                                reviewPair("Exact Total", ZcashZatoshis.format(r.totalZatoshis), weight: .semibold)
                                reviewPair("Expiry Height", expiryText, color: .secondary)
                            }
                        }
                        if let m = r.memo, !m.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { VStack(alignment: .leading, spacing: 3) { Text("Encrypted Memo").font(.caption.weight(.medium)).foregroundStyle(.secondary); Text(verbatim: m).font(.caption.monospaced()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true).padding(8).frame(maxWidth: .infinity, alignment: .leading).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6, style: .continuous)) } }
                        if wallet.proving { HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Generating local zero-knowledge proof & persisting journal…").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }.padding(.top, 4) }
                    } else {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Shielded Unified Address or ZIP-321 URI").font(.caption).foregroundStyle(.secondary)
                            TextField("Shielded Unified Address or ZIP-321 URI", text: $recipient, prompt: Text("utest1… or zcash:…")).labelsHidden().accessibilityLabel("Recipient shielded address or ZIP-321 URI").font(.callout.monospaced()).textFieldStyle(.roundedBorder)
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Amount (ZEC · up to 8 decimal places)").font(.caption).foregroundStyle(.secondary)
                            TextField("Amount in ZEC", text: $amount, prompt: Text("0.01")).labelsHidden().accessibilityLabel("Amount in ZEC").monospacedDigit().textFieldStyle(.roundedBorder)
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            let memoTitle = Text("Encrypted shielded memo (optional)").font(.caption).foregroundStyle(.secondary)
                            let memoCount = Text("\(memoBytes.formatted()) / 512 bytes").font(.caption2).monospacedDigit().foregroundStyle(memoBytes > 512 ? .red : .secondary).fixedSize()
                            ViewThatFits(in: .horizontal) {
                                HStack(spacing: 8) { memoTitle; Spacer(minLength: 8); memoCount }
                                VStack(alignment: .leading, spacing: 2) { memoTitle; memoCount }
                            }
                            TextField("Encrypted shielded memo", text: $memo, prompt: Text("Optional encrypted memo"), axis: .vertical).labelsHidden().accessibilityLabel("Optional encrypted shielded memo").lineLimit(2...5).textFieldStyle(.roundedBorder)
                        }
                    }
                    if let error { ShieldedWalletProblemText(message: error) }
                }.padding(20)
            }.frame(maxHeight: 500)
        } footer: {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) { cancelBtn; backBtn; Spacer(minLength: 8); primaryBtn }
                VStack(alignment: .trailing, spacing: 8) {
                    HStack(spacing: 10) { cancelBtn; backBtn; Spacer(minLength: 0) }
                    primaryBtn
                }.frame(maxWidth: .infinity, alignment: .trailing)
            }
        }
        .modalEditingGuard(busy || wallet.proving || prepared != nil)
        .onDisappear { if !didSend && (prepared != nil || wallet.proving) { wallet.cancelPreparedOrProving() } }
    }
}

private struct ZcashEndpointSheet: View {
    let wallet: ZcashWallet; @Environment(\.dismiss) private var dismiss; @State private var text = ""; @State private var error: String?
    private var isDirty: Bool { text.trimmingCharacters(in: .whitespacesAndNewlines) != wallet.customEndpointText.trimmingCharacters(in: .whitespacesAndNewlines) }
    var body: some View {
        let defStr = zcashEndpointText(wallet.network.defaultEndpoint), fbStr = zcashEndpointText(wallet.network.fallbackEndpoint)
        ActionSheetChrome(title: "Zcash Server Endpoint", subtitle: "Single-endpoint isolation: Cloak allows outbound TLS strictly to this host:port (:443, :9067, or custom TLS port ≥1024).", symbol: "server.rack", width: 500) {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Presets (\(wallet.network.title))").font(.caption).foregroundStyle(.secondary)
                        ZcashFlow(spacing: 8, rowSpacing: 6) {
                            Button { text = ""; error = nil } label: { Text(verbatim: defStr).lineLimit(1).truncationMode(.middle) }.controlSize(.small).help(defStr)
                            Button { text = fbStr; error = nil } label: { Text(verbatim: fbStr).lineLimit(1).truncationMode(.middle) }.controlSize(.small).help(fbStr)
                        }
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        Text(verbatim: "Custom host:port (leave blank for \(defStr))").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        TextField("Custom Zcash server host and port", text: $text, prompt: Text(verbatim: defStr)).labelsHidden().accessibilityLabel("Custom Zcash server host and port").font(.callout.monospaced()).textFieldStyle(.roundedBorder)
                    }
                    if let error { ShieldedWalletProblemText(message: error) }
                }.padding(20)
            }.frame(maxHeight: 360)
        } footer: {
            Spacer(); Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).fixedSize()
            Button("Save Server") { let t = text.trimmingCharacters(in: .whitespacesAndNewlines); if !t.isEmpty && ZcashWallet.parseEndpoint(t) == nil { error = ZcashWalletError.invalidEndpoint.localizedDescription; return }; wallet.customEndpointText = t; dismiss() }.buttonStyle(.cloakProminent).fixedSize()
        }.modalEditingGuard(isDirty).onAppear { text = wallet.customEndpointText }
    }
}

private struct ZcashRecoveryExportSheet: View {
    let wallet: ZcashWallet; @Environment(\.dismiss) private var dismiss
    @State private var pass = ""; @State private var confirm = ""; @State private var busy = false; @State private var error: String?; @State private var saved: String?
    private var effectivePassCount: Int { pass.trimmingCharacters(in: .whitespacesAndNewlines).count }
    var body: some View {
        ActionSheetChrome(
            title: "Export Encrypted Zcash Backup",
            subtitle: "Portable PBKDF2 + ChaCha20-Poly1305 .cloakzcash archive with birthday height & QSK metadata.",
            symbol: "doc.badge.gearshape", width: 500,
            onDismissRequest: { if !(busy || !pass.isEmpty || !confirm.isEmpty) { dismiss() } }
        ) {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Recovery passphrase (at least 12 non-whitespace characters)").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        SecureField("Recovery passphrase", text: $pass, prompt: Text("At least 12 characters")).labelsHidden().accessibilityLabel("Zcash recovery passphrase").textFieldStyle(.roundedBorder)
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Confirm passphrase").font(.caption).foregroundStyle(.secondary)
                        SecureField("Confirm passphrase", text: $confirm, prompt: Text("Re-enter passphrase")).labelsHidden().accessibilityLabel("Confirm Zcash recovery passphrase").textFieldStyle(.roundedBorder)
                    }
                    Text(pass.isEmpty ? "Choose a strong passphrase of at least 12 non-whitespace characters." : (effectivePassCount < 12 ? "\(effectivePassCount.formatted()) / 12 minimum characters" : (confirm.isEmpty ? "Confirm your passphrase below." : (pass == confirm ? "Passphrases match." : "Passphrases do not match."))))
                        .font(.caption).monospacedDigit().foregroundStyle(effectivePassCount >= 12 && pass == confirm ? .green : .secondary).fixedSize(horizontal: false, vertical: true)
                    if let error { ShieldedWalletProblemText(message: error) }; if let saved { InlineNoticeBanner(saved, tone: .ready) }
                }.padding(20)
            }.frame(maxHeight: 420)
        } footer: {
            Spacer(); Button(saved == nil ? "Cancel" : "Done") { dismiss() }.keyboardShortcut(.cancelAction).fixedSize().disabled(busy)
            Button(busy ? "Exporting…" : "Save Backup…") {
                busy = true; error = nil
                let secret = pass
                Task {
                    defer { busy = false }
                    do {
                        let exp = try await wallet.exportRecovery(passphrase: secret)
                        let panel = NSSavePanel(); panel.nameFieldStringValue = "Regents-Cloak-Zcash-\(wallet.network.rawValue).cloakzcash"
                        guard await panel.presentAsync() == .OK, let dest = panel.url else { return }
                        try Places.writeOwnerOnlyAtomically(try JSONEncoder().encode(exp), to: dest)
                        pass = ""; confirm = ""
                        saved = "Saved encrypted Zcash recovery to \(dest.lastPathComponent)."
                    } catch { self.error = error.localizedDescription }
                }
            }.buttonStyle(.cloakProminent).fixedSize().disabled(busy || effectivePassCount < 12 || pass != confirm)
        }
        .modalEditingGuard(busy || !pass.isEmpty || !confirm.isEmpty)
        .onDisappear { pass = ""; confirm = "" }
    }
}

private struct ZcashGuideSheet: View {
    @Environment(\.dismiss) private var dismiss
    @ScaledMetric(relativeTo: .callout) private var iconWidth: CGFloat = 22
    private static let items: [(String, String, String)] = [
        ("shield.lefthalf.filled", "Testnet Beta & Mainnet Lock", "Zcash in Cloak currently runs on Testnet (utest1… addresses). Mainnet is compile-time locked until Phase 4 independent cryptographic security audit completes."),
        ("key.fill", "Isolated 24-Word ZIP-32 Custody", "Zcash uses a dedicated 24-word seed, birthday height, and separate 32-byte SQLCipher DB key in this Mac’s Keychain (never synced to iCloud). Existing 12-word EVM phrases and .cloakvault v1 backups never cover Zcash."),
        ("network.badge.shield.half.filled", "Tor-First Single-Endpoint Sandbox", "The SHA-256-verified cloak-zcash-wallet worker runs under macOS sandbox-exec (deny network*) and routes strictly to one active lightwalletd/Zaino TLS server over Tor by default."),
        ("checkmark.shield", "Pre-Broadcast Journal & Reconciliation", "Sends use exact integer zatoshis, 2-step review, Touch ID approval, and durable pre-broadcast journaling. If a broadcast drops mid-flight, Cloak enters Outcome Unknown and requires Reconcile before retrying."),
        ("text.bubble", "Inert Untrusted Memos", "Incoming encrypted memos render strictly as plain text and are never forwarded to Chat, Local Context, or Connected Apps / MCP."),
    ]
    var body: some View {
        ActionSheetChrome(title: "How Zcash Works in Cloak", subtitle: "Shielded-only architecture, custody isolation, and honest beta boundaries.", symbol: "shield.lefthalf.filled", width: 560) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    ForEach(Self.items, id: \.1) { symbol, title, detail in
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: symbol).font(.callout).foregroundStyle(.tint).frame(width: iconWidth).padding(.top, 1).accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(title).font(.callout.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                                Text(detail).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    }
                }.padding(20)
            }.frame(maxHeight: 480)
        } footer: {
            Text("Full guide: docs/zcash-wallet.md").font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).help("Full guide: docs/zcash-wallet.md")
            Spacer(minLength: 8)
            Button("Done") { dismiss() }.buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).fixedSize()
        }
    }
}

#if DEBUG || CLOAK_SHIELDED_WALLET_DEV
extension ZcashWalletView {
    static func breakUICreateSheet(wallet: ZcashWallet, created: ZcashCreatedWallet? = nil, answers: [String] = ["", "", ""], error: String? = nil, pack: Manifest.RuntimePack? = nil, packState: RuntimePackManager.PackState? = nil) -> AnyView { AnyView(ZcashCreateSheet(wallet: wallet, previewCreated: created, previewAnswers: answers, previewError: error, previewPack: pack, previewPackState: packState)) }
    static func breakUIRestoreSheet(wallet: ZcashWallet, phrase: String, birthday: String = "", error: String? = nil) -> AnyView { AnyView(ZcashRestoreSheet(wallet: wallet, previewPhrase: phrase, previewBirthday: birthday, previewError: error)) }
    static func breakUISendSheet(wallet: ZcashWallet, recipient: String = "", amount: String = "", memo: String = "", prepared: ZcashPreparedPayment? = nil, error: String? = nil) -> AnyView { AnyView(ZcashSendSheet(wallet: wallet, previewRecipient: recipient, previewAmount: amount, previewMemo: memo, previewPrepared: prepared, previewError: error)) }
    static func breakUIEndpointSheet(wallet: ZcashWallet) -> AnyView { AnyView(ZcashEndpointSheet(wallet: wallet)) }
    static func breakUIRecoverySheet(wallet: ZcashWallet) -> AnyView { AnyView(ZcashRecoveryExportSheet(wallet: wallet)) }
    static func breakUISeedSheet(record: ZcashSeedRecord) -> AnyView { AnyView(ZcashRevealedSeedSheet(record: record, onDone: {})) }
    static func breakUIGuideSheet() -> AnyView { AnyView(ZcashGuideSheet()) }
}
#endif
