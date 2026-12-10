import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

struct ZcashWalletView: View {
    private enum ActiveSheet: Identifiable {
        case create, restore, send, endpoints, recovery, guide, revealedSeed(ZcashSeedRecord)
        var id: String {
            switch self {
            case .create: "create"; case .restore: "restore"; case .send: "send"
            case .endpoints: "endpoints"; case .recovery: "recovery"; case .guide: "guide"; case .revealedSeed: "revealedSeed"
            }
        }
    }
    @Bindable var wallet: ZcashWallet = .shared
    @State private var activeSheet: ActiveSheet?
    @State private var expandedMemos: Set<String> = []
    @State private var confirmForget = false; @State private var confirmDisableTor = false

    var body: some View {
        let packState = Launch.supervisor.runtimePacks.state(for: .zcash), hasPack = Launch.supervisor.manifest.pack(.zcash) != nil
        let packMissing = hasPack && !packState.isReady && !wallet.hasLocalHelperBinary
        Form {
            Section {
                HStack(spacing: 8) {
                    ShieldedWalletPill(words: "Zcash Testnet Beta", color: .purple); ShieldedWalletPill(words: wallet.state.label, color: stateColor); transportPill; Spacer()
                    Button("How it works…") { activeSheet = .guide }.controlSize(.small)
                    if wallet.hasWallet && wallet.opened != nil { Button("Lock") { wallet.lock() }.controlSize(.small) }
                }
                Text("Shielded-only Zcash on Testnet Beta with isolated 24-word custody and Tor-first routing. Mainnet stays locked until Phase 4 audit.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if !wallet.online {
                Section { InlineNoticeBanner("Local only blocks Zcash network access. Saved SQLCipher balances stay readable offline; switch Connections to Anon only or All modes to sync or send.", title: "Offline (Local Only)", tone: .off, symbol: "lock.fill") }
            }
            if packMissing {
                Section("Step 1 · Install Zcash Runtime Pack (anon_funds_zcash)") {
                    HStack(spacing: 10) {
                        Text(packState.isBusy ? "Downloading & verifying SHA-256 over Tor…" : "Install the SHA-256-verified Rust Zcash worker over Tor before creating or syncing a wallet.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true); Spacer()
                        if packState.isBusy { ProgressView().controlSize(.small); Button("Cancel") { Launch.supervisor.runtimePacks.cancel(.zcash) }.controlSize(.small) }
                        else { Button("Install over Tor") { Task { await wallet.installRuntimePack() } }.buttonStyle(.cloakProminent).controlSize(.small).disabled(!wallet.online || wallet.busy) }
                    }
                }
            }
            if let err = wallet.lastError { Section { ShieldedWalletProblemText(message: err) } }
            if let notice = wallet.lastBroadcastNotice { Section { InlineNoticeBanner(notice, tone: .ready, onDismiss: { wallet.clearBroadcastNotice() }) } }
            if case .networkDisagreement(let detail) = wallet.state {
                Section { InlineNoticeBanner("The configured Zcash server disagreed with expected chain state (\(detail)). Verify your endpoint in Transport & Server before retrying.", title: "Network Disagreement", tone: .attention, symbol: "exclamationmark.triangle.fill") }
            }
            if case .migrationRequired(let detail) = wallet.state {
                Section { InlineNoticeBanner("Local Zcash vault requires migration before continuing: \(detail)", title: "Migration Required", tone: .attention, symbol: "arrow.triangle.2.circlepath.circle.fill") }
            }
            if case .outcomeUnknown(let txids) = wallet.state {
                Section("Post-Broadcast Reconciliation Required") {
                    InlineNoticeBanner("Signed transaction(s) were persisted locally (\(txids.count)), but chain confirmation is unknown. Reconcile before sending again to prevent accidental double-spends.", title: "Check pending transaction before retrying", tone: .attention, symbol: "exclamationmark.triangle.fill")
                    ForEach(txids, id: \.self) { txid in
                        HStack(spacing: 8) { Text(verbatim: txid).font(.caption2.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle); Spacer(); ShieldedCopyButton(text: txid, sensitive: false, accessibilityCopyLabel: "Copy pending transaction ID") }
                    }
                    Button(wallet.busy ? "Reconciling…" : "Reconcile Pending") { Task { await wallet.reconcilePending() } }.buttonStyle(.cloakProminent).disabled(!wallet.online || wallet.busy)
                }
            }
            if !wallet.hasWallet { onboardingSection(packMissing: packMissing) }
            else if wallet.opened == nil { lockedSection(packMissing: packMissing) }
            else { balanceSection; receiveSection; historySection; privacySection; recoverySection }
        }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
        .sheet(item: $activeSheet) { sheet in
            switch sheet {
            case .create: ZcashCreateSheet(wallet: wallet)
            case .restore: ZcashRestoreSheet(wallet: wallet)
            case .send: ZcashSendSheet(wallet: wallet)
            case .endpoints: ZcashEndpointSheet(wallet: wallet)
            case .recovery: ZcashRecoveryExportSheet(wallet: wallet)
            case .guide: ZcashGuideSheet()
            case .revealedSeed(let record): ZcashRevealedSeedSheet(record: record) { activeSheet = nil }
            }
        }
    }

    private var stateColor: Color { switch wallet.state { case .ready: .green; case .synchronizing, .pendingIncoming, .pendingOutgoing: .blue; case .outcomeUnknown, .migrationRequired, .networkDisagreement: .orange; case .locked, .offline: .gray } }
    private var hasUnknownOutcome: Bool { if case .outcomeUnknown = wallet.state { return true }; return false }
    @ViewBuilder private var transportPill: some View {
        switch wallet.transportDecision { case .offline: ShieldedWalletPill(words: "Offline", color: .gray); case .directClearnetOptIn: ShieldedWalletPill(words: "Direct · no Tor", color: .orange); case .torRequired: ShieldedWalletPill(words: wallet.torBootstrapping ? "Tor connecting…" : "Tor", color: .blue) }
    }
    @ViewBuilder private func onboardingSection(packMissing: Bool) -> some View {
        Section {
            VStack(spacing: 14) {
                Image(systemName: "shield.lefthalf.filled").font(.system(size: 32)).foregroundStyle(.tint).accessibilityHidden(true)
                VStack(spacing: 4) {
                    Text("Shielded Zcash (ZEC) Wallet").font(.headline)
                    Text("Hold and send Zcash privately over Tor using shielded-only Unified Addresses.").font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center)
                }
                VStack(alignment: .leading, spacing: 6) {
                    Label("Shielded-only Unified Addresses (Orchard) — never exposes a transparent t-address.", systemImage: "checkmark.shield")
                    Label("Dedicated 24-word ZIP-32 seed & encrypted SQLCipher database — isolated from 12-word EVM phrases and .cloakvault v1.", systemImage: "key.fill")
                    Label("Tor-first single-endpoint routing with inert plain-text memos never sent to Chat or MCP.", systemImage: "network.badge.shield.half.filled")
                }.font(.caption).foregroundStyle(.secondary).padding(12).frame(maxWidth: 460, alignment: .leading).background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                HStack(spacing: 10) {
                    Button("Create 24-word Wallet") { activeSheet = .create }.buttonStyle(.cloakProminent)
                    Button("Restore 24-word Seed…") { activeSheet = .restore }.buttonStyle(.cloakPush)
                }.controlSize(.large).disabled(packMissing).tip(packMissing ? "Install Runtime Pack 4 (anon_funds_zcash) above first." : "")
            }.frame(maxWidth: .infinity).padding(.vertical, 18)
        }
    }
    @ViewBuilder private func lockedSection(packMissing: Bool) -> some View {
        Section {
            VStack(spacing: 12) {
                Image(systemName: "lock.fill").font(.system(size: 28)).foregroundStyle(.tint).accessibilityHidden(true)
                Text("Zcash Wallet Locked").font(.headline)
                Text("Unlock your local SQLCipher vault to view shielded balances, receive addresses, and activity.").font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center)
                Button(wallet.busy ? "Unlocking…" : "Unlock Wallet") { Task { do { try await wallet.unlock() } catch { wallet.lastError = error.localizedDescription } } }
                    .buttonStyle(.cloakProminent).controlSize(.large).disabled(wallet.busy || packMissing)
            }.frame(maxWidth: .infinity).padding(.vertical, 18)
        }
    }
    @ViewBuilder private var balanceSection: some View {
        Section("Shielded Balance") {
            let b = wallet.balances, avail = b?.availableZatoshis ?? 0, total = b?.totalZatoshis ?? 0, pend = b?.pendingZatoshis ?? 0, locked = b?.lockedZatoshis ?? 0
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    Text("Spendable").font(.caption.weight(.medium)).foregroundStyle(.secondary)
                    InfoButton("Exact zatoshis", note: "All Zcash balances, sends, and fees use exact integer zatoshis (1 ZEC = 100,000,000 zatoshis) with zero floating-point rounding.")
                }
                Text(ZcashZatoshis.format(avail)).font(.system(size: 30, weight: .semibold, design: .rounded)).monospacedDigit().privacySensitive()
                HStack(spacing: 14) {
                    Text("Total \(ZcashZatoshis.format(total))").foregroundStyle(.secondary)
                    if pend > 0 { HStack(spacing: 4) { Circle().fill(.orange).frame(width: 6, height: 6); Text("Pending \(ZcashZatoshis.format(pend))") }.foregroundStyle(.orange) }
                    if locked > 0 { Text("Locked \(ZcashZatoshis.format(locked))").foregroundStyle(.secondary) }
                }.font(.caption).monospacedDigit()
                if let s = wallet.syncState, s.chainTipHeight > 0 {
                    let pct = min(1.0, Double(s.syncedHeight) / Double(s.chainTipHeight))
                    VStack(alignment: .leading, spacing: 3) {
                        if case .synchronizing = wallet.state { ProgressView(value: pct).progressViewStyle(.linear) }
                        Text("Synced height \(s.syncedHeight.formatted()) / \(s.chainTipHeight.formatted()) (\(Int((pct * 100).rounded()))%)").font(.caption2).monospacedDigit().foregroundStyle(.secondary)
                    }
                } else {
                    Text("Not synced yet — click Sync to scan shielded blocks over Tor.").font(.caption2).foregroundStyle(.secondary)
                }
            }.padding(.vertical, 2)
            HStack(spacing: 10) {
                Button { activeSheet = .send } label: { Label("Send ZEC", systemImage: "paperplane.fill") }.buttonStyle(.cloakProminent).disabled(!wallet.online || hasUnknownOutcome).tip(hasUnknownOutcome ? "Reconcile pending broadcast before sending again." : (!wallet.online ? "Switch Connections out of Local only to send." : ""))
                if case .synchronizing = wallet.state {
                    HStack(spacing: 6) { ProgressView().controlSize(.small); Button("Pause Sync") { Task { await wallet.pauseSync() } } }
                } else {
                    Button { Task { await wallet.startSync() } } label: { Label("Sync", systemImage: "arrow.clockwise") }.disabled(!wallet.online)
                }
                Spacer()
            }
        }
    }
    @ViewBuilder private var receiveSection: some View {
        if let ua = wallet.receiveAddress?.unifiedAddress ?? wallet.opened?.unifiedAddress {
            Section("Receive (Shielded-Only)") {
                HStack(alignment: .top, spacing: 14) {
                    if let cg = QRCode.image(for: ua) {
                        Image(decorative: cg, scale: 1).interpolation(.none).resizable().frame(width: 104, height: 104).padding(8).background(Color.white, in: RoundedRectangle(cornerRadius: 10, style: .continuous)).overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75))
                    }
                    VStack(alignment: .leading, spacing: 7) {
                        HStack(spacing: 6) {
                            let receivers = wallet.receiveAddress?.receivers ?? []
                            ShieldedWalletPill(words: receivers.isEmpty ? "Shielded Unified Address" : receivers.map(\.capitalized).joined(separator: " · "), color: .purple)
                            InfoButton("Shielded-only address", note: "Unified Addresses issued by Cloak contain shielded receivers only and never include a transparent t-address.")
                        }
                        Text(verbatim: ua).font(.caption.monospaced()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        HStack(spacing: 8) {
                            ShieldedCopyButton(text: ua, sensitive: false, label: "Copy address")
                            Button { Task { await wallet.generateFreshReceiveAddress() } } label: { Label("New address", systemImage: "arrow.triangle.2.circlepath") }.controlSize(.small).tip("Derive a fresh diversified shielded Unified Address from your Zcash account.")
                        }
                    }
                }.padding(.vertical, 2)
            }
        }
    }
    @ViewBuilder private var historySection: some View {
        Section("Shielded Activity") {
            if wallet.history.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text("No shielded Zcash transactions synced yet.").font(.callout).foregroundStyle(.secondary)
                    Text("Share your shielded Unified Address above to receive Testnet ZEC, then click Sync.").font(.caption).foregroundStyle(.tertiary)
                }.padding(.vertical, 4)
            } else {
                ForEach(wallet.history) { item in
                    let isIn = item.direction.lowercased() == "incoming" || item.direction.lowercased() == "received"
                    let expanded = expandedMemos.contains(item.id)
                    let longMemo = (item.memoUntrusted?.count ?? 0) > 100 || (item.memoUntrusted?.contains("\n") ?? false)
                    VStack(alignment: .leading, spacing: 5) {
                        HStack(spacing: 8) {
                            Image(systemName: isIn ? "arrow.down.left.circle.fill" : "arrow.up.right.circle.fill").foregroundStyle(isIn ? .green : .secondary).accessibilityHidden(true)
                            Text(item.direction.capitalized).fontWeight(.medium)
                            ShieldedWalletPill(words: item.status.capitalized, color: item.status == "confirmed" ? .green : .orange)
                            if let pool = item.pool, !pool.isEmpty { ShieldedWalletPill(words: pool.capitalized, color: .secondary) }
                            Spacer()
                            Text("\(isIn ? "+" : "−")\(ZcashZatoshis.format(item.amountZatoshis))").monospacedDigit().fontWeight(.semibold).privacySensitive()
                        }
                        HStack(spacing: 8) {
                            Text(verbatim: item.txid).font(.caption2.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                            ShieldedCopyButton(text: item.txid, sensitive: false, accessibilityCopyLabel: "Copy transaction ID")
                            Spacer()
                            if let h = item.height { Text("Block \(h.formatted())").font(.caption2).monospacedDigit().foregroundStyle(.tertiary) }
                            if let fee = item.feeZatoshis, fee > 0 { Text("Fee \(ZcashZatoshis.format(fee))").font(.caption2).monospacedDigit().foregroundStyle(.tertiary) }
                        }
                        if let memo = item.memoUntrusted, !memo.isEmpty {
                            VStack(alignment: .leading, spacing: 3) {
                                Text("Untrusted memo · plain text only · never sent to Chat or MCP").font(.caption2).foregroundStyle(.secondary)
                                Text(verbatim: memo).font(.caption.monospaced()).lineLimit(expanded ? nil : 3).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                                if longMemo { Button(expanded ? "Show less" : "Show full memo") { if expanded { expandedMemos.remove(item.id) } else { expandedMemos.insert(item.id) } }.buttonStyle(.borderless).font(.caption2) }
                            }.padding(7).frame(maxWidth: .infinity, alignment: .leading).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                        }
                    }.padding(.vertical, 3)
                }
            }
        }
    }
    @ViewBuilder private var privacySection: some View {
        let torOn = Binding(get: { !wallet.allowDirectWithoutTor }, set: { on in if on { wallet.allowDirectWithoutTor = false } else { confirmDisableTor = true } })
        Section {
            LabeledContent("lightwalletd / Zaino") { HStack(spacing: 8) { Text(wallet.activeEndpoint.map { "\($0.host):\($0.port)" } ?? "Invalid").font(.caption.monospaced()).foregroundStyle(.secondary); Button("Configure…") { activeSheet = .endpoints }.controlSize(.small) } }
            if wallet.online && !wallet.isTorLocked {
                Toggle("Require Tor for Zcash", isOn: torOn)
                    .alert("Disable Tor for Zcash?", isPresented: $confirmDisableTor) { Button("Disable Tor", role: .destructive) { wallet.allowDirectWithoutTor = true }; Button("Keep Tor On", role: .cancel) {} } message: { Text("Direct mode exposes your IP address to the Zcash lightwalletd/Zaino server. Only disable Tor for troubleshooting.") }
            }
        } header: { Text("Transport & Server") } footer: {
            Text(wallet.isTorLocked ? "Tor is locked on by your Anon only profile." : ((wallet.allowDirectWithoutTor && wallet.online) ? "Direct mode is active — your IP is visible to the configured server. Turn Tor back on to protect privacy." : "Traffic is confined to your single configured TLS server over Tor."))
        }
    }
    @ViewBuilder private var recoverySection: some View {
        Section {
            if let o = wallet.opened {
                LabeledContent("Account Metadata") {
                    HStack(spacing: 6) {
                        Text("Birthday \(o.birthdayHeight.formatted()) · QSK \((o.useQsk ?? true) ? "Enabled" : "Off")").font(.caption).monospacedDigit().foregroundStyle(.secondary)
                        InfoButton("Birthday height & QSK", note: "Save your birthday height alongside your 24 words so future restores scan from creation instead of network activation. QSK marks ZIP-32 quantum-safe key derivation.")
                    }
                }
            }
            HStack(spacing: 10) {
                Button("Reveal 24-word Seed") { Task { do { activeSheet = .revealedSeed(try await wallet.revealRecoveryPhrase()) } catch { wallet.lastError = error.localizedDescription } } }
                Button("Export .cloakzcash…") { activeSheet = .recovery }.tip("Save a password-encrypted Zcash recovery file (separate from EVM .cloakvault v1 backups).")
                Spacer()
                Button(role: .destructive) { confirmForget = true } label: { Text("Forget Zcash Wallet").foregroundStyle(.red) }
                    .alert("Forget Zcash wallet?", isPresented: $confirmForget) { Button("Forget Wallet", role: .destructive) { wallet.forgetWallet() }; Button("Cancel", role: .cancel) {} } message: { Text("Removes local SQLCipher state and Keychain items for \(wallet.network.title). EVM wallets are unaffected. You need your 24-word Zcash seed to restore.") }
            }
        } header: { Text("Isolated Zcash Recovery") } footer: {
            Text("Zcash keys live in a dedicated Keychain namespace and are never included in EVM .cloakvault v1 exports.")
        }
    }
}

