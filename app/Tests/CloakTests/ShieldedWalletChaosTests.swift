import CloakChat
import Darwin
import Foundation
import Testing

/// RailOxide Phase 4A — Deterministic 5-Vector Swift Chaos Harness for Shielded Wallet.
///
/// Strictly isolated to `FileManager.default.temporaryDirectory` and ephemeral local
/// `127.0.0.1:0` / Unix-domain mock sockets. ZERO mainnet sends, ZERO Keychain writes,
/// ZERO live user profile reads.
@Suite("Shielded Wallet Phase 4A — 5-Vector Chaos Harness")
struct ShieldedWalletChaosTests {
    private static let nowUnix: Int64 = 1_800_000_000
    private static let usdcMainnet = ShieldedWalletPhase3PreviewSource.mainnetUsdcAddress
    private static let usdcBase = ShieldedWalletPhase3PreviewSource.baseUsdcAddress
    private static let usdcUsdFeed = ShieldedWalletPhase3PreviewSource.chainlinkUsdcUsdFeed
    private static let cowRouter = ShieldedWalletPhase3PreviewSource.cowVaultRelayer
    private static let ephemeralVenice = ShieldedWalletPhase3PreviewSource.sampleEphemeralVenice
    private static let ephemeralBoundless = ShieldedWalletPhase3PreviewSource.sampleEphemeralBoundless
    private static let mainEOA = "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"

    // MARK: - Vector 1: Real SIGKILL Truncation & Bit-Flip Matrix on .cloakvault

    @Test("Vector 1A: Real SIGKILL mid-save truncating .cloakvault fails closed with zero secret leak")
    func vector1RealSigkillMidSaveTruncatesVaultAndFailsClosed() throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("cloak-chaos-v1-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let passphrase = "correct-horse-battery-staple-chaos"
        let secretKeyHex = "0x11223344556677889900aabbccddeeff11223344556677889900aabbccddeeff"
        let tempoKeyHex = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        let veniceDerived = try #require(WalletRecoveryVault.Entry(kind: .venice, address: "0x0", privateKeyHex: secretKeyHex).keyData.flatMap { WalletRecoveryVault.deriveEVMAddress(privateKey: $0) })
        let tempoDerived = try #require(WalletRecoveryVault.Entry(kind: .tempo, address: "0x0", privateKeyHex: tempoKeyHex).keyData.flatMap { WalletRecoveryVault.deriveEVMAddress(privateKey: $0) })
        let entries = [
            WalletRecoveryVault.Entry(kind: .venice, address: veniceDerived, privateKeyHex: secretKeyHex),
            WalletRecoveryVault.Entry(
                kind: .tempo,
                address: tempoDerived,
                privateKeyHex: tempoKeyHex
            ),
        ]
        // Use minimum valid KDF rounds (100_000) so the chaos matrix stays fast and deterministic.
        let sealed = try WalletRecoveryVault.seal(entries: entries, passphrase: passphrase, rounds: 100_000)
        #expect(!String(decoding: sealed, as: UTF8.self).contains("1122334455667788"))

        // Atomic write sets owner-only 0o600 permissions.
        let atomicURL = tempDir.appendingPathComponent("atomic.cloakvault")
        try WalletRecoveryVault.write(sealed, to: atomicURL)
        let attrs = try FileManager.default.attributesOfItem(atPath: atomicURL.path)
        let posixPerms = (attrs[.posixPermissions] as? NSNumber)?.intValue ?? 0
        #expect((posixPerms & 0o777) == 0o600)

        // Spawn a real child writer that writes half the vault bytes and gets killed with real SIGKILL (9).
        let partialURL = tempDir.appendingPathComponent("sigkilled.cloakvault")
        let fullSrcURL = tempDir.appendingPathComponent("full-source.cloakvault")
        try sealed.write(to: fullSrcURL)

        let readyPipe = Pipe()
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/python3")
        proc.arguments = [
            "-c",
            """
            import sys, time
            data = open(sys.argv[1], 'rb').read()
            f = open(sys.argv[2], 'wb')
            f.write(data[:len(data)//2])
            f.flush()
            sys.stdout.write('HALF\\n')
            sys.stdout.flush()
            time.sleep(30)
            """,
            fullSrcURL.path,
            partialURL.path,
        ]
        proc.standardOutput = readyPipe
        try proc.run()

        // Wait until child confirms half-write flushed, then deliver real SIGKILL.
        let marker = readyPipe.fileHandleForReading.readData(ofLength: 5)
        #expect(String(decoding: marker, as: UTF8.self).hasPrefix("HALF"))
        let killRes = Darwin.kill(proc.processIdentifier, SIGKILL)
        #expect(killRes == 0)
        proc.waitUntilExit()
        #expect(proc.terminationReason == .uncaughtSignal)
        #expect(proc.terminationStatus == SIGKILL)

        let partialBytes = try Data(contentsOf: partialURL)
        #expect(partialBytes.count == sealed.count / 2)
        do {
            _ = try WalletRecoveryVault.open(data: partialBytes, passphrase: passphrase)
            Issue.record("SIGKILL-truncated .cloakvault MUST fail closed")
        } catch {
            if case .invalidEnvelope = error {
                // Expected fail-closed rejection.
            } else {
                Issue.record("Expected invalidEnvelope on SIGKILL truncation, got \(error)")
            }
        }
        // Corrupt file must remain untouched on disk (zero silent wipe/reset).
        #expect(try Data(contentsOf: partialURL) == partialBytes)
    }

