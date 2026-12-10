import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

struct ZcashWalletView: View {
    private enum ActiveSheet: Identifiable {
        case create, restore, send, endpoints, recovery, revealedSeed(ZcashSeedRecord)
        var id: String {
            switch self {
            case .create: "create"; case .restore: "restore"; case .send: "send"
            case .endpoints: "endpoints"; case .recovery: "recovery"; case .revealedSeed: "revealedSeed"
            }
        }
    }
    @Bindable var wallet: ZcashWallet = .shared
    @State private var activeSheet: ActiveSheet?
    @State private var confirmForget = false; @State private var confirmDisableTor = false

    var body: some View {
        let packState = Launch.supervisor.runtimePacks.state(for: .zcash), hasPack = Launch.supervisor.manifest.pack(.zcash) != nil
        Form {
            Section {
                HStack(spacing: 8) {
                    ShieldedWalletPill(words: "Zcash Testnet Beta", color: .purple); ShieldedWalletPill(words: wallet.state.label, color: stateColor); transportPill; Spacer()
                    if wallet.hasWallet && wallet.opened != nil { Button("Lock") { wallet.lock() }.controlSize(.small) }
                }
                Text("Isolated 24-word ZIP-32 Zcash custody (separate Keychain namespace & SQLCipher DB). Mainnet is locked until Phase 4 independent security audit completes.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if hasPack && !packState.isReady {
                Section("Zcash Runtime Pack (anon_funds_zcash)") {
                    HStack {
                        Text(packState.isBusy ? "Downloading & verifying SHA-256 over Tor…" : "Install the isolated Rust Zcash worker to create or sync a wallet.").font(.callout).foregroundStyle(.secondary); Spacer()
                        if packState.isBusy { ProgressView().controlSize(.small); Button("Cancel") { Launch.supervisor.runtimePacks.cancel(.zcash) }.controlSize(.small) }
                        else { Button("Install over Tor") { Task { await wallet.installRuntimePack() } }.buttonStyle(.cloakProminent).controlSize(.small).disabled(!wallet.online || wallet.busy) }
                    }
                }
            }
            if let err = wallet.lastError { Section { ShieldedWalletProblemText(message: err) } }
            if let notice = wallet.lastBroadcastNotice { Section { InlineNoticeBanner(notice, tone: .ready) } }
            if case .outcomeUnknown(let txids) = wallet.state {
                Section("Post-Broadcast Reconciliation Needed") {
                    Text("Signed transaction(s) persisted locally (\(txids.count)), but chain confirmation is unknown. Reconcile before retrying to avoid double-spending.").font(.callout).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                    Button("Reconcile Pending") { Task { await wallet.reconcilePending() } }.buttonStyle(.cloakProminent).disabled(!wallet.online || wallet.busy)
                }
            }
            if !wallet.hasWallet {
                Section {
                    VStack(spacing: 14) {
                        Image(systemName: "shield.lefthalf.filled").font(.system(size: 32)).foregroundStyle(.tint)
                        Text("Hold and send Zcash (ZEC) in a shielded-only wallet over Tor.").multilineTextAlignment(.center)
                        Text("Uses a dedicated 24-word Zcash seed. Existing 12-word EVM phrases and .cloakvault v1 backups never apply to Zcash.").font(.caption).foregroundStyle(.secondary).multilineTextAlignment(.center)
                        HStack(spacing: 10) { Button("Create 24-word Wallet") { activeSheet = .create }.buttonStyle(.cloakProminent); Button("Restore 24-word Seed…") { activeSheet = .restore } }.controlSize(.large)
                    }.frame(maxWidth: .infinity).padding(.vertical, 22)
                }
            } else if wallet.opened == nil {
                Section("Zcash Wallet Locked") {
                    HStack {
                        Text("Unlock local SQLCipher vault to inspect balances or sync.").foregroundStyle(.secondary); Spacer()
                        Button(wallet.busy ? "Unlocking…" : "Unlock") { Task { do { try await wallet.unlock() } catch { wallet.lastError = error.localizedDescription } } }.buttonStyle(.cloakProminent).disabled(wallet.busy)
                    }
                }
            } else { balanceSection; receiveSection; historySection; privacySection; recoverySection }
        }.formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
        .sheet(item: $activeSheet) { sheet in
            switch sheet {
            case .create: ZcashCreateSheet(wallet: wallet)
            case .restore: ZcashRestoreSheet(wallet: wallet)
            case .send: ZcashSendSheet(wallet: wallet)
            case .endpoints: ZcashEndpointSheet(wallet: wallet)
            case .recovery: ZcashRecoveryExportSheet(wallet: wallet)
            case .revealedSeed(let record):
                ActionSheetChrome(title: "Zcash 24-Word Recovery Seed", width: 520) {
                    VStack(alignment: .leading, spacing: 10) {
                        ZcashPhraseGrid(words: record.mnemonic24.split(separator: " ").map(String.init))
                        Text("Network: \(record.metadata.network.title) · Birthday: \(record.metadata.birthdayHeight) · use_qsk: \(record.metadata.useQsk ? "true" : "false")").font(.caption.monospaced()).foregroundStyle(.secondary)
                        Text("Not included in EVM .cloakvault v1 exports. Copied secrets clear after 30s.").font(.caption).foregroundStyle(.secondary)
                    }.padding(20)
                } footer: {
                    ShieldedCopyButton(text: record.mnemonic24, sensitive: true, label: "Copy 24-word seed"); Spacer()
                    Button("Done") { ShieldedWalletClipboard.shared.clearNowIfOwned(); activeSheet = nil }.keyboardShortcut(.defaultAction)
                }
            }
        }
    }

    private var stateColor: Color { switch wallet.state { case .ready: .green; case .synchronizing, .pendingIncoming, .pendingOutgoing: .blue; case .outcomeUnknown, .migrationRequired, .networkDisagreement: .orange; case .locked, .offline: .gray } }
    @ViewBuilder private var transportPill: some View {
        switch wallet.transportDecision { case .offline: ShieldedWalletPill(words: "Offline", color: .gray); case .directClearnetOptIn: ShieldedWalletPill(words: "Direct · no Tor", color: .orange); case .torRequired: ShieldedWalletPill(words: wallet.torBootstrapping ? "Tor connecting…" : "Tor", color: .blue) }
    }
    @ViewBuilder private var balanceSection: some View {
        Section("Shielded Balance (Integer Zatoshis)") {
            let b = wallet.balances
            VStack(alignment: .leading, spacing: 6) {
                Text(ZcashZatoshis.format(b?.availableZatoshis ?? 0)).font(.system(size: 28, weight: .semibold, design: .rounded)).monospacedDigit().privacySensitive()
                HStack(spacing: 14) { Text("Total: \(ZcashZatoshis.format(b?.totalZatoshis ?? 0))"); Text("Pending: \(ZcashZatoshis.format(b?.pendingZatoshis ?? 0))"); Text("Locked: \(ZcashZatoshis.format(b?.lockedZatoshis ?? 0))") }.font(.caption).monospacedDigit().foregroundStyle(.secondary)
            }
            HStack(spacing: 10) {
                Button { activeSheet = .send } label: { Label("Send ZEC", systemImage: "paperplane.fill") }.buttonStyle(.cloakProminent).disabled(!wallet.online)
                if case .synchronizing = wallet.state { Button("Pause Sync") { Task { await wallet.pauseSync() } } } else { Button("Sync") { Task { await wallet.startSync() } }.disabled(!wallet.online) }
                Spacer(); if let s = wallet.syncState { Text("Height \(s.syncedHeight.formatted()) / \(s.chainTipHeight.formatted())").font(.caption).monospacedDigit().foregroundStyle(.secondary) }
            }
        }
    }
    @ViewBuilder private var receiveSection: some View {
        if let ua = wallet.receiveAddress?.unifiedAddress ?? wallet.opened?.unifiedAddress {
            Section("Shielded-Only Unified Address") {
                HStack(alignment: .top, spacing: 14) {
                    if let cg = QRCode.image(for: ua) { Image(decorative: cg, scale: 1).interpolation(.none).resizable().frame(width: 96, height: 96).padding(6).background(Color.white, in: RoundedRectangle(cornerRadius: 8)) }
                    VStack(alignment: .leading, spacing: 6) {
                        Text(verbatim: ua).font(.caption.monospaced()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        Text("Shielded receivers only — never leaks a transparent t-address.").font(.caption2).foregroundStyle(.secondary); ShieldedCopyButton(text: ua, sensitive: false, label: "Copy address")
                    }
                }
            }
        }
    }
    @ViewBuilder private var historySection: some View {
        Section("History & Untrusted Memos") {
            if wallet.history.isEmpty { Text("No shielded Zcash transactions synced yet.").font(.callout).foregroundStyle(.secondary) } else {
                ForEach(wallet.history) { item in
                    VStack(alignment: .leading, spacing: 4) {
                        HStack { Text(item.direction.capitalized).fontWeight(.medium); ShieldedWalletPill(words: item.status, color: item.status == "confirmed" ? .green : .orange); Spacer(); Text(ZcashZatoshis.format(item.amountZatoshis)).monospacedDigit().fontWeight(.semibold) }
                        Text(verbatim: item.txid).font(.caption2.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                        if let memo = item.memoUntrusted, !memo.isEmpty {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Untrusted memo (inert plain text · never forwarded to Chat/MCP)").font(.caption2).foregroundStyle(.secondary)
                                Text(verbatim: memo).font(.caption.monospaced()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                            }.padding(6).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 6))
                        }
                    }.padding(.vertical, 2)
                }
            }
        }
    }
    @ViewBuilder private var privacySection: some View {
        let torOn = Binding(get: { !wallet.allowDirectWithoutTor }, set: { on in if on { wallet.allowDirectWithoutTor = false } else { confirmDisableTor = true } })
        Section("Transport & Server") {
            LabeledContent("lightwalletd / Zaino") { HStack(spacing: 8) { Text(wallet.activeEndpoint.map { "\($0.host):\($0.port)" } ?? "Invalid").font(.caption.monospaced()).foregroundStyle(.secondary); Button("Configure…") { activeSheet = .endpoints }.controlSize(.small) } }
            if wallet.online && !wallet.isTorLocked {
                Toggle("Require Tor for Zcash", isOn: torOn)
                    .alert("Disable Tor for Zcash?", isPresented: $confirmDisableTor) { Button("Disable Tor", role: .destructive) { wallet.allowDirectWithoutTor = true }; Button("Keep Tor On", role: .cancel) {} } message: { Text("Direct mode exposes your IP address to the Zcash lightwalletd/Zaino server. Only disable Tor for troubleshooting.") }
            }
        }
    }
    @ViewBuilder private var recoverySection: some View {
        Section("Isolated Zcash Recovery") {
            HStack(spacing: 10) {
                Button("Reveal 24-word Seed") { Task { do { activeSheet = .revealedSeed(try await wallet.revealRecoveryPhrase()) } catch { wallet.lastError = error.localizedDescription } } }
                Button("Export Encrypted Recovery…") { activeSheet = .recovery }; Spacer()
                Button(role: .destructive) { confirmForget = true } label: { Text("Forget Zcash Wallet").foregroundStyle(.red) }
                    .alert("Forget Zcash wallet?", isPresented: $confirmForget) { Button("Forget Wallet", role: .destructive) { wallet.forgetWallet() }; Button("Cancel", role: .cancel) {} } message: { Text("Removes local SQLCipher state and Keychain items for \(wallet.network.title). You need your 24-word Zcash seed to restore.") }
            }
        }
    }
}

private struct ZcashPhraseGrid: View {
    let words: [String]
    var body: some View {
        Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 6) {
            ForEach(0..<(words.count + 3) / 4, id: \.self) { row in GridRow { ForEach(row * 4..<min(row * 4 + 4, words.count), id: \.self) { i in HStack(spacing: 4) { Text("\(i + 1).").font(.caption).monospacedDigit().foregroundStyle(.secondary).frame(width: 22, alignment: .trailing); Text(verbatim: words[i]).font(.caption.monospaced()) } } } }
        }.privacySensitive()
    }
}

