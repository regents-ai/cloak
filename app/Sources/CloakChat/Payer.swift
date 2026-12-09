import Foundation
import Observation
import os

@MainActor
@Observable
public final class Payer {
    public enum State: Equatable, Sendable { case unread, none, depositing(String), ready, settling, withdrawing(String), taken, failed(String) }
    public enum Band: Sendable, Equatable { case far, near, due }
    public enum Review: Sendable, Equatable {
        case deposit(PayQuote, microUSD: UInt64), withdrawal(PayQuote), transfer(PayQuote, to: String, wei: String)
        public var quote: PayQuote { switch self { case .deposit(let q, _), .withdrawal(let q), .transfer(let q, _, _): q } }
        var route: String { switch self { case .deposit: "funding"; case .withdrawal: "withdrawal"; case .transfer: "return" } }
    }
    public enum Block: Sendable, Equatable { case paused, oneAtATime, nothingToWithdraw, needs(Decimal), needsFee, nothingToTransfer, activeDeposit, pendingTransaction }
    public enum Stop: Sendable, Equatable { case quote(PayStop), approve(PayStop), unread }
    public enum StopTarget: Equatable, Sendable { case deposit, withdrawal, transfer }
    public enum Activity: Equatable, Sendable { case quotingDeposit, previewingWithdrawal, quotingWithdrawal, quotingTransfer, approvingDeposit, approvingWithdrawal, approvingTransfer }
    public struct PayAnswer: Sendable, Equatable {
        public let text: String, tokens: Tokens?, model: String
        public init(text: String, tokens: Tokens?, model: String) { self.text = text; self.tokens = tokens; self.model = model }
    }
    private enum Reads: Equatable { case idle, reading(again: Bool), waiting(nap: Task<Void, Never>) }

    public static let warning: TimeInterval = 10 * 24 * 60 * 60
    public let queue: PayQueue
    public private(set) var state = State.unread
    public private(set) var funding: FundingStatus?
    public private(set) var withdrawal: WithdrawalStatus?
    public private(set) var returning: ReturnStatus?
    public private(set) var view: DepositView?
    public private(set) var models: [PayModel]?
    public private(set) var prices: [String: PayPrice]?
    public private(set) var review: Review?
    public private(set) var withdrawalPreview: WithdrawalFeeEstimate?
    public private(set) var readStop: PayStop?
    public private(set) var stop: Stop?
    public private(set) var stopTarget: StopTarget?
    public private(set) var savedExpiry: Date?
    public private(set) var working = 0
    public private(set) var checkedAt: Date?
    public private(set) var activity: Activity?

