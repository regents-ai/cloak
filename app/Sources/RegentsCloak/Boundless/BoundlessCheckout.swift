import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakFFI
import CryptoKit
import Foundation

extension BoundlessMode {
    struct Request {
        let id: UUID
        let network: BoundlessRail
        let model: String
        let body: Data
        let messages: [CloudWireMessage]
        let identity: String
        let stream: Bool
        let reviewedPayer, fingerprint: String
        let turnID: UUID?
        let app: Door.BoundlessRequest?
        let current: @MainActor () -> Bool
        let disclose: @MainActor () -> Void
        let progress: @MainActor (String) -> Void
        let sink: (@Sendable (Data) async throws -> Void)?
        var visaWorkKey: String?

        var caller: String { app?.appID.uuidString ?? "chat" }
        var preview: String {
            if app?.agent == true { return String(decoding: body, as: UTF8.self) }
            if messages.count == 1, let message = messages.first, message.role == "user" { return message.content }
            return messages.map { "\($0.role.capitalized)\n\($0.content)" }.joined(separator: "\n\n")
        }
        var dedup: String {
            let request = app?.idempotencyKey ?? id.uuidString
            let hash = SHA256.hash(data: Data("\(network.rawValue)|\(caller)|\(request)".utf8))
            return "boundless_x402:" + Data(hash).base64EncodedString()
        }
    }

    struct PaymentCancelled: Error {
        var edit = false
        var model: String?
    }

    struct ChatPayment {
        enum Decision: Sendable { case pay, edit(String?) }
        let entry: BoundlessReceipt
        let preview: String
        let estimate: String
        let limit: UInt64
        let tor: Bool
        let response: AsyncStream<Decision>.Continuation

        func respond(_ decision: Decision) {
            response.yield(decision)
            response.finish()
        }
    }

    private func reviewInChat(_ entry: BoundlessReceipt, preview: String, estimate: String, limit: UInt64, tor: Bool) async throws {
        let (answers, response) = AsyncStream.makeStream(of: ChatPayment.Decision.self)
        chatPayment = ChatPayment(entry: entry, preview: preview, estimate: estimate, limit: limit, tor: tor, response: response)
        defer { chatPayment = nil }
        var replies = answers.makeAsyncIterator()
        switch await replies.next() {
        case .pay: return
        case .edit(let model): throw PaymentCancelled(edit: true, model: model)
        case nil: throw PaymentCancelled()
        }
    }

    struct Result {
        let text: String
        let bytes: Data
        let receipt: BoundlessReceipt
    }

    func sendForDoor(
        _ app: Door.BoundlessRequest, sink: @escaping @Sendable (Data) async throws -> Void
    ) async throws -> Door.BoundlessResult {
        guard app.network == rail.rawValue, rail.isBase, !settings.doorPaused, app.isCurrent(), refusal == nil,
              let address = try? await BoundlessPayment.address() else {
            throw CloakDoor.Failure(409, "boundless_unavailable", "Check the wallet and connection in Boundless. No payment sent.")
        }
        let call = Request(id: app.attemptID, network: rail, model: app.model, body: app.body,
            messages: app.prepared.wireMessages, identity: app.identity, stream: app.streaming,
            reviewedPayer: address, fingerprint: app.prepared.fingerprint, turnID: nil, app: app,
                           current: { [weak self] in
                               self?.settings.doorPaused == false && self?.rail.rawValue == app.network && app.isCurrent()
                           }, disclose: app.onDisclosed, progress: { _ in }, sink: sink)
        do {
            let result = try await send(call)
            return Door.BoundlessResult(data: result.bytes, usage: result.receipt.usage)
        } catch let stop as CloakDoor.Failure { throw stop }
        catch is PaymentCancelled { throw CloakDoor.Failure(409, "boundless_not_paid", "Request cancelled. No payment sent.") }
        catch {
            throw CloakDoor.Failure(409, "boundless_not_paid", (error as? Failure)?.message ?? "Boundless stopped before payment.")
        }
    }

