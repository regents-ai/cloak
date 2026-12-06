import CloakControl
import SwiftUI

/// The Shielded Wallet window: a RAILGUN wallet for USDC and ETH, in dev
/// builds only.
struct ShieldedWalletView: View {
    static var isAvailable: Bool {
        #if CLOAK_SHIELDED_WALLET_DEV
        Bundle.main.bundleIdentifier == "sh.regents.cloak.dev" || Places.isWalletPreview
        #else
        false
        #endif
    }

    var body: some View {
        #if CLOAK_SHIELDED_WALLET_DEV
        // Each opening starts with fresh screens: no sheet, typed secret or
        // shown phrase outlives a closing of the window.
        WalletScreens(wallet: .shared)
            .id(ShieldedWallet.shared.visit)
            .frame(minWidth: 520, minHeight: 440)
        #else
        EmptyView()
        #endif
    }
}

#if CLOAK_SHIELDED_WALLET_DEV
private struct WalletScreens: View {
    let wallet: ShieldedWallet
    @State private var creating = false
    @State private var adding = false

    var body: some View {
        switch wallet.phase {
        case .closed, .opening:
            ProgressView()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .noWallet where creating:
            CreateWallet(wallet: wallet) { creating = false }
        case .noWallet:
            Form {
                NetworkSection(wallet: wallet)
                Section {
                    VStack(spacing: 16) {
                        Image(systemName: "lock.shield")
                            .font(.system(size: 34))
                            .foregroundStyle(.tint)
                        Text("Hold and send USDC and ETH privately on Ethereum.")
                            .multilineTextAlignment(.center)
                        HStack(spacing: 10) {
                            Button("Create wallet") { creating = true }
                                .buttonStyle(.borderedProminent)
                            Button("Add existing") { adding = true }
                        }
                        .controlSize(.large)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 28)
                }
            }
            .formStyle(.grouped)
            .sheet(isPresented: $adding) { AddWallet(wallet: wallet) }
        case .needsTestChain:
            Form {
                NetworkSection(wallet: wallet)
                Section {
                    HStack {
                        Text("Run a chain on this Mac with test funds.")
                        Spacer()
                        if wallet.startingTestChain {
                            ProgressView()
                                .controlSize(.small)
                            Text("Starting…")
                                .foregroundStyle(.secondary)
                        } else {
                            Button("Start") { wallet.startTestChain() }
                                .disabled(!wallet.online)
                        }
                    }
                    ProblemText(wallet: wallet, place: .testChain)
                } footer: {
                    ShieldedWalletOfflineNote(wallet: wallet)
                }
            }
            .formStyle(.grouped)
        case .ready(let opened):
            WalletForm(wallet: wallet, opened: opened)
        case .failed(let message):
            Form {
                NetworkSection(wallet: wallet)
                Section {
                    ShieldedWalletProblemText(message: message)
                    HStack {
                        Button("Try again") { wallet.reopen() }
                        Spacer()
                        ForgetButton(wallet: wallet)
                    }
                    ProblemText(wallet: wallet, place: .forget)
                }
            }
            .formStyle(.grouped)
        }
    }
}

private struct NetworkSection: View {
    @Bindable var wallet: ShieldedWallet

    var body: some View {
        Section {
            Picker(selection: $wallet.network) {
                ForEach(ShieldedWalletNetwork.allCases) { network in
                    Text(network.title).tag(network)
                }
            } label: {
                HStack(spacing: 8) {
                    Text("Network")
                    if wallet.network == .testChain { ShieldedWalletPill.testFunds }
                }
            }
        }
    }
}

private struct WalletForm: View {
    let wallet: ShieldedWallet
    let opened: ShieldedWalletOpened
    @State private var action: ShieldedWalletAction.Kind?
    @State private var phrase: String?

