#if CLOAK_SHIELDED_WALLET_DEV
import SwiftUI

/// Deposit, Send or Withdraw: the person fills in the action, reviews the
/// engine's quote, and only then sends it once. Both Review and the final
/// confirm action are single-flight so a double-click or Return key repeat
/// during proving cannot enqueue a duplicate on-chain broadcast.
struct ShieldedWalletActionSheet: View {
    let wallet: ShieldedWallet
    let opened: ShieldedWalletOpened
    let kind: ShieldedWalletAction.Kind
    @Environment(\.dismiss) private var dismiss
    @State private var tokenID: String?
    @State private var amount = ""
    @State private var recipient = ""
    @State private var problem: Problem?
    @State private var quotes = 0
    @State private var review: Review?
    @State private var sends = 0
    @State private var step: ShieldedWalletSendStep?
    @State private var transactions: [String] = []

    private enum Field {
        case amount, to, action
    }

    private struct Problem {
        let field: Field
        let message: String
    }

    /// A token the action can move, with how much of it the wallet can spend.
    private struct Token: Identifiable {
        let id: String
        /// None for ETH itself.
        let address: String?
        let symbol: String
        let decimals: Int
        let balance: ShieldedUnits

        func amount(_ units: ShieldedUnits) -> String {
            ShieldedAmount(units: units, decimals: decimals, symbol: symbol).formatted
        }
    }

