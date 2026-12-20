@testable import CloakChat
@testable import CloakDoor
import CloakControl
import CloakFFI
import Foundation
import Testing

@Suite("Boundless 0.11.8 Hardening")
struct Boundless0118Tests {
    private static let testPayer = "0x1111111111111111111111111111111111111111"
    private static let testTx = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"

    @Test("SpendLedger adjustSettledRefund reduces daily/monthly spend idempotently and survives clearHistory")
    func spendLedgerRefundSurvivesClearHistory() async throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "b0118-ledger-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let file = dir.appending(path: "spend-ledger.json")
        let ledger = SpendLedger(file: file)
        let appID = UUID()
        let policy = SpendPolicy(
            enabled: true,
            dailyLimitMicroUSD: 100_000,
            monthlyLimitMicroUSD: 200_000,
            perCallLimitMicroUSD: 100_000,
            allowedNetworks: [.base]
        )
        let quote = SpendQuote(
            idempotencyKey: "boundless-test-hold-1",
            appID: appID,
            service: "Boundless inference",
            provider: "boundless_x402",
            recipient: "0x0a29D1b5E3064CAca395CC5E687e4736215b5390",
            network: .base,
            expectedChainID: 8453,
            asset: "USDC",
            maxMicroUSD: 50_000,
            leavesThisMac: "Test prompt"
        )
        let decision = await ledger.authorize(quote, policy: policy)
        guard case .approved(let resID) = decision else {
            Issue.record("Expected reservation approval, got \(decision)")
            return
        }
        let changed = try await ledger.reconcile(reservationID: resID, debit: 50_000, transaction: Self.testTx)
        #expect(changed)

        // Clearing clearable UI receipt history must NOT lose durable settlement or block recovery.
        await ledger.clearHistory()
        #expect(await ledger.allReceipts().isEmpty)
        let rec = try #require(await ledger.lookupReconciled(reservationID: resID))
        #expect(rec.settled)
        #expect(rec.idempotencyKey == "boundless-test-hold-1")
        #expect(rec.committedMicroUsd == 50_000)
        #expect(rec.txHash == Self.testTx)

        // Credit confirmed refund ($0.048 of $0.05 upfront hold).
        let credited = try await ledger.adjustSettledRefund(reservationID: resID, refundMicroUSD: 48_000)
        #expect(credited == 48_000)
        // Repeating the same refund is idempotent.
        let repeatCredited = try await ledger.adjustSettledRefund(reservationID: resID, refundMicroUSD: 48_000)
        #expect(repeatCredited == 0)

        let snap = await ledger.snapshot()
        #expect(snap.spentTodayMicroUSD == 2_000)
        #expect(snap.spentThisMonthMicroUSD == 2_000)
        #expect(snap.spendSummary(for: appID).spentTodayMicroUSD == 2_000)

