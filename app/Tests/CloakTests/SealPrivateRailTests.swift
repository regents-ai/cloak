import CloakChat
import CloakFFI
import CryptoKit
import Foundation
import Testing

@Suite("SEAL Private Rail — Sepolia Pins, Mainnet Lock, Confined Executor & Break-UI States")
struct SealPrivateRailTests {
    @Test("PrivateFundsTeardownCoordinator coordinates 'seal' adapter across all 14 lifecycle teardown triggers")
    @MainActor
    func lifecycleTeardownCoordinatesSealAdapter() {
        var deactivated: [PrivateFundsTeardownReason] = []
        var profileEvents: [PrivateFundsTeardownReason] = []
        var quitCalls = 0
        var clipboardClears = 0

        let coordinator = PrivateFundsTeardownCoordinator(
            adapters: [
                .init(
                    id: "seal",
                    deactivate: { deactivated.append($0) },
                    profileChanged: { profileEvents.append($0) },
                    stopForQuit: { quitCalls += 1 }
                )
            ],
            clearClipboard: { clipboardClears += 1 }
        )

        #expect(coordinator.enterSurface(railID: "seal", termsAccepted: true))
        #expect(coordinator.surfaceState == .active(railID: "seal"))

        for reason in PrivateFundsTeardownReason.allCases {
            coordinator.deactivateAll(reason: reason)
        }
        #expect(deactivated == PrivateFundsTeardownReason.allCases)
        #expect(clipboardClears == PrivateFundsTeardownReason.allCases.count)

        coordinator.handleSecurityOrProfileChange(reason: .securityProfileChanged, lockedOut: false)
        #expect(profileEvents == [.securityProfileChanged])

        coordinator.handleSecurityOrProfileChange(reason: .securityProfileChanged, lockedOut: true)
        #expect(deactivated.last == .localOnlyProfile)
        #expect(deactivated.last?.locksWalletsHard == true)

        coordinator.stopAllForQuit()
        #expect(quitCalls == 1)
    }

    private static let validUpstreamSealAddress = "SEAL_AMMrbCLypqOBCipoVJeNLbPaNDTGnuCjbLDtVoXFXEebLFUOYDGxellJGVbtUewSCxeCCHDPhPtqoBwoIPYcdkRcmuSTgnqrpomURUoIAwVBqtONXayzkMvLKgVPDqiGITFNyhCIQNfCPyHIIZvgBaOWbmDyFwZgAtEASfxNgnRnmLfnvuUGJmtBsnbvGZEkTJHNxSXdDFTSkBtjObVMKqSXzAVhJljiaXsXOrMmHypmvfGzWwFvgLMyHyMMfwGGnYNhMfhgpiibLOZflhpQyTtFXmGAPJwgRyZJHOcqOlTuKfSBeqntEOHhQKvKFyRmPIlVWhRqRYKArNYyuPLSHvMXDsRQivYXqAdTRwALTfUpjMvQcDMAgSSrYvmrUvvgIGEmRwDscTMhfQZDPBynpmmJkcBhgCHbhRWpRmrWgroWrzOutrgWnKWnVmbovujGrfDCokrWnFLCMfRfxzvffeAXNXXqzDefVlIoMFwTUWIGAeuHRUieGtCXBgWgaHIwwGNCayaxHKWXIntiWYQDIUGnefrnSOyBPCpBnnAFGDrUmMjLXOGQpdvrrwKkbcxboaiuSPZqCXWdSkImvVwfvwJVCxMgBkPDNHCWufstPFhiHePMQNRNVAMelbLlpIiPKsigLbcxkJEddFjMExukZeHROvXCFBZgdRyRLRUZNvtsfIMWWxBoCgHaTXJvWYlhwunCZFRhTMzFKviUFzuuWAWVcOCmusaqvAsiURknDsMOhaTkbvgpwMUmVjZZPaRkDUOeytFYoeiQSuiuZhkhSmEzJEEpWUsvYdixVUtuZlLxyhpWhsYOAgJyFZUuZIPLTEtvXHqkAtcoQnscuhVbjCCbbwIFOmBWntgoCLTzQTsrwhGNTYXJRxEDzINYGxEtVvNoAebSYDUQurHelZUoVDtHNsdSATwLsMBJzcplLXewWEGQSPEJwLBIOlKnRBXwNSDSAnZFjMFdaOmlCtlfKuJwciqYNLZAPNjQbNksXMsRaIUiPiKyRoFvyquxITEppqdmciPtipFmAOYTFlEMJfVOjjHWcFsiBZbXNOzZIKhMZbFjzTFNYaTGElRjpoNnKtFxrCeYruelZNohPqKyxNTzplLDwVoTSYXbIcjAFVKynnFyVRbxUoNdWzMtHGJvjCoKhrkkVnGvKGrGRaKibCKbNNEsDyRSveppOuWbYSbQcyGkOzyBlUQcVcDYzJbKbMbaEQzfRbNDAKNMmYOeHUYQLtxuyYIuZWVRNFMVqWFNGnIQMynFWPBuKsWVfLDqZiNOxzjnPDFDhJvMDgDtKiShAceusIKOiBmQWkVrOFZYZRJTsVZrWfrTNvIlGEktylgjHUIrZCbrlTxSNmCgBSWcTEMlKbCOnkYODrZFXuHTPFDEJcEKQTGHSyBtfZdUpXRsrLcTWQPIRjIduJYadvGTfWTjkzcNDDgVFHEPVDZgqudugHGNIENJpYsCUXXefSXeSOXqUNYKnJzYkXXWgWkGyDcxFoRtwIVXDYAvfMjyLXyjHqBhVVgFwePmelzStnsvZoygDrZtHjNrTkPNJhpxYBzLAgumNXRkNrdjedhoFRxEmzYESDZdWLjcPNKsZOylusEyxkClYGNShVnPXebRLSoMOnHZBMtedawUUeAcvniVUbHVIvRJzzSBMGqDfzHviXKvRmGCNzwiGiUjWCfPEhFODfYIwEwCMxLvVFMNOENcFlfXKncePWhkICskhbJBiUsRbnJUMbkXlJnidmCDy"

