import CloakChat
import SwiftUI

extension BoundlessMode {
    // Titles are for display only. Search, review, routing and receipts keep the full provider ID.
    static func modelTitle(_ id: String) -> String {
        let brands = ["deepseek": "DeepSeek", "mimo": "MiMo", "gpt": "GPT", "glm": "GLM", "a3b": "A3B"]
        return Chat.shortModelName(id).split(separator: "-").map { part in
            let word = String(part)
            return brands[word] ?? (word.first?.isNumber == true ? word.uppercased() : word.prefix(1).uppercased() + word.dropFirst())
        }.joined(separator: " ")
    }
}

@MainActor extension BoundlessMode.Model {
    var name: String { BoundlessMode.modelTitle(id) }
    var rate: String? { pricing.map { CloudPickerProvider.boundlessRate($0.input, $0.output) } }
}

struct BoundlessModelMenu: View {
    let model: String
    var catalog: [BoundlessMode.Model]? = nil
    let select: (String) -> Void

    var body: some View {
        let models = catalog ?? AppDelegate.current?.boundless.models ?? []
        let names = Dictionary(grouping: models, by: \.name)
        let title = BoundlessMode.modelTitle(model)
        Menu {
            Picker("Model", selection: Binding(get: { model }, set: { if $0 != model { select($0) } })) {
                if !models.contains(where: { $0.id == model }) {
                    Text(model.isEmpty ? "Select a model" : "Unavailable").tag(model)
                }
                ForEach(models) { item in
                    let name = names[item.name]?.count == 1 ? item.name : item.id
                    Text(verbatim: [name, item.rate].compactMap { $0 }.joined(separator: "   ")).tag(item.id)
                }
            }.pickerStyle(.inline).labelsHidden()
            if !model.isEmpty {
                Divider()
                Text(verbatim: model)
                Button("Copy Model ID") { Clipboard.copy(model) }
            }
        } label: {
            Text(verbatim: model.isEmpty ? "Select a model" : (names[title]?.count == 1 ? title : model))
                .lineLimit(1).truncationMode(.middle)
        }
        .menuStyle(.borderlessButton).fixedSize(horizontal: false, vertical: true)
        .contextMenu { if !model.isEmpty { Button("Copy Model ID") { Clipboard.copy(model) } } }
        .accessibilityLabel("Model").accessibilityValue(model).help(model)
    }
}

struct BoundlessFunds: View {
    let payments: BoundlessMode
    let wallet: Wallet

    @State private var importing = false
    @State private var opening = false
    @State private var visiblePayments = 5

    private var rail: BoundlessRail { payments.rail }
    private var choice: BoundlessMode.Model? { payments.models.first { $0.id == payments.model } }
    private var ready: Bool { !opening && payments.setupHint == nil }