private struct ZcashPhraseGrid: View {
    let words: [String]
    var body: some View {
        Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 6) {
            ForEach(0..<(words.count + 3) / 4, id: \.self) { row in
                GridRow {
                    ForEach(row * 4..<min(row * 4 + 4, words.count), id: \.self) { i in
                        HStack(spacing: 4) {
                            Text("\(i + 1).").font(.caption).monospacedDigit().foregroundStyle(.secondary).frame(width: 22, alignment: .trailing)
                            Text(verbatim: words[i]).font(.caption.monospaced().weight(.medium))
                        }.padding(.horizontal, 6).padding(.vertical, 3).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                    }
                }
            }
        }.privacySensitive()
    }
}

private struct ZcashRevealedSeedSheet: View {
    let record: ZcashSeedRecord; let onDone: () -> Void
    var body: some View {
        ActionSheetChrome(title: "Zcash 24-Word Recovery Seed", subtitle: "Stored on this Mac only · never covered by EVM .cloakvault v1 exports.", symbol: "key.fill", width: 560) {
            VStack(alignment: .leading, spacing: 10) {
                ZcashPhraseGrid(words: record.mnemonic24.split(separator: " ").map(String.init))
                Text("Network: \(record.metadata.network.title) · Birthday height: \(record.metadata.birthdayHeight.formatted()) · Quantum-safe key (QSK): \(record.metadata.useQsk ? "Enabled" : "Off")").font(.caption).monospacedDigit().foregroundStyle(.secondary)
                Text("Write down all 24 words and your birthday height offline. Copied secrets clear automatically after 30 seconds.").font(.caption).foregroundStyle(.secondary)
            }.padding(20)
        } footer: {
            ShieldedCopyButton(text: record.mnemonic24, sensitive: true, label: "Copy 24-word seed"); Spacer()
            Button("Done") { ShieldedWalletClipboard.shared.clearNowIfOwned(); onDone() }.keyboardShortcut(.defaultAction)
        }
    }
}

