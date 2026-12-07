import AppKit
import CloakChat
import CloakControl
import LocalAuthentication
import SwiftUI
import UniformTypeIdentifiers

/// Portable password-encrypted wallet backup & restore sheet (`PAY05` / `PAY07`).
///
/// - **Export:** Touch ID / Mac password authenticated; encrypts all present self-custodial
///   EVM wallet keys (`Venice Base`, `Boundless Tempo`, `Arc Mainnet`) with PBKDF2-HMAC-SHA512
///   (600,000 rounds) + `ChaChaPoly` AEAD into an owner-only `0o600` `.cloakvault` file.
/// - **Restore:** Decrypts a `.cloakvault` file locally, previews every address before writing,
///   and restores missing keys into macOS Keychain without ever overwriting a different existing wallet.
struct WalletRecoverySheet: View {
    enum Mode: String, CaseIterable, Identifiable {
        case export = "Back Up"
        case restore = "Restore"

        var id: Self { self }
    }

    let wallet: Wallet
    let veniceMode: VeniceMode
    var surplusMode: SurplusMode? = nil
    let arcMode: ArcMode
    var onVaultSealed: (@MainActor (Data, [WalletRecoveryVault.WalletKind: String]) async -> Void)? = nil
    @Environment(\.dismiss) private var dismiss

    @State private var mode: Mode = .export
    @State private var passphrase = ""
    @State private var confirmPassphrase = ""
    @State private var busy = false
    @State private var errorMessage: String?
    @State private var successMessage: String?

    // Restore state
    @State private var selectedBackupURL: URL?
    @State private var restorePassphrase = ""
    @State private var unlockedPayload: WalletRecoveryVault.Payload?

