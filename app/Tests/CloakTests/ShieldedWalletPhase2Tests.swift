import CloakChat
import Foundation
import Testing

@Suite("Shielded Wallet Phase 2A — Pool Anonymity, Hints, Notes & Activity")
struct ShieldedWalletPhase2Tests {
    private static let nowUnix: Int64 = 1_765_000_000

    private static func freshPoolSnapshot(asOfUnix: Int64 = nowUnix - 120) -> PoolAnonymitySnapshot {
        PoolAnonymitySnapshot(
            chainId: 1,
            asOfUnix: asOfUnix,
            staleAfterSeconds: 1800,
            buckets: [
                PoolBucketStat(tokenSymbol: "USDC", bucketAmountDecimal: "100", depositCount: 48, exitCount: 39, windowDays: 30),
                PoolBucketStat(tokenSymbol: "USDC", bucketAmountDecimal: "500", depositCount: 31, exitCount: 25, windowDays: 30),
                PoolBucketStat(tokenSymbol: "USDC", bucketAmountDecimal: "1000", depositCount: 82, exitCount: 67, windowDays: 30),
                PoolBucketStat(tokenSymbol: "USDC", bucketAmountDecimal: "2500", depositCount: 2, exitCount: 1, windowDays: 30),
                PoolBucketStat(tokenSymbol: "ETH", bucketAmountDecimal: "0.1", depositCount: 40, exitCount: 34, windowDays: 30),
                PoolBucketStat(tokenSymbol: "ETH", bucketAmountDecimal: "1", depositCount: 65, exitCount: 59, windowDays: 30),
            ]
        )
    }

    // MARK: - JSON-RPC Schema Decoding

    @Test("Decodes pool_stats JSON-RPC payload in both camelCase and snake_case")
    func decodesPoolStatsBothCasings() throws {
        let camelJSON = """
        {
          "chainId": 1,
          "asOfUnix": 1764999800,
          "staleAfterSeconds": 1800,
          "buckets": [
            {
              "tokenSymbol": "USDC",
              "bucketAmountDecimal": "100",
              "depositCount": 48,
              "exitCount": 39,
              "windowDays": 30
            }
          ]
        }
        """
        let snakeJSON = """
        {
          "chain_id": 1,
          "as_of_unix": 1764999800,
          "stale_after_seconds": 1800,
          "is_distinct_depositor_estimate": false,
          "buckets": [
            {
              "token_symbol": "USDC",
              "bucket_amount_decimal": "100",
              "deposit_count": 48,
              "exit_count": 39,
              "window_days": 30
            }
          ]
        }
        """

        let camel = try PoolAnonymitySnapshot.decodeRPC(Data(camelJSON.utf8))
        let snake = try PoolAnonymitySnapshot.decodeRPC(Data(snakeJSON.utf8))

        #expect(camel.chainId == 1)
        #expect(camel.isDistinctDepositorEstimate == false)
        #expect(camel.disclaimer.contains("not distinct depositors"))
        #expect(camel.buckets.count == 1)
        #expect(camel.buckets[0].formattedAmountLabel == "100 USDC")
        #expect(camel == snake)
    }