private struct ZcashCreateSheet: View {
    let wallet: ZcashWallet; @Environment(\.dismiss) private var dismiss
    @State private var created: ZcashCreatedWallet?; @State private var error: String?; @State private var checkIndices = [1, 12, 24]; @State private var answers = ["", "", ""]; @State private var saving = false; @State private var hideWords = false
    private func wordMatches(_ slot: Int) -> Bool { guard let w = created?.mnemonic24.split(separator: " ").map(String.init), w.count == 24 else { return false }; return w[checkIndices[slot] - 1] == answers[slot].trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
    private var verified: Bool { (0..<3).allSatisfy(wordMatches) }
    var body: some View {
        ActionSheetChrome(title: "Create Zcash 24-Word Wallet", subtitle: "Write down all 24 words and your birthday height. Make sure nobody can see your screen.", symbol: "shield.lefthalf.filled", width: 580) {
            VStack(alignment: .leading, spacing: 12) {
                if let created {
                    if hideWords {
                        HStack { Text("24-word seed hidden.").font(.callout).foregroundStyle(.secondary); Spacer(); Button("Show Words") { hideWords = false }.controlSize(.small) }.padding(14).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8))
                    } else {
                        ZcashPhraseGrid(words: created.mnemonic24.split(separator: " ").map(String.init))
                    }
                    HStack(spacing: 8) {
                        Text("Birthday height: \(created.birthdayHeight.formatted()) · QSK: \(created.useQsk ? "Enabled" : "Off")").font(.caption).monospacedDigit().foregroundStyle(.secondary); Spacer()
                        Button(hideWords ? "Show" : "Hide") { hideWords.toggle() }.controlSize(.small)
                        ShieldedCopyButton(text: created.mnemonic24, sensitive: true, label: "Copy (30s)")
                    }
                    Divider(); Text("Confirm 3 words before saving to Keychain:").font(.caption.weight(.semibold))
                    HStack(spacing: 10) {
                        ForEach(0..<3, id: \.self) { i in
                            HStack(spacing: 4) {
                                TextField("Word #\(checkIndices[i])", text: $answers[i]).textFieldStyle(.roundedBorder)
                                Image(systemName: wordMatches(i) ? "checkmark.circle.fill" : "circle").font(.caption).foregroundStyle(wordMatches(i) ? .green : .secondary.opacity(0.4)).accessibilityHidden(true)
                            }
                        }
                    }
                } else if error == nil { ProgressView("Generating isolated 256-bit ZIP-32 seed…").frame(maxWidth: .infinity).padding(.vertical, 20) }
                if let error { ShieldedWalletProblemText(message: error) }
            }.padding(20)
        } footer: {
            Spacer(); Button("Cancel") { ShieldedWalletClipboard.shared.clearNowIfOwned(); dismiss() }.keyboardShortcut(.cancelAction).disabled(saving)
            Button(saving ? "Saving…" : "Save Wallet") {
                guard let c = created else { return }; saving = true
                Task { defer { saving = false }; do { try await wallet.saveVerifiedNewWallet(mnemonic24: c.mnemonic24, birthdayHeight: c.birthdayHeight, useQsk: c.useQsk); dismiss() } catch { self.error = error.localizedDescription } }
            }.buttonStyle(.cloakProminent).disabled(!verified || saving)
        }.interactiveDismissDisabled(saving).task { do { created = try await wallet.generateNewSeedForBackup() } catch { self.error = error.localizedDescription } }
    }
}

