import CloakChat
import Foundation
import SwiftUI

struct ChatCosts: View {
    let chat: Chat
    let conversation: Conversation

    var body: some View {
        let costs = amounts()
        AdaptiveSplitRow(spacing: 16, verticalSpacing: 4, trailingWrap: .trailing) {
            figure("Chat total", costs.total)
        } trailing: {
            HStack(spacing: 10) {
                figure("Last request", costs.last)
                if chat.settings.effectiveSecurityProfile.allowsAnyCloud {
                    Button {
                        chat.requestedWalletTab = .activity
                        chat.showingWallet = true
                    } label: {
                        Image(systemName: "chart.bar.xaxis")
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("Open spending activity")
                    .help("Open spending activity")
                }
            }
        }
        .font(.callout)
        .monospacedDigit()
        .padding(.horizontal, 16)
        .padding(.vertical, 7)
        .task(id: conversation.id) {
            if usesBase {
                await chat.basePayments?.loadLocalReceipts()
            }
        }
    }

    private func figure(_ label: String, _ amount: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text(label).foregroundStyle(.secondary)
            Text(amount).fontWeight(.medium).textSelection(.enabled)
        }
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .combine)
    }

    private var usesBase: Bool {
        conversation.turns.contains { $0.boundlessNetwork == BoundlessRail.base.rawValue }
    }

    private func amounts() -> (total: String, last: String) {
        // A refund can settle after a reply is saved. A receipt replaces the cached usage for that turn.
        var byTurn: [UUID: [BoundlessReceipt]] = [:]
        if usesBase, let journal = chat.basePayments?.journal {
            let ids = Set(conversation.turns.map(\.id))
            for entry in journal.entries where entry.rail == .base && entry.appID == nil {
                if let id = entry.turnID, ids.contains(id) { byTurn[id, default: []].append(entry) }
            }
        }
        var all: [CloudUsageReceipt] = []
        var incomplete = false
        var last = "Unknown"
        for turn in conversation.turns {
            let attempts = byTurn[turn.id]?.filter { $0.state != .cancelled }
            let dispatchedAttempts = attempts?.filter(\.dispatched) ?? []
            var receipts = dispatchedAttempts.map(\.usage)
            if receipts.isEmpty, let saved = turn.cloudUsage { receipts.append(saved) }
            let noChargeStop: Bool = switch chat.sendStops[turn.id]?.reason {
            case .boundlessCancelled: true
            case let reason?: !reason.mayHaveGone
            case nil: false
            }
            let unsentStop = noChargeStop && turn.answer == nil
            let unpaidPending = attempts?.contains(where: { !$0.dispatched }) == true && receipts.isEmpty
            let cancelled = ((attempts?.isEmpty == true) || unsentStop) && receipts.isEmpty && chat.sending[turn.id] == nil
            if receipts.isEmpty && !cancelled && !unpaidPending { incomplete = true }
            all.append(contentsOf: receipts)
            if turn.id == conversation.turns.last?.id {
                if cancelled {
                    last = "No charge"
                } else if receipts.isEmpty && chat.sending[turn.id] != nil && !unpaidPending {
                    last = "Pending"
                } else if let entry = attempts?.first, attempts?.count == 1, entry.net == nil {
                    last = entry.dispatched ? entry.badge : entry.summary
                } else {
                    last = label(receipts)
                }
            }
        }
        let total = all.isEmpty && !incomplete ? "No charge" : label(all, incomplete: incomplete)
        let singleDispatched = conversation.turns.count == 1 && !all.isEmpty
        return (singleDispatched ? last : total, last)
    }

    private func label(_ entries: [CloudUsageReceipt], incomplete: Bool = false) -> String {
        let amounts = entries.filter {
            $0.status != .unresolved && $0.costSource != .unknown &&
            ($0.computeValueMicroUSD != nil || $0.diemCreditsMicroUSD != nil || $0.usdCreditsMicroUSD != nil || $0.ethSpentGwei != nil)
        }
        guard let summary = ConversationUsageSummary.summarize(amounts) else { return "Unknown" }
        // Usage paid in credits or ETH can also carry a USD estimate. Count each receipt once.
        let dollars = amounts.filter {
            ($0.diemCreditsMicroUSD ?? 0) == 0 && ($0.ethSpentGwei ?? 0) == 0 && ($0.usdCreditsMicroUSD ?? 0) == 0
        }
        var parts: [String] = []
        if let usd = ConversationUsageSummary.summarize(dollars) {
            parts.append(ArcUSDC(microUnits: usd.totalComputeMicroUSD).formattedUSD)
        }
        if summary.totalDiemMicroUSD > 0 || summary.totalEthGwei > 0 || summary.totalUSDCreditsMicroUSD > 0 {
            parts.append(summary.compactLabel)
        }
        var text = parts.isEmpty ? "No charge" : parts.joined(separator: " + ")
        if summary.estimatedCount > 0 { text += " estimated" }
        if incomplete || amounts.count != entries.count { text += " + unknown" }
        return text
    }
}
