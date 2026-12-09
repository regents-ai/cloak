import CloakChat
import Foundation
import Testing

@Suite("Shielded Wallet Phase 5 — Live Rust <-> Swift leanPCS, Daisugi & CryptoPosture E2E")
struct ShieldedWalletLeanPcsTests {

    private func locateExperimentalWalletBinary() -> URL? {
        let fm = FileManager.default
        let here = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // CloakTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // app
            .deletingLastPathComponent() // repo root
        let candidates = [
            here.appendingPathComponent("wallet/target/release/cloak-wallet"),
            here.appendingPathComponent("wallet/target/debug/cloak-wallet"),
        ]
        return candidates.first(where: { fm.isExecutableFile(atPath: $0.path) })
    }

    @Test("Live Rust cloak-wallet subprocess round-trips leanPcsStatus, prototype guard, and 5-layer PrivacyAuditReport into Swift decoders")
    func liveRustSubprocessLeanPcsRoundTrip() throws {
        guard let bin = locateExperimentalWalletBinary() else {
            return
        }
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("cloak-swift-leanpcs-e2e-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let proc = Process()
        proc.executableURL = bin
        let inPipe = Pipe()
        let outPipe = Pipe()
        proc.standardInput = inPipe
        proc.standardOutput = outPipe
        proc.standardError = FileHandle.nullDevice
        try proc.run()
        defer {
            inPipe.fileHandleForWriting.closeFile()
            proc.terminate()
            proc.waitUntilExit()
        }

        let reader = outPipe.fileHandleForReading
        var buffer = Data()

        func sendAndRead(_ dict: [String: Any]) throws -> [String: Any] {
            var data = try JSONSerialization.data(withJSONObject: dict)
            data.append(0x0A)
            inPipe.fileHandleForWriting.write(data)
            while true {
                if let nl = buffer.firstIndex(of: 0x0A) {
                    let lineData = buffer.subdata(in: 0..<nl)
                    buffer.removeSubrange(0...nl)
                    let obj = try JSONSerialization.jsonObject(with: lineData) as! [String: Any]
                    if obj["progress"] != nil { continue }
                    return obj
                }
                let chunk = reader.availableData
                if chunk.isEmpty { break }
                buffer.append(chunk)
            }
            throw NSError(domain: "CloakE2E", code: 1, userInfo: [NSLocalizedDescriptionKey: "EOF"])
        }

        // 1. Generate phrase and open offline wallet.
        let phraseReply = try sendAndRead(["op": "phrase"])
        let phrase = ((phraseReply["ok"] as? [String: Any])?["phrase"] as? String) ?? ""
        #expect(phrase.split(separator: " ").count == 12)

        let openReply = try sendAndRead([
            "op": "open",
            "secret": ["phrase": phrase],
            "network": ["chainID": 11_155_111, "rpc": "https://127.0.0.1:1"],
            "stateDirectory": tempDir.path,
        ])
        #expect(openReply["ok"] != nil)

        // 2. Decode live PrivacyAuditReport with 5-layer cryptoPosture & 11-class Tor inventory.
        let auditReply = try sendAndRead(["op": "privacyAudit"])
        let auditOk = try #require(auditReply["ok"])
        let auditData = try JSONSerialization.data(withJSONObject: auditOk)
        let audit = try PrivacyAuditReport.decodeRPC(auditData)
        #expect(audit.tlsResumptionDisabled)
        let posture = try #require(audit.cryptoPosture)
        #expect(posture.privacyRailSpendAuth.contains("classical"))
        let inv = try #require(audit.networkPrivacyInventory)
        #expect(inv.isolatedTorRequestClasses.count == 11)
        #expect(inv.zeroWitnessEgressGuard)

        // 3. Query leanPcsStatus — if built with --features lean-pcs-experimental, verify full Swift decode.
        let statusReply = try sendAndRead(["op": "leanPcsStatus", "profile": "daisugi-devnet-0"])
        if let statusOk = statusReply["ok"] {
            let statusData = try JSONSerialization.data(withJSONObject: statusOk)
            let status = try LeanPcsStatusResponse.decodeRPC(statusData)
            #expect(status.experimentalEnabled)
            #expect(status.interoperatingExecutionClients == 1)
            #expect(!status.isZeroKnowledge)
            #expect(status.derivationProfileId == "erc8499-bip39-hash-v1")
            #expect(status.pqPublicKeyHex?.hasPrefix("0x") == true)

            // 4. Synthetic prototype membership succeeds and decodes via LeanPcsProveResponse.
            let proveReply = try sendAndRead([
                "op": "leanPcsProvePrototypeMembership",
                "syntheticSeedTag": 42,
                "witnessClassification": "synthetic_test_fixture",
            ])
            let proveOk = try #require(proveReply["ok"])
            let proveData = try JSONSerialization.data(withJSONObject: proveOk)
            let prove = try LeanPcsProveResponse.decodeRPC(proveData)
            #expect(prove.verifiedLocally)
            #expect(!prove.isZeroKnowledge)
            #expect(prove.hidingMode == "non_zk_prototype_gf192")
            #expect(prove.evidenceLevel == "synthetic_fixture")

            // 5. Real wallet note MUST fail closed with non-zk-prototype-guard.
            let realErr = try sendAndRead([
                "op": "leanPcsProvePrototypeMembership",
                "syntheticSeedTag": 42,
                "witnessClassification": "real_wallet_note",
            ])
            let errObj = try #require(realErr["error"] as? [String: Any])
            #expect(errObj["code"] as? String == "non-zk-prototype-guard")

            // 6. Real upstream leanPCS WHIR pcs_claim (n=15) round-trips cleanly into Swift LeanPcsWhirResponse.
            let whirReply = try sendAndRead([
                "op": "leanPcsProveWhirClaim",
                "numVariables": 15,
                "syntheticSeedTag": 42,
                "witnessClassification": "synthetic_test_fixture",
            ])
            let whirOk = try #require(whirReply["ok"])
            let whirData = try JSONSerialization.data(withJSONObject: whirOk)
            let whir = try LeanPcsWhirResponse.decodeRPC(whirData)
            #expect(whir.verifiedByUpstreamWhir)
            #expect(!whir.isZeroKnowledge)
            #expect(whir.committedWords == 32_768)
            #expect(whir.claimWireBytes == 442)
            #expect(whir.hidingMode == "non_zk_prototype_gf192")
            #expect(whir.evidenceLevel == "pcs_opening_verified")
            #expect(whir.backendRevision?.hasPrefix("db77697f") == true)

            // 7. WHIR MUST also fail closed on real_wallet_note.
            let whirRealErr = try sendAndRead([
                "op": "leanPcsProveWhirClaim",
                "numVariables": 15,
                "syntheticSeedTag": 42,
                "witnessClassification": "real_wallet_note",
            ])
            let whirErrObj = try #require(whirRealErr["error"] as? [String: Any])
            #expect(whirErrObj["code"] as? String == "non-zk-prototype-guard")
        }
    }
}
