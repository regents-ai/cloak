import CloakChat
import SwiftUI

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
                    .disabled(payments.busy || payments.refreshing || payments.refusal != nil)
            }.padding(.vertical, 4)
            if let address = payments.payer {
                HStack(spacing: 4) {
                    CopyableAddressRow("Address", value: address, wrap: true)
                    CodeButton(address: address, only: "Only send native \(rail.token) on \(rail.label).")
                }
                Text(
                    "Tempo shares this address. Balances stay separate. Only send native \(rail.token) on \(rail.label)."
                )
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else if payments.walletMissing, !payments.refreshing, payments.refusal == nil {
                walletSetup
                if let problem = wallet.stop { InlineNoticeBanner(problem.detail, tone: .attention) }
            }
            if let problem = payments.refusal ?? payments.message {
                InlineNoticeBanner(problem, tone: .attention)
            }
        } header: { Text("Wallet") }
        Section {
            let current = payments.model
            let fallback = current.isEmpty ? "Select a model" : "Unavailable · \(current)"
            SettingsMenuRow("Model", value: choice?.id ?? fallback,
                            selection: Binding(get: { payments.model }, set: { payments.model = $0 }),
                            enabled: !payments.models.isEmpty && !payments.busy) {
                if choice == nil { Text(verbatim: fallback).tag(current) }
                ForEach(payments.models) { Text(verbatim: $0.id).tag($0.id) }
            }.truncationMode(.middle)
            if let price = choice?.pricing {
                let format = Decimal.FormatStyle.Currency(code: "USD").precision(.fractionLength(2...4))
                LabeledContent("Per million tokens") {
                    Text("\(price.input.formatted(format)) input · \(price.output.formatted(format)) output").monospacedDigit()
                }
            } else if choice != nil {
                LabeledContent("Per million tokens", value: "Price unavailable")
            }
            LabeledContent("Maximum per request", value: rail.money(payments.cap))
            AdaptiveSplitRow {
                Text(payments.setupHint ?? "Review the message and approve one payment.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } trailing: {
                Button("New Chat", systemImage: "square.and.pencil") { startChat() }
                    .buttonStyle(.cloakProminent).disabled(!ready)
            }
        } header: { Text("Pay per request") }
        if !receipts.isEmpty {
            Section {
                ForEach(receipts.prefix(visiblePayments)) { entry in BoundlessReceiptRow(entry: entry) }
                if receipts.count > visiblePayments {
                    Button("Show More Payments") { visiblePayments += 25 }
                }
                if visiblePayments > 5 { Button("Show Less") { visiblePayments = 5 } }
            } header: { Text("\(rail.label) activity") } footer: {
                Text(
                    "Refresh checks the chain without sending another request. Payment records remain on this Mac after a chat is deleted."
                )
            }
        }
    }

    @ViewBuilder private var walletSetup: some View {
        AdaptiveSplitRow(trailingWrap: .flow) {
            Text("Use one Boundless wallet for Tempo and Base.").foregroundStyle(.secondary)
        } trailing: {
            Button("Use Existing…") { importing = true }
            Button("Create Wallet") {
                Task {
                    await wallet.create()
                    await payments.refresh()
                }
            }
                .buttonStyle(.cloakProminent)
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
                        Text(verbatim: entry.model).fontWeight(.medium).lineLimit(expanded ? nil : 2).truncationMode(.middle)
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
                    Text("Verification pending. Refresh to check again.").foregroundStyle(.secondary)
                }
            }.font(.callout).padding(.vertical, 5)
        }
    }

    @ViewBuilder private func transaction(_ label: String, _ tx: String) -> some View {
        HStack {
            CopyableAddressRow(label, value: tx)
            if let url = entry.rail.explorer(tx) { Link("BaseScan ↗", destination: url) }
        }
    }
}