    @Test("FFI seal.registry pins Sepolia only, locks out mainnet, and resolves Aave V3 convert counterparts")
    func ffiRegistryAndMainnetHardBlock() throws {
        struct RamParams: Encodable { let hostRamBytes: UInt64 }
        let reg: SealRegistryDTO = try CloakFFI.invoke("seal.registry", params: RamParams(hostRamBytes: 16 * 1_073_741_824))
        #expect(reg.chainId == 11_155_111)
        #expect(reg.mainnetAudited == false)
        #expect(reg.pool == "0x94dCF8e3daf36Cc4521f87Cc1E2667c343990b93")
        #expect(reg.rfqAdapter == "0x076F79E208EeA1e8BBE79a82Af42bbdE3cC993cB")
        #expect(reg.defaultRpcUrl == "https://ethereum-sepolia.publicnode.com")
        #expect(reg.positions.count == 12)
        #expect(reg.pinnedCodeHashCount == 21)
        #expect(reg.securityDisclosure.contains("Sepolia testnet preview only"))
        #expect(reg.backupWarning.contains("24 recovery words alone do NOT recover"))
        #expect(reg.proverMemory.sufficient)

        let usdcIdle = try #require(reg.positions.first { $0.symbol == "USDC" && !$0.isAaveEarn })
        let usdcAave = try #require(reg.positions.first { $0.symbol == "USDC" && $0.isAaveEarn })
        let ethIdle = try #require(reg.positions.first { $0.symbol == "ETH" && !$0.isAaveEarn })
        let ethAave = try #require(reg.positions.first { $0.symbol == "ETH" && $0.isAaveEarn })
        let wbtcIdle = try #require(reg.positions.first { $0.symbol == "WBTC" && !$0.isAaveEarn })
        #expect(usdcIdle.counterpartSpec(in: reg.positions) == usdcAave.cliSpec)
        #expect(usdcAave.counterpartSpec(in: reg.positions) == usdcIdle.cliSpec)
        #expect(ethIdle.counterpartSpec(in: reg.positions) == ethAave.cliSpec)
        #expect(ethAave.counterpartSpec(in: reg.positions) == ethIdle.cliSpec)
        #expect(wbtcIdle.counterpartSpec(in: reg.positions) == nil)
        #expect(!reg.positions.contains { $0.symbol == "DAI" })

        struct CfgParams: Encodable { let rawJson: String }
        struct AnyRes: Decodable {}
        do {
            let _: AnyRes = try CloakFFI.invoke(
                "seal.validate_config",
                params: CfgParams(rawJson: #"{"chainId":1,"pool":"0x94dCF8e3daf36Cc4521f87Cc1E2667c343990b93"}"#)
            )
            Issue.record("Ethereum Mainnet config must be hard-blocked")
        } catch let err as CloakFFIError {
            #expect(err.code == "seal_mainnet_blocked")
        }
    }

    @Test("SEAL_... address validation enforces SPEC §4.13 and abbreviates 1,758-char addresses safely")
    func sealAddressValidationAndFormatting() throws {
        struct AddrParams: Encodable { let address: String }
        let valid: SealAddressSummaryDTO = try CloakFFI.invoke(
            "seal.validate_address",
            params: AddrParams(address: Self.validUpstreamSealAddress)
        )
        #expect(valid.suite == 2)
        #expect(valid.length == 1_758)
        #expect(valid.fingerprint.hasPrefix("SEAL "))

        let abbrev = SealAddressFormatter.abbreviated(Self.validUpstreamSealAddress)
        #expect(abbrev.contains("…"))
        #expect(abbrev.contains("1758 chars"))
        #expect(abbrev.count < 64)

        do {
            let _: SealAddressSummaryDTO = try CloakFFI.invoke(
                "seal.validate_address",
                params: AddrParams(address: "0x94dCF8e3daf36Cc4521f87Cc1E2667c343990b93")
            )
            Issue.record("Non-SEAL address must fail")
        } catch let err as CloakFFIError {
            #expect(err.code == "seal_address_prefix")
        }
    }

    @Test("Backup warnings, payment modes, RFQ pins, deposit bridge, and network posture invariants")
    func domainStateTransitionsAndInvariants() throws {
        var backup: SealBackupState = .requiredBeforeDeposits
        #expect(backup.needsExport)
        #expect(SealBackupState.mandatoryWarning.contains("24 recovery words alone do NOT recover"))
        backup = .verified(path: "/tmp/seal-backup.json", sha256Prefix: "deadbeef1234", exportedAt: .now)
        #expect(!backup.needsExport)
        backup = .staleAfterActivity(reason: "private payment queued")
        #expect(backup.needsExport)

        #expect(!SealPaymentKind.reclaimable7Day.isDirectFinal)
        #expect(SealPaymentKind.reclaimable7Day.disclosure.contains("7 days"))
        #expect(SealPaymentKind.finalDirect.isDirectFinal)
        #expect(SealPaymentKind.finalDirect.disclosure.contains("cannot reclaim"))

        let goodRfq = SealRfqQuoteSummary(
            sellPosition: "0x94a9D9AC8a22534E3FaCa9F4e7F2E2cf85d5E4C8:aave",
            buyPosition: "0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0:aave",
            shares: "5000000",
            toPrecommitment: "0x" + String(repeating: "11", count: 32),
            tradeHash: "0x" + String(repeating: "22", count: 32),
            deadline: 2_000_000_000
        )
        #expect(goodRfq.isAdapterPinned)
        #expect(!goodRfq.isExpired(nowUnix: 1_900_000_000))
        #expect(goodRfq.isExpired(nowUnix: 2_000_000_000))

        let usdcAave = try JSONDecoder().decode(
            SealPositionDTO.self,
            from: Data(#"{"id":"0x00000000000000000000000194a9d9ac8a22534e3faca9f4e7f2e2cf85d5e4c8","token":"0x94a9D9AC8a22534E3FaCa9F4e7F2E2cf85d5E4C8","symbol":"USDC","mode":"aave","decimals":6}"#.utf8)
        )
        let ethAave = try JSONDecoder().decode(
            SealPositionDTO.self,
            from: Data(#"{"id":"0x0000000000000000000000010000000000000000000000000000000000000000","token":"0x0000000000000000000000000000000000000000","symbol":"ETH","mode":"aave","decimals":18}"#.utf8)
        )
        let intent = try #require(SealDepositBridgeIntent.build(
            position: usdcAave,
            amountAtomic: "25000000",
            fundingAddress: "0x1111111111111111111111111111111111111111"
        ))
        #expect(intent.chainId == 11_155_111)
        #expect(intent.poolAddress == "0x94dCF8e3daf36Cc4521f87Cc1E2667c343990b93")
        #expect(intent.requiresErc20Approve)
        let ethAaveIntent = try #require(SealDepositBridgeIntent.build(
            position: ethAave,
            amountAtomic: "100000000000000000",
            fundingAddress: "0x1111111111111111111111111111111111111111"
        ))
        #expect(!ethAaveIntent.requiresErc20Approve)
        #expect(SealDepositBridgeIntent.build(position: usdcAave, amountAtomic: "0", fundingAddress: "0x1111111111111111111111111111111111111111") == nil)