    var body: some View {
        Form {
            NetworkSection(wallet: wallet)
            Section {
                if let snapshot = wallet.snapshot {
                    ForEach(snapshot.privateTokens, id: \.token) { token in
                        PrivateRow(token: token)
                    }
                } else {
                    Text("Sync to see balances.")
                        .foregroundStyle(.secondary)
                }
            } header: {
                HStack(spacing: 8) {
                    Text("Private")
                    if !opened.canSend { ShieldedWalletPill(words: "View only", color: .gray) }
                }
            }
            Section {
                if opened.canSend {
                    HStack(spacing: 10) {
                        Button("Deposit") { action = .deposit }
                        Button("Send") { action = .send }
                        Button("Withdraw") { action = .withdraw }
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.large)
                    .disabled(!wallet.online)
                }
                SyncRow(wallet: wallet)
                ProblemText(wallet: wallet, place: .sync)
                if wallet.network == .testChain, opened.canSend {
                    HStack {
                        Button("Test funds") { wallet.addTestFunds() }
                            .disabled(!wallet.online)
                        if wallet.faucets > 0 {
                            ProgressView()
                                .controlSize(.small)
                        }
                    }
                    ProblemText(wallet: wallet, place: .testFunds)
                }
            } footer: {
                ShieldedWalletOfflineNote(wallet: wallet)
            }
            if opened.canSend, let snapshot = wallet.snapshot {
                Section("Public") {
                    ForEach(snapshot.publicTokens, id: \.token) { token in
                        Text(ShieldedAmount(units: token.amount, decimals: token.decimals, symbol: token.symbol).formatted)
                            .monospacedDigit()
                    }
                }
            }
            Section("Addresses") {
                LabeledContent("Private address") { ShieldedWalletAddress(address: opened.privateAddress) }
                if let address = opened.publicAddress {
                    LabeledContent("Public address") { ShieldedWalletAddress(address: address) }
                }
            }
            Section {
                if opened.canSend {
                    Button("Recovery phrase") {
                        Task { phrase = await wallet.recoveryPhrase() }
                    }
                    ProblemText(wallet: wallet, place: .recoveryPhrase)
                }
                ForgetButton(wallet: wallet)
                ProblemText(wallet: wallet, place: .forget)
            }
        }
        .formStyle(.grouped)
        .sheet(item: $action) { kind in
            ShieldedWalletActionSheet(wallet: wallet, opened: opened, kind: kind)
        }
        .sheet(isPresented: Binding(get: { phrase != nil }, set: { if !$0 { phrase = nil } })) {
            VStack(alignment: .leading, spacing: 20) {
                Text("Recovery phrase")
                    .font(.title2.weight(.semibold))
                PhraseGrid(words: phrase?.components(separatedBy: " ") ?? [])
                HStack {
                    Spacer()
                    Button("Done") { phrase = nil }
                        .keyboardShortcut(.defaultAction)
                }
            }
            .padding(24)
            .frame(width: 460)
        }
    }
}

private struct PrivateRow: View {
    let token: ShieldedWalletSnapshot.Private

    var body: some View {
        HStack(spacing: 8) {
            Text(ShieldedAmount(units: token.available, decimals: token.decimals, symbol: token.symbol).formatted)
                .monospacedDigit()
            Spacer()
            if !token.pending.isZero {
                Text(ShieldedAmount(units: token.pending, decimals: token.decimals, symbol: token.symbol).formatted)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
                ShieldedWalletPill(words: "Pending", color: .orange)
                InfoButton("Pending", note: "New funds wait for an innocence check before they can be spent.")
            }
        }
    }
}

private struct SyncRow: View {
    let wallet: ShieldedWallet

    var body: some View {
        HStack(spacing: 8) {
            // The time since the last save moves on by itself.
            TimelineView(.everyMinute) { _ in
                Text(status)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
            Spacer()
            if wallet.syncs > 0 {
                ProgressView()
                    .controlSize(.small)
                Button("Cancel") { wallet.endSession() }
            }
            Button("Sync") { wallet.sync() }
                .disabled(!wallet.online)
        }
    }

    private var status: String {
        if wallet.syncs > 0 {
            guard let progress = wallet.syncProgress else { return "Syncing…" }
            return "Block \(progress.block.formatted()) of \(progress.target.formatted())"
        }
        guard let snapshot = wallet.snapshot else { return "Not synced yet" }
        let block = "Block \(snapshot.block.formatted())"
        guard let savedAt = wallet.savedAt else { return block }
        return "\(block) · \(savedAt.formatted(.relative(presentation: .named)))"
    }
}

private struct ForgetButton: View {
    let wallet: ShieldedWallet
    @State private var asking = false

    var body: some View {
        Button("Forget wallet", role: .destructive) { asking = true }
            .alert("Forget this wallet?", isPresented: $asking) {
                Button("Forget wallet", role: .destructive) { wallet.forget() }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("You’ll need its recovery phrase or viewing key to add it again.")
            }
    }
}

private struct CreateWallet: View {
    let wallet: ShieldedWallet
    let finish: () -> Void
    @State private var phrase: String?
    @State private var problem: String?
    @State private var saved = false
    @State private var attempt = 0

    var body: some View {
        Form {
            Section("Recovery phrase") {
                if let phrase {
                    PhraseGrid(words: phrase.components(separatedBy: " "))
                    HStack(alignment: .top) {
                        Text("Write these 12 words down. Anyone who has them can spend from this wallet, and nothing can recover them.")
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer()
                        CopyButton(text: phrase)
                            .overhanging()
                    }
                    Toggle("I saved them", isOn: $saved)
                        .toggleStyle(.checkbox)
                } else if problem == nil {
                    ProgressView()
                        .frame(maxWidth: .infinity)
                }
                if let problem {
                    ShieldedWalletProblemText(message: problem)
                    if phrase == nil {
                        Button("Try again") { attempt += 1 }
                    }
                }
            }
            Section {
                HStack {
                    Spacer()
                    Button("Cancel", action: finish)
                        .keyboardShortcut(.cancelAction)
                    Button("Continue", action: save)
                        .keyboardShortcut(.defaultAction)
                        .disabled(phrase == nil || !saved)
                }
            }
        }
        .formStyle(.grouped)
        .task(id: attempt) {
            problem = nil
            do {
                phrase = try await wallet.newPhrase()
            } catch {
                problem = ShieldedWallet.message(for: error)
            }
        }
    }

