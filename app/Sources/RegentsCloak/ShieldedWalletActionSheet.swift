#if CLOAK_SHIELDED_WALLET_DEV
import CloakChat
import SwiftUI

/// Deposit, Send or Withdraw: the person fills in the action, chooses the
/// broadcast privacy mode (gasless Public Broadcaster, Sponsored EIP-7702, or
/// explicit Self-broadcast), reviews the pinned quote + Chainlink oracle check,
/// confirms via Touch ID (for private sends & withdrawals), and broadcasts once.
struct ShieldedWalletActionSheet: View {
    let wallet: ShieldedWallet
    let opened: ShieldedWalletOpened
    let kind: ShieldedWalletAction.Kind
    var initialTokenSymbol: String? = nil
    var initialAmount: String? = nil
    @Environment(\.dismiss) private var dismiss
    @State private var tokenID: String?
    @State private var amount = ""
    @State private var recipient = ""
    @State private var broadcastMode: ShieldedWalletBroadcastMode = .selfEoa
    @State private var broadcasterFee = "0.20"
    @State private var broadcasterMaxCap = "0.25"
    @State private var tipCapEth = "0.005"
    @State private var selectedRetryRecoveryKey: String = ""
    @State private var problem: Problem?
    @State private var quotes = 0
    @State private var review: Review?
    @State private var sends = 0
    @State private var step: ShieldedWalletSendStep?
    @State private var transactions: [String] = []

    private enum Field {
        case amount, to, broadcast, action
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

        func shieldedAmount(_ units: ShieldedUnits) -> ShieldedAmount {
            ShieldedAmount(units: units, decimals: decimals, symbol: symbol)
        }