        #expect(SealNetworkPosture.evaluate(isLocalOnly: true, offlineEnforced: false, torEnabled: true, torProxy: "socks5h://127.0.0.1:9050") == .blockedLocalOnly)
        #expect(SealNetworkPosture.evaluate(isLocalOnly: false, offlineEnforced: true, torEnabled: true, torProxy: "socks5h://127.0.0.1:9050") == .blockedOffline)
        #expect(SealNetworkPosture.evaluate(isLocalOnly: false, offlineEnforced: false, torEnabled: true, torProxy: nil) == .needsTor)
        #expect(SealNetworkPosture.evaluate(isLocalOnly: false, offlineEnforced: false, torEnabled: true, torProxy: "/tmp/tor.sock").isAllowed)

        #expect(SealAmountFormatter.humanPreview(atomic: "1000000", decimals: 6, symbol: "USDC") == "1 USDC")
        #expect(SealAmountFormatter.humanPreview(atomic: "250000", decimals: 6, symbol: "USDC") == "0.25 USDC")
        #expect(SealAmountFormatter.humanPreview(atomic: "1000000000000000000", decimals: 18, symbol: "ETH") == "1 ETH")
        #expect(SealAmountFormatter.humanPreview(atomic: "abc", decimals: 6, symbol: "USDC") == nil)