private struct ZcashRestoreSheet: View {
    let wallet: ZcashWallet; @Environment(\.dismiss) private var dismiss
    @State private var phrase = ""; @State private var birthday = ""; @State private var passphrase = ""; @State private var busy = false; @State private var error: String?
    private var wordCount: Int { phrase.split(whereSeparator: \.isWhitespace).count }
    var body: some View {
        ActionSheetChrome(title: "Restore 24-Word Zcash Wallet", subtitle: "12-word EVM Private Funds Wallet phrases are never valid for Zcash.", symbol: "arrow.counterclockwise.circle", width: 520) {
            VStack(alignment: .leading, spacing: 10) {
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text("24-word Zcash BIP-39 phrase").font(.caption).foregroundStyle(.secondary); Spacer()
                        Text("\(wordCount) / 24 words").font(.caption2.weight(.medium)).monospacedDigit().foregroundStyle(wordCount == 24 ? .green : (wordCount == 12 ? .orange : .secondary))
                    }
                    SecureField("", text: $phrase, prompt: Text("word1 word2 … word24")).labelsHidden().textFieldStyle(.roundedBorder).privacySensitive()
                    if wordCount == 12 { Text("That looks like a 12-word EVM phrase. Zcash requires its own 24-word seed.").font(.caption2).foregroundStyle(.orange) }
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text("Birthday height (optional — speeds up initial scan)").font(.caption).foregroundStyle(.secondary)
                    TextField("", text: $birthday, prompt: Text("e.g. 2800000")).labelsHidden().monospacedDigit().textFieldStyle(.roundedBorder)
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text("BIP-39 passphrase (unsupported in Beta v1 — leave blank)").font(.caption).foregroundStyle(.secondary)
                    SecureField("", text: $passphrase, prompt: Text("Leave blank")).labelsHidden().textFieldStyle(.roundedBorder)
                }
                if let error { ShieldedWalletProblemText(message: error) }
            }.padding(20)
        } footer: {
            Spacer(); Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).disabled(busy)
            Button(busy ? "Restoring…" : "Restore Wallet") {
                busy = true; error = nil; let b = UInt64(birthday.trimmingCharacters(in: .whitespacesAndNewlines))
                Task { defer { busy = false }; do { try await wallet.restoreWallet(mnemonic24: phrase, birthdayHeight: b, passphrase: passphrase.isEmpty ? nil : passphrase); dismiss() } catch { self.error = error.localizedDescription } }
            }.buttonStyle(.cloakProminent).disabled(wordCount != 24 || busy)
        }.interactiveDismissDisabled(busy)
    }
}