    private var exportableWallets: [(kind: WalletRecoveryVault.WalletKind, address: String)] {
        var list: [(WalletRecoveryVault.WalletKind, String)] = []
        if let addr = veniceMode.presence.address { list.append((.venice, addr)) }
        if let addr = surplusMode?.presence.address { list.append((.surplus, addr)) }
        if let addr = wallet.presence.address { list.append((.tempo, addr)) }
        if let addr = arcMode.presence.address { list.append((.arc, addr)) }
        return list
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "lock.shield")
                    .font(.title2)
                    .foregroundStyle(.tint)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Wallet Recovery")
                        .font(.headline)
                    HStack(spacing: 2) {
                        Text("An encrypted backup of the wallet keys on this Mac.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        InfoButton(
                            "Encryption",
                            note: "PBKDF2-HMAC-SHA512 (600,000 rounds) with ChaChaPoly, in a file only you can read. It holds the Venice, Boundless and Arc wallet keys."
                        )
                    }
                }
                Spacer()
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 14)

            Divider()

            Form {
                Section {
                    Picker("Action", selection: $mode) {
                        ForEach(Mode.allCases) { item in
                            Text(item.rawValue).tag(item)
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                }

                if let errorMessage {
                    Section {
                        Label(errorMessage, systemImage: "exclamationmark.triangle.fill")
                            .foregroundStyle(.orange)
                            .font(.callout)
                    }
                }
                if let successMessage {
                    Section {
                        Label(successMessage, systemImage: "checkmark.circle.fill")
                            .foregroundStyle(.green)
                            .font(.callout)
                    }
                }

                switch mode {
                case .export:
                    exportSections
                case .restore:
                    restoreSections
                }
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)

            Divider()

            HStack {
                Text("Never synced to iCloud · Zero telemetry")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 14)
        }
        .frame(width: 580, height: 520)
        .task {
            await wallet.find()
            await veniceMode.findWallet()
            await surplusMode?.findWallet()
            await arcMode.findWallet()
        }
        .onChange(of: mode) { _, _ in
            errorMessage = nil
            successMessage = nil
        }
        .onDisappear {
            passphrase = ""
            confirmPassphrase = ""
            restorePassphrase = ""
            unlockedPayload = nil
        }
    }

    @ViewBuilder
    private var exportSections: some View {
        Section("Wallets") {
            if exportableWallets.isEmpty {
                Text("No wallets on this Mac yet. Create a Venice, Boundless or Arc wallet first.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else {
                ForEach(exportableWallets, id: \.kind) { item in
                    VStack(alignment: .leading, spacing: 4) {
                        HStack {
                            Text(item.kind.title)
                                .fontWeight(.medium)
                            Spacer()
                            CopyButton("Copy \(item.kind.title) address", side: 20, text: item.address)
                        }
                        Text(item.address)
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(.vertical, 2)
                }
            }
        }

        if !exportableWallets.isEmpty {
            Section {
                SecureField("Recovery passphrase (≥12 characters)", text: $passphrase)
                SecureField("Confirm recovery passphrase", text: $confirmPassphrase)
                if !passphrase.isEmpty && passphrase.count < WalletRecoveryVault.minimumPassphraseLength {
                    Text("Use at least \(WalletRecoveryVault.minimumPassphraseLength) characters (\(passphrase.count)/\(WalletRecoveryVault.minimumPassphraseLength)).")
                        .font(.caption)
                        .foregroundStyle(.orange)
                } else if !confirmPassphrase.isEmpty && passphrase != confirmPassphrase {
                    Text("Passphrases do not match.")
                        .font(.caption)
                        .foregroundStyle(.orange)
                }
                HStack {
                    Spacer()
                    Button(busy ? "Encrypting…" : "Save Backup…") {
                        exportVault()
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(
                        busy
                            || passphrase.count < WalletRecoveryVault.minimumPassphraseLength
                            || passphrase != confirmPassphrase
                    )
                }
            } header: {
                Text("Encrypt & Save")
            } footer: {
                Text("Asks for Touch ID first. Keep the file and passphrase apart: Cloak can't recover a forgotten passphrase.")
            }
        }
    }

    @ViewBuilder
    private var restoreSections: some View {
        Section("Backup File") {
            HStack {
                if let url = selectedBackupURL {
                    Text(url.lastPathComponent)
                        .font(.callout.monospaced())
                        .lineLimit(1)
                        .truncationMode(.middle)
                } else {
                    Text("No file chosen")
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("Choose File…") { pickBackupFile() }
                    .controlSize(.small)
            }
            if selectedBackupURL != nil {
                HStack(spacing: 8) {
                    SecureField("Backup passphrase", text: $restorePassphrase)
                    Button(busy ? "Unlocking…" : "Unlock") {
                        unlockBackup()
                    }
                    .controlSize(.small)
                    .disabled(busy || restorePassphrase.isEmpty)
                }
            }
        }

        if let payload = unlockedPayload {
            Section {
                ForEach(payload.entries) { entry in
                    let status = existingStatus(for: entry)
                    VStack(alignment: .leading, spacing: 4) {
                        HStack {
                            Text(entry.kind.title)
                                .fontWeight(.medium)
                            Spacer()
                            CopyButton("Copy \(entry.kind.title) address", side: 20, text: entry.address)
                            StatusPill(status.label, status.tone)
                        }
                        Text(entry.address)
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(.vertical, 2)
                }
                HStack {
                    Spacer()
                    Button(busy ? "Restoring…" : "Restore Missing Wallets to Keychain") {
                        restoreMissingWallets(from: payload)
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(busy || !payload.entries.contains { existingStatus(for: $0).canImport })
                }
            } header: {
                Text("In Backup")
            } footer: {
                Text("Backed up \(payload.exportedAt.formatted(date: .abbreviated, time: .shortened)). Cloak never replaces a different wallet already on this Mac.")
            }
        }
    }

    private func existingStatus(for entry: WalletRecoveryVault.Entry) -> (label: String, tone: Tone, canImport: Bool) {
        let presence: WalletPresence? = switch entry.kind {
        case .venice: veniceMode.presence
        case .surplus: surplusMode?.presence
        case .tempo: wallet.presence
        case .arc: arcMode.presence
        }
        guard let presence else {
            return ("Unavailable", .off, false)
        }
        switch presence {
        case .absent:
            return ("Ready", .ready, true)
        case .held(let currentAddress):
            if currentAddress.lowercased() == entry.address.lowercased() {
                return ("Already here", .off, false)
            }
            return ("Different wallet", .attention, false)
        case .looking, .creating:
            return ("Checking…", .working, false)
        case .unreadable:
            return ("Keychain locked", .attention, false)
        }
    }

    private func exportVault() {
        busy = true
        errorMessage = nil
        successMessage = nil
        let targets = exportableWallets
        let secretPass = passphrase

        Task {
            defer { busy = false }
            let context = LAContext()
            var authError: NSError?
            guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &authError) else {
                errorMessage = "Device authentication is unavailable."
                return
            }
            do {
                let ok = try await context.evaluatePolicy(
                    .deviceOwnerAuthentication,
                    localizedReason: "Authenticate to export an encrypted backup of your Cloak wallet keys.")
                guard ok else { return }
            } catch let laError as LAError where laError.code == .userCancel || laError.code == .appCancel || laError.code == .systemCancel {
                return
            } catch {
                errorMessage = "Authentication failed."
                return
            }

            let sealedData: Data
            do {
                sealedData = try await Task.detached(priority: .userInitiated) {
                    var entries: [WalletRecoveryVault.Entry] = []
                    for item in targets {
                        let keyBytes: Data
                        switch item.kind {
                        case .venice: keyBytes = try VeniceWalletKeychain.key()
                        case .surplus: keyBytes = try SurplusWalletKeychain.key()
                        case .tempo: keyBytes = try WalletKeychain.key()
                        case .arc: keyBytes = try ArcWalletKeychain.key()
                        }
                        let hex = "0x" + keyBytes.map { String(format: "%02x", $0) }.joined()
                        entries.append(WalletRecoveryVault.Entry(kind: item.kind, address: item.address, privateKeyHex: hex))
                    }
                    return try WalletRecoveryVault.seal(entries: entries, passphrase: secretPass)
                }.value
            } catch {
                errorMessage = error.localizedDescription
                return
            }

            let panel = NSSavePanel()
            let dateTag = ISO8601DateFormatter.string(from: .now, timeZone: .current, formatOptions: [.withFullDate])
            panel.nameFieldStringValue = "Regents-Cloak-Wallets-\(dateTag).\(WalletRecoveryVault.fileExtension)"
            panel.canCreateDirectories = true
            panel.isExtensionHidden = false
            guard panel.runModal() == .OK, let dest = panel.url else { return }

            do {
                try WalletRecoveryVault.write(sealedData, to: dest)
                if let onVaultSealed {
                    let addresses = Dictionary(uniqueKeysWithValues: targets.map { ($0.kind, $0.address) })
                    await onVaultSealed(sealedData, addresses)
                }
                passphrase = ""
                confirmPassphrase = ""
                successMessage = "Saved encrypted backup (\(targets.count) \(targets.count == 1 ? "wallet" : "wallets")) to \(dest.lastPathComponent), readable only by you."
            } catch {
                errorMessage = "Could not write backup file: \(error.localizedDescription)"
            }
        }
    }

    private func pickBackupFile() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        if let vaultType = UTType(filenameExtension: WalletRecoveryVault.fileExtension) {
            panel.allowedContentTypes = [vaultType, .json]
        }
        guard panel.runModal() == .OK, let url = panel.url else { return }
        selectedBackupURL = url
        unlockedPayload = nil
        errorMessage = nil
        successMessage = nil
    }

    private func unlockBackup() {
        guard let url = selectedBackupURL else { return }
        busy = true
        errorMessage = nil
        successMessage = nil
        let pass = restorePassphrase
        Task {
            defer { busy = false }
            do {
                let raw = try Data(contentsOf: url)
                let payload = try await Task.detached(priority: .userInitiated) {
                    try WalletRecoveryVault.open(data: raw, passphrase: pass)
                }.value
                unlockedPayload = payload
            } catch {
                unlockedPayload = nil
                errorMessage = error.localizedDescription
            }
        }
    }

    private func restoreMissingWallets(from payload: WalletRecoveryVault.Payload) {
        busy = true
        errorMessage = nil
        successMessage = nil
        Task {
            defer {
                busy = false
                restorePassphrase = ""
                unlockedPayload = nil
            }
            var restoredCount = 0
            var skippedCount = 0
            var restoreFailure: String?
            for entry in payload.entries {
                guard existingStatus(for: entry).canImport, var keyData = entry.keyData else {
                    skippedCount += 1
                    continue
                }
                defer { Places.zeroize(&keyData) }
                do {
                    switch entry.kind {
                    case .venice:
                        try await VeniceWalletKeychain.store(key: keyData, address: entry.address)
                    case .surplus:
                        try await SurplusWalletKeychain.store(key: keyData, address: entry.address)
                    case .tempo:
                        try await WalletKeychain.store(key: keyData, address: entry.address)
                    case .arc:
                        try await ArcWalletKeychain.store(key: keyData, address: entry.address)
                    }
                    restoredCount += 1
                } catch {
                    restoreFailure = "Failed restoring \(entry.kind.title): \(error.localizedDescription)"
                    break
                }
            }
            await wallet.find()
            await veniceMode.findWallet()
            await surplusMode?.findWallet()
            await arcMode.findWallet()
            if let restoreFailure {
                errorMessage = restoreFailure
            } else {
                successMessage = "Restored \(restoredCount) \(restoredCount == 1 ? "wallet" : "wallets") into macOS Keychain\(skippedCount > 0 ? " (\(skippedCount) skipped)" : "")."
            }
        }
    }
}