    @Test("Decodes notes_and_utxos JSON-RPC payload across all five NoteLockReason cases")
    func decodesNotesAndLockReasons() throws {
        let json = """
        {
          "chain_id": 1,
          "as_of_block": 26610420,
          "as_of_unix": 1765000000,
          "notes": [
            {
              "id": "n1",
              "token_symbol": "USDC",
              "amount_decimal": "100",
              "chain_id": 1,
              "lock_reason": { "kind": "spendable" },
              "received_at_unix": 1764900000,
              "commitment_prefix": "0x8a4f91c2b0e1"
            },
            {
              "id": "n2",
              "token_symbol": "USDC",
              "amount_decimal": "498.75",
              "chain_id": 1,
              "lock_reason": {
                "kind": "poi_standby",
                "remaining_seconds": 1620,
                "standby_ends_at_unix": 1765001620
              },
              "received_at_unix": 1764998020,
              "commitment_prefix": "0x3c11d4a7e904"
            },
            {
              "id": "n3",
              "token_symbol": "USDC",
              "amount_decimal": "50",
              "chain_id": 1,
              "lock_reason": {
                "kind": "in_flight_broadcast",
                "tx_ref": "0xabcdef1234567890abcdef1234567890abcdef1234567890abcdef1234567890"
              },
              "received_at_unix": 1764950000,
              "commitment_prefix": "0x6f20a8d112ce"
            },
            {
              "id": "n4",
              "token_symbol": "ETH",
              "amount_decimal": "0.1",
              "chain_id": 1,
              "lock_reason": {
                "kind": "unconfirmed_block",
                "confirmations": 3,
                "required": 12
              },
              "received_at_unix": 1764999900,
              "commitment_prefix": "0x91be07f24a61"
            },
            {
              "id": "n5",
              "token_symbol": "USDC",
              "amount_decimal": "25",
              "chain_id": 1,
              "lock_reason": "spent",
              "received_at_unix": 1764800000,
              "commitment_prefix": "0x04de9b77c103"
            }
          ]
        }
        """

        let snapshot = try ShieldedNotesSnapshot.decodeRPC(Data(json.utf8))
        #expect(snapshot.spendableNotes.map(\.id) == ["n1"])
        #expect(Set(snapshot.lockedNotes.map(\.id)) == Set(["n2", "n3", "n4"]))
        #expect(snapshot.spentNotes.map(\.id) == ["n5"])

        let poiNote = try #require(snapshot.notes.first { $0.id == "n2" })
        #expect(poiNote.lockReason.shortTitle == "Innocence standby")
        #expect(poiNote.lockReason.liveDetail(nowUnix: Self.nowUnix).contains("27m remaining"))
        #expect(poiNote.lockReason.liveDetail(nowUnix: Self.nowUnix + 2000).contains("Sync to unlock"))

        let unconfirmed = try #require(snapshot.notes.first { $0.id == "n4" })
        #expect(unconfirmed.lockReason.liveDetail(nowUnix: Self.nowUnix) == "3 of 12 block confirmations.")

        let inFlight = try #require(snapshot.notes.first { $0.id == "n3" })
        #expect(inFlight.lockReason.liveDetail(nowUnix: Self.nowUnix).contains("0xabcdef..7890"))
    }

    @Test("Decodes activity_history JSON-RPC payload with snake_case and camelCase enum variants")
    func decodesActivityHistory() throws {
        let json = """
        {
          "chain_id": 1,
          "as_of_unix": 1765000000,
          "is_encrypted_at_rest": true,
          "entries": [
            {
              "id": "a1",
              "kind": "private_ai_fund",
              "token_symbol": "USDC",
              "amount_decimal": "25",
              "fee_decimal": "0.10",
              "status": "poi_standby",
              "timestamp_unix": 1764999000,
              "tx_hash": "0x111122223333444455556666777788889999aaaabbbbccccddddeeeeffff0001",
              "counterparty_label": "Private AI rail",
              "broadcast_mode": "relay_adapt_7702"
            }
          ]
        }
        """

        let snapshot = try ShieldedActivitySnapshot.decodeRPC(Data(json.utf8))
        #expect(snapshot.isEncryptedAtRest == true)
        let entry = try #require(snapshot.entries.first)
        #expect(entry.kind == .privateAiFund)
        #expect(entry.status == .poiStandby)
        #expect(entry.broadcastMode == .relayAdapt7702)
        #expect(entry.formattedSignedAmount == "−25 USDC")
    }

    // MARK: - Pool Bucket & Privacy Hint Engine

