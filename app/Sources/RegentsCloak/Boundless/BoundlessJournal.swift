import CloakChat
import CloakDoor
import CloakControl
import CryptoKit
import Foundation

enum BoundlessRail: String, Codable, Sendable {
    case tempo, key, base = "eip155:8453", sepolia = "eip155:84532"

    static var options: [Self] {
        #if BOUNDLESS_PREVIEW
        [.base, .tempo, .key, .sepolia]
        #else
        [.base, .tempo, .key]
        #endif
    }

    static func selected(in defaults: UserDefaults) -> Self {
        defaults.string(forKey: "boundlessRail").flatMap(Self.init(rawValue:)) ?? .tempo
    }

    var isBase: Bool { self == .base || self == .sepolia }
    var route: Door.MacRoute { isBase ? .boundlessX402 : self == .key ? .boundlessKey : .tempo }
    var provider: PayProvider { self == .key ? .boundlessKey : .boundless }

    var label: String {
        switch self {
        case .key: "API key"
        case .tempo: "Tempo"
        case .base: "Base"
        case .sepolia: "Base Sepolia"
        }
    }
    var token: String { self == .sepolia ? "test USDC" : "USDC" }
    var host: String { BoundlessTransport.host(for: rawValue) ?? label }

    func money(_ amount: UInt64) -> String {
        let fractional = String(format: "%06llu", amount % 1_000_000)
        let trimmed = fractional.reversed().drop(while: { $0 == "0" }).reversed()
        return "\(amount / 1_000_000)" + (trimmed.isEmpty ? "" : "." + String(trimmed)) + " \(token)"
    }

    func explorer(_ transaction: String) -> URL? {
        let domain = self == .sepolia ? "sepolia.basescan.org" : "basescan.org"
        return URL(string: "https://\(domain)/tx/\(transaction)")
    }
}

/// No prompt, authorization, signature or response text goes into the recovery record.
/// A payment outlives the chat and can be checked without sending the original message.
struct BoundlessReceipt: Identifiable, Codable, Sendable {
    enum State: String, Codable {
        case quoted, reserved, cancelled, submitting, debited, unused
    }
    let id: UUID
    let date: Date
    let rail: BoundlessRail
    let model, payer, payee, asset, dedup: String
    let amount: UInt64
    var nonce: String
    var validBefore: UInt64
    let appID, turnID: UUID?
    var visaWorkKey: String?
    var reservation: UUID?
    var state: State = .quoted
    var fromBlock: UInt64?
    var streaming: Bool?
    var answered = false
    var reportedTransaction: String?
    var reportedRefund: BoundlessPayment.Refund?
    var debit, refund: BoundlessTransfer?
    var jobID: UUID?

    static let estimateNote = "• Short reply, about 250 tokens\n• Actual cost varies\n• Refunds start at 0.0005 USDC"
    func estimate(messages: [CloudWireMessage], rate: BoundlessMode.Model.Price?) -> String {
        let cost = CloudCostEstimate.estimate(wireMessages: messages, inputPerMillionUSD: rate?.input,
                                             outputPerMillionUSD: rate?.output, fundingKind: .walletPayment)
        guard let short = cost.estimatedReplyLowMicroUSD else { return "Cost \(rail.money(min(1_000, amount))) to \(rail.money(amount))" }
        let net = min(amount, max(1_000, short))
        let refund = amount - net
        if refund < 500 { return "Est. cost \(rail.money(amount))" }
        return "Est. cost \(rail.money(net))\nEst. refund \(rail.money(refund))"
    }