private struct ZcashSendSheet: View {
    let wallet: ZcashWallet; @Environment(\.dismiss) private var dismiss
    @State private var recipient = ""; @State private var amount = ""; @State private var memo = ""; @State private var prepared: ZcashPreparedPayment?; @State private var busy = false; @State private var error: String?
    private var memoBytes: Int { memo.trimmingCharacters(in: .whitespacesAndNewlines).utf8.count }
    private var routeLabel: String { switch wallet.transportDecision { case .torRequired: "Isolated Tor circuit"; case .directClearnetOptIn: "Direct clearnet (no Tor)"; case .offline: "Offline" } }
    var body: some View {
        ActionSheetChrome(title: prepared == nil ? "Send Zcash (ZEC)" : "Review Exact Zcash Send", subtitle: prepared == nil ? "Available: \(ZcashZatoshis.format(wallet.balances?.availableZatoshis ?? 0)) · \(routeLabel)" : "Verify every field before signing with Touch ID.", symbol: "paperplane.fill", width: 540) {
            VStack(alignment: .leading, spacing: 10) {
                if let r = prepared {
                    LabeledContent("Recipient") { Text(verbatim: r.recipient).font(.caption.monospaced()).lineLimit(2).truncationMode(.middle).textSelection(.enabled) }
                    LabeledContent("Pool / Privacy") { Text(verbatim: r.poolEffect).font(.caption) }
                    LabeledContent("Route") { Text(routeLabel).font(.caption).foregroundStyle(wallet.transportDecision == .directClearnetOptIn ? .orange : .secondary) }
                    Divider()
                    LabeledContent("Amount") { Text(ZcashZatoshis.format(r.amountZatoshis)).monospacedDigit() }
                    LabeledContent("Network Fee") { Text(ZcashZatoshis.format(r.feeZatoshis)).monospacedDigit() }
                    LabeledContent("Exact Total") { Text(ZcashZatoshis.format(r.totalZatoshis)).monospacedDigit().fontWeight(.semibold) }
                    LabeledContent("Expiry Height") { Text("\(r.expiryHeight.formatted()) · ~\(r.expectedConfirmations) conf").monospacedDigit().font(.caption).foregroundStyle(.secondary) }
                    if let m = r.memo, !m.isEmpty { LabeledContent("Encrypted Memo") { Text(verbatim: m).font(.caption.monospaced()).fixedSize(horizontal: false, vertical: true) } }
                    if wallet.proving { HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Generating local zero-knowledge proof & persisting journal…").font(.caption).foregroundStyle(.secondary) }.padding(.top, 4) }
                } else {
                    VStack(alignment: .leading, spacing: 4) { Text("Shielded Unified Address or ZIP-321 URI").font(.caption).foregroundStyle(.secondary); TextField("", text: $recipient, prompt: Text("utest1… or zcash:…")).labelsHidden().font(.callout.monospaced()).textFieldStyle(.roundedBorder) }
                    VStack(alignment: .leading, spacing: 4) { Text("Amount (ZEC · up to 8 decimal places)").font(.caption).foregroundStyle(.secondary); TextField("", text: $amount, prompt: Text("0.01")).labelsHidden().monospacedDigit().textFieldStyle(.roundedBorder) }
                    VStack(alignment: .leading, spacing: 4) {
                        HStack { Text("Encrypted shielded memo (optional)").font(.caption).foregroundStyle(.secondary); Spacer(); Text("\(memoBytes) / 512 bytes").font(.caption2).monospacedDigit().foregroundStyle(memoBytes > 512 ? .red : .secondary) }
                        TextField("", text: $memo, prompt: Text("Optional encrypted memo")).labelsHidden().textFieldStyle(.roundedBorder)
                    }
                }
                if let error { ShieldedWalletProblemText(message: error) }
            }.padding(20)
        } footer: {
            Button(wallet.proving ? "Cancel Before Broadcast" : "Cancel") { wallet.cancelPreparedOrProving(); dismiss() }.keyboardShortcut(.cancelAction)
            if prepared != nil && !wallet.proving { Button("Back") { prepared = nil; error = nil }.disabled(busy) }
            Spacer()
            if let r = prepared {
                Button(wallet.proving ? "Proving…" : "Approve with Touch ID & Send") {
                    busy = true; error = nil; Task { defer { busy = false }; do { _ = try await wallet.authorizeAndSend(reviewId: r.reviewId); dismiss() } catch { self.error = error.localizedDescription } }
                }.buttonStyle(.cloakProminent).disabled(busy || wallet.proving)
            } else {
                Button(busy ? "Validating…" : "Review Send") {
                    busy = true; error = nil; Task { defer { busy = false }; do { prepared = try await wallet.prepareSend(recipient: recipient, amountText: amount, memo: memo) } catch { self.error = error.localizedDescription } }
                }.buttonStyle(.cloakProminent).disabled(recipient.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || amount.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || memoBytes > 512 || busy)
            }
        }.interactiveDismissDisabled(busy || wallet.proving)
    }
}

private struct ZcashEndpointSheet: View {
    let wallet: ZcashWallet; @Environment(\.dismiss) private var dismiss; @State private var text = ""; @State private var error: String?
    var body: some View {
        let def = wallet.network.defaultEndpoint, fb = wallet.network.fallbackEndpoint
        ActionSheetChrome(title: "Zcash Server Endpoint", subtitle: "Single-endpoint isolation: Cloak allows outbound TLS strictly to this host:port (:443, :9067, or custom TLS port ≥1024).", symbol: "server.rack", width: 500) {
            VStack(alignment: .leading, spacing: 10) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Presets (\(wallet.network.title))").font(.caption).foregroundStyle(.secondary)
                    HStack(spacing: 8) {
                        Button("\(def.host):\(def.port)") { text = ""; error = nil }.controlSize(.small)
                        Button("\(fb.host):\(fb.port)") { text = "\(fb.host):\(fb.port)"; error = nil }.controlSize(.small)
                    }
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text("Custom host:port (leave blank for \(def.host):\(def.port))").font(.caption).foregroundStyle(.secondary)
                    TextField("", text: $text, prompt: Text("\(def.host):\(def.port)")).labelsHidden().font(.callout.monospaced()).textFieldStyle(.roundedBorder)
                }
                if let error { ShieldedWalletProblemText(message: error) }
            }.padding(20)
        } footer: {
            Spacer(); Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
            Button("Save Server") { let t = text.trimmingCharacters(in: .whitespacesAndNewlines); if !t.isEmpty && ZcashWallet.parseEndpoint(t) == nil { error = ZcashWalletError.invalidEndpoint.localizedDescription; return }; wallet.customEndpointText = t; dismiss() }.buttonStyle(.cloakProminent)
        }.onAppear { text = wallet.customEndpointText }
    }
}