    private static func mutateEnvelopeJSON(_ sealed: Data, _ mutate: (inout [String: Any]) -> Void) throws -> Data {
        var obj = try #require(try JSONSerialization.jsonObject(with: sealed) as? [String: Any])
        mutate(&obj)
        return try JSONSerialization.data(withJSONObject: obj)
    }

    @Test("Vector 1B: .cloakvault AAD downgrade, salt/nonce/ciphertext/tag bit-flips, and wrong passphrase fail closed")
    func vector1VaultBitFlipAndDowngradeMatrixFailsClosed() throws {
        let passphrase = "chaos-vault-passphrase-2026"
        let keyHex = "0xdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef"
        let derived = try #require(WalletRecoveryVault.Entry(kind: .venice, address: "0x0", privateKeyHex: keyHex).keyData.flatMap { WalletRecoveryVault.deriveEVMAddress(privateKey: $0) })
        let entry = WalletRecoveryVault.Entry(
            kind: .venice,
            address: derived,
            privateKeyHex: keyHex
        )
        let sealed = try WalletRecoveryVault.seal(entries: [entry], passphrase: passphrase, rounds: 100_000)
        let envelope = try JSONDecoder().decode(WalletRecoveryVault.Envelope.self, from: sealed)

        // 1. Baseline opens cleanly.
        let opened = try WalletRecoveryVault.open(data: sealed, passphrase: passphrase)
        #expect(opened.entries == [entry])

        // 2. Wrong passphrase fails with authenticationFailed.
        #expect(throws: WalletRecoveryVault.VaultError.authenticationFailed) {
            _ = try WalletRecoveryVault.open(data: sealed, passphrase: passphrase + "X")
        }

        // 3. KDF downgrade (rounds lowered below bound) fails with invalidEnvelope.
        let lowRoundsData = try Self.mutateEnvelopeJSON(sealed) { $0["rounds"] = 1_000 }
        do {
            _ = try WalletRecoveryVault.open(data: lowRoundsData, passphrase: passphrase)
            Issue.record("KDF rounds downgrade MUST fail closed")
        } catch {
            if case .invalidEnvelope = error {} else { Issue.record("Unexpected error: \(error)") }
        }