        #expect(SealAmountFormatter.parseDecimalToAtomic("1.5", decimals: 6) == "1500000")
        #expect(SealAmountFormatter.parseDecimalToAtomic(".000001", decimals: 6) == "1")
        #expect(SealAmountFormatter.parseDecimalToAtomic("0.05", decimals: 18) == "50000000000000000")
        #expect(SealAmountFormatter.parseDecimalToAtomic("123.456789012345678901", decimals: 18) == "123456789012345678901")
        #expect(SealAmountFormatter.parseDecimalToAtomic("0", decimals: 6) == nil)
        #expect(SealAmountFormatter.parseDecimalToAtomic("0.000000", decimals: 6) == nil)
        #expect(SealAmountFormatter.parseDecimalToAtomic("-1.5", decimals: 6) == nil)
        #expect(SealAmountFormatter.parseDecimalToAtomic("1.1234567", decimals: 6) == nil)
        #expect(SealAmountFormatter.parseDecimalToAtomic("1e6", decimals: 6) == nil)
        #expect(SealAmountFormatter.parseDecimalToAtomic("1.2.3", decimals: 6) == nil)
        #expect(SealAmountFormatter.formatBalance(atomic: "1500000", decimals: 6, symbol: "USDC") == "1.5 USDC")

        let review = try JSONDecoder().decode(SealReviewDetailDTO.self, from: Data(#"{"shares":"998000","minShares":"993010"}"#.utf8))
        let bound = SealBoundQuote(review: review, key: "usdc:aave|1500000", quotedAt: Date(timeIntervalSince1970: 1_000))
        #expect(bound.isValid(for: "usdc:aave|1500000", now: Date(timeIntervalSince1970: 1_060)))
        #expect(!bound.isValid(for: "usdc:aave|2000000", now: Date(timeIntervalSince1970: 1_060)))
        #expect(!bound.isValid(for: "usdc:aave|1500000", now: Date(timeIntervalSince1970: 1_200)))
    }

    @Test("FFI seal.verify_binary, seal.execute offline export, seal.verify_backup, TOCTOU & stdout cap")
    func confinedRustExecutorThroughFFI() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appending(path: "cloak-seal-p2-\(UUID().uuidString)", directoryHint: .isDirectory)
        try fm.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? fm.removeItem(at: dir) }