    @Test("Popular exact or fee-adjusted bucket amounts produce no unique-amount warning")
    func popularBucketAmountIsQuiet() {
        let snapshot = Self.freshPoolSnapshot()

        let exactContext = ShieldedHintContext(
            action: .shield,
            tokenSymbol: "USDC",
            amountDecimal: "100",
            poolSnapshot: snapshot,
            transport: .tor,
            nowUnix: Self.nowUnix
        )
        #expect(ShieldedPrivacyHintEngine.evaluate(exactContext).isEmpty)

        // 0.25% RAILGUN shield fee on 100 USDC arrives as 99.75 USDC: unshielding 99.75 matches bucket within 0.5%.
        let feeAdjustedContext = ShieldedHintContext(
            action: .unshield,
            tokenSymbol: "USDC",
            amountDecimal: "99.75",
            poolSnapshot: snapshot,
            transport: .tor,
            nowUnix: Self.nowUnix
        )
        #expect(ShieldedPrivacyHintEngine.evaluate(feeAdjustedContext).isEmpty)
    }

    @Test("Unique non-bucket amount flags caution and suggests nearest popular bucket")
    func uniqueAmountSuggestsNearestPopularBucket() throws {
        let context = ShieldedHintContext(
            action: .shield,
            tokenSymbol: "USDC",
            amountDecimal: "137.42",
            poolSnapshot: Self.freshPoolSnapshot(),
            transport: .tor,
            nowUnix: Self.nowUnix
        )
        let hints = ShieldedPrivacyHintEngine.evaluate(context)
        let uniqueHint = try #require(hints.first { $0.code == .uniqueAmount })
        #expect(uniqueHint.severity == .caution)
        #expect(uniqueHint.suggestedBucketAmount == "100")
        #expect(uniqueHint.detail.contains("not distinct depositors"))
    }

    @Test("Dust amount flags dustAmount and suggests smallest active bucket")
    func dustAmountFlagsCaution() throws {
        let context = ShieldedHintContext(
            action: .shield,
            tokenSymbol: "USDC",
            amountDecimal: "1.25",
            poolSnapshot: Self.freshPoolSnapshot(),
            transport: .tor,
            nowUnix: Self.nowUnix
        )
        let hints = ShieldedPrivacyHintEngine.evaluate(context)
        let dustHint = try #require(hints.first { $0.code == .dustAmount })
        #expect(dustHint.severity == .caution)
        #expect(dustHint.suggestedBucketAmount == "100")
        #expect(!hints.contains { $0.code == .uniqueAmount })
    }

    @Test("Stale pool snapshot strictly suppresses all bucket and dust suggestions")
    func staleSnapshotSuppressesBucketAdvice() {
        let staleSnapshot = Self.freshPoolSnapshot(asOfUnix: Self.nowUnix - 7200)
        #expect(staleSnapshot.isStale(nowUnix: Self.nowUnix))

        let uniqueContext = ShieldedHintContext(
            action: .shield,
            tokenSymbol: "USDC",
            amountDecimal: "137.42",
            poolSnapshot: staleSnapshot,
            transport: .tor,
            nowUnix: Self.nowUnix
        )
        let uniqueHints = ShieldedPrivacyHintEngine.evaluate(uniqueContext)
        #expect(!uniqueHints.contains { $0.code == .uniqueAmount })
        #expect(!uniqueHints.contains { $0.code == .dustAmount })
        #expect(uniqueHints.allSatisfy { $0.suggestedBucketAmount == nil })
        #expect(uniqueHints.contains { $0.code == .stalePoolStats && $0.severity == .info })

        let dustContext = ShieldedHintContext(
            action: .shield,
            tokenSymbol: "USDC",
            amountDecimal: "0.50",
            poolSnapshot: staleSnapshot,
            transport: .tor,
            nowUnix: Self.nowUnix
        )
        let dustHints = ShieldedPrivacyHintEngine.evaluate(dustContext)
        #expect(!dustHints.contains { $0.code == .dustAmount })
        #expect(dustHints.allSatisfy { $0.suggestedBucketAmount == nil })

        // Future-skewed snapshot beyond 5 minutes is also rejected as stale.
        let skewedFuture = Self.freshPoolSnapshot(asOfUnix: Self.nowUnix + 900)
        #expect(skewedFuture.isStale(nowUnix: Self.nowUnix))
    }