    func send(_ call: Request) async throws -> Result {
        guard !busy, !refreshing else {
            if call.app != nil {
                var failure = CloakDoor.Failure(
                    503,
                    "boundless_busy",
                    "Another Boundless payment is in progress. Retry in a moment. No payment sent."
                )
                failure.retryAfterSeconds = 2
                throw failure
            }
            throw Failure("Finish the current Boundless request first.")
        }
        if taskSession?.live == false { endTask() }
        let delegated = taskSession.flatMap { $0.scope == call.app?.scope && $0.payer == call.reviewedPayer ? $0 : nil }
        activeID = call.id
        if delegated != nil { taskAttempt = call.id }
        defer {
            if let taskSession, taskSession.remaining < 1_000 { self.taskSession = nil }
            taskAttempt = nil
            activeID = nil
            status = nil
        }
        let version = revision, network = call.network, tor = settings.tokenTor
        let session = verificationID
        let policy = AppSettings.spendPolicy(in: .standard)
        let limit = min(cap, call.app?.maxMicroUSD ?? cap, call.app?.appPerCallLimitMicroUSD ?? cap,
                        delegated?.remaining ?? cap, delegated?.perCall ?? cap)
        guard limit >= 1_000 else { throw Failure("The remaining limit is below the minimum price. No message sent.") }
        let security = settings.effectiveSecurityProfile
        @MainActor func ensureCurrent() throws {
            do {
                try check(version, network)
                guard activeID == call.id, tor == settings.tokenTor, security == settings.effectiveSecurityProfile,
                      verificationID == session,
                      delegated == nil || (taskSession?.id == delegated?.id && taskSession?.live == true),
                      AppSettings.spendPolicy(in: .standard) == policy, call.current() else {
                    throw Failure("The request or its permissions changed. Review it again.")
                }
            } catch {
                if delegated != nil { taskSession = nil }
                throw error
            }
        }
        try ensureCurrent()
        try await openHistory(version: version, network: network)
        try ensureCurrent()
        let activeJournal = journal
        guard let address = try await BoundlessPayment.address(), address == call.reviewedPayer else {
            throw Failure("Check your Boundless address in Cloud and review again.")
        }
        try ensureCurrent()
        payer = address
        guard !receipts.contains(where: \.blocksNewRequest) else {
            throw Failure("A previous payment needs confirmation. Refresh Boundless activity first.")
        }
        // Chat keeps its turn across restarts. A Connected App supplies its own request key.
        let dedup = call.dedup
        if let previous = receipts.first(where: {
            $0.dispatched && ($0.id == call.id || $0.dedup == dedup || (call.turnID != nil && $0.turnID == call.turnID))
        }) {
            throw Failure("This request was already submitted. \(previous.summary). Check Boundless activity.")
        }
        let client = transport(call.identity)
        let terms = BoundlessPayment.Envelope(attempt: call.id, caller: call.caller, model: call.model,
            payer: address, network: network.rawValue, tor: tor, policy: call.fingerprint, cap: limit, agent: call.app?.agent == true)
        let prepared: BoundlessPayment.Prepared
        do { prepared = try BoundlessPayment.Prepared(call.body, envelope: terms) }
        catch { throw Failure("Boundless needs a text request, a specific model and a valid token limit.") }
        if let app = call.app, delegated == nil {
            let allow = await confirm(title: "Send to Boundless for \(app.appName)?",
                text: "\(call.model) · \(network.label) · \(tor ? "Tor" : "Direct HTTPS")\n"
                    + "Boundless receives this text. You choose whether to pay.",
                action: "Send for Quote", preview: call.preview)
            guard allow else { throw Failure("Quote cancelled. No message sent.") }
        }
        try ensureCurrent()
        let offers = models.isEmpty ? (try? await fetchModels(client).1) ?? [] : models
        let rate = offers.first { $0.id == call.model }?.pricing
        try ensureCurrent()
        status = "Getting quote…"
        call.disclose()
        let challenge: SurplusResponse
        do { challenge = try await client.chat(body: call.body) }
        catch is CancellationError { throw PaymentCancelled() }
        catch { throw error }
        guard challenge.status == 402, let required = challenge.headers["payment-required"] else {
            let refusal = await Self.quoteRefusal(challenge)
            if call.app != nil { throw refusal }
            throw Failure(refusal.message)
        }
        let data = try await Self.data(challenge, limit: 65_536)
        try ensureCurrent()
        // Price discovery uses the review ceiling. The actual signature is bound to
        // the ledger reservation and its smaller exact amount, never to this ceiling.
        let price: BoundlessPayment.Approval
        do { price = try prepared.review(header: required, challenge: data, reservation: call.id, reserved: limit).approval }
        catch let problem as CloakFFIError where problem.code == "boundless" { throw Failure(problem.message + " No payment sent.") }
        catch { throw Failure("No matching exact quote within \(network.money(limit)). No payment sent.") }
        let available = try await client.balance(payer: address)
        try ensureCurrent()
        guard available.balance >= price.amountMicroUsd else {
            throw Failure(
                "Available on \(network.label) · \(network.money(available.balance)). "
                    + "This request needs \(network.money(price.amountMicroUsd))."
            )
        }
        var item = BoundlessReceipt(id: call.id, date: .now, rail: network, model: call.model, payer: address, payee: price.payTo,
                                    asset: price.asset, dedup: dedup, amount: price.amountMicroUsd,
                                    nonce: price.nonce, validBefore: price.validBefore, appID: call.app?.appID, turnID: call.turnID,
                                    fromBlock: available.block, streaming: call.stream)
        item.visaWorkKey = call.visaWorkKey
        try save(item)
        var dispatchPossible = false
        do {
            let reservation = try await reserve(item, policy: policy, app: call.app)
            item.reservation = reservation
            let reviewed = try prepared.review(header: required, challenge: data, reservation: reservation, reserved: item.amount)
            let final = reviewed.approval
            guard final.amountMicroUsd == price.amountMicroUsd, final.payTo == price.payTo, final.asset == price.asset
            else { throw Failure("The quote changed. No payment sent.") }
            item.nonce = final.nonce
            item.validBefore = final.validBefore
            item.state = .reserved
            try save(item)
            try ensureCurrent()
            status = delegated == nil ? "Review payment" : "Checking task limit…"
            let amount = network.money(item.amount)
            let estimate = item.estimate(messages: call.messages, rate: rate)
            let deadline = Date(timeIntervalSince1970: TimeInterval(final.validBefore))
            let entry = item
            let prompt: @MainActor @Sendable () async throws -> TaskSession? = { [self] in
                if let delegated {
                    guard delegated.accepts(entry) else { throw Failure("The quote no longer matches the task. No payment sent.") }
                    return delegated
                }
                let budget: UInt64?
                if let app = call.app {
                    let snap = await ledger.snapshot()
                    let maxSession = Self.maxSessionBudgetMicroUSD(
                        policy: policy,
                        snapshot: snap,
                        app: app,
                        currentAmount: entry.amount
                    )
                    budget = try await approveApp(
                        app,
                        entry: entry,
                        preview: call.preview,
                        estimate: estimate,
                        limit: limit,
                        maxSessionBudget: maxSession
                    )
                } else {
                    try await reviewInChat(entry, preview: call.preview, estimate: estimate, limit: limit, tor: tor)
                    budget = nil
                }
                try ensureCurrent()
                try reviewed.revalidate()
                try await verifyPayment(call, amount: amount, taskBudget: budget)
                guard let budget, let app = call.app, let scope = app.scope else { return nil }
                return TaskSession(scope: scope, name: app.appName, payer: entry.payer, payee: entry.payee,
                                   asset: entry.asset, perCall: min(limit, budget), budget: budget)
            }
            let permission = try await withThrowingTaskGroup(of: TaskSession?.self) { group in
                group.addTask { try await prompt() }
                group.addTask {
                    try await Task.sleep(for: .seconds(max(0, deadline.timeIntervalSinceNow)))
                    throw Failure("The quote expired. No payment sent. Review the request to get a fresh price.")
                }
                defer { group.cancelAll() }
                return try await group.next() ?? nil
            }
            try ensureCurrent()
            try reviewed.revalidate()
            status = "Checking wallet…"
            try await confirmReservation(item)
            try ensureCurrent()
            let signature = try await BoundlessPayment.sign(reviewed, interactive: delegated == nil)
            try ensureCurrent()
            try reviewed.revalidate()
            item.jobID = permission?.scope.job
            item.state = .submitting
            try save(item)
            try ensureCurrent()
            try call.app?.onSubmitting(item.amount)
            if var task = permission {
                task.used += item.amount
                taskSession = task
                taskAttempt = call.id
            }
            dispatchPossible = true
            status = "Waiting for Boundless…"
            let reply = try await client.chat(body: call.body, paymentSignature: signature)
            try check(version, network)
            if let value = reply.headers["payment-response"],
               let report = try? BoundlessPayment.response(
                   value, payer: address, network: network.rawValue, amount: item.amount, cap: limit
               ),
               report.success {
                item.reportedTransaction = report.transaction
                try save(item, to: activeJournal)
            }
            guard reply.status == 200 else { throw Failure("Boundless returned HTTP \(reply.status) after payment submission.") }
            let answer = try await consume(reply, call: call, item: &item, cap: limit)
            try check(version, network)
            item.answered = true
            try save(item, to: activeJournal)
            status = "Checking payment…"
            // A failed refund lookup or brief Base RPC indexing lag can follow HTTP 200.
            var updated = (try? await reconcile(item, via: client))
                ?? activeJournal?.entries.first(where: { $0.id == item.id }) ?? item
            let needsQuickRetry: (BoundlessReceipt) -> Bool = { entry in
                entry.blocksNewRequest
                    || (entry.reportedRefund?.transaction != nil && entry.refund == nil)
            }
            if needsQuickRetry(updated) {
                for delayMs in [1500, 2000] {
                    try? await Task.sleep(for: .milliseconds(delayMs))
                    guard !Task.isCancelled, revision == version, network == rail else { break }
                    if let retried = try? await reconcile(updated, via: client) {
                        updated = retried
                        if !needsQuickRetry(updated) { break }
                    }
                }
            }
            if updated.blocksNewRequest { taskSession = nil }
            await updateBalance(client, for: address, version: version, tor: tor)
            if updated.needsCheck, revision == version, network == rail {
                schedulePendingReconciliation()
            }
            return Result(text: answer.text, bytes: answer.bytes, receipt: updated)
        } catch {
            if dispatchPossible {
                taskSession = nil
                if item.rail == .base, let id = item.reservation { await ledger.markAmbiguous(reservationID: id) }
                let note = "The request stopped after payment submission. Check Boundless activity before sending again."
                message = note
                if call.app != nil { throw CloakDoor.Failure(409, "boundless_payment_unconfirmed", note) }
                throw Failure(note)
            }
            item.state = item.reservation == nil ? .quoted : .reserved
            try await cancelUnsent(item, journal: activeJournal)
            if error is PaymentCancelled { throw error }
            if case OwnerAuth.Failure.cancelled = error { throw PaymentCancelled() }
            if let problem = error as? Failure { throw problem }
            if let problem = error as? CloakFFIError, problem.code == "boundless" { throw Failure(problem.message) }
            throw Failure("Approval did not finish. No payment sent.")
        }
    }