        // Reopen from disk to prove durability.
        let reopened = SpendLedger(file: file)
        let reopenedSnap = await reopened.snapshot()
        #expect(reopenedSnap.spentTodayMicroUSD == 2_000)
        let reopenedRec = try #require(await reopened.lookupReconciled(reservationID: resID))
        #expect(reopenedRec.refundedMicroUsd == 48_000)
    }

    @Test("BoundlessPayment.response surfaces success == false cleanly and refund enforces exact totals and cap")
    func paymentResponseAndGeneralizedRefund() throws {
        let failedPayload: [String: Any] = [
            "success": false,
            "transaction": Self.testTx,
            "network": "eip155:8453",
            "payer": Self.testPayer,
            "errorReason": "settlement_reverted",
        ]
        let failedHeader = try JSONSerialization.data(withJSONObject: failedPayload).base64EncodedString()
        let report = try BoundlessPayment.response(
            failedHeader,
            payer: Self.testPayer,
            network: "eip155:8453",
            amount: 50_000
        )
        #expect(report.success == false)
        #expect(report.transaction == Self.testTx)

        let refundLine = ": x402 charged 0.002 USD; refund 0.048 USD tx \(Self.testTx)\n"
        let refund = try BoundlessPayment.refund(refundLine, amount: 50_000)
        #expect(refund.chargedMicroUsd == 2_000)
        #expect(refund.amountMicroUsd == 48_000)
        #expect(refund.transaction == Self.testTx)

        let fullRefundLine = ": x402 charged 0 USD; refund 0.25 USD tx \(Self.testTx)\r\n"
        let fullRefund = try BoundlessPayment.refund(fullRefundLine, amount: 250_000)
        #expect(fullRefund.chargedMicroUsd == 0)
        #expect(fullRefund.amountMicroUsd == 250_000)
        #expect(fullRefund.transaction == Self.testTx)

        // Amounts above per-turn MAXIMUM ($0.25) are rejected.
        #expect(throws: Error.self) {
            _ = try BoundlessPayment.refund(
                ": x402 charged 1.25 USD; refund 0.75 USD tx \(Self.testTx)\n",
                amount: 2_000_000
            )
        }
    }

    @Test("BoundlessTransport DebitEvidence decodes authorizationUsed when log scan misses")
    func debitEvidenceDecodesAuthorizationUsed() throws {
        let json = Data("{\"transfer\":null,\"authorizationUsed\":true}".utf8)
        let decoded = try JSONDecoder().decode(BoundlessTransport.DebitEvidence.self, from: json)
        #expect(decoded.transfer == nil)
        #expect(decoded.authorizationUsed == true)
    }

    @Test("BoundlessPayment.Prepared binds exact request body and validates exact v2 quote")
    func preparedQuoteValidationRoundtrip() throws {
        let body = Data(
            "{\"model\":\"deepseek/deepseek-v4-flash-0731\",\"messages\":[{\"role\":\"user\",\"content\":\"hi\"}],\"max_tokens\":32,\"stream\":true}"
                .utf8
        )
        let envelope = BoundlessPayment.Envelope(
            attempt: UUID(),
            caller: "chat",
            model: "deepseek/deepseek-v4-flash-0731",
            payer: Self.testPayer,
            network: "eip155:8453",
            tor: true,
            policy: "pol-1",
            cap: 100_000,
            agent: false
        )
        let prepared = try BoundlessPayment.Prepared(body, envelope: envelope)
        let challengeObj: [String: Any] = [
            "x402Version": 2,
            "resource": [
                "url": "https://api.inference.boundless.network/x402/v1/chat/completions",
                "description": "Boundless chat",
                "mimeType": "text/event-stream",
            ],
            "accepts": [[
                "scheme": "exact",
                "network": "eip155:8453",
                "asset": "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
                "payTo": "0x0a29D1b5E3064CAca395CC5E687e4736215b5390",
                "amount": "25000",
                "maxTimeoutSeconds": 120,
                "extra": [
                    "name": "USD Coin",
                    "version": "2",
                    "paymentFlow": "upfront",
                    "assetTransferMethod": "eip3009",
                ],
            ]],
        ]
        let challengeData = try JSONSerialization.data(withJSONObject: challengeObj)
        let requiredHeader = challengeData.base64EncodedString()
        let reviewed = try prepared.review(
            header: requiredHeader,
            challenge: challengeData,
            reservation: UUID(),
            reserved: 50_000
        )
        #expect(reviewed.approval.amountMicroUsd == 25_000)
        try reviewed.revalidate()
    }

    @Test("BoundlessTourState enforces Base x402 & Tempo MPP step order, unique IDs, clamping, switching, and security auto-dismiss")
    func boundlessTourStateMachineAndInvariants() {
        var tour = BoundlessTourState()
        #expect(!tour.isActive)
        #expect(tour.currentStop == nil)
        #expect(tour.stepNumber == 0)

        // Verify all tracks have 5 ordered stops with globally unique stop IDs and non-empty copy.
        let allStops = BoundlessTourTrack.allCases.flatMap(\.stops)
        let uniqueStopIDs = Set(allStops.map(\.id))
        #expect(uniqueStopIDs.count == allStops.count)
        for track in BoundlessTourTrack.allCases {
            #expect(track.stops.count == 5)
            #expect(track.stops.map(\.index) == [0, 1, 2, 3, 4])
            #expect(Set(track.stops.map(\.anchor)).count == 5)
            for stop in track.stops {
                #expect(!stop.title.isEmpty)
                #expect(!stop.summary.isEmpty)
                #expect(!stop.summary.localizedCaseInsensitiveContains("fail-closed"))
                #expect(!stop.summary.localizedCaseInsensitiveContains("fail closed"))
            }
        }

        // Verify unique scroll IDs across all anchor cases.
        let scrollIDs = Set(BoundlessTourAnchor.allCases.map(\.scrollID))
        #expect(scrollIDs.count == BoundlessTourAnchor.allCases.count)

        // Start Base x402 tour and walk every stop in order.
        tour.start(.baseX402)
        #expect(tour.isActive)
        #expect(tour.activeTrack == .baseX402)
        #expect(tour.stepNumber == 1)
        #expect(!tour.canGoBack)
        #expect(tour.currentStop?.destination == .cloudBoundlessBase)
        #expect(tour.currentStop?.anchor == .boundlessRailPicker)

        // Back at step 0 clamps cleanly.
        tour.back()
        #expect(tour.stepIndex == 0)

        let expectedBaseFlow: [(BoundlessTourAnchor, BoundlessTourDestination)] = [
            (.boundlessRailPicker, .cloudBoundlessBase),
            (.chatBoundlessControls, .chat),
            (.connectedAppsBoundlessTask, .connectedApps),
            (.boundlessWalletCap, .cloudBoundlessBase),
            (.boundlessActivity, .cloudBoundlessBase),
        ]
        for (idx, expected) in expectedBaseFlow.enumerated() {
            #expect(tour.stepIndex == idx)
            #expect(tour.currentStop?.anchor == expected.0)
            #expect(tour.currentStop?.destination == expected.1)
            if idx < expectedBaseFlow.count - 1 {
                let finished = tour.advanceOrFinish()
                #expect(!finished)
            }
        }
        #expect(tour.isLastStep)
        #expect(tour.canGoBack)

        // Next at last step clamps cleanly; advanceOrFinish dismisses.
        tour.next()
        #expect(tour.stepIndex == 4)
        let didFinish = tour.advanceOrFinish()
        #expect(didFinish)
        #expect(!tour.isActive)

        // Switch tracks between Base x402 and Tempo MPP, verify Tempo flow & jump clamping.
        tour.start(.baseX402)
        tour.jump(to: 99)
        #expect(tour.stepIndex == 4)
        tour.switchTrack(.tempoMPP)
        #expect(tour.activeTrack == .tempoMPP)
        #expect(tour.stepIndex == 0)
        #expect(BoundlessTourTrack.tempoMPP.counterpart == .baseX402)
        #expect(BoundlessTourTrack.baseX402.counterpart == .tempoMPP)

        let expectedTempoFlow: [(BoundlessTourAnchor, BoundlessTourDestination)] = [
            (.boundlessRailPicker, .cloudBoundlessTempo),
            (.tempoChannelBalance, .cloudBoundlessTempo),
            (.connectedAppsTempoAllowance, .connectedApps),
            (.chatBoundlessControls, .chat),
            (.firewallTeardown, .connectedAppsFirewall),
        ]
        for (idx, expected) in expectedTempoFlow.enumerated() {
            tour.jump(to: idx)
            #expect(tour.currentStop?.anchor == expected.0)
            #expect(tour.currentStop?.destination == expected.1)
        }

        // Security interrupt (lock / lockdown / clearSensitiveState) auto-dismisses immediately.
        tour.handleSecurityInterrupt()
        #expect(!tour.isActive)
        #expect(tour.activeTrack == nil)
        #expect(tour.stepIndex == 0)
    }
}