    private func save() {
        guard let phrase else { return }
        do {
            try wallet.create(phrase: phrase)
            finish()
        } catch {
            problem = ShieldedWallet.message(for: error)
        }
    }
}

private struct AddWallet: View {
    let wallet: ShieldedWallet
    @Environment(\.dismiss) private var dismiss
    @State private var kind = Kind.phrase
    @State private var secret = ""
    @State private var problem: String?
    @State private var adding = false

    private enum Kind {
        case phrase, viewingKey
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Add wallet")
                .font(.title2.weight(.semibold))
            Picker("Kind", selection: $kind) {
                Text("Phrase").tag(Kind.phrase)
                Text("Viewing key").tag(Kind.viewingKey)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            SecureField(kind == .phrase ? "Recovery phrase" : "Viewing key", text: $secret)
                .textFieldStyle(.roundedBorder)
                .privacySensitive()
            if let problem { ShieldedWalletProblemText(message: problem) }
            HStack {
                if adding {
                    ProgressView()
                        .controlSize(.small)
                }
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Add", action: add)
                    .keyboardShortcut(.defaultAction)
                    .disabled(secret.isEmpty || adding)
            }
        }
        .padding(24)
        .frame(width: 440)
        .onChange(of: kind) {
            secret = ""
            problem = nil
        }
    }

    private func add() {
        let entry: ShieldedWalletSecret = switch kind {
        // A phrase is its words, in lower case, one space apart.
        case .phrase: .phrase(secret.lowercased().split(whereSeparator: \.isWhitespace).joined(separator: " "))
        case .viewingKey: .viewingKey(secret.trimmingCharacters(in: .whitespacesAndNewlines))
        }
        problem = nil
        adding = true
        Task {
            defer { adding = false }
            do {
                try await wallet.add(entry)
                dismiss()
            } catch {
                problem = ShieldedWallet.message(for: error)
            }
        }
    }
}

/// The words of a recovery phrase, numbered, three to a row.
private struct PhraseGrid: View {
    let words: [String]

    var body: some View {
        Grid(alignment: .leading, horizontalSpacing: 24, verticalSpacing: 10) {
            ForEach(0..<(words.count + 2) / 3, id: \.self) { row in
                GridRow {
                    ForEach(row * 3..<min(row * 3 + 3, words.count), id: \.self) { index in
                        HStack(spacing: 8) {
                            Text("\(index + 1)")
                                .monospacedDigit()
                                .foregroundStyle(.secondary)
                                .frame(minWidth: 18, alignment: .trailing)
                            Text(words[index])
                                .monospaced()
                        }
                    }
                }
            }
        }
        .privacySensitive()
        .padding(.vertical, 6)
    }
}

private struct ProblemText: View {
    let wallet: ShieldedWallet
    let place: ShieldedWallet.Place

    var body: some View {
        if let problem = wallet.problem, problem.place == place {
            ShieldedWalletProblemText(message: problem.message)
        }
    }
}

/// Why the network buttons are off, under them, while the security profile
/// keeps the wallet off the network.
struct ShieldedWalletOfflineNote: View {
    let wallet: ShieldedWallet

    var body: some View {
        if !wallet.online {
            Text("Choose All modes in Settings to sync. Saved results stay available offline.")
        }
    }
}

/// A problem, beside the control that caused it.
struct ShieldedWalletProblemText: View {
    let message: String

    var body: some View {
        Label(message, systemImage: "exclamationmark.circle.fill")
            .font(.callout)
            .foregroundStyle(.red)
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// A state word on a faint tint of its colour.
struct ShieldedWalletPill: View {
    let words: String
    let color: Color

    /// On everything on the test chain, so nobody mistakes it for real money.
    static var testFunds: Self { Self(words: "Test funds", color: .purple) }

    var body: some View {
        Text(words)
            .font(.caption2.weight(.semibold))
            .foregroundStyle(color)
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .background(color.opacity(0.14), in: Capsule())
    }
}

/// An address or transaction hash, shortened, in full under the pointer,
/// with Copy.
struct ShieldedWalletAddress: View {
    let address: String

    var body: some View {
        HStack(spacing: 4) {
            Text(Self.short(address))
                .monospaced()
                .tip(address)
            CopyButton(text: address)
                .overhanging()
        }
    }

    /// `0x` or `0zk`, the first four characters after it, `..`, the last four.
    static func short(_ value: String) -> String {
        let prefix = value.hasPrefix("0zk") ? "0zk" : value.hasPrefix("0x") ? "0x" : ""
        let rest = value.dropFirst(prefix.count)
        guard rest.count > 8 else { return value }
        return "\(prefix)\(rest.prefix(4))..\(rest.suffix(4))"
    }
}
#endif