    @Test("Round-trip timing flags unshield shortly after a similar-sized shield, not after window expires")
    func roundTripTimingCorrelation() throws {
        let recentShield = ShieldedActivityEntry(
            id: "shield-recent",
            kind: .shield,
            tokenSymbol: "USDC",
            amountDecimal: "500",
            feeDecimal: "1.25",
            status: .confirmed,
            timestampUnix: Self.nowUnix - 3 * 3600,
            txHash: "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            counterpartyLabel: "Self",
            broadcastMode: .selfEoa
        )

        let closeUnshield = ShieldedHintContext(
            action: .unshield,
            tokenSymbol: "USDC",
            amountDecimal: "498.75",
            poolSnapshot: Self.freshPoolSnapshot(),
            recentActivity: [recentShield],
            transport: .tor,
            nowUnix: Self.nowUnix
        )
        let closeHints = ShieldedPrivacyHintEngine.evaluate(closeUnshield)
        let timingHint = try #require(closeHints.first { $0.code == .roundTripTiming })
        #expect(timingHint.severity == .caution)
        #expect(timingHint.title.contains("3h"))

        // 36 hours later (past 24h window): no round-trip warning.
        let laterUnshield = ShieldedHintContext(
            action: .unshield,
            tokenSymbol: "USDC",
            amountDecimal: "498.75",
            poolSnapshot: Self.freshPoolSnapshot(),
            recentActivity: [recentShield],
            transport: .tor,
            nowUnix: Self.nowUnix + 36 * 3600
        )
        #expect(!ShieldedPrivacyHintEngine.evaluate(laterUnshield).contains { $0.code == .roundTripTiming })
    }

    @Test("Split batch, multi-note consolidation, dust change, and clearnet transport hints fire accurately")
    func splitBatchNotesAndClearnetHints() {
        let notes = [
            ShieldedNoteRecord(
                id: "n1", tokenSymbol: "USDC", amountDecimal: "60", chainId: 1,
                lockReason: .spendable, receivedAtUnix: Self.nowUnix - 10_000, commitmentPrefix: "0x1111"
            ),
            ShieldedNoteRecord(
                id: "n2", tokenSymbol: "USDC", amountDecimal: "60", chainId: 1,
                lockReason: .spendable, receivedAtUnix: Self.nowUnix - 20_000, commitmentPrefix: "0x2222"
            ),
        ]

        let multiNoteClearnet = ShieldedHintContext(
            action: .unshield,
            tokenSymbol: "USDC",
            amountDecimal: "100",
            poolSnapshot: Self.freshPoolSnapshot(),
            spendableNotes: notes,
            transport: .directClearnet,
            nowUnix: Self.nowUnix
        )
        let hints = ShieldedPrivacyHintEngine.evaluate(multiNoteClearnet)
        #expect(hints.contains { $0.code == .clearnetDegradedTransport && $0.severity == .caution })
        #expect(hints.contains { $0.code == .splitBatchOrChange && $0.title.contains("Combines 2") })

        // Private 0zk->0zk transfer does not trigger public pool-bucket warnings, but still warns on multi-recipient batch.
        let batchedPrivateSend = ShieldedHintContext(
            action: .privateTransfer,
            tokenSymbol: "USDC",
            amountDecimal: "137.42",
            poolSnapshot: Self.freshPoolSnapshot(),
            transport: .tor,
            plannedRecipientCount: 3,
            nowUnix: Self.nowUnix
        )
        let privateHints = ShieldedPrivacyHintEngine.evaluate(batchedPrivateSend)
        #expect(!privateHints.contains { $0.code == .uniqueAmount })
        #expect(privateHints.contains { $0.code == .splitBatchOrChange && $0.title.contains("3 recipients") })
    }

    // MARK: - Redacted-by-Default Export & CSV Injection Defense

