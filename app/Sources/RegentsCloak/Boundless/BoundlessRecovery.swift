import CloakChat
import CloakDoor
import Foundation

extension BoundlessMode {
    /// Reserve only the selected exact quote. A test token never debits a dollar budget.
    func reserve(_ entry: BoundlessReceipt, policy: SpendPolicy, app: Door.BoundlessRequest?) async throws -> UUID {
        if entry.rail == .sepolia { return entry.id }
        let quote = SpendQuote(
            idempotencyKey: entry.reservationKey, appID: entry.appID, service: "Boundless inference",
            provider: "boundless_x402", recipient: entry.payee, network: .base, expectedChainID: 8453,
            asset: "USDC", maxMicroUSD: entry.amount, leavesThisMac: "Reviewed text and exact USDC payment on Base"
        )
        switch await ledger.authorize(quote, policy: policy, appDailyLimitMicroUSD: app?.appDailyLimitMicroUSD,
                                      appMonthlyLimitMicroUSD: app?.appMonthlyLimitMicroUSD,
                                      appPerCallLimitMicroUSD: app?.appPerCallLimitMicroUSD) {
        case .rejected(let reason): throw Failure(reason.message)
        case .idempotentReplay: throw Failure("Already requested. Check Boundless activity before trying again.")
        case .approved(let id): return id
        }
    }

    func confirmReservation(_ entry: BoundlessReceipt) async throws {
        if entry.rail == .sepolia { return }
        guard let item = await ledger.allReceipts().first(where: { $0.id == entry.reservation }),
              item.status == .reserved, item.idempotencyKey == entry.reservationKey, item.authorizedMaxMicroUSD == entry.amount,
              item.appID == entry.appID, item.provider == "boundless_x402", item.recipient == entry.payee,
              item.network == .base, item.chainID == 8453, item.asset == "USDC" else {
            throw Failure("The spending reservation changed. No payment was sent.")
        }
    }

    private func finishReservation(_ entry: BoundlessReceipt, paid: Bool) async throws {
        guard entry.rail == .base else { return }
        let amount = paid ? entry.amount : nil, hash = paid ? entry.debit?.transaction : nil
        var id = entry.reservation
        if id == nil {
            // Crash between the ledger write and saving the assigned reservation ID.
            id = await ledger.allReceipts().first { $0.idempotencyKey == entry.reservationKey }?.id
        }
        guard let id else {
            if entry.state == .quoted { return }
            throw Failure("Couldn’t find the spending reservation.")
        }
        _ = try await ledger.reconcile(reservationID: id, debit: amount, transaction: hash)
        guard let item = await ledger.allReceipts().first(where: { $0.id == id }),
              item.idempotencyKey == entry.reservationKey, item.status == (paid ? .settled : .failed),
              item.actualChargeMicroUSD == amount, item.txHash == hash else {
            throw Failure("Couldn’t confirm the payment record. Refresh Boundless before continuing.")
        }
    }

    func cancelUnsent(_ original: BoundlessReceipt) async throws {
        var item = original
        guard item.state == .quoted || item.state == .reserved else { return }
        try await finishReservation(item, paid: false)
        item.state = .cancelled
        try save(item)
    }

    /// A server receipt points to a transaction. Count a debit only when the chain
    /// also proves the authorization nonce, token, amount and both addresses.
    func reconcile(_ original: BoundlessReceipt, via client: BoundlessTransport) async throws -> BoundlessReceipt {
        var item = original
        guard item.rail.rawValue == client.network, item.rail == rail else { throw Failure("Select the matching network.") }
        if item.state == .quoted || item.state == .reserved {
            try await cancelUnsent(item)
            item.state = .cancelled
            return item
        }
        let version = revision
        if item.state == .submitting {
            let tx = item.debit?.transaction ?? item.reportedTransaction
            let expired = UInt64(Date.now.timeIntervalSince1970) > item.validBefore
            func lookup(_ transaction: String?) async throws -> BoundlessTransfer? {
                try check(version, item.rail)
                return try await client.debit(transaction: transaction, payer: item.payer, payee: item.payee,
                                              amount: item.amount, nonce: item.nonce, fromBlock: item.fromBlock)
            }
            // A provider's transaction ID is a hint. Once the authorization expires,
            // a missing or mismatched hint must not prevent an independent lookup.
            let evidence: BoundlessTransfer?
            if let tx, expired {
                if let match = try? await lookup(tx) { evidence = match }
                else { evidence = try await lookup(nil) }
            } else {
                evidence = try await lookup(tx)
            }
            try check(version, item.rail)
            item.debit = evidence
            if evidence?.finalized == true {
                try await finishReservation(item, paid: true)
                item.state = .debited
            } else if evidence == nil, expired,
                      try await client.unusedAfterExpiry(payer: item.payer, nonce: item.nonce, validBefore: item.validBefore) {
                try await finishReservation(item, paid: false)
                item.state = .unused
            }
            try check(version, item.rail)
            try save(item)
        }
        if let report = item.reportedRefund, let tx = report.transaction, report.amountMicroUsd > 0,
           let debit = item.debit, item.refund?.finalized != true {
            let proof = try await client.refund(transaction: tx, payer: item.payer, source: item.payee, amount: report.amountMicroUsd)
            try check(version, item.rail)
            if let proof, proof.blockNumber >= debit.blockNumber, proof.transaction != debit.transaction,
                !receipts.contains(where: {
                    $0.id != item.id && $0.refund?.transaction == proof.transaction && $0.refund?.logIndex == proof.logIndex
                })
            {
                item.refund = proof
                try save(item)
            }
        }
        return item
    }
}
