import CloakChat
import CloakDoor
import Foundation

extension BoundlessMode {
    static func checkedEpochSeconds(_ date: Date) -> UInt64 {
        checkedNonNegativeUInt64(date.timeIntervalSince1970)
    }

    static func checkedSecondsUntil(_ date: Date) -> UInt64 {
        checkedNonNegativeUInt64(date.timeIntervalSinceNow.rounded(.up))
    }

    static func checkedNonNegativeUInt64(_ raw: Double) -> UInt64 {
        guard raw.isFinite, raw > 0 else { return 0 }
        let ceiling = Double(UInt64.max)
        if raw >= ceiling { return UInt64.max }
        return UInt64(raw)
    }

    static func normalizedTxHash(_ raw: String?) -> String? {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines),
              trimmed.count == 66,
              trimmed.hasPrefix("0x") || trimmed.hasPrefix("0X")
        else { return nil }
        let hex = trimmed.dropFirst(2)
        guard hex.allSatisfy({ $0.isASCII && $0.isHexDigit }) else { return nil }
        return "0x" + hex.lowercased()
    }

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

    private func resolveReservationID(_ entry: BoundlessReceipt) async -> UUID? {
        if let id = entry.reservation { return id }
        // Crash between the ledger write and saving the assigned reservation ID.
        return await ledger.allReceipts().first { $0.idempotencyKey == entry.reservationKey }?.id
    }

    private func finishReservation(_ entry: inout BoundlessReceipt, paid: Bool) async throws {
        guard entry.rail == .base else { return }
        let amount = paid ? entry.amount : nil
        let hash = paid ? entry.debit?.transaction : nil
        let id = await resolveReservationID(entry)
        if let id, entry.reservation == nil {
            entry.reservation = id
        }
        guard let id else {
            if entry.state == .quoted { return }
            throw Failure("Couldn’t find the spending reservation.")
        }
        _ = try await ledger.reconcile(reservationID: id, debit: amount, transaction: hash)
        // Verify against durable settled_records so Clear History never deadlocks recovery.
        guard let rec = await ledger.lookupReconciled(reservationID: id),
              rec.idempotencyKey == entry.reservationKey,
              rec.settled == paid,
              (!paid || rec.committedMicroUsd == entry.amount),
              rec.txHash == hash else {
            throw Failure("Couldn’t confirm the payment record. Refresh Boundless before continuing.")
        }
        await AppDelegate.current?.door.refreshSpendSnapshot()
    }

    private func creditConfirmedRefundIfNeeded(_ entry: inout BoundlessReceipt, refundMicroUSD: UInt64) async {
        guard entry.rail == .base,
              entry.state == .debited,
              entry.refund?.finalized == true,
              refundMicroUSD > 0 else { return }
        guard let resID = await resolveReservationID(entry) else { return }
        if entry.reservation == nil {
            entry.reservation = resID
            try? save(entry)
        }
        if let rec = await ledger.lookupReconciled(reservationID: resID),
           rec.refundedMicroUsd >= min(refundMicroUSD, rec.committedMicroUsd) {
            return
        }
        if let credited = try? await ledger.adjustSettledRefund(
            reservationID: resID,
            refundMicroUSD: refundMicroUSD
        ), credited > 0 {
            await AppDelegate.current?.door.refreshSpendSnapshot()
        }
    }

    func cancelUnsent(_ original: BoundlessReceipt, journal targetJournal: BoundlessJournal? = nil) async throws {
        var item = original
        guard item.state == .quoted || item.state == .reserved else { return }
        try await finishReservation(&item, paid: false)
        item.state = .cancelled
        try save(item, to: targetJournal)
    }

    func verifyPaymentByHash(_ entry: BoundlessReceipt, txHash: String) async {
        guard !busy, !refreshing, refusal == nil else { return }
        guard let normalized = Self.normalizedTxHash(txHash) else {
            message = "Enter a valid 66-character Base transaction hash starting with 0x."
            return
        }
        let version = revision
        let network = rail
        let tor = settings.tokenTor
        refreshing = true
        message = nil
        defer { if revision == version { refreshing = false } }
        do {
            try await openHistory(version: version, network: network)
            let client = transport(Chat.newIdentity())
            let updated = try await reconcile(entry, via: client, manualTx: normalized)
            if updated.state == .submitting, updated.debit == nil, message == nil {
                message = "That Base transaction didn’t match this payment’s wallet, recipient, or nonce."
            }
            if let address = payer {
                await updateBalance(client, for: address, version: version, tor: tor)
            }
        } catch {
            if version == revision, tor == settings.tokenTor, !Task.isCancelled {
                message = (error as? Failure)?.message ?? "Couldn’t verify that transaction on \(network.label)."
            }
        }
    }

    /// A server receipt points to a transaction. Count a debit only when the chain
    /// also proves the authorization nonce, token, amount and both addresses.
    func reconcile(
        _ original: BoundlessReceipt,
        via client: BoundlessTransport,
        manualTx: String? = nil
    ) async throws -> BoundlessReceipt {
        var item = original
        guard item.rail.rawValue == client.network, item.rail == rail else { throw Failure("Select the matching network.") }
        if item.state == .quoted || item.state == .reserved {
            try await cancelUnsent(item)
            item.state = .cancelled
            return item
        }
        let version = revision
        if item.state == .submitting {
            let tx = Self.normalizedTxHash(manualTx) ?? item.debit?.transaction ?? item.reportedTransaction
            let expired = Self.checkedEpochSeconds(.now) > item.validBefore
            func lookup(_ transaction: String?) async throws -> BoundlessTransport.DebitEvidence {
                try check(version, item.rail)
                return try await client.debitEvidence(
                    transaction: transaction, payer: item.payer, payee: item.payee,
                    amount: item.amount, nonce: item.nonce, fromBlock: item.fromBlock
                )
            }
            // A provider's transaction ID is a hint. Once the authorization expires,
            // a missing or mismatched hint must not prevent an independent lookup.
            let evidence: BoundlessTransport.DebitEvidence
            if let tx, expired, manualTx == nil {
                if let match = try? await lookup(tx), match.transfer != nil {
                    evidence = match
                } else {
                    evidence = try await lookup(nil)
                }
            } else {
                evidence = try await lookup(tx)
            }
            try check(version, item.rail)
            item.debit = evidence.transfer
            if evidence.transfer?.finalized == true {
                try await finishReservation(&item, paid: true)
                item.state = .debited
                needsManualTxIDs.remove(item.id)
            } else if evidence.transfer == nil, evidence.authorizationUsed == true {
                needsManualTxIDs.insert(item.id)
                message = "Payment authorization was used outside the recent block window. "
                    + "Paste the Base transaction hash under Activity to confirm it."
            } else if evidence.transfer == nil, expired,
                      try await client.unusedAfterExpiry(payer: item.payer, nonce: item.nonce, validBefore: item.validBefore) {
                try await finishReservation(&item, paid: false)
                item.state = .unused
                needsManualTxIDs.remove(item.id)
            }
            try check(version, item.rail)
            try save(item)
        }
        if let report = item.reportedRefund, let tx = report.transaction, report.amountMicroUsd > 0,
           let debit = item.debit {
            if item.refund?.finalized != true {
                let proof = try await client.refund(
                    transaction: tx,
                    payer: item.payer,
                    source: item.payee,
                    amount: report.amountMicroUsd
                )
                try check(version, item.rail)
                if let proof, proof.blockNumber >= debit.blockNumber, proof.transaction != debit.transaction,
                   !receipts.contains(where: {
                       $0.id != item.id
                           && $0.refund?.transaction == proof.transaction
                           && $0.refund?.logIndex == proof.logIndex
                   }) {
                    item.refund = proof
                    try save(item)
                }
            }
            await creditConfirmedRefundIfNeeded(&item, refundMicroUSD: report.amountMicroUsd)
        }
        return item
    }
}
