import CloakChat
import Foundation
import Testing

@Suite("Shielded Wallet Cross-Language Parity — Rust <-> Swift Golden SHA-256 & Live Subprocess IPC")
struct ShieldedWalletCrossLanguageParityTests {

    /// Exact SHA-256 vectors emitted by `wallet/engine/src/phase3_swap_ai.rs`
    /// (`golden_sha256_vectors_match_cross_language_contract`). Any single-byte
    /// divergence in field ordering, normalization, or `\u{1F}` delimiter across
    /// Rust Engine, macOS SwiftUI, or Windows Tauri breaks this test immediately.
    @Test("Swift canonical SHA-256 matches Rust engine golden vectors byte-for-byte")
    func swiftCanonicalSha256MatchesRustGoldenVectors() {
        let fixedNow: Int64 = 1_760_000_000
        let swap = PrivateSwapQuote(
            quoteId: "golden-swap-1",
            rail: .cow,
            sourceChainId: .ethereum,
            destinationChainId: .ethereum,
            sellTokenSymbol: "USDC",
            sellTokenAddress: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
            buyTokenSymbol: "ETH",
            buyTokenAddress: nil,
            sellAmountDecimal: "100",
            expectedBuyAmountDecimal: "0.03988",
            minBuyAmountDecimal: "0.0396806",
            feeDecimal: "0.3",
            slippageBps: 50,
            priceImpactBps: 10,
            chainlinkOracle: ChainlinkOracleReference(
                feedAddress: "0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419",
                pairLabel: "USDC/ETH",
                referenceRateDecimal: "0.0004",
                updatedAtUnix: fixedNow - 30,
                heartbeatSeconds: 3_600,
                roundId: "18446744073709561299"
            ),
            isolatedTorCircuitId: "cloak-swap-golden-01",
            routerAddress: "0xC92E8bdf79f0507f65a392b0ab4667716BFE0110",
            recipientAddress: "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed",
            expiresAtUnix: fixedNow + 180
        )
        #expect(
            swap.computeCanonicalSha256()
                == "ae0a8fce32962a07d75413c9cf5eafb7ccd52b6ca2811034bab70402fbc6eed4"
        )