    @ObservationIgnored private let running: @MainActor () -> Bool
    @ObservationIgnored private let keep: @MainActor (Date?) -> Void
    @ObservationIgnored private let chosen: @MainActor () -> String?
    private var reads = Reads.idle
    @ObservationIgnored private var approved = 0
    @ObservationIgnored private var quoteGeneration: UInt64 = 0
    @ObservationIgnored private var approving: Set<String> = []
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "payer")
    private static let posix = Locale(identifier: "en_US_POSIX")

    public init(queue: PayQueue, running: @escaping @MainActor () -> Bool, expiry: Date?, keep: @escaping @MainActor (Date?) -> Void, chosen: @escaping @MainActor () -> String?) {
        self.queue = queue; self.running = running; savedExpiry = expiry; self.keep = keep; self.chosen = chosen
    }

    // MARK: Reading

    public func refresh() async {
        if stop == .unread { stop = nil; stopTarget = nil }
        guard running() else {
            state = .unread; (funding, withdrawal, returning, view, readStop) = (nil, nil, nil, nil, nil)
            (models, prices) = (nil, nil); checkedAt = nil; quoteGeneration &+= 1; review = nil; withdrawalPreview = nil; stop = nil; stopTarget = nil
            return
        }
        guard await fetchSnapshot(logPrefix: "anon-v refresh") else { return }
        if case .failed = state { return }
        if await carryOn(allowRevertReset: false) { _ = await fetchSnapshot(logPrefix: "zkapi post-transition refresh") }
    }

    @discardableResult
    private func fetchSnapshot(logPrefix: String) async -> Bool {
        guard running() else { return false }
        let snap = approved
        do throws(PayStop) {
            let v = try await queue.view(chain: true)
            let f: FundingStatus = try decode(await queue.call("GET", "/admin/funding/address"))
            let w: WithdrawalStatus = try decode(await queue.call("GET", "/admin/withdrawal"))
            let r: ReturnStatus = try decode(await queue.call("GET", "/admin/return"))
            guard self.approved == snap else { return false }
            (view, funding, withdrawal, returning, readStop) = (v, f, w, r, nil)
            checkedAt = .now; settle(); pruneStaleReview()
            let exp: Date? = state == .taken ? nil : v.wallet.note.map { Date(timeIntervalSince1970: TimeInterval($0.expiryTs)) }
            if exp != savedExpiry { savedExpiry = exp; keep(exp) }
            return true
        } catch {
            logger.error("\(logPrefix, privacy: .public) stopped: \(error.code.rawValue, privacy: .public) — \(error.detail, privacy: .public)")
            readStop = error; return false
        }
    }

    private func pruneStaleReview() {
        if withdrawalPreview != nil, state != .ready && state != .settling { withdrawalPreview = nil }
        guard let review else { return }
        switch review {
        case .deposit: if case .depositing = state { self.review = nil } else if state == .ready || state == .settling { self.review = nil }
        case .withdrawal:
            if case .withdrawing(let phase) = state, phase != "quoted" && phase != "reverted" { self.review = nil }
            else if state == .none || state == .taken { self.review = nil }
        case .transfer: if returning?.phase == "return_pending" { self.review = nil }
        }
    }

    private func settle() { guard let view, let funding, let withdrawal else { return }; state = Self.state(view: view, funding: funding, withdrawal: withdrawal, sending: queue.sending) }

    public static func state(view: DepositView, funding: FundingStatus, withdrawal: WithdrawalStatus, sending: Bool) -> State {
        switch funding.phase {
        case "ready", "waiting_funds", "active", "withdrawal_pending", "return_pending": break
        case "approval_pending", "deposit_pending", "confirming":
            let stage = funding.depositStage ?? "pending"
            return ["pending", "fee_wait", "finalizing", "activating", "failed_finalizing"].contains(stage) ? .depositing(stage) : .failed(stage)
        case "reverted": return .depositing("reverted")
        default: return .failed(funding.phase)
        }
        switch withdrawal.phase {
        case "no_note", "ready", "complete": break
        case "waiting_settlement": if withdrawal.destination != nil { return .withdrawing(withdrawal.phase) }
        case "quoted", "waiting_funds", "withdrawal_pending", "confirming", "reverted": return .withdrawing(withdrawal.phase)
        default: return .failed(withdrawal.phase)
        }
        guard view.wallet.hasNote else { return .none }
        if view.chain?.note?.status == "closed" { return .taken }
        return (view.wallet.pendingRequest && !sending) ? .settling : .ready
    }

    @discardableResult
    private func carryOn(allowRevertReset: Bool) async -> Bool {
        let snap = approved; var transitioned = false
        do throws(PayStop) {
            if let f = funding, (["approval_pending", "deposit_pending", "confirming"].contains(f.phase) || (allowRevertReset && f.phase == "reverted")), let amount = f.amount {
                let ans: FundingStatus = try decode(await queue.call("POST", "/admin/funding/deposit", body: json(["amount": amount])))
                guard self.approved == snap else { return false }
                funding = ans; if ans.phase != f.phase && !["approval_pending", "deposit_pending", "confirming"].contains(ans.phase) { transitioned = true }
            }
            if let w = withdrawal, (["withdrawal_pending", "confirming"].contains(w.phase) || (allowRevertReset && w.phase == "reverted")), let dest = w.destination, let note = w.noteId {
                var payload: [String: Any] = ["destination": dest, "note_id": note]
                if w.phase == "reverted", let txHash = w.transactionHash, !txHash.isEmpty { payload["retry_transaction_hash"] = txHash }
                let ans: WithdrawalStatus = try decode(await queue.call("POST", "/admin/withdrawal", body: json(payload)))
                guard self.approved == snap else { return false }
                withdrawal = ans; if ans.phase != w.phase && !["withdrawal_pending", "confirming"].contains(ans.phase) { transitioned = true }
            }
            if returning?.phase == "return_pending" {
                let ans: ReturnStatus = try decode(await queue.call("POST", "/admin/return"))
                guard self.approved == snap else { return false }
                returning = ans; if ans.phase != "return_pending" { transitioned = true }
            }
            if !transitioned { settle() }
        } catch {
            logger.error("anon-v follow stopped: \(error.code.rawValue, privacy: .public) — \(error.detail, privacy: .public)")
            readStop = error
        }
        return transitioned
    }

    public func follow() {
        switch reads {
        case .idle: reads = .reading(again: false); Task { await loop() }
        case .reading: reads = .reading(again: true)
        case .waiting(let nap): nap.cancel()
        }
    }

    private func loop() async {
        while true {
            await refresh()
            if reads == .reading(again: true) { reads = .reading(again: false) }
            else if running(), moving || (readStop == nil && review.map({ !$0.quote.expired(at: .now) }) == true) {
                let nap = Task { _ = try? await Task.sleep(for: .seconds(readStop == nil ? 10 : 15)) }
                reads = .waiting(nap: nap); await nap.value; reads = .reading(again: false)
            } else { reads = .idle; return }
        }
    }

    public var reading: Bool { if case .reading = reads { true } else { false } }

    public var moving: Bool {
        switch state {
        case .depositing(let s): s != "reverted"; case .withdrawing(let p): p != "quoted" && p != "reverted"
        case .settling: true; case .failed: false; default: returning?.phase == "return_pending"
        }
    }

    public func retry() async {
        stop = nil; stopTarget = nil
        if await carryOn(allowRevertReset: true) { _ = await fetchSnapshot(logPrefix: "zkapi post-transition refresh") }
        follow()
    }

    // MARK: Presses

    public func quoteDeposit(microUSD: UInt64) async {
        await quote(.quotingDeposit, target: .deposit) { () throws(PayStop) in .deposit(try decode(await queue.call("POST", "/admin/funding/quote", body: json(["micro_usd": microUSD]))), microUSD: microUSD) }
    }

    public func previewWithdrawal() async {
        guard activity == nil else { return }
        guard funding?.address != nil, view?.wallet.note != nil || withdrawal?.noteId != nil else { stop = .unread; stopTarget = .withdrawal; return }
        await runQuoteFlow(.previewingWithdrawal, target: .withdrawal, logName: "zkapi withdrawal fee preview") { () throws(PayStop) in
            let est: WithdrawalFeeEstimate = try decode(await queue.call("GET", "/cloak/withdrawal/fee")); return { self.withdrawalPreview = est }
        }
    }

    public func estimateWithdrawalFee() async -> WithdrawalFeeEstimate? {
        guard running() else { return nil }
        do throws(PayStop) { return try decode(await queue.call("GET", "/cloak/withdrawal/fee")) } catch {
            logger.error("zkapi withdrawal fee estimate failed: \(error.code.rawValue, privacy: .public) — \(error.detail, privacy: .public)"); return nil
        }
    }

    public func quoteWithdrawal() async {
        let note: UInt64? = view?.wallet.note.map { UInt64($0.noteId) } ?? withdrawal?.noteId
        guard let address = funding?.address, let note else { stop = .unread; stopTarget = .withdrawal; return }
        var payload: [String: Any] = ["destination": address, "note_id": note]
        if withdrawal?.phase == "reverted", let txHash = withdrawal?.transactionHash, !txHash.isEmpty { payload["retry_transaction_hash"] = txHash }
        await quote(.quotingWithdrawal, target: .withdrawal) { () throws(PayStop) in .withdrawal(try decode(await queue.call("POST", "/admin/withdrawal/quote", body: json(payload)))) }
    }

    public func quoteTransfer(to destination: String, wei: String) async {
        await quote(.quotingTransfer, target: .transfer) { () throws(PayStop) in
            .transfer(try decode(await queue.call("POST", "/admin/return/quote", body: json(["destination": destination, "amount_wei": wei]))), to: destination, wei: wei)
        }
    }

    private func quote(_ kind: Activity, target: StopTarget, _ make: () async throws(PayStop) -> Review) async {
        await runQuoteFlow(kind, target: target, logName: "zkapi quote") { () throws(PayStop) in let next = try await make(); return { self.review = next; self.follow() } }
    }

    private func runQuoteFlow(_ kind: Activity, target: StopTarget, logName: String, _ work: () async throws(PayStop) -> () -> Void) async {
        guard activity == nil else { return }
        quoteGeneration &+= 1; let gen = quoteGeneration
        withdrawalPreview = nil; stop = nil; stopTarget = nil; working += 1; activity = kind
        defer { working -= 1; if activity == kind { activity = nil } }
        do { let apply = try await work(); guard quoteGeneration == gen, running() else { return }; apply() } catch {
            guard quoteGeneration == gen else { return }
            logger.error("\(logName, privacy: .public) stopped: \(error.code.rawValue, privacy: .public) — \(error.detail, privacy: .public)")
            stop = .quote(error); stopTarget = target
        }
    }

    public func confirm() async {
        guard running(), activity == nil, let review else { return }
        let quote = review.quote
        guard !quote.expired(at: .now) else {
            switch review { case .deposit(_, let m): await quoteDeposit(microUSD: m); case .withdrawal: await quoteWithdrawal(); case .transfer(_, let d, let w): await quoteTransfer(to: d, wei: w) }
            return
        }
        guard approving.insert(quote.id).inserted else { return }; defer { approving.remove(quote.id) }
        let gen = quoteGeneration
        stop = nil; stopTarget = nil; working += 1
        let (approveActivity, target): (Activity, StopTarget) = switch review {
        case .deposit: (.approvingDeposit, .deposit); case .withdrawal: (.approvingWithdrawal, .withdrawal); case .transfer: (.approvingTransfer, .transfer)
        }
        activity = approveActivity; defer { working -= 1; if activity == approveActivity { activity = nil } }
        do throws(PayStop) {
            let ans = try await queue.call("POST", "/admin/\(review.route)/approve", body: json(["quote_id": quote.id]), limit: PayLimit.approve)
            guard quoteGeneration == gen, running() else { return }
            switch review { case .deposit: funding = try decode(ans); case .withdrawal: withdrawal = try decode(ans); case .transfer: returning = try decode(ans) }
            approved += 1; if self.review == review { self.review = nil }; settle()
        } catch {
            guard quoteGeneration == gen else { return }
            logger.error("zkapi approve stopped: \(error.code.rawValue, privacy: .public) — \(error.detail, privacy: .public)")
            if error.code == .timedOut {
                if self.review == review { self.review = nil }
            } else {
                let lower = error.detail.lowercased()
                if lower.contains("quote") && (lower.contains("expired") || lower.contains("changed")), self.review == review {
                    let expired = PayQuote(inputMicroUsd: quote.inputMicroUsd, id: quote.id, kind: quote.kind, amount: quote.amount, destination: quote.destination,
                                           noteId: quote.noteId, principalWei: quote.principalWei, requiredFeeWei: quote.requiredFeeWei, requiredTotalWei: quote.requiredTotalWei, shortfallWei: quote.shortfallWei, expiresAt: 0)
                    switch review { case .deposit(_, let m): self.review = .deposit(expired, microUSD: m); case .withdrawal: self.review = .withdrawal(expired); case .transfer(_, let to, let wei): self.review = .transfer(expired, to: to, wei: wei) }
                }
            }
            stop = .approve(error); stopTarget = target
        }
        follow()
    }

    public func cancelReview() { quoteGeneration &+= 1; review = nil; withdrawalPreview = nil; if stopTarget != nil { stop = nil; stopTarget = nil } }
    public func dismiss() { stop = nil; stopTarget = nil }

    // MARK: Buttons

    public var depositBlock: Block? { view?.chain.flatMap { $0.paused ? .paused : ($0.note?.status == "active" ? .oneAtATime : nil) } }
    public var withdrawBlock: Block? { view?.chain.flatMap { $0.paused ? .paused : ($0.note?.status != "active" ? .nothingToWithdraw : nil) } }

    public var transferBlock: Block? {
        if returning?.phase == "return_pending" { return .pendingTransaction }
        switch state { case .depositing, .withdrawing, .settling: return .pendingTransaction; default: break }
        if state != .taken && (view?.wallet.hasNote == true || view?.wallet.pendingRequest == true || state == .ready) { return .activeDeposit }
        guard let bal = view?.chain.flatMap({ Decimal(string: $0.balanceWei, locale: Self.posix) }) else { return nil }
        return bal == 0 ? .nothingToTransfer : nil
    }

    public func previewBlock(_ estimate: WithdrawalFeeEstimate) -> Block? {
        if view?.chain?.paused == true { return .paused }
        return Decimal(string: estimate.shortfallWei, locale: Self.posix).flatMap { $0 > 0 ? .needs($0) : nil }
    }

    public func confirmBlock(_ review: Review) -> Block? {
        guard let chain = view?.chain, let bal = Decimal(string: chain.balanceWei, locale: Self.posix) else { return nil }
        switch review {
        case .deposit(let q, _):
            if chain.paused { return .paused }
            return Decimal(string: q.requiredTotalWei, locale: Self.posix).flatMap { bal < $0 ? .needs($0 - bal) : nil }
        case .withdrawal(let q):
            if chain.paused { return .paused }
            return Decimal(string: q.requiredFeeWei, locale: Self.posix).flatMap { bal < $0 ? .needsFee : nil }
        case .transfer(let q, _, _):
            return Decimal(string: q.requiredTotalWei, locale: Self.posix).flatMap { bal < $0 ? .needs($0 - bal) : nil }
        }
    }

    public var expiry: Date? { view?.wallet.note.map { Date(timeIntervalSince1970: TimeInterval($0.expiryTs)) } ?? savedExpiry }
    public func band(at now: Date) -> Band? { expiry.map { $0 <= now ? .due : ($0.timeIntervalSince(now) <= Self.warning ? .near : .far) } }

    public func expiryCountdownText(now: Date = .now) -> String? {
        guard let expiry else { return nil }
        let sec = expiry.timeIntervalSince(now); if sec <= 0 { return "Expired" }
        let hrs = Int((sec / 3600).rounded(.down))
        if hrs >= 48 { return "\(hrs / 24) days left" }
        if hrs >= 1 { return "\(hrs) \(hrs == 1 ? "hour" : "hours") left" }
        let mins = max(1, Int((sec / 60).rounded(.up))); return "\(mins) \(mins == 1 ? "min" : "mins") left"
    }

    public var closed: Bool { view?.wallet.hasNote == true && view?.chain?.note?.status == "closed" }

    // MARK: Models & Sending

    public func loadModels() async throws(PayStop) { struct List: Decodable { let data: [PayModel] }; models = try decode(await queue.call("GET", "/v1/models"), as: List.self).data }
    public func loadPrices() async throws(PayStop) {
        struct List: Decodable { let data: [PayPrice] }
        prices = Dictionary(try decode(await queue.call("GET", "/cloak/prices"), as: List.self).data.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
    }

    public static let preferredDefaults = [
        "anthropic/claude-sonnet-5.5", "anthropic/claude-haiku-5.5", "openai/gpt-5.6-terra", "openai/gpt-5.6-luna",
        "x-ai/grok-4.7", "google/gemini-3.8-flash", "deepseek/deepseek-v4.1-flash", "qwen/qwen3.8-flash",
    ]
    public static let recommendedModels = [
        "anthropic/claude-fable-5.2", "anthropic/claude-opus-5.5", "anthropic/claude-sonnet-5.5", "openai/gpt-5.6-terra-pro",
        "openai/gpt-5.6-sol", "openai/gpt-5.6-terra", "x-ai/grok-4.7", "qwen/qwen3.8-max-prime",
        "anthropic/claude-haiku-5.5", "openai/gpt-5.6-luna", "google/gemini-3.8-flash", "deepseek/deepseek-v4.1-flash",
    ]

    public var model: String? {
        guard let models else { return nil }
        if let chosen = chosen(), models.contains(where: { $0.id == chosen }) { return chosen }
        return Self.preferredDefaults.first { c in models.contains { $0.id == c } } ?? models.min { $0.cap < $1.cap }?.id
    }

    public func modelForSend() async throws(PayStop) -> String {
        if models == nil { try await loadModels() }
        guard let model else { throw PayStop(.modelUnavailable, "the service lists no model") }
        return model
    }

    public func send(_ turn: UUID, in conversation: Conversation, identity: String) async throws(PayStop) -> String { try await sendWithReceipt(turn, in: conversation, identity: identity).text }

    public func sendWithReceipt(_ turn: UUID, in conversation: Conversation, identity: String) async throws(PayStop) -> PayAnswer {
        guard let messages = Remote.messages(for: turn, in: conversation) else { throw PayStop(.failed, "the turn is not in the conversation") }
        let model = try await modelForSend(), body: Data
        do { body = try JSONSerialization.data(withJSONObject: ["model": model, "messages": messages, "stream": false], options: .withoutEscapingSlashes) }
        catch { throw PayStop(.failed, "cannot build the body: \(error)") }
        let completion = try await queue.complete(body, identity: identity, rank: .owner)
        do { return PayAnswer(text: try Remote.content(of: completion), tokens: Remote.parseTokens(from: completion), model: model) }
        catch { throw PayStop(error.code == .answerRefused ? .answerRefused : .providerFailed, error.detail) }
    }

    private func decode<T: Decodable>(_ data: Data, as type: T.Type = T.self) throws(PayStop) -> T {
        do { return try JSONDecoder.pay.decode(type, from: data) } catch { throw PayStop(.failed, "an answer did not read as \(type): \(error)") }
    }
    private func json(_ object: [String: Any]) -> Data { (try? JSONSerialization.data(withJSONObject: object)) ?? Data() }
}
