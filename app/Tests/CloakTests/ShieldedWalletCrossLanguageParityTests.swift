import CloakChat
import Foundation
import Testing

@Suite("Shielded Wallet Cross-Language Parity — Rust <-> Swift Golden SHA-256 & Live Subprocess IPC")
struct ShieldedWalletCrossLanguageParityTests {
    @Test("Swift canonical SHA-256 matches Rust engine golden vectors byte-for-byte")
    func swiftCanonicalSha256MatchesRustGoldenVectors() {
        let fixedNow: Int64 = 1_760_000_000
        let swap = PrivateSwapQuote(
            quoteId: "golden-swap-1", rail: .cow, sourceChainId: .ethereum, destinationChainId: .ethereum,
            sellTokenSymbol: "USDC", sellTokenAddress: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", buyTokenSymbol: "ETH", buyTokenAddress: nil,
            sellAmountDecimal: "100", expectedBuyAmountDecimal: "0.03988", minBuyAmountDecimal: "0.0396806", feeDecimal: "0.3", slippageBps: 50, priceImpactBps: 10,
            chainlinkOracle: ChainlinkOracleReference(feedAddress: "0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419", pairLabel: "USDC/ETH", referenceRateDecimal: "0.0004", updatedAtUnix: fixedNow - 30, heartbeatSeconds: 3_600, roundId: "18446744073709561299"),
            isolatedTorCircuitId: "cloak-swap-golden-01", routerAddress: "0xC92E8bdf79f0507f65a392b0ab4667716BFE0110", recipientAddress: "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed", expiresAtUnix: fixedNow + 180
        )
        #expect(swap.computeCanonicalSha256() == "ae0a8fce32962a07d75413c9cf5eafb7ccd52b6ca2811034bab70402fbc6eed4")
        let ai = PrivateAIFundingQuote(
            quoteId: "golden-ai-1", target: .veniceBaseUsdc, sourceChainId: .ethereum, destinationChainId: .base,
            sourceTokenSymbol: "USDC", sourceTokenAddress: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", sourceAmountDecimal: "25", destinationTokenSymbol: "USDC",
            freshEphemeralAddress: "0xfB6916095ca1df60bB79Ce92cE3Ea74c37c5d359", addressIndex: 0, isolatedTorCircuitId: "cloak-ai-golden-01",
            routeSummary: "Shielded USDC -> Across -> fresh one-time USDC ephemeral address (index #0)", estimatedAiCreditsUsd: "24.875", minReceivedDecimal: "24.750625", feeDecimal: "0.125", chainlinkReferenceRateDecimal: "1",
            chainlinkOracle: ChainlinkOracleReference(feedAddress: "0x8fFfFfd4AfB6115b954Bd326cbe7B4BA576818f6", pairLabel: "USDC/USD", referenceRateDecimal: "1", updatedAtUnix: fixedNow - 30, heartbeatSeconds: 3_600, roundId: "18446744073709561299"),
            expiresAtUnix: fixedNow + 180, privacyGuarantees: [], residualRisks: []
        )
        #expect(ai.computeCanonicalSha256() == "0ec9b700b762be7a3e780dac85084b9d1575c2bcc26c16182a4c19c2c7c1fe5e")
    }

    private func runSession(binary: URL, lines: [String]) throws -> [String] {
        let proc = Process(), stdinPipe = Pipe(), stdoutPipe = Pipe()
        proc.executableURL = binary; proc.standardInput = stdinPipe; proc.standardOutput = stdoutPipe; proc.standardError = FileHandle.nullDevice
        try proc.run()
        for line in lines { try stdinPipe.fileHandleForWriting.write(contentsOf: Data((line + "\n").utf8)) }
        try stdinPipe.fileHandleForWriting.close(); proc.waitUntilExit(); #expect(proc.terminationStatus == 0)
        return String(decoding: stdoutPipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self).split(separator: "\n").map(String.init)
    }