private struct ZcashRecoveryExportSheet: View {
    let wallet: ZcashWallet; @Environment(\.dismiss) private var dismiss
    @State private var pass = ""; @State private var confirm = ""; @State private var busy = false; @State private var error: String?; @State private var saved: String?
    var body: some View {
        ActionSheetChrome(title: "Export Encrypted Zcash Backup", subtitle: "Portable PBKDF2 + ChaCha20-Poly1305 .cloakzcash archive with birthday height & QSK metadata.", symbol: "doc.badge.gearshape", width: 500) {
            VStack(alignment: .leading, spacing: 10) {
                SecureField("Recovery passphrase (at least 12 characters)", text: $pass).textFieldStyle(.roundedBorder)
                SecureField("Confirm passphrase", text: $confirm).textFieldStyle(.roundedBorder)
                Text(pass.isEmpty ? "Choose a strong passphrase of at least 12 characters." : (pass.count < 12 ? "\(pass.count) / 12 minimum characters" : (confirm.isEmpty ? "Confirm your passphrase below." : (pass == confirm ? "Passphrases match." : "Passphrases do not match.")))).font(.caption).foregroundStyle(pass.count >= 12 && pass == confirm ? .green : .secondary)
                if let error { ShieldedWalletProblemText(message: error) }; if let saved { InlineNoticeBanner(saved, tone: .ready) }
            }.padding(20)
        } footer: {
            Spacer(); Button("Done") { dismiss() }.disabled(busy)
            Button(busy ? "Exporting…" : "Save Backup…") {
                busy = true; error = nil
                Task {
                    defer { busy = false; pass = ""; confirm = "" }
                    do {
                        let exp = try await wallet.exportRecovery(passphrase: pass), panel = NSSavePanel(); panel.nameFieldStringValue = "Regents-Cloak-Zcash-\(wallet.network.rawValue).cloakzcash"
                        guard panel.runModal() == .OK, let dest = panel.url else { return }
                        try Places.writeOwnerOnlyAtomically(try JSONEncoder().encode(exp), to: dest); saved = "Saved encrypted Zcash recovery to \(dest.lastPathComponent)."
                    } catch { self.error = error.localizedDescription }
                }
            }.buttonStyle(.cloakProminent).disabled(busy || pass.count < 12 || pass != confirm)
        }.interactiveDismissDisabled(busy)
    }
}