    @Test("Redacted export is the default and strips full 0zk addresses, 0x EOAs, and full tx hashes")
    func redactedByDefaultScrubsSensitiveIdentifiers() {
        let full0zk = "0zk1qyq8secretrecipient9876543210abcdefghijklmnopqrstuvwxyz"
        let fullEOA = "0x71C7656EC7ab88b098defB751B7401B5f6d8976F"
        let fullTx = "0x111122223333444455556666777788889999aaaabbbbccccddddeeeeffff0001"

        let entries = [
            ShieldedActivityEntry(
                id: "act-zk",
                kind: .privateTransfer,
                tokenSymbol: "USDC",
                amountDecimal: "100",
                feeDecimal: "0.35",
                status: .confirmed,
                timestampUnix: Self.nowUnix - 500,
                txHash: fullTx,
                counterpartyLabel: "Alice \(full0zk) / backup \(fullEOA)",
                broadcastMode: .publicBroadcaster
            ),
        ]

        // Default mode MUST be `.redacted`.
        let redactedCSV = ShieldedActivityExporter.exportCSV(entries)
        let redactedText = ShieldedActivityExporter.exportPlainText(entries, chainId: 1, exportedAtUnix: Self.nowUnix)

        for output in [redactedCSV, redactedText] {
            #expect(!output.contains(full0zk))
            #expect(!output.contains(fullEOA))
            #expect(!output.contains(fullTx))
            #expect(output.contains("0zk1qyq..wxyz"))
            #expect(output.contains("0x71C7..976F"))
            #expect(output.contains("0x111122..0001"))
        }

        // Explicit `.full` opt-in preserves complete values.
        let fullCSV = ShieldedActivityExporter.exportCSV(entries, mode: .full)
        #expect(fullCSV.contains(full0zk))
        #expect(fullCSV.contains(fullEOA))
        #expect(fullCSV.contains(fullTx))
    }

    @Test(
        "CSV exporter neutralizes formula injection prefixes and applies RFC-4180 quoting",
        arguments: [
            "=CMD|' /C calc'!A0",
            "+SUM(A1:A2)",
            "-2+3+cmd|' /C calc'!A0",
            "@SUM(1+1)*cmd|' /C calc'!A0",
            "\t=1+1",
            "   =HYPERLINK(\"https://evil.example\")",
        ]
    )
    func csvFormulaInjectionIsNeutralized(payload: String) {
        let cell = ShieldedActivityExporter.safeCSVCell(payload)
        let unquoted = cell.hasPrefix("\"") && cell.hasSuffix("\"")
            ? String(cell.dropFirst().dropLast()).replacingOccurrences(of: "\"\"", with: "\"")
            : cell
        #expect(unquoted.hasPrefix("'"))

        let entry = ShieldedActivityEntry(
            id: "inj-1",
            kind: .privateTransfer,
            tokenSymbol: "USDC",
            amountDecimal: "10",
            feeDecimal: "0.05",
            status: .confirmed,
            timestampUnix: Self.nowUnix,
            txHash: "0x111122223333444455556666777788889999aaaabbbbccccddddeeeeffff0001",
            counterpartyLabel: payload,
            broadcastMode: .relayAdapt7702
        )
        let csv = ShieldedActivityExporter.exportCSV([entry], mode: .redacted)
        #expect(csv.contains("\r\n"))
        #expect(csv.contains("'\(payload.replacingOccurrences(of: "\"", with: "\"\""))"))
    }

    @Test("CSV quoting escapes embedded commas, quotes, and newlines per RFC-4180")
    func csvEscapesSpecialCharacters() {
        let cell = ShieldedActivityExporter.safeCSVCell("Treasury, \"Main\"\nLine 2")
        #expect(cell == "\"Treasury, \"\"Main\"\"\nLine 2\"")
    }

    @Test("Preview data source satisfies Phase 2 seam cleanly")
    func previewDataSourceLoadsAllThreePayloads() async throws {
        let source = ShieldedWalletPhase2PreviewSource(referenceNowUnix: Self.nowUnix)
        let pool = try await source.loadPoolStats(chainId: 1)
        let notes = try await source.loadNotesAndUTXOs(chainId: 1)
        let activity = try await source.loadActivityHistory(chainId: 1)

        #expect(!pool.isStale(nowUnix: Self.nowUnix))
        #expect(pool.availableTokenSymbols.contains("USDC"))
        #expect(pool.availableTokenSymbols.contains("ETH"))
        #expect(!notes.spendableNotes.isEmpty)
        #expect(!notes.lockedNotes.isEmpty)
        #expect(!notes.spentNotes.isEmpty)
        #expect(activity.isEncryptedAtRest)
        #expect(activity.entries.count == 4)
    }