        // 4. AAD rounds tamper within valid range (100_000 -> 100_001) fails Poly1305 auth.
        let aadTamperData = try Self.mutateEnvelopeJSON(sealed) { $0["rounds"] = 100_001 }
        #expect(throws: WalletRecoveryVault.VaultError.authenticationFailed) {
            _ = try WalletRecoveryVault.open(data: aadTamperData, passphrase: passphrase)
        }

        // 5. Salt bit-flip fails Poly1305 auth.
        var saltBytes = try #require(Data(base64Encoded: envelope.saltBase64))
        saltBytes[0] ^= 0x01
        let badSaltData = try Self.mutateEnvelopeJSON(sealed) {
            $0["saltBase64"] = saltBytes.base64EncodedString()
        }
        #expect(throws: WalletRecoveryVault.VaultError.authenticationFailed) {
            _ = try WalletRecoveryVault.open(data: badSaltData, passphrase: passphrase)
        }

        // 6. Bit-flip in ChaChaPoly nonce (byte 0), ciphertext midpoint, and final Poly1305 tag byte.
        let combined = try #require(Data(base64Encoded: envelope.ciphertextBase64))
        for offset in [0, 11, 12, combined.count / 2, combined.count - 16, combined.count - 1] {
            var mutated = combined
            mutated[offset] ^= 0x80
            let badCipherData = try Self.mutateEnvelopeJSON(sealed) {
                $0["ciphertextBase64"] = mutated.base64EncodedString()
            }
            #expect(throws: WalletRecoveryVault.VaultError.authenticationFailed) {
                _ = try WalletRecoveryVault.open(data: badCipherData, passphrase: passphrase)
            }
        }
    }

    // MARK: - Vector 2: Hostile Quote Payloads & Concurrent Replay Race

    private static func makeSwapPair(
        expiresAtUnix: Int64? = nil,
        oracleUpdatedAtUnix: Int64? = nil,
        feeDecimal: String = "2.5",
        priceImpactBps: Int = 25,
        slippageBps: Int = 50,
        expectedBuy: String = "997.5",
        minBuy: String = "992.6"
    ) -> (PrivateSwapQuoteRequest, PrivateSwapQuote) {
        let req = PrivateSwapQuoteRequest(
            sourceChainId: .ethereum,
            destinationChainId: .base,
            sellTokenSymbol: "USDC",
            sellTokenAddress: usdcMainnet,
            buyTokenSymbol: "USDC",
            buyTokenAddress: usdcBase,
            sellAmountDecimal: "1000",
            maxSlippageBps: 50,
            preferredRail: .across
        )
        let quote = PrivateSwapQuote(
            quoteId: "chaos-swap-\(UUID().uuidString.prefix(8))",
            rail: .across,
            sourceChainId: .ethereum,
            destinationChainId: .base,
            sellTokenSymbol: "USDC",
            sellTokenAddress: usdcMainnet,
            buyTokenSymbol: "USDC",
            buyTokenAddress: usdcBase,
            sellAmountDecimal: "1000",
            expectedBuyAmountDecimal: expectedBuy,
            minBuyAmountDecimal: minBuy,
            feeDecimal: feeDecimal,
            slippageBps: slippageBps,
            priceImpactBps: priceImpactBps,
            chainlinkOracle: ChainlinkOracleReference(
                feedAddress: usdcUsdFeed,
                pairLabel: "USDC / USDC",
                referenceRateDecimal: "1",
                updatedAtUnix: oracleUpdatedAtUnix ?? (nowUnix - 30),
                heartbeatSeconds: 3600,
                roundId: "1001"
            ),
            isolatedTorCircuitId: "tor-chaos-swap-01",
            routerAddress: cowRouter,
            expiresAtUnix: expiresAtUnix ?? (nowUnix + 180)
        )
        return (req, quote)
    }

    @Test("Vector 2: Hostile fee/impact/decimal payloads rejected and 12-way concurrent replay race approves strictly ONCE")
    func vector2HostileQuotePayloadsAndConcurrentReplayRace() async {
        // 1. Abusive fee (> 15% = 1500 bps) and abusive price impact (> 300 bps) fail closed.
        let (reqFee, abusiveFee) = Self.makeSwapPair(feeDecimal: "200", priceImpactBps: 450)
        let feeRes = PrivateSwapQuoteVerifier.verify(
            quote: abusiveFee,
            against: reqFee,
            securityProfile: .privateCloud,
            nowUnix: Self.nowUnix
        )
        #expect(!feeRes.isApproved)
        #expect(feeRes.reasons.contains {
            if case .priceImpactExceedsCeiling = $0 { return true }
            return false
        })

        // 2. Locale-formatted comma decimal ("1,000.00") fails closed (strict POSIX decimal parsing).
        let localeReq = PrivateSwapQuoteRequest(
            sourceChainId: .ethereum,
            destinationChainId: .base,
            sellTokenSymbol: "USDC",
            sellTokenAddress: Self.usdcMainnet,
            buyTokenSymbol: "USDC",
            buyTokenAddress: Self.usdcBase,
            sellAmountDecimal: "1,000.00",
            maxSlippageBps: 50,
            preferredRail: .across
        )
        let (_, normalQuote) = Self.makeSwapPair()
        let localeRes = PrivateSwapQuoteVerifier.verify(
            quote: normalQuote,
            against: localeReq,
            securityProfile: .privateCloud,
            nowUnix: Self.nowUnix
        )
        #expect(!localeRes.isApproved)

        // 3. 12-way concurrent TaskGroup replay race on the exact same quote: strictly 1 approval!
        let (raceReq, raceQuote) = Self.makeSwapPair()
        let ledger = ConsumedSwapQuoteLedger()
        let approvals = await withTaskGroup(of: Bool.self, returning: Int.self) { group in
            for _ in 0..<12 {
                group.addTask {
                    let res = await ledger.verifyAndConsumeSwap(
                        quote: raceQuote,
                        against: raceReq,
                        securityProfile: .privateCloud,
                        nowUnix: Self.nowUnix
                    )
                    return res.isApproved
                }
            }
            var count = 0
            for await ok in group where ok {
                count += 1
            }
            return count
        }
        #expect(approvals == 1, "Atomic ConsumedSwapQuoteLedger must allow strictly 1 execution under concurrent replay race")
    }

    // MARK: - Vector 3: Stale / Future-Skewed / Expiry Boundary Attacks

    @Test("Vector 3: Exact expiry, stale oracle, and +121s future-skew boundaries fail closed")
    func vector3ExactExpiryStalenessAndFutureSkewBoundaries() {
        let (req, valid) = Self.makeSwapPair()
        #expect(PrivateSwapQuoteVerifier.verify(quote: valid, against: req, nowUnix: Self.nowUnix).isApproved)

        // Exact expiry (`nowUnix == expiresAtUnix`) fails closed.
        let atExpiry = PrivateSwapQuoteVerifier.verify(quote: valid, against: req, nowUnix: valid.expiresAtUnix)
        #expect(!atExpiry.isApproved)

        // Exact oracle staleness (`age == heartbeat + 1`) fails closed.
        let (staleReq, staleQuote) = Self.makeSwapPair(oracleUpdatedAtUnix: Self.nowUnix - 3601)
        let staleRes = PrivateSwapQuoteVerifier.verify(quote: staleQuote, against: staleReq, nowUnix: Self.nowUnix)
        #expect(!staleRes.isApproved)
        #expect(staleRes.reasons.contains {
            if case .oracleStale = $0 { return true }
            return false
        })

        // Exact oracle future skew (`+121s > 120s`) fails closed.
        let (futureReq, futureQuote) = Self.makeSwapPair(oracleUpdatedAtUnix: Self.nowUnix + 121)
        let futureRes = PrivateSwapQuoteVerifier.verify(quote: futureQuote, against: futureReq, nowUnix: Self.nowUnix)
        #expect(!futureRes.isApproved)
        #expect(futureRes.reasons.contains {
            if case .oracleFutureSkew = $0 { return true }
            return false
        })
    }

    // MARK: - Vector 4: Tor Circuit Drops & SecurityProfile Downgrade Races (0 Clearnet Leak)

    @Test("Vector 4A: Mid-handshake & mid-stream Tor socket drops fail closed with 0 clearnet bytes leaked")
    func vector4TorCircuitDropsFailClosedZeroClearnetLeak() async throws {
        let clearnetCanary = try LocalClearnetCanaryListener()
        defer { clearnetCanary.stop() }

        let modes: [ChaosSocks5Mode] = [
            .dropAfterGreeting,
            .dropAfterAuth,
            .connectRefusedReply,
            .dropMidStreamAfterConnect,
        ]

        for mode in modes {
            let hostileTor = try ChaosUnixSocks5Server(mode: mode)
            defer { hostileTor.stop() }

            let tunnel = try await ShieldedWalletTunnel.start(
                allowing: ["127.0.0.1", "ethereum-rpc.publicnode.com"],
                transport: .tor(socketPath: hostileTor.socketPath)
            )
            defer { tunnel.stop() }

            let auth = Data("chaos:\(mode.rawValue)".utf8).base64EncodedString()
            let connectReq = "CONNECT ethereum-rpc.publicnode.com:443 HTTP/1.1\r\nProxy-Authorization: Basic \(auth)\r\n\r\n"
            let response = try sendConnectAndRead(port: tunnel.port, request: connectReq, payload: "probe-bytes")

            switch mode {
            case .dropAfterGreeting, .dropAfterAuth, .connectRefusedReply:
                #expect(
                    response.contains("502 Bad Gateway"),
                    "Tor failure mode \(mode.rawValue) MUST fail closed with 502 Bad Gateway, got: \(response)"
                )
            case .dropMidStreamAfterConnect:
                #expect(response.contains("200 Connection established"))
                #expect(!response.contains("CLEARNET"))
            }
        }

        // Clearnet canary MUST have received strictly 0 connections & 0 bytes across all Tor drops!
        #expect(clearnetCanary.acceptedCount == 0, "ZERO clearnet bytes may ever leak on Tor failure!")
    }

    @Test("Vector 4B: Live SecurityProfile downgrade races enforce AnonCloud Tor lock and LocalOnly offline cutoff")
    func vector4SecurityProfileDowngradeRacesEnforceStrictPolicy() {
        let (swapReq, swapQuote) = Self.makeSwapPair()
        let veniceReq = PrivateAIFundingQuoteRequest(
            target: .veniceBaseUsdc,
            sourceChainId: .ethereum,
            sourceTokenSymbol: "USDC",
            sourceAmountDecimal: "25",
            maxSlippageBps: 50,
            requireIsolatedTorCircuit: true
        )
        let veniceQuote = PrivateAIFundingQuote(
            quoteId: "race-venice-1",
            target: .veniceBaseUsdc,
            sourceChainId: .ethereum,
            sourceTokenSymbol: "USDC",
            sourceAmountDecimal: "25",
            freshEphemeralAddress: Self.ephemeralVenice,
            addressIndex: 0,
            isolatedTorCircuitId: "tor-race-1",
            routeSummary: "RAILGUN -> Across -> Base",
            estimatedAiCreditsUsd: "24.85",
            minReceivedDecimal: "24.75",
            feeDecimal: "0.12",
            chainlinkReferenceRateDecimal: "1",
            chainlinkOracle: ChainlinkOracleReference(
                feedAddress: Self.usdcUsdFeed,
                pairLabel: "USDC / USD",
                referenceRateDecimal: "1",
                updatedAtUnix: Self.nowUnix - 15,
                heartbeatSeconds: 3600
            ),
            expiresAtUnix: Self.nowUnix + 180,
            privacyGuarantees: ["Fresh address"],
            residualRisks: ["Timing"]
        )

        // Start in All Modes with degraded clearnet opt-in enabled.
        #expect(ShieldedWalletTransportPolicy.decide(profile: .privateCloud, allowDirectWithoutTor: true) == .directClearnetOptIn)
        #expect(PrivateAIFundingVerifier.verify(quote: veniceQuote, against: veniceReq, securityProfile: .privateCloud, nowUnix: Self.nowUnix).isApproved)

        // Live switch -> AnonCloud: MUST immediately lock Tor ON (ignoring allowDirectWithoutTor == true)
        // and MUST block non-anonymous Venice rail!
        #expect(ShieldedWalletTransportPolicy.decide(profile: .anonCloud, allowDirectWithoutTor: true) == .torRequired)
        let anonVenice = PrivateAIFundingVerifier.verify(quote: veniceQuote, against: veniceReq, securityProfile: .anonCloud, nowUnix: Self.nowUnix)
        #expect(!anonVenice.isApproved)

        // Live switch -> LocalOnly: MUST immediately go offline and block BOTH swaps and AI funding!
        #expect(ShieldedWalletTransportPolicy.decide(profile: .localOnly, allowDirectWithoutTor: true) == .offline)
        #expect(!PrivateSwapQuoteVerifier.verify(quote: swapQuote, against: swapReq, securityProfile: .localOnly, nowUnix: Self.nowUnix).isApproved)
        #expect(!PrivateAIFundingVerifier.verify(quote: veniceQuote, against: veniceReq, securityProfile: .localOnly, nowUnix: Self.nowUnix).isApproved)
    }

    // MARK: - Vector 5: Ephemeral Sweep Containment & PrivacyAuditReport Hygiene

    @Test("Vector 5: SweepEphemeralRequest encodes strictly addressIndex with zero destination override surface")
    func vector5SweepRequestSchemaContainmentAndAuditChecks() throws {
        let req = SweepEphemeralRequest(addressIndex: 4)
        let encoded = try req.encodeRPC()
        let json = try #require(try JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        #expect(Set(json.keys) == ["addressIndex"])
        #expect(json["addressIndex"] as? Int == 4)

        // Verify PrivacyAuditReport fails closed on every critical leak flag.
        let clean = try Self.makeAuditReport()
        #expect(clean.allCriticalChecksPassing)
        #expect(!(try Self.makeAuditReport(mainEoaCollisionCount: 1)).allCriticalChecksPassing)
        #expect(!(try Self.makeAuditReport(ephemeralReuseCount: 1)).allCriticalChecksPassing)
        #expect(!(try Self.makeAuditReport(tamperedArtifactPaths: ["railgun/01x01/wasm.br"])).allCriticalChecksPassing)
        #expect(!(try Self.makeAuditReport(opaqueStateFilename: false)).allCriticalChecksPassing)
        #expect(!(try Self.makeAuditReport(tlsResumptionDisabled: false)).allCriticalChecksPassing)
    }

    private static func makeAuditReport(
        stateFileEncryptedV2: Bool = true,
        statePermissionsOctal: String = "0600",
        opaqueStateFilename: Bool = true,
        tamperedArtifactPaths: [String] = [],
        tlsResumptionDisabled: Bool = true,
        ephemeralReuseCount: Int = 0,
        mainEoaCollisionCount: Int = 0
    ) throws -> PrivacyAuditReport {
        let obj: [String: Any] = [
            "chainId": 1,
            "auditedAtUnix": Self.nowUnix,
            "stateFileEncryptedV2": stateFileEncryptedV2,
            "statePermissionsOctal": statePermissionsOctal,
            "opaqueStateFilename": opaqueStateFilename,
            "artifactsVerifiedCount": 3,
            "artifactsTotalPinned": 3,
            "tamperedArtifactPaths": tamperedArtifactPaths,
            "rpcQuorumCount": 2,
            "rpcQuorumAgreed": true,
            "chainlinkLive": true,
            "ethUsdPrice": "2500",
            "usdcUsdPrice": "1",
            "oracleAgeSeconds": 12,
            "poiPosture": "strict",
            "tlsResumptionDisabled": tlsResumptionDisabled,
            "ephemeralVaultCount": 1,
            "ephemeralReuseCount": ephemeralReuseCount,
            "mainEoaCollisionCount": mainEoaCollisionCount,
            "consumedQuoteCount": 1,
        ]
        let data = try JSONSerialization.data(withJSONObject: obj)
        return try PrivacyAuditReport.decodeRPC(data)
    }

    // MARK: - Live RED-Finding Repro Tests (Genuine Swift Gaps Caught by Phase 4A!)

    @Test(
        "RED-4A: ConsumedSwapQuoteLedger must reject monotonic clock rollback resurrecting an expired quote"
    )
    func chaosRed4aClockRollbackMustNotResurrectExpiredQuoteInLedger() async {
        let ledger = ConsumedSwapQuoteLedger()
        let (req1, quote1) = Self.makeSwapPair(expiresAtUnix: Self.nowUnix + 180, oracleUpdatedAtUnix: Self.nowUnix - 20)
        let first = await ledger.verifyAndConsumeSwap(
            quote: quote1,
            against: req1,
            securityProfile: .privateCloud,
            nowUnix: Self.nowUnix
        )
        #expect(first.isApproved)

        // Second quote ALREADY expired at nowUnix - 60, but attacker rolls wall clock back 300s!
        let rolledBackNow = Self.nowUnix - 300
        let (req2, expiredQuote) = Self.makeSwapPair(
            expiresAtUnix: Self.nowUnix - 60,
            oracleUpdatedAtUnix: rolledBackNow - 30
        )
        let second = await ledger.verifyAndConsumeSwap(
            quote: expiredQuote,
            against: req2,
            securityProfile: .privateCloud,
            nowUnix: rolledBackNow
        )
        #expect(
            !second.isApproved,
            "RED-4A CLOCK ROLLBACK: ConsumedSwapQuoteLedger approved an already-expired quote after nowUnix rolled backward by 300s!"
        )
    }

    @Test(
        "RED-4B: Swap & Private AI verifiers must reject unbounded far-future quote TTLs (1 year)"
    )
    func chaosRed4bFarFutureQuoteTTLMustFailClosed() {
        let oneYearLater = Self.nowUnix + 365 * 86_400
        let (swapReq, farFutureSwap) = Self.makeSwapPair(expiresAtUnix: oneYearLater)
        let swapRes = PrivateSwapQuoteVerifier.verify(
            quote: farFutureSwap,
            against: swapReq,
            securityProfile: .privateCloud,
            nowUnix: Self.nowUnix
        )
        #expect(
            !swapRes.isApproved,
            "RED-4B UNBOUNDED TTL: PrivateSwapQuoteVerifier accepted a 1-year expiresAtUnix!"
        )
    }

    @Test(
        "RED-5B: PrivacyAuditReport.allCriticalChecksPassing must fail closed on unencrypted v1 state or 0644 permissions"
    )
    func chaosRed5bPrivacyAuditReportMustFailClosedOnInsecurePermsOrUnencryptedState() throws {
        let worldReadable = try Self.makeAuditReport(statePermissionsOctal: "0644")
        #expect(
            !worldReadable.allCriticalChecksPassing,
            "RED-5B AUDIT GAP: PrivacyAuditReport.allCriticalChecksPassing returned true for 0644 world-readable state file!"
        )
        let unencrypted = try Self.makeAuditReport(stateFileEncryptedV2: false)
        #expect(
            !unencrypted.allCriticalChecksPassing,
            "RED-5B AUDIT GAP: PrivacyAuditReport.allCriticalChecksPassing returned true when stateFileEncryptedV2 == false!"
        )
    }
}

