import CloakAntseed
import SwiftUI

/// Buying inference: run Antseed's buyer, try a model, and move USDC in and out of Antseed credits.
struct AntseedUseSection: View {
    let mode: AntseedMode
    @Binding var selection: AntseedMarket.Offering?
    let confirm: (AntseedConfirm) -> Void
    @State private var model = ""; @State private var prompt = ""; @State private var amount = ""

    private var running: Bool { mode.buyer == .on || mode.buyer == .outside }
    private var address: String? { if case .ready(let address) = mode.wallet { address } else { nil } }

    var body: some View {
        if let offer = selection {
            Section("Network offer") {
                LabeledContent(offer.marketTitle, value: offer.marketSeller)
                Copyable(text: offer.route)
                let match = mode.models.first { $0.id == offer.route } ?? mode.models.first { $0.id == offer.service }
                if running, let match {
                    if match.id != offer.route {
                        Text("The buyer lists this model without a fixed provider. The seller and price can change.")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                    Button("Select in Try") { model = match.id; selection = nil }
                } else {
                    Text(running ? "This model hasn’t appeared in the buyer’s list." : "Start the buyer to check availability. No prompt will be sent.")
                        .font(.callout).foregroundStyle(.secondary)
                }
                Button("Dismiss") { selection = nil }.controlSize(.small)
            }
        }
        Section("Status") {
            LabeledContent("Antseed") {
                HStack(spacing: 8) {
                    StatusPill(mode.buyer)
                    switch mode.buyer {
                    case .off: Button("Start") { mode.startBuyer() }.buttonStyle(.cloakProminent).controlSize(.small)
                    case .starting, .on: Button("Stop") { Task { await mode.stopBuyer() } }.controlSize(.small)
                    case .stopping, .outside, .failed: EmptyView()
                    }
                }
            }
            if case .failed(let failure) = mode.buyer { AntseedFailureRow(failure: failure, action: "Start Again") { mode.startBuyer() } }
            if mode.buyer == .outside { Text("Antseed is already running outside Cloak. Cloak leaves it alone.").font(.callout).foregroundStyle(.secondary) }
            if running {
                LabeledContent("Peers") { Text(mode.buyerStatus?.peerCount ?? 0, format: .number).monospacedDigit() }
                VStack(alignment: .leading, spacing: 4) {
                    Text("Apps on this Mac can use this address.").font(.callout)
                    Copyable(text: "http://127.0.0.1:\(Antseed.buyerPort)/v1")
                }
            }
            AntseedLog(lines: mode.log[.buyer] ?? [])
        }
        if running { tryBox }
        if let address { funds(address) }
    }

    private var tryBox: some View {
        Section("Try") {
            if mode.models.isEmpty {
                Text("No models yet. Antseed is still finding sellers.").font(.callout).foregroundStyle(.secondary)
            } else {
                Picker("Model", selection: $model) {
                    Text("Choose").tag("")
                    ForEach(mode.models) { Text(label($0)).tag($0.id) }
                }
                TextField("Prompt", text: $prompt, prompt: Text("Say hello in five words"), axis: .vertical).lineLimit(2...6)
                HStack(spacing: 8) {
                    Spacer()
                    if model.isEmpty { Text("Choose a model").font(.caption).foregroundStyle(.secondary) }
                    Button("Ask") { Task { await mode.ask(model: model, prompt: prompt) } }.buttonStyle(.cloakProminent).controlSize(.small)
                        .disabled(model.isEmpty || prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                switch mode.reply {
                case .asking: ProgressView().controlSize(.small).accessibilityLabel("Asking")
                case .answer(let text): Text(text).frame(maxWidth: .infinity, alignment: .leading)
                case .failed(let words):
                    VStack(alignment: .leading, spacing: 2) {
                        Text(words).foregroundStyle(.red)
                        Text("Ask again, or choose another model.").font(.caption).foregroundStyle(.secondary)
                    }
                case nil: EmptyView()
                }
            }
        }
    }

    @ViewBuilder private func funds(_ address: String) -> some View {
        Section {
            LabeledContent("Wallet USDC") { Text(usdc(mode.balance?.walletUSDC)).monospacedDigit() }
            LabeledContent("Credits") { Text(usdc(mode.balance?.depositsAvailable)).monospacedDigit() }
            LabeledContent("Reserved") { Text(usdc(mode.balance?.depositsReserved)).monospacedDigit() }
            if let event = mode.deposit?.status?.lastEvent {
                LabeledContent("Last deposit") {
                    HStack(spacing: 8) { if let base = event.amountBaseUnits { Text("\(Antseed.units(base, decimals: 6, places: 2)) USDC").monospacedDigit() }; depositPill(event) }
                }
                if let error = event.error { Text("\(error) Your USDC stays in the wallet. Restart Antseed to try again.").font(.caption).foregroundStyle(.secondary) }
            }
        } header: {
            HStack { Text("Balance"); Spacer(); Button("Refresh") { Task { await mode.refreshBalance() } }.controlSize(.small) }
        }
        Section("Add Funds") {
            Copyable(text: address)
            AntseedBullets(["Send only USDC on Base.", "The first deposit must be at least $1.", "While Antseed runs, it moves USDC into credits by itself. It takes a small fixed fee and needs no ETH."])
        }
        Section("Withdraw") {
            let valid = AntseedAction.amount(amount, decimals: 6)
            HStack(spacing: 8) {
                TextField("Amount", text: $amount, prompt: Text("10.00")).textFieldStyle(.roundedBorder).frame(maxWidth: 120)
                Text("USDC").foregroundStyle(.secondary)
                Spacer()
                if valid == nil { Text("Enter a USDC amount").font(.caption).foregroundStyle(.secondary) }
                AntseedPressPill(mode: mode) { if case .buyerWithdraw = $0 { true } else { false } }
                Button("Withdraw") {
                    guard let valid else { return }
                    confirm(AntseedConfirm(title: "Withdraw \(valid) USDC?", message: "\(valid) USDC moves from your Antseed credits back to your wallet.", button: "Withdraw", action: .buyerWithdraw(usdc: valid), reason: "Authenticate to withdraw \(valid) USDC from Antseed."))
                }.controlSize(.small).disabled(valid == nil)
            }
            HStack(spacing: 8) {
                Text("One time, before your first withdrawal. Needs a little ETH on Base.").font(.caption).foregroundStyle(.secondary)
                Spacer()
                AntseedPressPill(mode: mode) { $0 == .authorizeSelf }
                Button("Allow Withdrawals") {
                    confirm(AntseedConfirm(title: "Allow withdrawals?", message: "A one-time step before your first withdrawal. It is a transaction on Base, paid with a little ETH.", button: "Allow Withdrawals", action: .authorizeSelf, reason: "Authenticate to allow withdrawals from Antseed."))
                }.controlSize(.small)
            }
        }
    }

    private func label(_ model: AntseedModel) -> String {
        guard let input = model.price?.input, let output = model.price?.output else { return model.name ?? model.id }
        return "\(model.name ?? model.id) · \(AntseedFormat.price(input, output))"
    }

    private func usdc(_ text: String?) -> String { text.flatMap(Double.init).map(AntseedFormat.usd) ?? "—" }

    private func depositPill(_ event: AntseedDeposits.Event) -> StatusPill {
        switch event.phase {
        case "credited": StatusPill("Added", .ready)
        case "received": StatusPill("Received", .working)
        case "sweeping": StatusPill("Moving", .working)
        case "error": StatusPill("Failed", .blocked)
        default: StatusPill("Waiting", .off)
        }
    }
}