private struct ZcashCreateSheet: View {
    let wallet: ZcashWallet; @Environment(\.dismiss) private var dismiss
    @State private var created: ZcashCreatedWallet?; @State private var error: String?; @State private var checkIndices = [1, 12, 24]; @State private var answers = ["", "", ""]; @State private var saving = false
    private var verified: Bool { guard let w = created?.mnemonic24.split(separator: " ").map(String.init), w.count == 24 else { return false }; return zip(checkIndices, answers).allSatisfy { w[$0 - 1] == $1.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() } }
    var body: some View {
        ActionSheetChrome(title: "Create Zcash 24-Word Wallet", subtitle: "Independent of EVM 12-word phrases and .cloakvault v1 files.", width: 560) {
            VStack(alignment: .leading, spacing: 12) {
                if let created {
                    ZcashPhraseGrid(words: created.mnemonic24.split(separator: " ").map(String.init))
                    HStack { Text("Birthday: \(created.birthdayHeight) · use_qsk: \(created.useQsk ? "true" : "false")").font(.caption.monospaced()).foregroundStyle(.secondary); Spacer(); ShieldedCopyButton(text: created.mnemonic24, sensitive: true, label: "Copy (30s)") }
                    Divider(); Text("Verify 3 words before saving:").font(.caption.weight(.semibold))
                    HStack(spacing: 10) { ForEach(0..<3, id: \.self) { i in TextField("Word #\(checkIndices[i])", text: $answers[i]).textFieldStyle(.roundedBorder) } }
                } else if error == nil { ProgressView("Generating 256-bit ZIP-32 seed…").frame(maxWidth: .infinity) }
                if let error { ShieldedWalletProblemText(message: error) }
            }.padding(20)
        } footer: {
            Spacer(); Button("Cancel") { ShieldedWalletClipboard.shared.clearNowIfOwned(); dismiss() }.keyboardShortcut(.cancelAction)
            Button(saving ? "Saving…" : "Save Wallet") {
                guard let c = created else { return }; saving = true
                Task { defer { saving = false }; do { try await wallet.saveVerifiedNewWallet(mnemonic24: c.mnemonic24, birthdayHeight: c.birthdayHeight, useQsk: c.useQsk); dismiss() } catch { self.error = error.localizedDescription } }
            }.buttonStyle(.cloakProminent).disabled(!verified || saving)
        }.task { do { created = try await wallet.generateNewSeedForBackup() } catch { self.error = error.localizedDescription } }
    }
}