        func amount(_ units: ShieldedUnits) -> String {
            shieldedAmount(units).formatted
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
        .frame(
            minWidth: 520,
            idealWidth: 560,
            minHeight: 480,
            idealHeight: kind == .deposit ? 520 : 640
        )
        .interactiveDismissDisabled(sends > 0)
        .onAppear {
            if let initialTokenSymbol,
               let matched = tokens.first(where: { $0.symbol.caseInsensitiveCompare(initialTokenSymbol) == .orderedSame })
            {
                tokenID = matched.id
            } else {
                tokenID = tokens.first?.id
            }
            if let initialAmount, !initialAmount.isEmpty {
                amount = initialAmount
            }
            if kind != .deposit,
               !wallet.configuredBroadcasterURL.isEmpty,
               !wallet.configuredBroadcasterAddress.isEmpty
            {
                broadcastMode = .publicBroadcaster
            } else {
                broadcastMode = .selfEoa
            }
        }
        .task {
            if wallet.poolSnapshot == nil {
                await wallet.refreshPhase2ReadModelsQuietly()
            }
        }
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
                if let selected {
                    let hintContext = ShieldedHintContext(
                        action: kind.phase2ActionKind,
                        tokenSymbol: selected.symbol,
                        amountDecimal: amount,
                        poolSnapshot: wallet.poolSnapshot,
                        recentActivity: wallet.activitySnapshot?.entries ?? [],
                        spendableNotes: wallet.notesSnapshot?.spendableNotes ?? [],
                        transport: wallet.phase2TransportPosture,
                        nowUnix: Int64(Date().timeIntervalSince1970)
                    )
                    let hints = ShieldedPrivacyHintEngine.evaluate(hintContext)
                    if !hints.isEmpty {
                        Section("Privacy guidance") {
                            ShieldedPrivacyHintsBanner(hints: hints, tokenSymbol: selected.symbol) { suggested in
                                amount = suggested
                            }
                        }
                    }
                }
                if kind != .deposit {
                    Section {
                        Picker("Broadcast", selection: $broadcastMode) {
                            Text("Gasless broadcaster").tag(ShieldedWalletBroadcastMode.publicBroadcaster)
                            Text("Sponsored EIP-7702").tag(ShieldedWalletBroadcastMode.relayAdapt7702)
                            Text("Self-broadcast").tag(ShieldedWalletBroadcastMode.selfEoa)
                        }
                        switch broadcastMode {
                        case .publicBroadcaster:
                            LabeledContent("Broadcaster") {
                                if wallet.configuredBroadcasterURL.isEmpty {
                                    Text("Not configured")
                                        .foregroundStyle(.orange)
                                } else {
                                    Text(wallet.configuredBroadcasterURL)
                                        .font(.caption.monospaced())
                                        .lineLimit(1)
                                        .truncationMode(.middle)
                                }
                            }
                            TextField(
                                "Broadcaster fee (\(selected?.symbol ?? "token"))",
                                text: $broadcasterFee,
                                prompt: Text("0.5"))
                            TextField(
                                "Max fee cap (\(selected?.symbol ?? "token"))",
                                text: $broadcasterMaxCap,
                                prompt: Text("1"))
                            let pendingKeys = opened.pendingRecoveryKeys ?? []
                            if !pendingKeys.isEmpty {
                                Picker("Retry pending broadcast", selection: $selectedRetryRecoveryKey) {
                                    Text("None (new broadcast)").tag("")
                                    ForEach(pendingKeys, id: \.self) { key in
                                        Text(ShieldedWalletAddress.short(key)).tag(key)
                                    }
                                }
                            }
                        case .relayAdapt7702:
                            LabeledContent("7702 contract") {
                                if wallet.configured7702Contract.isEmpty {
                                    Text("Not configured")
                                        .foregroundStyle(.orange)
                                } else {
                                    ShieldedWalletAddress(address: wallet.configured7702Contract)
                                }
                            }
                            TextField("Max coinbase tip (ETH)", text: $tipCapEth, prompt: Text("0.005"))
                        case .selfEoa:
                            Label(
                                "Self-broadcast pays gas from your public EOA and links it to this transaction on-chain.",
                                systemImage: "exclamationmark.triangle.fill")
                                .font(.caption)
                                .foregroundStyle(.orange)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        problemText(.broadcast)
                    } header: {
                        Text("Privacy Broadcast")
                    } footer: {
                        if broadcastMode == .publicBroadcaster {
                            Text("Fee is paid inside the ZK proof from your shielded balance. Zero ETH needed on your EOA; fees are checked against on-chain Chainlink oracles.")
                        } else if broadcastMode == .relayAdapt7702 {
                            Text("Uses a fresh zero-ETH ephemeral EOA with EIP-7702 authorization bound into the proof. Configure contract & builder RPC in Privacy & Nodes.")
                        }
                    }
                }
                if let problem, problem.field == .action {
                    Section {
                        ShieldedWalletProblemText(message: problem.message)
                    }
                }
            }
            .formStyle(.grouped)
            VStack(alignment: .leading, spacing: 10) {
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
        let mode = terms.broadcastMode ?? .selfEoa
        let destination = kind == .deposit ? opened.privateAddress : terms.action.to
        let amountValue = review.token.shieldedAmount(terms.action.amount)
        let protocolFeeValue = review.token.shieldedAmount(terms.protocolFee)
        let networkFeeValue = ShieldedAmount(units: terms.networkFee, decimals: 18, symbol: "ETH")
        let arrivesValue = review.token.shieldedAmount(terms.arrives)
        return VStack(spacing: 0) {
            Form {
                Section {
                    LabeledContent("Amount") {
                        Text(amountValue.formatted)
                            .monospacedDigit()
                            .tip(amountValue.isSubMicroDust ? "\(amountValue.entry) \(amountValue.symbol)" : "")
                    }
                    if let destination {
                        LabeledContent("To") {
                            ShieldedWalletAddress(address: destination, sensitive: true, wrappedFull: true)
                        }
                    }
                    if !terms.protocolFee.isZero {
                        LabeledContent("Protocol fee") {
                            Text(protocolFeeValue.formatted)
                                .monospacedDigit()
                                .tip(protocolFeeValue.isSubMicroDust ? "\(protocolFeeValue.entry) \(protocolFeeValue.symbol)" : "")
                        }
                    }
                    LabeledContent("Broadcast") {
                        HStack(spacing: 6) {
                            Text(mode.title)
                            if mode == .selfEoa && kind != .deposit {
                                ShieldedWalletPill(words: "EOA linked", color: .orange)
                            } else if mode != .selfEoa {
                                ShieldedWalletPill(words: "Gasless", color: .green)
                            }
                        }
                    }
                    if let broadcaster = terms.broadcaster {
                        LabeledContent("Pinned broadcaster") {
                            ShieldedWalletAddress(address: broadcaster.railgunAddress, sensitive: true, wrappedFull: true)
                        }
                        if let feeVal = UInt128(broadcaster.feeAmount),
                           let capVal = UInt128(broadcaster.maxFeeCap)
                        {
                            LabeledContent("Broadcaster fee") {
                                Text("\(review.token.amount(ShieldedUnits(feeVal))) (cap \(review.token.amount(ShieldedUnits(capVal))))")
                                    .monospacedDigit()
                            }
                        }
                        if let fallbacks = broadcaster.fallbackBroadcasters, !fallbacks.isEmpty {
                            LabeledContent("Auto-failover") {
                                ShieldedWalletPill(
                                    words: "\(fallbacks.count) fallback\(fallbacks.count == 1 ? "" : "s") · shared-nullifier",
                                    color: .green
                                )
                            }
                        }
                    }
                    if let oracle = terms.oracleSanity, oracle.verified {
                        LabeledContent("Oracle fee check") {
                            ShieldedWalletPill(words: "Chainlink verified", color: .green)
                        }
                    }
                    if let spec7702 = terms.relayAdapt7702 {
                        LabeledContent("7702 contract") {
                            ShieldedWalletAddress(address: spec7702.contract, sensitive: false, wrappedFull: true)
                        }
                    }
                    if mode == .selfEoa {
                        LabeledContent("Network fee") {
                            Text("Up to \(networkFeeValue.formattedCeiling)")
                                .monospacedDigit()
                        }
                    }
                    LabeledContent("Arrives") {
                        Text(arrivesValue.formatted)
                            .monospacedDigit()
                            .tip(arrivesValue.isSubMicroDust ? "\(arrivesValue.entry) \(arrivesValue.symbol)" : "")
                    }
                } footer: {
                    Text(kind.visibility(for: mode))
                }
                if let problem {
                    Section {
                        ShieldedWalletProblemText(message: problem.message)
                    }
                }
            }
            .formStyle(.grouped)
            VStack(alignment: .leading, spacing: 10) {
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
                    Button(kind == .deposit ? "Deposit" : "Confirm & \(kind.title)") { confirm(review) }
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
            guard !value.isZero else {
                problem = Problem(field: .amount, message: "Enter an amount greater than zero.")
                return
            }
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

        var normalizedRecipient: String? = nil
        if kind == .withdraw {
            let trimmed = recipient.trimmingCharacters(in: .whitespacesAndNewlines)
            switch ShieldedEIP55.validate(trimmed) {
            case .valid(let checksummed):
                normalizedRecipient = checksummed
            case .invalidChecksum:
                problem = Problem(field: .to, message: ShieldedWalletProblem.invalidChecksum.message)
                return
            case .invalidFormat:
                problem = Problem(field: .to, message: "Enter a valid 0x Ethereum address.")
                return
            }
        } else if kind == .send {
            normalizedRecipient = recipient.trimmingCharacters(in: .whitespacesAndNewlines)
        }

        let broadcast: ShieldedBroadcastOptions
        if kind == .deposit || broadcastMode == .selfEoa {
            broadcast = .selfEoa
        } else if broadcastMode == .publicBroadcaster {
            guard let tokenAddress = token.address else {
                problem = Problem(field: .broadcast, message: "Choose a shielded ERC-20 token for gasless broadcast.")
                return
            }
            let url = wallet.configuredBroadcasterURL.trimmingCharacters(in: .whitespacesAndNewlines)
            let bAddr = wallet.configuredBroadcasterAddress.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !url.isEmpty, !bAddr.isEmpty else {
                problem = Problem(field: .broadcast, message: "Configure a pinned broadcaster in Privacy & Nodes first.")
                return
            }
            guard case .amount(let feeUnits) = ShieldedAmount.parse(broadcasterFee, decimals: token.decimals),
                  case .amount(let capUnits) = ShieldedAmount.parse(broadcasterMaxCap, decimals: token.decimals),
                  !feeUnits.isZero, !capUnits.isZero
            else {
                problem = Problem(field: .broadcast, message: "Enter a valid broadcaster fee and max cap.")
                return
            }
            guard feeUnits.value <= capUnits.value else {
                problem = Problem(field: .broadcast, message: "Broadcaster fee exceeds your max fee cap.")
                return
            }
            let fallbacks = wallet.configuredFallbackBroadcasters
            broadcast = ShieldedBroadcastOptions(
                mode: .publicBroadcaster,
                broadcaster: ShieldedBroadcasterSpec(
                    url: url,
                    railgunAddress: bAddr,
                    feeToken: tokenAddress,
                    feeAmount: String(feeUnits.value),
                    maxFeeCap: String(capUnits.value),
                    fallbackBroadcasters: fallbacks.isEmpty ? nil : fallbacks),
                relayAdapt7702: nil,
                retryRecoveryKey: selectedRetryRecoveryKey.isEmpty ? nil : selectedRetryRecoveryKey)
        } else {
            let contract = wallet.configured7702Contract.trimmingCharacters(in: .whitespacesAndNewlines)
            let builder = wallet.configured7702BuilderRPC.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !contract.isEmpty, !builder.isEmpty else {
                problem = Problem(field: .broadcast, message: "Configure the EIP-7702 contract and builder RPC in Privacy & Nodes.")
                return
            }
            guard case .valid(let checksummedContract) = ShieldedEIP55.validate(contract) else {
                problem = Problem(field: .broadcast, message: "The configured EIP-7702 contract has an invalid address or checksum.")
                return
            }
            guard case .amount(let tipUnits) = ShieldedAmount.parse(tipCapEth, decimals: 18), !tipUnits.isZero else {
                problem = Problem(field: .broadcast, message: "Enter a valid max coinbase tip in ETH.")
                return
            }
            broadcast = ShieldedBroadcastOptions(
                mode: .relayAdapt7702,
                broadcaster: nil,
                relayAdapt7702: ShieldedRelayAdapt7702Spec(
                    contract: checksummedContract,
                    builderRpc: builder,
                    maxCoinbaseTip: String(tipUnits.value)),
                retryRecoveryKey: nil)
        }

        let action = ShieldedWalletAction(
            kind: kind, token: token.address, amount: units,
            to: normalizedRecipient)
        quotes += 1
        Task {
            defer { quotes -= 1 }
            do {
                let quote = try await wallet.quote(action, broadcast: broadcast)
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

    var phase2ActionKind: ShieldedActionKind {
        switch self {
        case .deposit: .shield
        case .send: .privateTransfer
        case .withdraw: .unshield
        }
    }

    /// What anyone watching the chain can see, depending on broadcast mode.
    func visibility(for mode: ShieldedWalletBroadcastMode) -> String {
        switch self {
        case .deposit:
            "Visible on Ethereum: your public address, the token and the amount."
        case .send:
            switch mode {
            case .publicBroadcaster:
                "Visible on Ethereum: the broadcaster submitted the proof. Your public address is never linked; the amount, token and recipient stay private."
            case .relayAdapt7702:
                "Visible on Ethereum: a fresh zero-ETH ephemeral EOA authorized RelayAdapt7702. Your public address is never linked."
            case .selfEoa:
                "Visible on Ethereum: your public address paid the network fee. The amount, token and recipient stay private."
            }
        case .withdraw:
            switch mode {
            case .publicBroadcaster:
                "Visible on Ethereum: the recipient, token and amount. The broadcaster paid gas; your own public address is not linked."
            case .relayAdapt7702:
                "Visible on Ethereum: the recipient, token and amount via a fresh ephemeral EIP-7702 EOA."
            case .selfEoa:
                "Visible on Ethereum: your public address paid gas, plus the recipient, token and amount."
            }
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