    var reservationKey: String { "\(dedup):\(id.uuidString)" }
    var dispatched: Bool { state == .submitting || state == .debited || state == .unused }
    // A matched debit after a complete reply still reserves the full amount until finality.
    // It need not hold up a different request. An uncertain or interrupted one does.
    var blocksNewRequest: Bool {
        state == .quoted || state == .reserved || (state == .submitting && (debit == nil || !answered))
    }
    var needsCheck: Bool {
        blocksNewRequest || state == .submitting || (state == .debited && reportedRefund?.transaction != nil && refund?.finalized != true)
    }
    var belowRefundMinimum: UInt64? {
        guard let report = reportedRefund, report.transaction == nil, (1..<500).contains(report.amountMicroUsd) else { return nil }
        return report.amountMicroUsd
    }
    var paid: UInt64? { state == .debited ? amount : nil }
    var returned: UInt64? {
        if reportedRefund?.amountMicroUsd == 0 { return 0 }
        return refund?.finalized == true ? reportedRefund?.amountMicroUsd : nil
    }
    var net: UInt64? {
        guard let paid else { return nil }
        if let returned, returned <= paid { return paid - returned }
        return belowRefundMinimum == nil ? nil : paid
    }
    var badge: String {
        if state == .unused { return "No charge" }
        if let net { return rail.money(net) }
        if paid != nil { return needsCheck ? "Refund pending" : "Refund unverified" }
        return debit == nil ? "Payment unconfirmed" : "Confirming payment"
    }
    var usage: CloudUsageReceipt {
        let charge = state == .unused ? 0 : net
        let detail = if let paid, let returned, returned > 0 {
            "Paid \(rail.money(paid)) · Refunded \(rail.money(returned)) · \(summary)"
        } else { summary }
        return CloudUsageReceipt(fundingKind: .walletPayment, costSource: charge == nil ? .unknown : .reported,
            status: charge == nil ? .unresolved : .settled, computeValueMicroUSD: rail == .sepolia ? nil : charge,
            railLabel: "Boundless · \(rail.label)", note: detail)
    }
    var summary: String {
        switch state {
        case .quoted, .reserved: return "Awaiting approval"
        case .cancelled: return "No payment sent"
        case .unused: return "Authorization expired unused"
        case .submitting:
            return debit == nil ? "Payment unconfirmed" : "\(rail.money(amount)) · confirming"
        case .debited:
            if let returned, returned > 0, returned <= amount { return "\(rail.money(amount - returned)) net" }
            if let retained = belowRefundMinimum { return "Paid \(rail.money(amount)) · \(rail.money(retained)) below refund minimum" }
            if returned == nil { return "Paid \(rail.money(amount)) · " + (needsCheck ? "checking refund" : "refund unverified") }
            return "Paid \(rail.money(amount))"
        }
    }
}

@MainActor struct BoundlessJournal {
    private let file: URL
    private let key: SymmetricKey
    private let context = Data("Cloak.Boundless.x402.receipts.v1".utf8)
    private(set) var entries: [BoundlessReceipt]

    init(folder: URL) async throws {
        file = folder.appending(path: "boundless-payments.sealed")
        let exists = FileManager.default.fileExists(atPath: file.path)
        guard let stored = try await ConversationStore.key(for: Launch.layout.conversations,
                alsoSealed: [
                    file, folder.appending(path: "deposit"), Launch.layout.agents,
                    Launch.layout.conversations.appending(path: "phone-handoff.sealed"),
                ],
            find: Keychain.find, make: Keychain.make) else {
            throw BoundlessPayment.Failure("Unlock saved chats to read payment history.")
        }
        key = stored
        entries = []
        if exists { entries = try read() }
    }

    private func read() throws -> [BoundlessReceipt] {
        let box = try ChaChaPoly.SealedBox(combined: Data(contentsOf: file))
        let body = try ChaChaPoly.open(box, using: key, authenticating: context)
        return try JSONDecoder().decode([BoundlessReceipt].self, from: body)
    }

    mutating func save(_ item: BoundlessReceipt) throws {
        var next = entries
        if let index = next.firstIndex(where: { $0.id == item.id }) { next[index] = item }
        else { next.insert(item, at: 0) }
        let body = try JSONEncoder().encode(next)
        let data = try ChaChaPoly.seal(body, using: key, authenticating: context).combined
        try Places.makeOwnerOnly(file.deletingLastPathComponent())
        try ConversationStore.replace(file, with: data)
        entries = try read()
        guard entries.first(where: { $0.id == item.id })?.state == item.state else {
            throw BoundlessPayment.Failure("Payment history could not be verified. Check storage before continuing.")
        }
    }
}
