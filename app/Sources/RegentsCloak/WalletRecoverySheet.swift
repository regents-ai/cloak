import AppKit
import CloakChat
import CloakControl
import CloakFFI
import LocalAuthentication
import SwiftUI
import UniformTypeIdentifiers
struct WalletRecoverySheet: View {
    enum Mode: String, CaseIterable, Identifiable {
        case export = "Back Up", restore = "Restore"
        var id: Self { self }
    }
    let wallet: Wallet; let veniceMode: VeniceMode; var surplusMode: SurplusMode? = nil; let arcMode: ArcMode
    var onVaultSealed: (@MainActor (Data, [WalletRecoveryVault.WalletKind: String]) async throws -> Void)? = nil
    @Environment(\.dismiss) private var dismiss
    @State private var mode: Mode = .export
    @State private var passphrase = ""; @State private var confirmPassphrase = ""
    @State private var busy = false; @State private var errorMessage: String?; @State private var successMessage: String?
    @State private var selectedBackupURL: URL?; @State private var restorePassphrase = ""; @State private var unlockedPayload: WalletRecoveryVault.Payload?
    @State private var taskmarketWalletAddress: String?; @State private var restoreLimit = 50
    private var trimmedPassphraseCount: Int { passphrase.trimmingCharacters(in: .whitespacesAndNewlines).count }
    private var exportableWallets: [(kind: WalletRecoveryVault.WalletKind, address: String)] {
        [(.venice, veniceMode.presence.address), (.surplus, surplusMode?.presence.address), (.tempo, wallet.presence.address), (.arc, arcMode.presence.address), (.opengradient, AppDelegate.current?.openGradientMode.presence.address), (.taskmarket, taskmarketWalletAddress)]
            .compactMap { k, a in a.map { (k, $0) } }
    }
    var body: some View {
        ActionSheetChrome(
            title: "Wallet Recovery", subtitle: "An encrypted backup of the wallet keys on this Mac.",
            symbol: "lock.shield", width: 580, height: 520, onDismissRequest: { if !busy { dismiss() } }
        ) {
            InfoButton("Encryption", note: "PBKDF2-HMAC-SHA512 (600,000 rounds) with ChaChaPoly, in a file only you can read. It covers all 6 self-custodial EVM wallets (Venice, Surplus, Boundless, Arc, OpenGradient, and Taskmarket).")
        } content: {
            Form {
                Section {
                    let modeChoices = ForEach(Mode.allCases) { Text($0.rawValue).tag($0) }
                    ViewThatFits(in: .horizontal) {
                        Picker("Action", selection: $mode) { modeChoices }.pickerStyle(.segmented).labelsHidden()
                        Picker("Action", selection: $mode) { modeChoices }.pickerStyle(.menu).labelsHidden()
                    }
                }
                Section { InlineNoticeBanner(WalletRecoveryVault.zcashNonOverlapWarning, tone: .working) }
                if let errorMessage { Section { InlineNoticeBanner(errorMessage, tone: .attention) } }
                if let successMessage { Section { InlineNoticeBanner(successMessage, tone: .ready) } }
                if mode == .export { exportSections } else { restoreSections }
            }.formStyle(.grouped).scrollContentBackground(.hidden)
        } footer: {
            Text(onVaultSealed != nil ? "Saved on this Mac & synced encrypted to iPhone Guardian" : "Stored on this Mac only")
                .font(.caption).foregroundStyle(.secondary).lineLimit(2).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            Button("Done") { dismiss() }.keyboardShortcut(.cancelAction).disabled(busy).fixedSize()
        }
        .task {
            await wallet.find(); await veniceMode.findWallet(); await surplusMode?.findWallet(); await arcMode.findWallet(); await AppDelegate.current?.openGradientMode.findWallet()
            taskmarketWalletAddress = Self.loadTaskmarketWalletAddress(dataDir: Launch.layout.support.path)
        }
        .onChange(of: mode) { errorMessage = nil; successMessage = nil }
        .modalEditingGuard(busy || !passphrase.isEmpty || !confirmPassphrase.isEmpty || !restorePassphrase.isEmpty)
        .onDisappear { passphrase = ""; confirmPassphrase = ""; restorePassphrase = ""; unlockedPayload = nil }
    }
    @ViewBuilder private var exportSections: some View {
        Section("Wallets") {
            if exportableWallets.isEmpty {
                Text("No EVM wallets on this Mac yet. Create a Venice, Surplus, Boundless, Arc, OpenGradient, or Taskmarket wallet first.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else {
                ForEach(exportableWallets, id: \.kind) { item in
                    VStack(alignment: .leading, spacing: 4) {
                        HStack { Text(item.kind.title).fontWeight(.medium); Spacer(); CopyButton("Copy \(item.kind.title) address", side: 20, text: item.address) }
                        Text(item.address).font(.caption.monospaced()).foregroundStyle(.secondary).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    }.padding(.vertical, 2)
                }
            }
        }
        if !exportableWallets.isEmpty {
            Section {
                SecureField("Passphrase", text: $passphrase, prompt: Text("At least \(WalletRecoveryVault.minimumPassphraseLength) characters"))
                SecureField("Confirm", text: $confirmPassphrase, prompt: Text("Re-enter passphrase"))
                if !passphrase.isEmpty && trimmedPassphraseCount < WalletRecoveryVault.minimumPassphraseLength {
                    Text("Use at least \(WalletRecoveryVault.minimumPassphraseLength) characters excluding leading/trailing spaces (\(trimmedPassphraseCount.formatted())/\(WalletRecoveryVault.minimumPassphraseLength)).")
                        .font(.caption).monospacedDigit().foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                } else if !confirmPassphrase.isEmpty && passphrase != confirmPassphrase {
                    Text("Passphrases do not match.").font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                }
                HStack {
                    Spacer()
                    Button(busy ? "Encrypting…" : "Save Backup…", action: exportVault).buttonStyle(.cloakProminent).fixedSize()
                        .disabled(busy || trimmedPassphraseCount < WalletRecoveryVault.minimumPassphraseLength || passphrase != confirmPassphrase)
                }
            } header: { Text("Encrypt & Save") } footer: { Text("Asks for Touch ID first. Keep the file and passphrase apart: Cloak can't recover a forgotten passphrase.") }
        }
    }
    @ViewBuilder private var restoreSections: some View {
        Section("Backup File") {
            HStack(spacing: 8) {
                if let url = selectedBackupURL {
                    Text(url.lastPathComponent).font(.callout.monospaced()).lineLimit(1).truncationMode(.middle).help(url.path)
                } else { Text("No file chosen").foregroundStyle(.secondary) }
                Spacer(minLength: 8); Button("Choose File…", action: pickBackupFile).controlSize(.small).fixedSize().disabled(busy)
            }
            if selectedBackupURL != nil {
                HStack(spacing: 8) {
                    SecureField("Backup passphrase", text: $restorePassphrase, prompt: Text("Backup passphrase")).labelsHidden().textFieldStyle(.roundedBorder)
                    Button(busy ? "Unlocking…" : "Unlock", action: unlockBackup).controlSize(.small).fixedSize().disabled(busy || restorePassphrase.isEmpty)
                }
            }
        }
        if let payload = unlockedPayload {
            Section {
                if payload.entries.isEmpty {
                    Text("This backup file contains no wallet entries.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else {
                    let shown = Array(payload.entries.prefix(restoreLimit)), rem = payload.entries.count - shown.count
                    ForEach(shown) { entry in
                        let st = existingStatus(for: entry)
                        VStack(alignment: .leading, spacing: 4) {
                            let titleView = Text(entry.kind.title).fontWeight(.medium).fixedSize(horizontal: false, vertical: true)
                            let trailingView = HStack(spacing: 6) {
                                CopyButton("Copy \(entry.kind.title) address", side: 20, text: entry.address)
                                StatusPill(st.label, st.tone).fixedSize()
                            }
                            ViewThatFits(in: .horizontal) {
                                HStack(spacing: 8) { titleView; Spacer(minLength: 6); trailingView }
                                VStack(alignment: .leading, spacing: 4) { titleView; HStack { Spacer(minLength: 0); trailingView } }
                            }
                            Text(entry.address).font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        }.padding(.vertical, 2)
                    }
                    if rem > 0 {
                        Button("Show \(min(50, rem)) more (\(rem.formatted()) remaining)") { restoreLimit += 50 }
                            .buttonStyle(.cloakPush).controlSize(.small).frame(maxWidth: .infinity)
                    }
                    HStack {
                        Spacer()
                        Button(busy ? "Restoring…" : "Restore Missing Wallets") { restoreMissingWallets(from: payload) }
                            .buttonStyle(.cloakProminent).fixedSize().disabled(busy || !payload.entries.contains { existingStatus(for: $0).canImport })
                    }
                }
            } header: { Text("In Backup") } footer: { Text("Backed up \(payload.exportedAt.formatted(date: .abbreviated, time: .shortened)). Cloak never replaces a different wallet already on this Mac.") }
        }
    }
    private func existingStatus(for entry: WalletRecoveryVault.Entry) -> (label: String, tone: Tone, canImport: Bool) {
        let tmPresence: WalletPresence = taskmarketWalletAddress.map { .held(address: $0) } ?? .absent
        let p: WalletPresence? = switch entry.kind { case .venice: veniceMode.presence; case .surplus: surplusMode?.presence; case .tempo: wallet.presence; case .arc: arcMode.presence; case .opengradient: AppDelegate.current?.openGradientMode.presence; case .taskmarket: tmPresence }
        guard let p else { return ("Unavailable", .off, false) }
        switch p {
        case .absent: return ("Ready", .ready, true)
        case .held(let cur): return cur.lowercased() == entry.address.lowercased() ? ("Already here", .off, false) : ("Different wallet", .attention, false)
        case .looking, .creating: return ("Checking…", .working, false)
        case .unreadable: return ("Keychain locked", .attention, false)
        }
    }
    private func exportVault() {
        busy = true; errorMessage = nil; successMessage = nil
        let targets = exportableWallets, secretPass = passphrase
        Task {
            defer { busy = false }
            let ctx = LAContext(); var authErr: NSError?
            guard ctx.canEvaluatePolicy(.deviceOwnerAuthentication, error: &authErr) else { errorMessage = "Device authentication is unavailable."; return }
            do { guard try await ctx.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: "Authenticate to export an encrypted backup of your Cloak wallet keys.") else { return } }
            catch let e as LAError where e.code == .userCancel || e.code == .appCancel || e.code == .systemCancel { return }
            catch { errorMessage = "Authentication failed."; return }
            let sealedData: Data
            let dataDir = Launch.layout.support.path
            do {
                sealedData = try await Task.detached(priority: .userInitiated) {
                    let entries: [WalletRecoveryVault.Entry] = try targets.map { item in
                        if item.kind == .taskmarket {
                            guard let tm = WalletRecoveryVault.exportTaskmarketEntry(dataDir: dataDir) else {
                                throw WalletRecoveryVault.VaultError.invalidEntry("Taskmarket wallet is not sealed in vault.")
                            }
                            return tm
                        }
                        var keyData: Data = switch item.kind { case .venice: try VeniceWalletKeychain.key(); case .surplus: try SurplusWalletKeychain.key(); case .tempo: try WalletKeychain.key(); case .arc: try ArcWalletKeychain.key(); case .opengradient: try OpenGradientWalletKeychain.key(); case .taskmarket: Data() }
                        defer { Places.zeroize(&keyData) }
                        return WalletRecoveryVault.Entry(kind: item.kind, address: item.address, privateKeyHex: "0x" + keyData.map { String(format: "%02x", $0) }.joined())
                    }
                    return try WalletRecoveryVault.seal(entries: entries, passphrase: secretPass)
                }.value
            } catch { errorMessage = error.localizedDescription; return }
            let panel = NSSavePanel()
            let tag = ISO8601DateFormatter.string(from: .now, timeZone: .current, formatOptions: [.withFullDate])
            panel.nameFieldStringValue = "Regents-Cloak-Wallets-\(tag).\(WalletRecoveryVault.fileExtension)"
            panel.canCreateDirectories = true; panel.isExtensionHidden = false
            guard await panel.presentAsync() == .OK, let dest = panel.url else { return }
            do {
                try WalletRecoveryVault.write(sealedData, to: dest)
            } catch { errorMessage = "Could not write backup file: \(error.localizedDescription)"; return }
            do {
                if let onVaultSealed { try await onVaultSealed(sealedData, Dictionary(uniqueKeysWithValues: targets.map { ($0.kind, $0.address) })) }
                passphrase = ""; confirmPassphrase = ""
                let syncNote = onVaultSealed != nil ? " and synced to iPhone Guardian" : ""
                successMessage = "Saved encrypted backup (\(targets.count.formatted()) \(targets.count == 1 ? "wallet" : "wallets")) to \(dest.lastPathComponent)\(syncNote), readable only by you."
            } catch {
                errorMessage = "Saved \(dest.lastPathComponent) on this Mac, but Guardian sync failed: \(error.localizedDescription)"
            }
        }
    }
    private func pickBackupFile() {
        guard !busy else { return }
        busy = true
        Task {
            defer { busy = false }
            let panel = NSOpenPanel(); panel.canChooseFiles = true; panel.canChooseDirectories = false; panel.allowsMultipleSelection = false
            if let t = UTType(filenameExtension: WalletRecoveryVault.fileExtension) { panel.allowedContentTypes = [t, .json] }
            guard await panel.presentAsync() == .OK, let url = panel.url else { return }
            selectedBackupURL = url; unlockedPayload = nil; restoreLimit = 50; errorMessage = nil; successMessage = nil
        }
    }
    private func unlockBackup() {
        guard let url = selectedBackupURL else { return }
        busy = true; errorMessage = nil; successMessage = nil; let pass = restorePassphrase
        Task {
            defer { busy = false }
            do {
                let raw = try Data(contentsOf: url)
                unlockedPayload = try await Task.detached(priority: .userInitiated) { try WalletRecoveryVault.open(data: raw, passphrase: pass) }.value
                restoreLimit = 50
            } catch { unlockedPayload = nil; errorMessage = error.localizedDescription }
        }
    }
    private func restoreMissingWallets(from payload: WalletRecoveryVault.Payload) {
        busy = true; errorMessage = nil; successMessage = nil
        Task {
            defer { busy = false; restorePassphrase = ""; unlockedPayload = nil }
            var restored = 0, skipped = 0; var failure: String?
            for entry in payload.entries {
                guard existingStatus(for: entry).canImport, var keyData = entry.keyData else { skipped += 1; continue }
                defer { Places.zeroize(&keyData) }
                do {
                    switch entry.kind {
                    case .venice: try await VeniceWalletKeychain.store(key: keyData, address: entry.address)
                    case .surplus: try await SurplusWalletKeychain.store(key: keyData, address: entry.address)
                    case .tempo: try await WalletKeychain.store(key: keyData, address: entry.address)
                    case .arc: try await ArcWalletKeychain.store(key: keyData, address: entry.address)
                    case .opengradient: try await OpenGradientWalletKeychain.store(key: keyData, address: entry.address)
                    case .taskmarket: try WalletRecoveryVault.importTaskmarketWallet(privateKeyHex: entry.privateKeyHex, dataDir: Launch.layout.support.path)
                    }
                    restored += 1
                } catch { failure = "Failed restoring \(entry.kind.title): \(error.localizedDescription)"; break }
            }
            await wallet.find(); await veniceMode.findWallet(); await surplusMode?.findWallet(); await arcMode.findWallet(); await AppDelegate.current?.openGradientMode.findWallet(); AppDelegate.current?.openGradientMode.refreshStatus()
            taskmarketWalletAddress = Self.loadTaskmarketWalletAddress(dataDir: Launch.layout.support.path)
            if let failure { errorMessage = failure }
            else { successMessage = "Restored \(restored.formatted()) \(restored == 1 ? "wallet" : "wallets") into macOS Keychain\(skipped > 0 ? " (\(skipped.formatted()) skipped)" : "")." }
        }
    }
    private static func loadTaskmarketWalletAddress(dataDir: String) -> String? {
        struct DirReq: Encodable { let dataDir: String }
        struct Snap: Decodable { struct WS: Decodable { let walletAddress: String?; let keyStoredInVault: Bool }; let walletStatus: WS? }
        guard let snap: Snap = try? CloakFFI.invoke("taskmarket.snapshot", params: DirReq(dataDir: dataDir)),
              let ws = snap.walletStatus, ws.keyStoredInVault, let addr = ws.walletAddress, !addr.isEmpty else { return nil }
        return addr
    }
}