    // Only the unsigned quote can report a safe retry. A submitted payment goes through recovery.
    private static func quoteRefusal(_ reply: SurplusResponse) async -> CloakDoor.Failure {
        let status = reply.status
        let code: String
        var note: String
        switch status {
        case 503:
            let body = try? await data(reply, limit: 65_536)
            let paused = body?.range(of: Data("x402_paused".utf8)) != nil
            code = paused ? "boundless_x402_paused" : "boundless_unavailable"
            note = paused ? "Boundless payments are paused." : "Boundless is unavailable."
        case 429:
            code = "rate_limited"
            note = "Boundless is limiting requests."
        default:
            code = "boundless_not_paid"
            note = "No quote from Boundless (HTTP \(status))."
        }
        note += " No payment sent."
        var delay: UInt64?
        if let value = reply.headers["retry-after"]?.trimmingCharacters(in: .whitespaces) {
            if let seconds = UInt64(value) {
                delay = seconds
                note += " Try again in \(seconds) seconds."
            } else {
                let format = DateFormatter()
                format.locale = Locale(identifier: "en_US_POSIX")
                format.dateFormat = "EEE',' dd MMM yyyy HH':'mm':'ss z"
                if let date = format.date(from: value) {
                    delay = Self.checkedSecondsUntil(date)
                    note += " Try again after \(date.formatted())."
                }
            }
        }
        var failure = CloakDoor.Failure(status == 503 || status == 429 ? status : 409, code, note)
        failure.retryAfterSeconds = delay
        return failure
    }
}