    var body: some View {
        let receipts = payments.receipts
        Section {
            AdaptiveSplitRow(spacing: 14) {
                VStack(alignment: .leading, spacing: 3) {
                    Label(rail == .sepolia ? "Base Sepolia · Test funds" : "Base mainnet · Real funds",
                          systemImage: rail == .sepolia ? "testtube.2" : "wallet.bifold")
                        .font(.callout.weight(.medium)).foregroundStyle(rail == .sepolia ? Color.orange : .secondary)
                    Text(
                        payments.balance.map(rail.money)
                            ?? (payments.refreshing ? "Checking…" : payments.walletMissing ? "No wallet" : "Balance unavailable")
                    )
                        .font(.title2.weight(.semibold)).monospacedDigit()
                        .lineLimit(1).minimumScaleFactor(0.7).textSelection(.enabled)
                }
            } trailing: {
                if payments.refreshing { ProgressView().controlSize(.small) }
                Button("Refresh", systemImage: "arrow.clockwise") { Task { await payments.refresh() } }
                    .labelStyle(.iconOnly).help("Refresh balance and payments")
                    .disabled(payments.busy || payments.refreshing || payments.refusal != nil)
            }.padding(.vertical, 4)
            if let address = payments.payer {
                HStack(spacing: 4) {
                    CopyableAddressRow("Address", value: address, wrap: true)
                    CodeButton(address: address, only: "Only send native \(rail.token) on \(rail.label).")
                }
                Text("Only send native \(rail.token) on \(rail.label).")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else if payments.walletMissing, !payments.refreshing, payments.refusal == nil {
                walletSetup
                if let problem = wallet.stop { InlineNoticeBanner(problem.detail, tone: .attention) }
            }
            if let problem = payments.refusal ?? payments.message {
                InlineNoticeBanner(problem, tone: .attention)
            }
        }
        Section {
            LabeledContent("Model") {
                BoundlessModelMenu(model: payments.model) { payments.model = $0 }
                    .disabled(payments.models.isEmpty || payments.busy)
            }
            AdaptiveSplitRow {
                if let hint = payments.setupHint {
                    Text(hint).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else {
                    Text(choice?.rate ?? "Price unavailable").font(.callout).foregroundStyle(.secondary).monospacedDigit()
                }
            } trailing: {
                Button("New Chat", systemImage: "square.and.pencil", action: startChat)
                    .buttonStyle(.cloakProminent).disabled(!ready).help("New Chat · \(rail.money(payments.cap)) max per request")
            }
        }
        if !receipts.isEmpty {
            Section {
                ForEach(receipts.prefix(visiblePayments)) { entry in BoundlessReceiptRow(entry: entry) }
                if receipts.count > visiblePayments {
                    Button("Show More Payments") { visiblePayments += 25 }
                }
                if visiblePayments > 5 { Button("Show Less") { visiblePayments = 5 } }
            } header: {
                HStack(spacing: 2) {
                    Text("Activity")
                    InfoButton("Payment history", note: "Refresh checks the chain without paying again. "
                        + "Deleting a chat keeps its receipts.")
                }
            }
        }
    }

    @ViewBuilder private var walletSetup: some View {
        AdaptiveSplitRow(trailingWrap: .flow) {
            Text("One wallet for Base and Tempo").foregroundStyle(.secondary)
        } trailing: {
            Button("Use Existing…") { importing = true }
            Button("Create Wallet") {
                Task {
                    await wallet.create()
                    await payments.refresh()
                }
            }.buttonStyle(.cloakProminent)
        }
        .disabled(wallet.presence != .absent)
        .sheet(isPresented: $importing) {
            ExistingWalletSheet(targetName: "Boundless", excludeSlot: "Boundless", onImportHex: {
                try await wallet.importWallet(privateKeyHex: $0)
                await payments.refresh()
            }, onImportData: {
                try await wallet.importWallet(keyData: $0)
                await payments.refresh()
            })
        }
        .task { await wallet.find() }
        if wallet.presence == .unreadable {
            Text("Unlock Keychain, then refresh to check the wallet.").foregroundStyle(.secondary)
        }
    }

    private func startChat() {
        guard let app = AppDelegate.current, ready else { return }
        let network = rail, model = payments.model
        opening = true
        Task { @MainActor in
            defer { opening = false }
            let chat = app.conversations
            if !chat.isOpen { await chat.open() }
            guard network == rail, model == payments.model else { return }
            guard chat.isOpen, chat.isModeAllowed(.token), payments.setupHint == nil else {
                payments.message = "Unlock Chat and check your security level to continue."
                return
            }
            chat.showingWallet = false
            chat.agentOn = false
            chat.newConversation()
            chat.selectPayProvider(.boundless)
            app.openNewChat(mode: .token)
        }
    }
}

struct BoundlessReceiptRow: View {
    let entry: BoundlessReceipt
    @State private var expanded = false

    var body: some View {
        Button { expanded.toggle() } label: {
            HStack(alignment: .firstTextBaseline) {
                Image(systemName: expanded ? "chevron.down" : "chevron.forward")
                    .font(.caption.weight(.semibold)).foregroundStyle(.secondary).frame(width: 10)
                AdaptiveSplitRow(verticalSpacing: 3) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: BoundlessMode.modelTitle(entry.model)).fontWeight(.medium)
                            .lineLimit(expanded ? nil : 2).truncationMode(.middle).help(entry.model)
                        let source = entry.appID == nil ? "Chat" : "Connected App"
                        Text(
                            "\(source) · \(entry.date.formatted(date: .abbreviated, time: .shortened))"
                        )
                            .font(.caption).foregroundStyle(.secondary)
                    }
                } trailing: {
                    Text(entry.summary).monospacedDigit().foregroundStyle(entry.needsCheck ? Color.orange : .primary)
                }
            }
            .multilineTextAlignment(.leading).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityValue(expanded ? "Expanded" : "Collapsed")
        .accessibilityHint(expanded ? "Hide payment details" : "Show payment details")
        if expanded {
            VStack(alignment: .leading, spacing: 7) {
                LabeledContent("Requested", value: entry.rail.money(entry.amount))
                LabeledContent("Answer", value: entry.answered ? "Received" : entry.dispatched ? "Interrupted" : "No reply")
                if let paid = entry.paid { LabeledContent("Paid upfront", value: entry.rail.money(paid)) }
                if let returned = entry.returned, let net = entry.net {
                    LabeledContent("Refunded", value: entry.rail.money(returned))
                    LabeledContent("Net cost", value: entry.rail.money(net)).fontWeight(.semibold)
                } else if let retained = entry.belowRefundMinimum {
                    LabeledContent("Below refund minimum", value: entry.rail.money(retained))
                } else if let report = entry.reportedRefund {
                    LabeledContent("Refund reported", value: entry.rail.money(report.amountMicroUsd)
                        + (report.transaction == nil ? " · unverified" : " · pending"))
                }
                CopyableAddressRow("Recipient", value: entry.payee, wrap: true)
                if let tx = entry.debit?.transaction ?? entry.reportedTransaction { transaction("Payment", tx) }
                if let tx = entry.reportedRefund?.transaction { transaction("Refund", tx) }
                if entry.needsCheck {
                    Text("Confirmation pending").foregroundStyle(.secondary)
                }
            }.font(.callout).padding(.vertical, 5)
        }
    }

    @ViewBuilder private func transaction(_ label: String, _ tx: String) -> some View {
        HStack {
            CopyableAddressRow(label, value: tx)
            if let url = entry.rail.explorer(tx) {
                Link(destination: url) { Image(systemName: "arrow.up.right.square") }
                    .accessibilityLabel("Open in BaseScan").help("Open in BaseScan")
            }
        }
    }
}
