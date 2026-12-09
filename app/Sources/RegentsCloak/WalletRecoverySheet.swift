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
    var onVaultSealed: (@MainActor (Data, [WalletRecoveryVault.WalletKind: String]) async -> Void)? = nil
    @Environment(\.dismiss) private var dismiss
    @State private var mode: Mode = .export
    @State private var passphrase = ""; @State private var confirmPassphrase = ""
    @State private var busy = false; @State private var errorMessage: String?; @State private var successMessage: String?
    @State private var selectedBackupURL: URL?; @State private var restorePassphrase = ""; @State private var unlockedPayload: WalletRecoveryVault.Payload?
    @State private var taskmarketWalletAddress: String?
    private var exportableWallets: [(kind: WalletRecoveryVault.WalletKind, address: String)] {
        [(.venice, veniceMode.presence.address), (.surplus, surplusMode?.presence.address), (.tempo, wallet.presence.address), (.arc, arcMode.presence.address), (.opengradient, AppDelegate.current.openGradientMode.presence.address), (.taskmarket, taskmarketWalletAddress)]
            .compactMap { k, a in a.map { (k, $0) } }
    }
    var body: some View {
        ActionSheetChrome(title: "Wallet Recovery", subtitle: "An encrypted backup of the wallet keys on this Mac.", symbol: "lock.shield", width: 580, height: 520) {
            InfoButton("Encryption", note: "PBKDF2-HMAC-SHA512 (600,000 rounds) with ChaChaPoly, in a file only you can read. It holds the Venice, Boundless and Arc wallet keys.")
        } content: {
            Form {
                Section { Picker("Action", selection: $mode) { ForEach(Mode.allCases) { Text($0.rawValue).tag($0) } }.pickerStyle(.segmented).labelsHidden() }
                Section { InlineNoticeBanner(WalletRecoveryVault.zcashNonOverlapWarning, tone: .working) }
                if let errorMessage { Section { InlineNoticeBanner(errorMessage, tone: .attention) } }
                if let successMessage { Section { InlineNoticeBanner(successMessage, tone: .ready) } }
                if mode == .export { exportSections } else { restoreSections }
            }.formStyle(.grouped).scrollContentBackground(.hidden)
        } footer: {
            Text("Stored on this Mac only").font(.caption).foregroundStyle(.secondary); Spacer()
            Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
        }
        .task {
            await wallet.find(); await veniceMode.findWallet(); await surplusMode?.findWallet(); await arcMode.findWallet(); await AppDelegate.current.openGradientMode.findWallet()
            taskmarketWalletAddress = Self.loadTaskmarketWalletAddress(dataDir: Launch.layout.support.path)
        }
        .onChange(of: mode) { errorMessage = nil; successMessage = nil }
        .onDisappear { passphrase = ""; confirmPassphrase = ""; restorePassphrase = ""; unlockedPayload = nil }
    }
    @ViewBuilder private var exportSections: some View {
        Section("Wallets") {
            if exportableWallets.isEmpty {
                Text("No wallets on this Mac yet. Create a Venice, Boundless or Arc wallet first.").font(.callout).foregroundStyle(.secondary)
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
                SecureField("Recovery passphrase (≥12 characters)", text: $passphrase)
                SecureField("Confirm recovery passphrase", text: $confirmPassphrase)
                if !passphrase.isEmpty && passphrase.count < WalletRecoveryVault.minimumPassphraseLength {
                    Text("Use at least \(WalletRecoveryVault.minimumPassphraseLength) characters (\(passphrase.count)/\(WalletRecoveryVault.minimumPassphraseLength)).").font(.caption).foregroundStyle(.orange)
                } else if !confirmPassphrase.isEmpty && passphrase != confirmPassphrase {
                    Text("Passphrases do not match.").font(.caption).foregroundStyle(.orange)
                }
                HStack {
                    Spacer()
                    Button(busy ? "Encrypting…" : "Save Backup…", action: exportVault).buttonStyle(.cloakProminent)
                        .disabled(busy || passphrase.count < WalletRecoveryVault.minimumPassphraseLength || passphrase != confirmPassphrase)
                }
            } header: { Text("Encrypt & Save") } footer: { Text("Asks for Touch ID first. Keep the file and passphrase apart: Cloak can't recover a forgotten passphrase.") }
        }
    }
    @ViewBuilder private var restoreSections: some View {
        Section("Backup File") {
            HStack {
                if let url = selectedBackupURL { Text(url.lastPathComponent).font(.callout.monospaced()).lineLimit(1).truncationMode(.middle) }
                else { Text("No file chosen").foregroundStyle(.secondary) }
                Spacer(); Button("Choose File…", action: pickBackupFile).controlSize(.small)
            }
            if selectedBackupURL != nil {
                HStack(spacing: 8) {
                    SecureField("Backup passphrase", text: $restorePassphrase)
                    Button(busy ? "Unlocking…" : "Unlock", action: unlockBackup).controlSize(.small).disabled(busy || restorePassphrase.isEmpty)
                }
            }
        }
        if let payload = unlockedPayload {
            Section {
                ForEach(payload.entries) { entry in
                    let st = existingStatus(for: entry)
                    VStack(alignment: .leading, spacing: 4) {
                        HStack { Text(entry.kind.title).fontWeight(.medium); Spacer(); CopyButton("Copy \(entry.kind.title) address", side: 20, text: entry.address); StatusPill(st.label, st.tone) }
                        Text(entry.address).font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    }.padding(.vertical, 2)
                }
                HStack {
                    Spacer()
                    Button(busy ? "Restoring…" : "Restore Missing Wallets to Keychain") { restoreMissingWallets(from: payload) }
                        .buttonStyle(.cloakProminent).disabled(busy || !payload.entries.contains { existingStatus(for: $0).canImport })
                }
            } header: { Text("In Backup") } footer: { Text("Backed up \(payload.exportedAt.formatted(date: .abbreviated, time: .shortened)). Cloak never replaces a different wallet already on this Mac.") }
        }
    }
    private func existingStatus(for entry: WalletRecoveryVault.Entry) -> (label: String, tone: Tone, canImport: Bool) {
        let tmPresence: WalletPresence = taskmarketWalletAddress.map { .held(address: $0) } ?? .absent
        let p: WalletPresence? = switch entry.kind { case .venice: veniceMode.presence; case .surplus: surplusMode?.presence; case .tempo: wallet.presence; case .arc: arcMode.presence; case .opengradient: AppDelegate.current.openGradientMode.presence; case .taskmarket: tmPresence }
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
                            struct DirReq: Encodable { let dataDir: String }
                            struct TmEntry: Decodable { let address: String; let chainId: UInt64; let privateKeyHex: String }
                            guard let tm: TmEntry? = try CloakFFI.invoke("taskmarket.export_wallet_entry", params: DirReq(dataDir: dataDir)), let tm else {
                                throw WalletRecoveryVault.VaultError.invalidEntry("Taskmarket wallet is not sealed in vault.")
                            }
                            return WalletRecoveryVault.Entry(kind: .taskmarket, address: tm.address, privateKeyHex: tm.privateKeyHex, chainID: tm.chainId)
                        }
                        let bytes: Data = switch item.kind { case .venice: try VeniceWalletKeychain.key(); case .surplus: try SurplusWalletKeychain.key(); case .tempo: try WalletKeychain.key(); case .arc: try ArcWalletKeychain.key(); case .opengradient: try OpenGradientWalletKeychain.key(); case .taskmarket: Data() }
                        return WalletRecoveryVault.Entry(kind: item.kind, address: item.address, privateKeyHex: "0x" + bytes.map { String(format: "%02x", $0) }.joined())
                    }
                    return try WalletRecoveryVault.seal(entries: entries, passphrase: secretPass)
                }.value
            } catch { errorMessage = error.localizedDescription; return }
            let panel = NSSavePanel()
            let tag = ISO8601DateFormatter.string(from: .now, timeZone: .current, formatOptions: [.withFullDate])
            panel.nameFieldStringValue = "Regents-Cloak-Wallets-\(tag).\(WalletRecoveryVault.fileExtension)"
            panel.canCreateDirectories = true; panel.isExtensionHidden = false
            guard panel.runModal() == .OK, let dest = panel.url else { return }
            do {
                try WalletRecoveryVault.write(sealedData, to: dest)
                if let onVaultSealed { await onVaultSealed(sealedData, Dictionary(uniqueKeysWithValues: targets.map { ($0.kind, $0.address) })) }
                passphrase = ""; confirmPassphrase = ""
                successMessage = "Saved encrypted backup (\(targets.count) \(targets.count == 1 ? "wallet" : "wallets")) to \(dest.lastPathComponent), readable only by you."
            } catch { errorMessage = "Could not write backup file: \(error.localizedDescription)" }
        }
    }
    private func pickBackupFile() {
        let panel = NSOpenPanel(); panel.canChooseFiles = true; panel.canChooseDirectories = false; panel.allowsMultipleSelection = false
        if let t = UTType(filenameExtension: WalletRecoveryVault.fileExtension) { panel.allowedContentTypes = [t, .json] }
        guard panel.runModal() == .OK, let url = panel.url else { return }
        selectedBackupURL = url; unlockedPayload = nil; errorMessage = nil; successMessage = nil
    }
    private func unlockBackup() {
        guard let url = selectedBackupURL else { return }
        busy = true; errorMessage = nil; successMessage = nil; let pass = restorePassphrase
        Task {
            defer { busy = false }
            do {
                let raw = try Data(contentsOf: url)
                unlockedPayload = try await Task.detached(priority: .userInitiated) { try WalletRecoveryVault.open(data: raw, passphrase: pass) }.value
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
                    case .taskmarket:
                        struct ImportReq: Encodable { let dataDir, privateKeyHex: String }
                        let _: TMWalletStatus = try CloakFFI.invoke("taskmarket.import_wallet", params: ImportReq(dataDir: Launch.layout.support.path, privateKeyHex: entry.privateKeyHex))
                    }
                    restored += 1
                } catch { failure = "Failed restoring \(entry.kind.title): \(error.localizedDescription)"; break }
            }
            await wallet.find(); await veniceMode.findWallet(); await surplusMode?.findWallet(); await arcMode.findWallet(); await AppDelegate.current.openGradientMode.findWallet(); AppDelegate.current.openGradientMode.refreshStatus()
            taskmarketWalletAddress = Self.loadTaskmarketWalletAddress(dataDir: Launch.layout.support.path)
            if let failure { errorMessage = failure }
            else { successMessage = "Restored \(restored) \(restored == 1 ? "wallet" : "wallets") into macOS Keychain\(skipped > 0 ? " (\(skipped) skipped)" : "")." }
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