private struct ZcashRestoreSheet: View {
    let wallet: ZcashWallet; @Environment(\.dismiss) private var dismiss
    @State private var phrase = ""; @State private var birthday = ""; @State private var passphrase = ""; @State private var busy = false; @State private var error: String?
    var body: some View {
        ActionSheetChrome(title: "Restore 24-Word Zcash Wallet", subtitle: "12-word EVM Private Funds Wallet phrases are never valid for Zcash.", width: 500) {
            VStack(alignment: .leading, spacing: 10) {
                VStack(alignment: .leading, spacing: 4) { Text("24-word Zcash BIP-39 phrase").font(.caption).foregroundStyle(.secondary); SecureField("", text: $phrase, prompt: Text("word1 word2 … word24")).labelsHidden().textFieldStyle(.roundedBorder).privacySensitive() }
                VStack(alignment: .leading, spacing: 4) { Text("Birthday height (optional · dual-candidate scan if blank)").font(.caption).foregroundStyle(.secondary); TextField("", text: $birthday, prompt: Text("e.g. 2800000")).labelsHidden().monospacedDigit().textFieldStyle(.roundedBorder) }
                VStack(alignment: .leading, spacing: 4) { Text("BIP-39 passphrase (unsupported in v1 — leave blank)").font(.caption).foregroundStyle(.secondary); SecureField("", text: $passphrase, prompt: Text("Leave blank")).labelsHidden().textFieldStyle(.roundedBorder) }
                if let error { ShieldedWalletProblemText(message: error) }
            }.padding(20)
        } footer: {
            Spacer(); Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).disabled(busy)
            Button(busy ? "Restoring…" : "Restore") {
                busy = true; error = nil; let b = UInt64(birthday.trimmingCharacters(in: .whitespacesAndNewlines))
                Task { defer { busy = false }; do { try await wallet.restoreWallet(mnemonic24: phrase, birthdayHeight: b, passphrase: passphrase.isEmpty ? nil : passphrase); dismiss() } catch { self.error = error.localizedDescription } }
            }.buttonStyle(.cloakProminent).disabled(phrase.isEmpty || busy)
        }
    }
}