    @Test("Break-UI hardening: positive amount parsing, dust floor, no negative zero, clock skew, plurals, and countdown roll-up")
    func breakUIDecimalDustClockSkewAndPlurals() {
        // Positive amount parser rejects <= 0 and accepts grouped positive decimals.
        #expect(ShieldedDecimalParser.parsePositiveAmount("-100") == nil)
        #expect(ShieldedDecimalParser.parsePositiveAmount("0") == nil)
        #expect(ShieldedDecimalParser.parsePositiveAmount("0.0000") == nil)
        #expect(ShieldedDecimalParser.parsePositiveAmount("1,250.50") == Decimal(string: "1250.50"))

        // Sub-micro positive dust renders "<0.000001" instead of "0", and tiny negative never renders "−0".
        #expect(ShieldedDecimalParser.formattedDisplay("0.000000000000000001") == "<0.000001")
        #expect(ShieldedDecimalParser.formattedDisplay("0.0001", maxFractionDigits: 2) == "<0.01")
        #expect(ShieldedDecimalParser.formattedDisplay("-0.0000001") == "0")
        #expect(ShieldedDecimalParser.formattedDisplay("0") == "0")

        // Future clock skew is explicitly distinguished from stale past snapshots.
        let futureSnapshot = PoolAnonymitySnapshot(
            chainId: 1,
            asOfUnix: Self.nowUnix + 900,
            staleAfterSeconds: 1800,
            buckets: []
        )
        #expect(futureSnapshot.isStale(nowUnix: Self.nowUnix))
        #expect(futureSnapshot.isAheadOfClock(nowUnix: Self.nowUnix))

        // Singular confirmation wording and multi-day countdown roll-up.
        #expect(NoteLockReason.unconfirmedBlock(confirmations: 1, required: 1).liveDetail(nowUnix: Self.nowUnix) == "1 of 1 block confirmation.")
        #expect(NoteLockReason.unconfirmedBlock(confirmations: 1, required: 12).liveDetail(nowUnix: Self.nowUnix) == "1 of 12 block confirmations.")
        #expect(NoteLockReason.formatCountdown(90_000) == "1d 1h")
        #expect(NoteLockReason.formatCountdown(172_800) == "2d")
    }