private struct ZcashGuideSheet: View {
    @Environment(\.dismiss) private var dismiss
    private static let items: [(String, String, String)] = [
        ("shield.lefthalf.filled", "Testnet Beta & Mainnet Lock", "Zcash in Cloak currently runs on Testnet (utest1… addresses). Mainnet is compile-time locked until Phase 4 independent cryptographic security audit completes."),
        ("key.fill", "Isolated 24-Word ZIP-32 Custody", "Zcash uses a dedicated 24-word seed, birthday height, and separate 32-byte SQLCipher DB key in this Mac’s Keychain (never synced to iCloud). Existing 12-word EVM phrases and .cloakvault v1 backups never cover Zcash."),
        ("network.badge.shield.half.filled", "Tor-First Single-Endpoint Sandbox", "The SHA-256-verified cloak-zcash-wallet worker runs under macOS sandbox-exec (deny network*) and routes strictly to one active lightwalletd/Zaino TLS server over Tor by default."),
        ("checkmark.shield", "Pre-Broadcast Journal & Reconciliation", "Sends use exact integer zatoshis, 2-step review, Touch ID approval, and durable pre-broadcast journaling. If a broadcast drops mid-flight, Cloak enters Outcome Unknown and requires Reconcile before retrying."),
        ("text.bubble", "Inert Untrusted Memos", "Incoming encrypted memos render strictly as plain text and are never forwarded to Chat, Local Context, or Connected Apps / MCP."),
    ]
    var body: some View {
        ActionSheetChrome(title: "How Zcash Works in Cloak", subtitle: "Shielded-only architecture, custody isolation, and honest beta boundaries.", symbol: "shield.lefthalf.filled", width: 560) {
            VStack(alignment: .leading, spacing: 12) {
                ForEach(Self.items, id: \.1) { symbol, title, detail in
                    HStack(alignment: .top, spacing: 10) {
                        Image(systemName: symbol).font(.callout).foregroundStyle(.tint).frame(width: 22).padding(.top, 1).accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(title).font(.callout.weight(.semibold))
                            Text(detail).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }
            }.padding(20)
        } footer: {
            Text("Full guide: docs/zcash-wallet.md").font(.caption).foregroundStyle(.secondary); Spacer()
            Button("Done") { dismiss() }.buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction)
        }
    }
}