    @Test("Live Rust cloak-wallet subprocess IPC round-trips cleanly with Swift Phase 2 & Phase 3 decoders")
    func liveRustEngineSubprocessIPCRoundTrip() throws {
        guard let binary = locateCompiledWalletBinary() else { return }
        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("cloak-swift-rust-ipc-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true); defer { try? FileManager.default.removeItem(at: tempDir) }

        let lines = try runSession(binary: binary, lines: [#"{"op":"phrase"}"#, #"{"op":"supportedChains"}"#, #"{"op":"supported_chains"}"#])
        #expect(lines.count == 3)
        struct PhraseReply: Decodable { let phrase: String }
        let phraseReply = try JSONDecoder().decode(PhraseReply.self, from: try extractOkPayload(from: lines[0]))
        #expect(phraseReply.phrase.split(separator: " ").count == 12)
        let chainsCamel = try SupportedChainsResponse.decodeRPC(extractOkPayload(from: lines[1])), chainsSnake = try SupportedChainsResponse.decodeRPC(extractOkPayload(from: lines[2]))
        #expect(chainsCamel == chainsSnake)
        #expect(chainsCamel.chains.map(\.chainId) == [.ethereum, .arbitrum, .polygon, .base, .tempo, .arc, .sepolia, .localTestchain])

        let openLine = String(decoding: try JSONSerialization.data(withJSONObject: ["op": "open", "secret": ["phrase": phraseReply.phrase], "network": ["chainID": 1, "rpc": "https://ethereum-rpc.publicnode.com"], "stateDirectory": tempDir.path]), as: UTF8.self)
        let out2 = try runSession(binary: binary, lines: [openLine, #"{"op":"notesAndUtxos"}"#, #"{"op":"activityHistory"}"#, #"{"op":"ephemeralVaults"}"#, #"{"op":"privacyAudit"}"#, #"{"op":"bn254Advisory"}"#, #"{"op":"syncCacheStatus"}"#, #"{"op":"stealthAddress"}"#])
        #expect(out2.count == 8)
        #expect((try ShieldedNotesSnapshot.decodeRPC(extractOkPayload(from: out2[1]))).chainId == 1)
        #expect((try ShieldedActivitySnapshot.decodeRPC(extractOkPayload(from: out2[2]))).isEncryptedAtRest == true)
        #expect((try EphemeralVaultsResponse.decodeRPC(extractOkPayload(from: out2[3]))).vaults.isEmpty)
        let audit = try PrivacyAuditReport.decodeRPC(extractOkPayload(from: out2[4]))
        #expect(audit.chainId == 1); #expect(audit.opaqueStateFilename == true); #expect(audit.tlsResumptionDisabled == true)
        #expect(audit.tamperedArtifactPaths.isEmpty); #expect(audit.ephemeralReuseCount == 0); #expect(audit.mainEoaCollisionCount == 0)
        #expect(audit.artifactsTotalPinned == 33); #expect(audit.eip7702CollisionGuardEnabled == true); #expect(audit.rawTailCallsBlocked == true)
        #expect(audit.bn254Advisory?.advisoryDate == "2026-12-06")
        let advisory = try ShieldedBn254Advisory.decodeRPC(extractOkPayload(from: out2[5]))
        #expect(advisory.schemaVersion == "cloak-wallet/v1"); #expect(advisory.affectedProtocols.count == 2)
        let syncCache = try ShieldedSyncCacheStatus.decodeRPC(extractOkPayload(from: out2[6]))
        #expect(syncCache.dualSignatureRequired == true); #expect(syncCache.quorumAnchorRequired == true); #expect(syncCache.installed == false)
        let stealth = try ShieldedStealthAddressInfo.decodeRPC(extractOkPayload(from: out2[7]))
        #expect(stealth.stealthMetaAddressUri.hasPrefix("st:eth:0x")); #expect(stealth.atomicAnnounceEnforced == true); #expect(stealth.stealthStartBlock >= 19_856_000)

        let atomicIntentLine = String(decoding: try JSONSerialization.data(withJSONObject: ["op": "prepareTypedIntent", "intent": ["kind": "atomicStealthSend", "stealthMetaAddressUri": stealth.stealthMetaAddressUri, "amountRaw": "1000000000000000"], "maxEthValueWei": "2000000000000000", "dryRun": true, "revokeDelegationAfterUse": true]), as: UTF8.self)
        let rawTailBlockedLine = String(decoding: try JSONSerialization.data(withJSONObject: ["op": "prepareTypedIntent", "intent": ["kind": "nativeEthTransfer", "to": "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed", "amountWei": "1000"], "rawTailCalls": ["0xdeadbeef"]]), as: UTF8.self)
        let openBaseLine = String(decoding: try JSONSerialization.data(withJSONObject: ["op": "open", "secret": ["phrase": phraseReply.phrase], "network": ["chainID": 8453, "rpc": "https://base-rpc.publicnode.com"], "stateDirectory": tempDir.path]), as: UTF8.self)
        let out3 = try runSession(binary: binary, lines: [openLine, atomicIntentLine, rawTailBlockedLine, openBaseLine, #"{"op":"privacyPoolsState"}"#, #"{"op":"stealthAddress"}"#])
        #expect(out3.count == 6)
        let dryRun = try ShieldedTypedIntentDryRun.decodeRPC(extractOkPayload(from: out3[1]))
        #expect(dryRun.schemaVersion == "cloak-wallet/v1"); #expect(dryRun.dryRun == true); #expect(dryRun.broadcast == false)
        #expect(dryRun.atomicBatch == true); #expect(dryRun.rawTailCallsBlocked == true); #expect(dryRun.revokeDelegationAfterUse == true); #expect(dryRun.calls.count == 2)
        let blockedObj = try #require(try JSONSerialization.jsonObject(with: Data(out3[2].utf8)) as? [String: Any])
        #expect(((try #require(blockedObj["error"] as? [String: Any]))["code"] as? String) == "rejected")
        let basePP = try PrivacyPoolsLiveState.decodeRPC(extractOkPayload(from: out3[4]))
        #expect(basePP.supportedOnChain == true); #expect(basePP.chainId == 8_453); #expect(basePP.chainName == "base"); #expect(basePP.routes.count == 3); #expect(basePP.aspLeafCount == 0)
        #expect((try ShieldedStealthAddressInfo.decodeRPC(extractOkPayload(from: out3[5]))).stealthMetaAddressUri.hasPrefix("st:base:0x"))
        let summary = audit.redactedProofSummary(torStatus: "Tor Isolated", securityProfileTitle: "Anon only")
        #expect(summary.contains("CSW2 AEAD")); #expect(summary.contains("EIP7702Guard=true")); #expect(summary.contains("RawTailCallsBlocked=true")); #expect(!summary.contains(phraseReply.phrase))
    }

    @Test("Decodes Kohaku-hardening models in both camelCase and snake_case")
    func decodesKohakuHardeningModels() throws {
        let adv = try ShieldedBn254Advisory.decodeRPC(Data(#"{"schema_version":"cloak-wallet/v1","advisory_date":"2026-12-06","affected_protocols":["RAILGUN v2 (Groth16 BN254)","Privacy Pools v2 (Groth16 BN254)"],"title":"BN254 cryptography advisory","summary":"Balanced summary.","guidance":"Keep balances modest.","migration_status":"PQ migration active.","reference_url":"https://blog.ethereum.org/2026/12/06/bn254-security-warning"}"#.utf8))
        #expect(adv.advisoryDate == "2026-12-06"); #expect(adv.affectedProtocols.count == 2)
        let sync = try ShieldedSyncCacheStatus.decodeRPC(Data(#"{"schema_version":"cloak-wallet/v1","installed":true,"chain_id":1,"release":"2026-12-07-mainnet","finalized_block_number":26559011,"finalized_block_hash":"0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","verified_file_count":4,"total_file_count":4,"dual_signature_required":true,"quorum_anchor_required":true}"#.utf8))
        #expect(sync.installed == true); #expect(sync.finalizedBlockNumber == 26_559_011); #expect(sync.dualSignatureRequired == true); #expect(sync.quorumAnchorRequired == true)
        let ens = try ShieldedResolvedEnsRecord.decodeRPC(Data(#"{"schemaVersion":"cloak-wallet/v1","name":"vitalik.eth","namehash":"0xee6c4522aab0003e8d14cd40a6af439055fd2577951148c14b6cea9a53475835","resolver":"0x231b0Ee14048e9dCcD1d247744d114a4EB5E8E63","address":"0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045","stealthMetaAddress":null,"routedViaIsolatedTor":true,"ccipUsed":false}"#.utf8))
        #expect(ens.routedViaIsolatedTor == true); #expect(ens.name == "vitalik.eth")
    }

    private func extractOkPayload(from jsonLine: String) throws -> Data {
        let obj = try #require(try JSONSerialization.jsonObject(with: Data(jsonLine.utf8)) as? [String: Any])
        return try JSONSerialization.data(withJSONObject: try #require(obj["ok"]))
    }

    private func locateCompiledWalletBinary() -> URL? {
        var candidates: [String] = []
        if let envTarget = ProcessInfo.processInfo.environment["CARGO_TARGET_DIR"] { candidates.append("\(envTarget)/release/cloak-wallet") }
        candidates.append("\(FileManager.default.homeDirectoryForCurrentUser.path)/.cache/cloak-wallet-target/release/cloak-wallet")
        return candidates.first { FileManager.default.isExecutableFile(atPath: $0) }.map(URL.init(fileURLWithPath:))
    }
}