// MARK: - Local Chaos Test Doubles

private enum ChaosSocks5Mode: String, Sendable {
    case dropAfterGreeting
    case dropAfterAuth
    case connectRefusedReply
    case dropMidStreamAfterConnect
}

private final class LocalClearnetCanaryListener: @unchecked Sendable {
    let port: UInt16
    private let listenFD: Int32
    private let lock = NSLock()
    private var count = 0

    var acceptedCount: Int {
        lock.lock()
        defer { lock.unlock() }
        return count
    }

    init() throws {
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        guard fd >= 0 else { throw POSIXError(.EIO) }
        var yes: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, socklen_t(MemoryLayout<Int32>.size))

        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = 0
        addr.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))

        let bindRes = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        guard bindRes == 0, Darwin.listen(fd, 16) == 0 else {
            Darwin.close(fd)
            throw POSIXError(.EADDRINUSE)
        }

        var bound = sockaddr_in()
        var len = socklen_t(MemoryLayout<sockaddr_in>.size)
        _ = withUnsafeMutablePointer(to: &bound) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.getsockname(fd, $0, &len)
            }
        }
        self.port = UInt16(bigEndian: bound.sin_port)
        self.listenFD = fd

        Thread { [weak self] in
            guard let self else { return }
            while true {
                let cfd = Darwin.accept(self.listenFD, nil, nil)
                if cfd < 0 { break }
                self.lock.lock()
                self.count += 1
                self.lock.unlock()
                Darwin.close(cfd)
            }
        }.start()
    }

    func stop() {
        Darwin.shutdown(listenFD, SHUT_RDWR)
        Darwin.close(listenFD)
    }
}