    @Test("Pool advisor covers deposit crowds, TVL share, tree/ASP context, exit funding crowd, ±5% own-deposit correlation, and timestamp clamp")
    func poolAdvisorDepositWithdrawAndPrivacyPoolsChecks() throws {
        let ts = PoolTokenStats(
            tokenSymbol: "ETH", poolBalanceDecimal: "22678", deposits24h: 88, deposits30d: 2397, exits24h: 238, exits30d: 5223, totalDeposits: 49895, totalExits: 5223,
            trees: [.init(treeNumber: 3, depositCount: 8310, fillPercent: 100, isCurrent: false), .init(treeNumber: 4, depositCount: 6952, fillPercent: 96, isCurrent: true)],
            sizeRanges: [
                .init(minDecimal: "0.007812", maxDecimal: "0.015625", depositCount: 2800, exitCount: 900, byTree: ["4": 900]),
                .init(minDecimal: "0.5", maxDecimal: "1", depositCount: 4576, exitCount: 1200, byTree: ["4": 4852]),
            ],
            exactAmounts: [
                .init(amountDecimal: "0.009", depositCount: 52, depositCount30d: 12, exitCount: 15, exitCount30d: 8, depositsByTree: ["4": 20]),
                .init(amountDecimal: "0.01", depositCount: 444, depositCount30d: 80, exitCount: 110, exitCount30d: 44, depositsByTree: ["4": 150]),
                .init(amountDecimal: "0.015", depositCount: 65, depositCount30d: 14, exitCount: 20, exitCount30d: 6, depositsByTree: ["4": 25]),
                .init(amountDecimal: "0.02", depositCount: 185, depositCount30d: 40, exitCount: 50, exitCount30d: 18, depositsByTree: ["4": 60]),
            ]
        )
        let rgSnap = PoolAnonymitySnapshot(chainId: 1, asOfUnix: Self.nowUnix - 60, staleAfterSeconds: 1800, buckets: [], protocolName: "railgun", asOfBlock: 26_577_635, tokens: [ts])
        let dep = ShieldedPoolAdvisor.evaluate(isPrivacyPoolsV2: false, isDeposit: true, usesRelayerOrBroadcaster: false, tokenSymbol: "ETH", amountDecimal: "0.012312", availableBalanceDecimal: "0.018", poolSnapshot: rgSnap, viaTor: true, nowUnix: Self.nowUnix)
        #expect(dep.factors.first(where: { $0.id == "amount-crowd" })?.level == .bad)
        #expect(dep.factors.first(where: { $0.id == "railgun-tree" })?.text.contains("tree #4") == true)
        #expect(dep.factors.first(where: { $0.id == "tvl-share" })?.text.contains("less than 0.01%") == true)
        let enteredIdx = try #require(dep.commonAmounts.indices.first { dep.commonAmounts[$0].isEntered })
        #expect(dep.commonAmounts[enteredIdx].count == 0)
        #expect(dep.commonAmounts[enteredIdx - 1].amountDecimal == "0.01")
        #expect(dep.commonAmounts[enteredIdx + 1].amountDecimal == "0.015")
        #expect(dep.commonAmounts.first(where: { $0.amountDecimal == "0.02" })?.withinBalance == false)

        let bigDep = ShieldedPoolAdvisor.evaluate(isPrivacyPoolsV2: false, isDeposit: true, usesRelayerOrBroadcaster: false, tokenSymbol: "ETH", amountDecimal: "3000", poolSnapshot: rgSnap, viaTor: false, nowUnix: Self.nowUnix)
        #expect(bigDep.factors.first(where: { $0.id == "tvl-share" })?.level == .caution)
        #expect(bigDep.factors.first(where: { $0.id == "transport" })?.level == .caution)

        let exit = ShieldedPoolAdvisor.evaluate(isPrivacyPoolsV2: false, isDeposit: false, usesRelayerOrBroadcaster: true, tokenSymbol: "ETH", amountDecimal: "0.01", poolSnapshot: rgSnap, ownDepositAmounts: [Decimal(string: "0.009651")!], viaTor: true, nowUnix: Self.nowUnix)
        #expect(exit.factors.first(where: { $0.id == "sender" })?.level == .good)
        #expect(exit.factors.first(where: { $0.id == "funding-crowd" })?.text.contains("5,087") == true)
        #expect(exit.factors.first(where: { $0.id == "recent-exits" })?.text.contains("44 exits") == true)
        #expect(exit.factors.first(where: { $0.id == "own-deposit-5pct" })?.text.contains("within 5%") == true)

        let ppSnap = PoolAnonymitySnapshot(chainId: 8453, asOfUnix: Int64.max, staleAfterSeconds: 1800, buckets: [], protocolName: "privacy_pools_v2", aspApprovedLeafCount: 420, tokens: [ts])
        #expect(ppSnap.asOfUnix == PoolAnonymitySnapshot.maxSafeUnixTimestamp)
        let ppDep = ShieldedPoolAdvisor.evaluate(isPrivacyPoolsV2: true, isDeposit: true, usesRelayerOrBroadcaster: false, tokenSymbol: "ETH", amountDecimal: "0.01", poolSnapshot: ppSnap, viaTor: true, aspLeafCount: 420, nowUnix: Self.nowUnix)
        #expect(ppDep.factors.first(where: { $0.id == "asp-set" })?.text.contains("420 approved deposits") == true)
        let ppRq = ShieldedPoolAdvisor.evaluate(isPrivacyPoolsV2: true, isDeposit: false, usesRelayerOrBroadcaster: false, isRagequit: true, tokenSymbol: "ETH", amountDecimal: "0.01", poolSnapshot: ppSnap, viaTor: true, aspLeafCount: 420, nowUnix: Self.nowUnix)
        #expect(ppRq.factors.first(where: { $0.id == "sender" })?.level == .bad)
    }
}