        let ai = PrivateAIFundingQuote(
            quoteId: "golden-ai-1",
            target: .veniceBaseUsdc,
            sourceChainId: .ethereum,
            destinationChainId: .base,
            sourceTokenSymbol: "USDC",
            sourceTokenAddress: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
            sourceAmountDecimal: "25",
            destinationTokenSymbol: "USDC",
            freshEphemeralAddress: "0xfB6916095ca1df60bB79Ce92cE3Ea74c37c5d359",
            addressIndex: 0,
            isolatedTorCircuitId: "cloak-ai-golden-01",
            routeSummary: "Shielded USDC -> Across -> fresh one-time USDC ephemeral address (index #0)",
            estimatedAiCreditsUsd: "24.875",
            minReceivedDecimal: "24.750625",
            feeDecimal: "0.125",
            chainlinkReferenceRateDecimal: "1",
            chainlinkOracle: ChainlinkOracleReference(
                feedAddress: "0x8fFfFfd4AfB6115b954Bd326cbe7B4BA576818f6",
                pairLabel: "USDC/USD",
                referenceRateDecimal: "1",
                updatedAtUnix: fixedNow - 30,
                heartbeatSeconds: 3_600,
                roundId: "18446744073709561299"
            ),
            expiresAtUnix: fixedNow + 180,
            privacyGuarantees: [],
            residualRisks: []
        )
        #expect(
            ai.computeCanonicalSha256()
                == "0ec9b700b762be7a3e780dac85084b9d1575c2bcc26c16182a4c19c2c7c1fe5e"
        )
    }

    /// Spawns the real compiled Rust `cloak-wallet` helper binary (when present in
    /// the build cache), sends live Swift-encoded JSON-RPC requests (`phrase`,
    /// `supportedChains`, `supported_chains`, `open` offline, `poolStats`,
    /// `notesAndUtxos`, `activityHistory`, `ephemeralVaults`, `privacyAudit`),
    /// and verifies every single real Rust response decodes cleanly through Swift's
    /// production `decodeRPC` decoders!
    @Test("Live Rust cloak-wallet subprocess IPC round-trips cleanly with Swift Phase 2 & Phase 3 decoders")
    func liveRustEngineSubprocessIPCRoundTrip() throws {
        guard let binary = locateCompiledWalletBinary() else {
            // CI environments that build Swift without Rust still pass the golden SHA-256 check above.
            return
        }

        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("cloak-swift-rust-ipc-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let proc = Process()
        proc.executableURL = binary
        let stdinPipe = Pipe()
        let stdoutPipe = Pipe()
        proc.standardInput = stdinPipe
        proc.standardOutput = stdoutPipe
        proc.standardError = FileHandle.nullDevice
        try proc.run()

        let requests: [String] = [
            #"{"op":"phrase"}"#,
            #"{"op":"supportedChains"}"#,
            #"{"op":"supported_chains"}"#,
        ]
        for line in requests {
            try stdinPipe.fileHandleForWriting.write(contentsOf: Data((line + "\n").utf8))
        }
        try stdinPipe.fileHandleForWriting.close()
        proc.waitUntilExit()
        #expect(proc.terminationStatus == 0)

        let rawOut = stdoutPipe.fileHandleForReading.readDataToEndOfFile()
        let lines = String(decoding: rawOut, as: UTF8.self)
            .split(separator: "\n")
            .map(String.init)
        #expect(lines.count == 3)

        // 1. Decode `phrase` ok envelope.
        let phraseObj = try extractOkPayload(from: lines[0])
        struct PhraseReply: Decodable { let phrase: String }
        let phraseReply = try JSONDecoder().decode(PhraseReply.self, from: phraseObj)
        #expect(phraseReply.phrase.split(separator: " ").count == 12)

        // 2. Decode both `supportedChains` and `supported_chains` via Swift's real decoder.
        let chainsCamel = try SupportedChainsResponse.decodeRPC(extractOkPayload(from: lines[1]))
        let chainsSnake = try SupportedChainsResponse.decodeRPC(extractOkPayload(from: lines[2]))
        #expect(chainsCamel == chainsSnake)
        #expect(chainsCamel.chains.map(\.chainId) == [
            .ethereum, .arbitrum, .polygon, .base, .tempo, .arc, .sepolia, .localTestchain,
        ])

        // 3. Second session: open the fresh phrase offline & decode Phase 2/3 read models + privacyAudit!
        let proc2 = Process()
        proc2.executableURL = binary
        let in2 = Pipe()
        let out2 = Pipe()
        proc2.standardInput = in2
        proc2.standardOutput = out2
        proc2.standardError = FileHandle.nullDevice
        try proc2.run()

        let openReq: [String: Any] = [
            "op": "open",
            "secret": ["phrase": phraseReply.phrase],
            "network": ["chainID": 1, "rpc": "https://ethereum-rpc.publicnode.com"],
            "stateDirectory": tempDir.path,
        ]
        let openLine = String(decoding: try JSONSerialization.data(withJSONObject: openReq), as: UTF8.self)
        let session2Lines = [
            openLine,
            #"{"op":"notesAndUtxos"}"#,
            #"{"op":"activityHistory"}"#,
            #"{"op":"ephemeralVaults"}"#,
            #"{"op":"privacyAudit"}"#,
            #"{"op":"bn254Advisory"}"#,
            #"{"op":"syncCacheStatus"}"#,
            #"{"op":"stealthAddress"}"#,
        ]
        for line in session2Lines {
            try in2.fileHandleForWriting.write(contentsOf: Data((line + "\n").utf8))
        }
        try in2.fileHandleForWriting.close()
        proc2.waitUntilExit()
        #expect(proc2.terminationStatus == 0)

        let out2Lines = String(decoding: out2.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
            .split(separator: "\n")
            .map(String.init)
        #expect(out2Lines.count == 8)

        let notes = try ShieldedNotesSnapshot.decodeRPC(extractOkPayload(from: out2Lines[1]))
        #expect(notes.chainId == 1)
        let activity = try ShieldedActivitySnapshot.decodeRPC(extractOkPayload(from: out2Lines[2]))
        #expect(activity.isEncryptedAtRest == true)
        let vaults = try EphemeralVaultsResponse.decodeRPC(extractOkPayload(from: out2Lines[3]))
        #expect(vaults.vaults.isEmpty)
        let audit = try PrivacyAuditReport.decodeRPC(extractOkPayload(from: out2Lines[4]))
        #expect(audit.chainId == 1)
        #expect(audit.opaqueStateFilename == true)
        #expect(audit.tlsResumptionDisabled == true)
        #expect(audit.tamperedArtifactPaths.isEmpty)
        #expect(audit.ephemeralReuseCount == 0)
        #expect(audit.mainEoaCollisionCount == 0)
        #expect(audit.artifactsTotalPinned == 33)
        #expect(audit.eip7702CollisionGuardEnabled == true)
        #expect(audit.rawTailCallsBlocked == true)
        #expect(audit.bn254Advisory?.advisoryDate == "2026-12-06")

        let advisory = try ShieldedBn254Advisory.decodeRPC(extractOkPayload(from: out2Lines[5]))
        #expect(advisory.schemaVersion == "cloak-wallet/v1")
        #expect(advisory.affectedProtocols.count == 2)

        let syncCache = try ShieldedSyncCacheStatus.decodeRPC(extractOkPayload(from: out2Lines[6]))
        #expect(syncCache.dualSignatureRequired == true)
        #expect(syncCache.quorumAnchorRequired == true)
        #expect(syncCache.installed == false)

        let stealth = try ShieldedStealthAddressInfo.decodeRPC(extractOkPayload(from: out2Lines[7]))
        #expect(stealth.stealthMetaAddressUri.hasPrefix("st:eth:0x"))
        #expect(stealth.atomicAnnounceEnforced == true)
        #expect(stealth.stealthStartBlock >= 19_856_000)

        // 4. Third session: test prepareTypedIntent atomic stealth dry-run + raw --tail-calls refusal!
        let proc3 = Process()
        proc3.executableURL = binary
        let in3 = Pipe()
        let out3 = Pipe()
        proc3.standardInput = in3
        proc3.standardOutput = out3
        proc3.standardError = FileHandle.nullDevice
        try proc3.run()

        let atomicIntentLine = String(
            decoding: try JSONSerialization.data(withJSONObject: [
                "op": "prepareTypedIntent",
                "intent": [
                    "kind": "atomicStealthSend",
                    "stealthMetaAddressUri": stealth.stealthMetaAddressUri,
                    "amountRaw": "1000000000000000",
                ],
                "maxEthValueWei": "2000000000000000",
                "dryRun": true,
                "revokeDelegationAfterUse": true,
            ]),
            as: UTF8.self
        )
        let rawTailBlockedLine = String(
            decoding: try JSONSerialization.data(withJSONObject: [
                "op": "prepareTypedIntent",
                "intent": [
                    "kind": "nativeEthTransfer",
                    "to": "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed",
                    "amountWei": "1000",
                ],
                "rawTailCalls": ["0xdeadbeef"],
            ]),
            as: UTF8.self
        )
        let openBaseLine = String(
            decoding: try JSONSerialization.data(withJSONObject: [
                "op": "open",
                "secret": ["phrase": phraseReply.phrase],
                "network": ["chainID": 8453, "rpc": "https://base-rpc.publicnode.com"],
                "stateDirectory": tempDir.path,
            ]),
            as: UTF8.self
        )
        for line in [openLine, atomicIntentLine, rawTailBlockedLine, openBaseLine, #"{"op":"privacyPoolsState"}"#, #"{"op":"stealthAddress"}"#] {
            try in3.fileHandleForWriting.write(contentsOf: Data((line + "\n").utf8))
        }
        try in3.fileHandleForWriting.close()
        proc3.waitUntilExit()
        #expect(proc3.terminationStatus == 0)

        let out3Lines = String(decoding: out3.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
            .split(separator: "\n")
            .map(String.init)
        #expect(out3Lines.count == 6)

        let dryRun = try ShieldedTypedIntentDryRun.decodeRPC(extractOkPayload(from: out3Lines[1]))
        #expect(dryRun.schemaVersion == "cloak-wallet/v1")
        #expect(dryRun.dryRun == true)
        #expect(dryRun.broadcast == false)
        #expect(dryRun.atomicBatch == true)
        #expect(dryRun.rawTailCallsBlocked == true)
        #expect(dryRun.revokeDelegationAfterUse == true)
        #expect(dryRun.calls.count == 2)

        let blockedObj = try #require(
            try JSONSerialization.jsonObject(with: Data(out3Lines[2].utf8)) as? [String: Any]
        )
        let blockedErr = try #require(blockedObj["error"] as? [String: Any])
        #expect((blockedErr["code"] as? String) == "rejected")

        let basePP = try PrivacyPoolsLiveState.decodeRPC(extractOkPayload(from: out3Lines[4]))
        #expect(basePP.supportedOnChain == true)
        #expect(basePP.chainId == 8_453)
        #expect(basePP.chainName == "base")
        #expect(basePP.routes.count == 3)
        #expect(basePP.aspLeafCount == 0)
        let baseStealth = try ShieldedStealthAddressInfo.decodeRPC(extractOkPayload(from: out3Lines[5]))
        #expect(baseStealth.stealthMetaAddressUri.hasPrefix("st:base:0x"))

        let summary = audit.redactedProofSummary(torStatus: "Tor Isolated", securityProfileTitle: "Anon only")
        #expect(summary.contains("CSW2 AEAD"))
        #expect(summary.contains("EIP7702Guard=true"))
        #expect(summary.contains("RawTailCallsBlocked=true"))
        #expect(!summary.contains(phraseReply.phrase))
    }

    @Test("Decodes Kohaku-hardening models in both camelCase and snake_case")
    func decodesKohakuHardeningModels() throws {
        let advSnake = """
        {
          "schema_version": "cloak-wallet/v1",
          "advisory_date": "2026-12-06",
          "affected_protocols": ["RAILGUN v2 (Groth16 BN254)", "Privacy Pools v2 (Groth16 BN254)"],
          "title": "BN254 cryptography advisory",
          "summary": "Balanced summary.",
          "guidance": "Keep balances modest.",
          "migration_status": "PQ migration active.",
          "reference_url": "https://blog.ethereum.org/2026/12/06/bn254-security-warning"
        }
        """
        let adv = try ShieldedBn254Advisory.decodeRPC(Data(advSnake.utf8))
        #expect(adv.advisoryDate == "2026-12-06")
        #expect(adv.affectedProtocols.count == 2)

        let syncSnake = """
        {
          "schema_version": "cloak-wallet/v1",
          "installed": true,
          "chain_id": 1,
          "release": "2026-12-07-mainnet",
          "finalized_block_number": 26559011,
          "finalized_block_hash": "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
          "verified_file_count": 4,
          "total_file_count": 4,
          "dual_signature_required": true,
          "quorum_anchor_required": true
        }
        """
        let sync = try ShieldedSyncCacheStatus.decodeRPC(Data(syncSnake.utf8))
        #expect(sync.installed == true)
        #expect(sync.finalizedBlockNumber == 26_559_011)
        #expect(sync.dualSignatureRequired == true)
        #expect(sync.quorumAnchorRequired == true)

        let ensCamel = """
        {
          "schemaVersion": "cloak-wallet/v1",
          "name": "vitalik.eth",
          "namehash": "0xee6c4522aab0003e8d14cd40a6af439055fd2577951148c14b6cea9a53475835",
          "resolver": "0x231b0Ee14048e9dCcD1d247744d114a4EB5E8E63",
          "address": "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045",
          "stealthMetaAddress": null,
          "routedViaIsolatedTor": true,
          "ccipUsed": false
        }
        """
        let ens = try ShieldedResolvedEnsRecord.decodeRPC(Data(ensCamel.utf8))
        #expect(ens.routedViaIsolatedTor == true)
        #expect(ens.name == "vitalik.eth")
    }

    private func extractOkPayload(from jsonLine: String) throws -> Data {
        let obj = try #require(
            try JSONSerialization.jsonObject(with: Data(jsonLine.utf8)) as? [String: Any]
        )
        let okVal = try #require(obj["ok"])
        return try JSONSerialization.data(withJSONObject: okVal)
    }

    private func locateCompiledWalletBinary() -> URL? {
        let envTarget = ProcessInfo.processInfo.environment["CARGO_TARGET_DIR"]
        var candidates: [String] = []
        if let envTarget {
            candidates.append("\(envTarget)/release/cloak-wallet")
        }
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        candidates.append("\(home)/.cache/cloak-wallet-target/release/cloak-wallet")
        for path in candidates where FileManager.default.isExecutableFile(atPath: path) {
            return URL(fileURLWithPath: path)
        }
        return nil
    }
}