private struct ZcashSendSheet: View {
    let wallet: ZcashWallet; @Environment(\.dismiss) private var dismiss
    @State private var recipient = ""; @State private var amount = ""; @State private var memo = ""; @State private var prepared: ZcashPreparedPayment?; @State private var busy = false; @State private var error: String?
    var body: some View {
        ActionSheetChrome(title: prepared == nil ? "Send Zcash (ZEC)" : "Review Exact Zcash Send", width: 520) {
            VStack(alignment: .leading, spacing: 10) {
                if let r = prepared {
                    LabeledContent("Recipient") { Text(verbatim: r.recipient).font(.caption.monospaced()).lineLimit(2).truncationMode(.middle) }
                    LabeledContent("Pool / Privacy") { Text(verbatim: r.poolEffect).font(.caption) }
                    LabeledContent("Amount") { Text(ZcashZatoshis.format(r.amountZatoshis)).monospacedDigit() }
                    LabeledContent("Network Fee") { Text(ZcashZatoshis.format(r.feeZatoshis)).monospacedDigit() }
                    LabeledContent("Exact Total") { Text(ZcashZatoshis.format(r.totalZatoshis)).monospacedDigit().fontWeight(.semibold) }
                    LabeledContent("Expiry Height") { Text("\(r.expiryHeight) · ~\(r.expectedConfirmations) conf").monospacedDigit().font(.caption) }
                    if let m = r.memo, !m.isEmpty { LabeledContent("Memo") { Text(verbatim: m).font(.caption.monospaced()) } }
                    if wallet.proving { HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Generating local zero-knowledge proof…").font(.caption).foregroundStyle(.secondary) } }
                } else {
                    VStack(alignment: .leading, spacing: 4) { Text("Shielded Unified Address or ZIP-321 URI").font(.caption).foregroundStyle(.secondary); TextField("", text: $recipient, prompt: Text("utest1… or zcash:…")).labelsHidden().font(.callout.monospaced()).textFieldStyle(.roundedBorder) }
                    VStack(alignment: .leading, spacing: 4) { Text("Amount (ZEC · up to 8 decimals)").font(.caption).foregroundStyle(.secondary); TextField("", text: $amount, prompt: Text("0.01")).labelsHidden().monospacedDigit().textFieldStyle(.roundedBorder) }
                    VStack(alignment: .leading, spacing: 4) { Text("Encrypted shielded memo (optional)").font(.caption).foregroundStyle(.secondary); TextField("", text: $memo, prompt: Text("Optional memo")).labelsHidden().textFieldStyle(.roundedBorder) }
                }
                if let error { ShieldedWalletProblemText(message: error) }
            }.padding(20)
        } footer: {
            Button(wallet.proving ? "Cancel Before Broadcast" : "Cancel") { wallet.cancelPreparedOrProving(); dismiss() }.keyboardShortcut(.cancelAction); Spacer()
            if let r = prepared {
                Button(wallet.proving ? "Proving…" : "Approve with Touch ID & Send") {
                    busy = true; error = nil; Task { defer { busy = false }; do { _ = try await wallet.authorizeAndSend(reviewId: r.reviewId); dismiss() } catch { self.error = error.localizedDescription } }
                }.buttonStyle(.cloakProminent).disabled(busy || wallet.proving)
            } else {
                Button(busy ? "Validating…" : "Review Send") {
                    busy = true; error = nil; Task { defer { busy = false }; do { prepared = try await wallet.prepareSend(recipient: recipient, amountText: amount, memo: memo) } catch { self.error = error.localizedDescription } }
                }.buttonStyle(.cloakProminent).disabled(recipient.isEmpty || amount.isEmpty || busy)
            }
        }
    }
}

private struct ZcashEndpointSheet: View {
    let wallet: ZcashWallet; @Environment(\.dismiss) private var dismiss; @State private var text = ""; @State private var error: String?
    var body: some View {
        ActionSheetChrome(title: "Zcash Server Endpoint", subtitle: "Custom server isolates traffic strictly to your chosen host:port (:443, :9067, or custom TLS port ≥1024).", width: 480) {
            VStack(alignment: .leading, spacing: 8) {
                Text("Endpoint (blank = \(wallet.network.defaultEndpoint.host):\(wallet.network.defaultEndpoint.port))").font(.caption).foregroundStyle(.secondary)
                TextField("", text: $text, prompt: Text("host:port")).labelsHidden().font(.callout.monospaced()).textFieldStyle(.roundedBorder)
                if let error { ShieldedWalletProblemText(message: error) }
            }.padding(20)
        } footer: {
            Spacer(); Button("Cancel") { dismiss() }
            Button("Save") { let t = text.trimmingCharacters(in: .whitespacesAndNewlines); if !t.isEmpty && ZcashWallet.parseEndpoint(t) == nil { error = ZcashWalletError.invalidEndpoint.localizedDescription; return }; wallet.customEndpointText = t; dismiss() }.buttonStyle(.cloakProminent)
        }.onAppear { text = wallet.customEndpointText }
    }
}

private struct ZcashRecoveryExportSheet: View {
    let wallet: ZcashWallet; @Environment(\.dismiss) private var dismiss
    @State private var pass = ""; @State private var confirm = ""; @State private var busy = false; @State private var error: String?; @State private var saved: String?
    var body: some View {
        ActionSheetChrome(title: "Export Zcash Recovery", subtitle: "Portable PBKDF2 + ChaCha20-Poly1305 backup with use_qsk & birthday metadata.", width: 480) {
            VStack(alignment: .leading, spacing: 10) {
                SecureField("Recovery passphrase (≥12 chars)", text: $pass).textFieldStyle(.roundedBorder); SecureField("Confirm passphrase", text: $confirm).textFieldStyle(.roundedBorder)
                if let error { ShieldedWalletProblemText(message: error) }; if let saved { InlineNoticeBanner(saved, tone: .ready) }
            }.padding(20)
        } footer: {
            Spacer(); Button("Done") { dismiss() }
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
        }
    }
}