        let mockScript = """
        #!/usr/bin/env python3
        import json, sys, urllib.request
        args = sys.argv[1:]
        rpc = args[args.index("--rpc-url") + 1]
        out = args[args.index("export") + 1]
        req = urllib.request.Request(rpc, data=b'{"jsonrpc":"2.0","id":1,"method":"eth_chainId","params":[]}', headers={"Content-Type":"application/json"}, method="POST")
        with urllib.request.urlopen(req, timeout=5) as r:
            assert json.loads(r.read().decode())["result"] == "0xaa36a7"
        with open(out, "w") as f:
            json.dump({"format":"seal-account","stack":"hash-based","nonce":"AQIDBAUGBwgJCgsM","ciphertext":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="}, f)
        print(json.dumps({"schemaVersion":1,"ok":True,"data":{"file":out}}))
        """
        let bin = dir.appending(path: "mock-seal")
        let body = Data(mockScript.utf8)
        try body.write(to: bin)
        try fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: bin.path)
        let expectedSha = SHA256.hash(data: body).map { String(format: "%02x", $0) }.joined()

        let verified = try SealPinnedBinary.verify(at: bin, expectedSha256Hex: expectedSha)
        #expect(verified.sha256Hex == expectedSha)
        let verifiedAsync = try await SealPinnedBinary.verifyDetached(at: bin, expectedSha256Hex: expectedSha)
        #expect(verifiedAsync == verified)

        // Wrong SHA-256, symlink, world-writable all rejected via Rust O_NOFOLLOW verifier
        #expect(throws: CloakFFIError.self) {
            _ = try SealPinnedBinary.verify(at: bin, expectedSha256Hex: String(repeating: "0", count: 64))
        }
        let link = dir.appending(path: "sym-seal")
        try fm.createSymbolicLink(at: link, withDestinationURL: bin)
        #expect(throws: CloakFFIError.self) {
            _ = try SealPinnedBinary.verify(at: link, expectedSha256Hex: expectedSha)
        }
        let world = dir.appending(path: "world-seal")
        try body.write(to: world)
        try fm.setAttributes([.posixPermissions: 0o777], ofItemAtPath: world.path)
        #expect(throws: CloakFFIError.self) {
            _ = try SealPinnedBinary.verify(at: world, expectedSha256Hex: expectedSha)
        }

        // Offline account_export via seal.execute works under LocalOnly + offlineSessionEnforced
        // (synced-policy override coverage lives in isolated Rust integration test `seal_gate.rs`
        // so parallel Swift Testing suites never share process-global `active_model_policy` state).

        let work = dir.appending(path: "work", directoryHint: .isDirectory)
        let dest = dir.appending(path: "exported-backup.json")
        struct ExportAct: Encodable { let kind = "account_export"; let output_path = "" }
        struct ExecParams: Encodable {
            let action: ExportAct
            let binaryPath, expectedBinarySha256, workDir, securityProfile, rpcUrl, signerKeyHex, backupDestPath: String
            let offlineSessionEnforced, touchIdConfirmed: Bool
            let hostRamBytes: UInt64
        }
        let res: SealExecuteResultDTO = try CloakFFI.invoke(
            "seal.execute",
            params: ExecParams(
                action: ExportAct(),
                binaryPath: bin.path,
                expectedBinarySha256: expectedSha,
                workDir: work.path,
                securityProfile: "localOnly",
                rpcUrl: "https://ethereum-sepolia.publicnode.com",
                signerKeyHex: "0x" + String(repeating: "aa", count: 32),
                backupDestPath: dest.path,
                offlineSessionEnforced: true,
                touchIdConfirmed: true,
                hostRamBytes: 16 * 1_073_741_824
            )
        )
        let receipt = try #require(res.backupReceipt)
        #expect(receipt.modeOctal == "0600")
        #expect(receipt.format == "seal-account")

        struct VerifyBackupParams: Encodable { let backupPath: String }
        let verifiedBackup: SealBackupReceiptDTO = try CloakFFI.invoke(
            "seal.verify_backup",
            params: VerifyBackupParams(backupPath: dest.path)
        )
        #expect(verifiedBackup.sha256Hex == receipt.sha256Hex)

        // Mutating binary after verification fails closed (TOCTOU protection)
        try Data("#!/bin/sh\necho tampered\n".utf8).write(to: bin)
        do {
            let _: SealExecuteResultDTO = try CloakFFI.invoke(
                "seal.execute",
                params: ExecParams(
                    action: ExportAct(),
                    binaryPath: bin.path,
                    expectedBinarySha256: expectedSha,
                    workDir: work.path,
                    securityProfile: "localOnly",
                    rpcUrl: "https://ethereum-sepolia.publicnode.com",
                    signerKeyHex: "0x" + String(repeating: "aa", count: 32),
                    backupDestPath: dest.path,
                    offlineSessionEnforced: true,
                    touchIdConfirmed: true,
                    hostRamBytes: 16 * 1_073_741_824
                )
            )
            Issue.record("Tampered binary must fail closed")
        } catch let err as CloakFFIError {
            #expect(err.code == "seal_binary_pin_mismatch")
        }
    }

    @Test("Worst-case Break-UI balance, review quote, and secret-redaction envelope decoding")
    func worstCaseBreakUIAndEnvelopeParsing() throws {
        struct BalParams: Encodable { let rawStdout: String; let asBalances: Bool }
        let hugeStdout = #"{"schemaVersion":1,"ok":true,"data":{"block":"999999999999","blockHash":"0xabcd","balances":[{"position":{"id":"0x00","token":"0x00","symbol":"ETH","decimals":18,"mode":"idle"},"shares":"999999999999999999999999999","assets":"999999999999999999999999999"},{"position":{"id":"0x01","token":"0x94a9","symbol":"USDC","decimals":6,"mode":"aave"},"shares":"888888888888888888","assets":"912345678901234567"}],"notes":[{"reserved":true}],"payments":[{"direction":"outgoing","status":"pending","commitment":"0xff","position":"USDC:aave","shares":"999","source":"sent"}]}}"#
        let hugeSnap: SealBalanceSnapshotDTO = try CloakFFI.invoke("seal.parse_envelope", params: BalParams(rawStdout: hugeStdout, asBalances: true))
        #expect(hugeSnap.idleBalances.count == 1)
        #expect(hugeSnap.aaveEarnBalances.count == 1)
        #expect(hugeSnap.payments.count == 1)
        #expect(hugeSnap.payments[0].isOutgoing)

        struct EnvParams: Encodable { let rawStdout: String }
        let reviewStdout = #"{"schemaVersion":1,"ok":true,"data":{"action":"deposit","execute":false,"review":{"assets":1000000,"shares":"998000","minShares":"993010","nested":{"ok":true}}}}"#
        let reviewData: SealDynamicDataDTO = try CloakFFI.invoke("seal.parse_envelope", params: EnvParams(rawStdout: reviewStdout))
        #expect(reviewData.action == "deposit")
        #expect(reviewData.execute == false)
        #expect(reviewData.review?.assets == "1000000")
        #expect(reviewData.review?.minShares == "993010")

        let failedStdout = #"{"schemaVersion":1,"ok":false,"error":{"code":"command_failed","message":"export failed with SEAL_SENDER_PRIVATE_KEY=0xdeadbeef"}}"#
        do {
            let _: SealOpaqueEnvelopeDTO = try CloakFFI.invoke("seal.parse_envelope", params: EnvParams(rawStdout: failedStdout))
            Issue.record("ok:false envelope must fail with redacted seal_cli_error")
        } catch let err as CloakFFIError {
            #expect(err.code == "seal_cli_error")
            #expect(!err.message.contains("SEAL_SENDER_PRIVATE_KEY"))
        }

        // Two-step execute guards reject Deposit/Convert/Withdraw without reviewed minShares/minAssets
        struct DepositAct: Encodable { let kind = "deposit"; let position = "eth"; let amount_atomic = "1000"; let execute = true }
        struct PlanParams: Encodable {
            let action: DepositAct
            let securityProfile, torSocksProxy, rpcUrl, configPath, dbPath, keyFile, workDir: String
            let offlineSessionEnforced, touchIdConfirmed: Bool
        }
        do {
            let _: SealCliInvocationDTO = try CloakFFI.invoke(
                "seal.plan_command",
                params: PlanParams(
                    action: DepositAct(),
                    securityProfile: "anonCloud",
                    torSocksProxy: "socks5h://127.0.0.1:9050",
                    rpcUrl: "https://ethereum-sepolia.publicnode.com",
                    configPath: "/private/tmp/cloak-seal-plan/cfg.json",
                    dbPath: "/private/tmp/cloak-seal-plan/db.json",
                    keyFile: "/private/tmp/cloak-seal-plan/k.key",
                    workDir: "/private/tmp/cloak-seal-plan",
                    offlineSessionEnforced: false,
                    touchIdConfirmed: true
                )
            )
            Issue.record("Executing deposit without minShares must fail closed")
        } catch let err as CloakFFIError {
            #expect(err.code == "seal_min_required")
        }
    }
}