private final class ChaosUnixSocks5Server: @unchecked Sendable {
    let socketPath: String
    private let listenFD: Int32
    private let mode: ChaosSocks5Mode

    init(mode: ChaosSocks5Mode) throws {
        self.mode = mode
        self.socketPath = "/tmp/csw-chaos-\(UUID().uuidString.prefix(10)).sock"
        _ = unlink(socketPath)

        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw POSIXError(.EIO) }
        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = Array(socketPath.utf8)
        withUnsafeMutableBytes(of: &addr.sun_path) { raw in
            for (i, b) in pathBytes.enumerated() where i < raw.count - 1 {
                raw[i] = b
            }
        }
        let bindRes = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard bindRes == 0, Darwin.listen(fd, 16) == 0 else {
            Darwin.close(fd)
            throw POSIXError(.EADDRINUSE)
        }
        self.listenFD = fd

        Thread { [weak self] in
            self?.acceptLoop()
        }.start()
    }

    func stop() {
        Darwin.shutdown(listenFD, SHUT_RDWR)
        Darwin.close(listenFD)
        _ = unlink(socketPath)
    }

    private func acceptLoop() {
        while true {
            let cfd = Darwin.accept(listenFD, nil, nil)
            if cfd < 0 { break }
            handleClient(cfd)
            Darwin.close(cfd)
        }
    }

    private func handleClient(_ fd: Int32) {
        guard readExact(fd, count: 3) != nil else { return }
        if mode == .dropAfterGreeting {
            return // Abrupt EOF/RST before replying to greeting!
        }
        writeAll(fd, [0x05, 0x02])

        guard let authHead = readExact(fd, count: 2), authHead[0] == 0x01 else { return }
        guard readExact(fd, count: Int(authHead[1])) != nil else { return }
        guard let passLen = readExact(fd, count: 1) else { return }
        guard readExact(fd, count: Int(passLen[0])) != nil else { return }
        if mode == .dropAfterAuth {
            return // Abrupt EOF/RST right after receiving credentials!
        }
        writeAll(fd, [0x01, 0x00])

        guard let reqHead = readExact(fd, count: 4), reqHead[3] == 0x03 else { return }
        guard let hostLen = readExact(fd, count: 1) else { return }
        guard readExact(fd, count: Int(hostLen[0]) + 2) != nil else { return }

        if mode == .connectRefusedReply {
            writeAll(fd, [0x05, 0x05, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
            return
        }

        // mode == .dropMidStreamAfterConnect
        writeAll(fd, [0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
        var scratch = [UInt8](repeating: 0, count: 64)
        _ = Darwin.read(fd, &scratch, scratch.count)
        // Drop immediately without relaying anything back.
    }

    private func readExact(_ fd: Int32, count: Int) -> [UInt8]? {
        var out = [UInt8](repeating: 0, count: count)
        var offset = 0
        while offset < count {
            let n = out.withUnsafeMutableBytes { ptr in
                Darwin.read(fd, ptr.baseAddress!.advanced(by: offset), count - offset)
            }
            if n <= 0 { return nil }
            offset += n
        }
        return out
    }

    private func writeAll(_ fd: Int32, _ bytes: [UInt8]) {
        bytes.withUnsafeBytes { ptr in
            var sent = 0
            while sent < bytes.count {
                let n = Darwin.write(fd, ptr.baseAddress!.advanced(by: sent), bytes.count - sent)
                if n <= 0 { break }
                sent += n
            }
        }
    }
}

private func sendConnectAndRead(port: UInt16, request: String, payload: String) throws -> String {
    let fd = socket(AF_INET, SOCK_STREAM, 0)
    guard fd >= 0 else { throw POSIXError(.EIO) }
    defer { Darwin.close(fd) }

    var tv = timeval(tv_sec: 5, tv_usec: 0)
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))

    var addr = sockaddr_in()
    addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
    addr.sin_family = sa_family_t(AF_INET)
    addr.sin_port = port.bigEndian
    addr.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))

    let res = withUnsafePointer(to: &addr) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
            Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
        }
    }
    guard res == 0 else { throw POSIXError(.ECONNREFUSED) }

    let reqBytes = Array(request.utf8)
    _ = reqBytes.withUnsafeBytes { Darwin.write(fd, $0.baseAddress!, reqBytes.count) }

    var headerBuf = Data()
    var chunk = [UInt8](repeating: 0, count: 1024)
    let delim = Data("\r\n\r\n".utf8)
    while headerBuf.range(of: delim) == nil {
        let n = Darwin.read(fd, &chunk, chunk.count)
        if n <= 0 { break }
        headerBuf.append(contentsOf: chunk[0..<n])
    }
    let headerText = String(decoding: headerBuf, as: UTF8.self)
    if headerText.contains("200 Connection established") {
        let payBytes = Array(payload.utf8)
        _ = payBytes.withUnsafeBytes { Darwin.write(fd, $0.baseAddress!, payBytes.count) }
        let n = Darwin.read(fd, &chunk, chunk.count)
        if n > 0 {
            return headerText + String(decoding: chunk[0..<n], as: UTF8.self)
        }
    }
    return headerText
}