    private struct Review {
        let quote: ShieldedQuote
        let token: Token
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Text(kind.title)
                    .font(.title2.weight(.semibold))
                if wallet.network == .testChain { ShieldedWalletPill.testFunds }
            }
            .padding([.horizontal, .top], 24)
            if !transactions.isEmpty {
                done
            } else if let review {
                reviewing(review)
            } else {
                form
            }
        }
        .frame(width: 460, height: 440)
        .interactiveDismissDisabled(sends > 0)
        .onAppear { tokenID = tokens.first?.id }
    }

    /// Public tokens go in; private ones move privately or come out.
    private var tokens: [Token] {
        guard let snapshot = wallet.snapshot else { return [] }
        return switch kind {
        case .deposit:
            snapshot.publicTokens.map {
                Token(id: $0.token ?? "ETH", address: $0.token, symbol: $0.symbol, decimals: $0.decimals, balance: $0.amount)
            }
        case .send, .withdraw:
            snapshot.privateTokens.map {
                Token(id: $0.token, address: $0.token, symbol: $0.symbol, decimals: $0.decimals, balance: $0.available)
            }
        }
    }

    private var form: some View {
        let tokens = tokens
        let selected = tokens.first { $0.id == tokenID }
        return VStack(spacing: 0) {
            Form {
                Section {
                    if tokens.isEmpty {
                        Text("Sync first to choose a token.")
                            .foregroundStyle(.secondary)
                    } else {
                        Picker("Token", selection: $tokenID) {
                            ForEach(tokens) { token in
                                Text(name(of: token, among: tokens)).tag(Optional(token.id))
                            }
                        }
                    }
                    HStack {
                        TextField("Amount", text: $amount, prompt: Text("0"))
                        Button("Max") {
                            guard let selected else { return }
                            amount = ShieldedAmount(units: selected.balance, decimals: selected.decimals, symbol: selected.symbol).entry
                        }
                    }
                    problemText(.amount)
                    if kind != .deposit {
                        HStack {
                            TextField("To", text: $recipient, prompt: Text(kind == .send ? "0zk…" : "0x…"))
                            if kind == .withdraw, let address = opened.publicAddress {
                                Button("My address") { recipient = address }
                            }
                        }
                        problemText(.to)
                    }
                }
            }
            .formStyle(.grouped)
            VStack(alignment: .leading, spacing: 10) {
                problemText(.action)
                ShieldedWalletOfflineNote(wallet: wallet)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                HStack {
                    if quotes > 0 {
                        ProgressView()
                            .controlSize(.small)
                    }
                    Spacer()
                    Button("Cancel") { dismiss() }
                        .keyboardShortcut(.cancelAction)
                    Button("Review") { requestQuote(for: selected) }
                        .keyboardShortcut(.defaultAction)
                        .disabled(!wallet.online || quotes > 0)
                }
            }
            .padding(20)
        }
    }

    private func reviewing(_ review: Review) -> some View {
        let terms = review.quote.terms
        let destination = kind == .deposit ? opened.privateAddress : terms.action.to
        return VStack(spacing: 0) {
            Form {
                Section {
                    LabeledContent("Amount", value: review.token.amount(terms.action.amount))
                    if let destination {
                        LabeledContent("To") { ShieldedWalletAddress(address: destination) }
                    }
                    if !terms.protocolFee.isZero {
                        LabeledContent("Fee", value: review.token.amount(terms.protocolFee))
                    }
                    LabeledContent("Network fee") {
                        Text("Up to \(ShieldedAmount(units: terms.networkFee, decimals: 18, symbol: "ETH").formattedCeiling)")
                    }
                    LabeledContent("Arrives", value: review.token.amount(terms.arrives))
                } footer: {
                    Text(kind.visibility)
                }
            }
            .formStyle(.grouped)
            VStack(alignment: .leading, spacing: 10) {
                if let problem { ShieldedWalletProblemText(message: problem.message) }
                ShieldedWalletOfflineNote(wallet: wallet)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                HStack {
                    progress
                    Spacer()
                    Button("Back") {
                        self.review = nil
                        problem = nil
                    }
                    .keyboardShortcut(.cancelAction)
                    .disabled(sends > 0)
                    Button(kind.title) { confirm(review) }
                        .keyboardShortcut(.defaultAction)
                        .disabled(!wallet.online || sends > 0)
                }
            }
            .padding(20)
        }
    }

    private var done: some View {
        VStack(spacing: 0) {
            Form {
                Section("Confirmed") {
                    ForEach(Array(transactions.enumerated()), id: \.offset) { _, hash in
                        ShieldedWalletAddress(address: hash)
                    }
                }
            }
            .formStyle(.grouped)
            VStack(alignment: .leading, spacing: 10) {
                if let problem { ShieldedWalletProblemText(message: problem.message) }
                HStack {
                    progress
                    Spacer()
                    Button("Done") { dismiss() }
                        .keyboardShortcut(.defaultAction)
                }
            }
            .padding(20)
        }
    }

    /// The step of the send still running, as the engine reports it.
    @ViewBuilder private var progress: some View {
        if sends > 0 {
            HStack(spacing: 8) {
                ProgressView()
                    .controlSize(.small)
                if let step {
                    Text(step.words)
                        .foregroundStyle(.secondary)
                }
            }
        }
    }

    @ViewBuilder private func problemText(_ field: Field) -> some View {
        if let problem, problem.field == field {
            ShieldedWalletProblemText(message: problem.message)
        }
    }

    /// The symbol, with the token's short address when two share a symbol.
    private func name(of token: Token, among tokens: [Token]) -> String {
        guard let address = token.address, tokens.count(where: { $0.symbol == token.symbol }) > 1 else { return token.symbol }
        return "\(token.symbol) \(ShieldedWalletAddress.short(address))"
    }

    private func requestQuote(for token: Token?) {
        guard wallet.online, quotes == 0, review == nil, transactions.isEmpty else { return }
        problem = nil
        guard let token else {
            problem = Problem(field: .action, message: tokens.isEmpty ? "Sync first to choose a token." : "Choose a token.")
            return
        }
        let units: ShieldedUnits
        switch ShieldedAmount.parse(amount, decimals: token.decimals) {
        case .amount(let value):
            units = value
        case .invalid:
            problem = Problem(field: .amount, message: "Enter an amount.")
            return
        case .tooPrecise:
            let limit = switch token.decimals {
            case 0: "Enter a whole number."
            case 1: "Use at most 1 decimal place."
            default: "Use at most \(token.decimals) decimal places."
            }
            problem = Problem(field: .amount, message: limit)
            return
        }
        let action = ShieldedWalletAction(
            kind: kind, token: token.address, amount: units,
            to: kind == .deposit ? nil : recipient.trimmingCharacters(in: .whitespacesAndNewlines))
        quotes += 1
        Task {
            defer { quotes -= 1 }
            do {
                let quote = try await wallet.quote(action)
                guard quote.terms.action.matches(action) else {
                    problem = Problem(field: .action, message: "The quote didn’t match your request. Review again.")
                    return
                }
                guard review == nil, transactions.isEmpty else { return }
                review = Review(quote: quote, token: token)
            } catch {
                show(error)
            }
        }
    }

    private func confirm(_ review: Review) {
        guard wallet.online, sends == 0, transactions.isEmpty else { return }
        problem = nil
        sends += 1
        Task {
            defer {
                sends -= 1
                if sends == 0 { step = nil }
            }
            do {
                let hashes = try await wallet.send(review.quote) { step = $0 }
                transactions += hashes
            } catch {
                show(error)
            }
        }
    }

    /// The engine's message, beside the field it is about.
    private func show(_ error: any Error) {
        guard let message = ShieldedWallet.message(for: error) else { return }
        let field: Field = switch (error as? ShieldedWalletFailure)?.code {
        case "invalid-address": .to
        case "invalid-amount", "insufficient-funds": .amount
        default: .action
        }
        problem = Problem(field: field, message: message)
    }
}

private extension ShieldedWalletAction.Kind {
    var title: String {
        switch self {
        case .deposit: "Deposit"
        case .send: "Send"
        case .withdraw: "Withdraw"
        }
    }

    /// What anyone watching the chain can see.
    var visibility: String {
        switch self {
        case .deposit: "Visible on Ethereum: your public address, the token and the amount."
        case .send: "Visible on Ethereum: your public address paid the network fee. The amount, the token and the recipient stay private."
        case .withdraw: "Visible on Ethereum: the recipient, the token and the amount."
        }
    }
}

private extension ShieldedWalletSendStep {
    var words: String {
        switch self {
        case .proving: "Proving…"
        case .sending: "Sending…"
        case .confirming: "Confirming…"
        }
    }
}
#endif
