import CloakChat
import CloakFFI
import Foundation
import Testing
@Suite("Taskmarket FFI & Edge-Case Contracts")
struct TaskmarketFFITests {
    private struct DirReq: Encodable { let dataDir: String }
    private struct ConfigDTO: Decodable { let enabled, paused, requireTor: Bool; let baseUrl: String; let chainId: UInt64; let torSocksUnixPath: String? }
    private struct GateDTO: Decodable { let allowed, requireTor: Bool; let torSocksUnixPath: String? }
    private struct WalletStatusDTO: Decodable { let configured, keyStoredInVault: Bool; let walletAddress: String?; let secretBacking: String?; let secretBackingOsManaged: Bool? }
    private struct LeakScanDTO: Decodable { let passed: Bool; let secretCount, piiCount: Int; let binaryUnscanned: Bool? }
    private struct CheckReportDTO: Decodable { let passed: Bool }
    private struct ArtifactDTO: Decodable { let artifactId, taskId, role, frozenSha256: String; let frozenKeccak256: String?; let checkReport: CheckReportDTO; let leakScan: LeakScanDTO }
    private struct OpDTO: Decodable { let opId, kind, phase: String; let approvedMaxMicroUsd, escrowMicroUsd, feeCeilingMicroUsd: UInt64 }
    private struct SnapshotDTO: Decodable { let config: ConfigDTO; let networkGate: GateDTO; let walletStatus: WalletStatusDTO?; let operations: [OpDTO]; let artifacts: [ArtifactDTO]; let hasLegalReceipt: Bool? }
    private func makeTempDir() throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("cloak-tm-swift-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }
    @Test("Default Base mainnet URL alignment, Base Sepolia toggle (84532), Tempo Moderato (42431), and Unix Tor socket sync")
    func networkAlignmentAndUnixTorSocket() throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let initial: SnapshotDTO = try CloakFFI.invoke("taskmarket.snapshot", params: DirReq(dataDir: dir.path))
        #expect(initial.config.chainId == 8453)
        #expect(initial.config.baseUrl == "https://api.taskmarket.dev/api")
        #expect(initial.hasLegalReceipt == false)
        // Enabling Base Sepolia testing aligns to testnet API; switching back to Base mainnet aligns to api.taskmarket.dev
        struct Patch: Encodable { let dataDir: String; let securityProfile: String?; let chainId: UInt64?; let requireTor: Bool?; let torSocksUnixPath: String? }
        let sepolia: SnapshotDTO = try CloakFFI.invoke("taskmarket.update_config", params: Patch(dataDir: dir.path, securityProfile: nil, chainId: 84532, requireTor: nil, torSocksUnixPath: nil))
        #expect(sepolia.config.chainId == 84532)
        #expect(sepolia.config.baseUrl.contains("testnet-api-market.daydreams.systems"))
        // Missing Unix socket path fails closed (allowed == false); existing Unix socket opens gate!
        let missingGate: SnapshotDTO = try CloakFFI.invoke("taskmarket.update_config", params: Patch(dataDir: dir.path, securityProfile: "privateCloud", chainId: 8453, requireTor: true, torSocksUnixPath: dir.appendingPathComponent("missing.sock").path))
        #expect(missingGate.config.baseUrl == "https://api.taskmarket.dev/api")
        #expect(!missingGate.networkGate.allowed)
        let fakeSock = dir.appendingPathComponent("tor.sock")
        try Data().write(to: fakeSock)
        let mainnet: SnapshotDTO = try CloakFFI.invoke("taskmarket.update_config", params: Patch(dataDir: dir.path, securityProfile: "privateCloud", chainId: 8453, requireTor: true, torSocksUnixPath: fakeSock.path))
        #expect(mainnet.config.torSocksUnixPath == fakeSock.path)
        #expect(mainnet.networkGate.allowed)
        let tempoTest: SnapshotDTO = try CloakFFI.invoke("taskmarket.update_config", params: Patch(dataDir: dir.path, securityProfile: nil, chainId: 42431, requireTor: nil, torSocksUnixPath: nil))
        #expect(tempoTest.config.chainId == 42431)
        #expect(tempoTest.config.baseUrl.contains("testnet-api-market.daydreams.systems"))
    }
    @Test("Idempotent wallet creation never overwrites wallet.seal; camelCase checks & binary leak scan")
    func walletIdempotencyChecksAndBinaryLeakScan() throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let w1: WalletStatusDTO = try CloakFFI.invoke("taskmarket.create_wallet", params: DirReq(dataDir: dir.path)); let w2: WalletStatusDTO = try CloakFFI.invoke("taskmarket.create_wallet", params: DirReq(dataDir: dir.path)); let addr1 = try #require(w1.walletAddress)
        #expect(w1.keyStoredInVault)
        #expect(w2.walletAddress == addr1)
        // camelCase TaskCheckSpec with quoted RFC-4180 CSV + legacy role normalization
        let csvFile = dir.appendingPathComponent("deliverable.csv")
        try "name,notes,score\n\"Alice, PhD\",\"Quoted \"\"value\"\", ok\",99\n".write(to: csvFile, atomically: true, encoding: .utf8)
        struct StageReq: Encodable { let dataDir, taskId, sourcePath, fileName, mimeType, role: String; let checks: CloakFFIRawValue }
        let stagedCSV: ArtifactDTO = try CloakFFI.invoke("taskmarket.stage_and_check_artifact", params: StageReq(dataDir: dir.path, taskId: "task-csv-1", sourcePath: csvFile.path, fileName: "deliverable.csv", mimeType: "text/csv", role: "deliverable", checks: CloakFFIRawValue("[{\"kind\":\"csvNormalized\",\"expectedHeaders\":[\"name\",\"notes\",\"score\"],\"minRows\":1}]")))
        #expect(stagedCSV.role == "final")
        #expect(stagedCSV.checkReport.passed)
        #expect(stagedCSV.leakScan.passed)
        #expect(stagedCSV.leakScan.binaryUnscanned == false)
        #expect(stagedCSV.frozenKeccak256?.hasPrefix("0x") == true)
        // Binary non-UTF-8 artifact MUST NOT claim Leak Scan Clean
        let binFile = dir.appendingPathComponent("image.bin")
        try Data([0xFF, 0xFE, 0x00, 0x01, 0x80]).write(to: binFile)
        let stagedBin: ArtifactDTO = try CloakFFI.invoke("taskmarket.stage_and_check_artifact", params: StageReq(dataDir: dir.path, taskId: "task-bin-1", sourcePath: binFile.path, fileName: "image.bin", mimeType: "application/octet-stream", role: "attachment", checks: CloakFFIRawValue("[{\"kind\":\"fileSizeBounds\",\"minBytes\":1,\"maxBytes\":1024}]")))
        #expect(stagedBin.checkReport.passed)
        #expect(stagedBin.leakScan.binaryUnscanned == true)
        #expect(!stagedBin.leakScan.passed)
    }
    @Test("Supervision pause gate, AcceptSubmission fee ceiling isolation, cancel_op, and SpendPolicy serialization")
    func supervisionPauseCancelAndSpendPolicyEncoding() throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        // Pause earning -> ClaimTask blocked, SettleTask allowed
        struct PausePatch: Encodable { let dataDir: String; let enabled, paused: Bool }
        let _: SnapshotDTO = try CloakFFI.invoke("taskmarket.update_config", params: PausePatch(dataDir: dir.path, enabled: true, paused: true))
        struct PrepReq: Encodable { let dataDir, kind: String; let taskId, workerAddress: String?; let body: CloakFFIRawValue; let escrowMicroUsd, feeCeilingMicroUsd: UInt64 }
        #expect(throws: Error.self) {
            let _: OpDTO = try CloakFFI.invoke("taskmarket.prepare_op", params: PrepReq(dataDir: dir.path, kind: "claimTask", taskId: "t-1", workerAddress: nil, body: CloakFFIRawValue("{}"), escrowMicroUsd: 0, feeCeilingMicroUsd: 5_000))
        }
        let settleOp: OpDTO = try CloakFFI.invoke("taskmarket.prepare_op", params: PrepReq(dataDir: dir.path, kind: "settleTask", taskId: "t-1", workerAddress: nil, body: CloakFFIRawValue("{}"), escrowMicroUsd: 0, feeCeilingMicroUsd: 5_000))
        #expect(settleOp.phase == "prepared")
        // cancel_op transitions prepared -> cancelled
        struct CancelReq: Encodable { let dataDir, opId: String }
        let cancelled: OpDTO = try CloakFFI.invoke("taskmarket.cancel_op", params: CancelReq(dataDir: dir.path, opId: settleOp.opId))
        #expect(cancelled.phase == "cancelled")
        // AcceptSubmission does NOT inflate approvedMaxMicroUsd with already-escrowed reward
        let acceptOp: OpDTO = try CloakFFI.invoke("taskmarket.prepare_op", params: PrepReq(dataDir: dir.path, kind: "acceptSubmission", taskId: "t-1", workerAddress: "0x1111111111111111111111111111111111111111", body: CloakFFIRawValue("{\"worker\":\"0x1111111111111111111111111111111111111111\"}"), escrowMicroUsd: 5_000_000, feeCeilingMicroUsd: 10_000))
        #expect(acceptOp.approvedMaxMicroUsd == 10_000)
        // SpendPolicy JSON wire format matches Rust `spend_guard::SpendPolicy`
        let policy = SpendPolicy(enabled: true, dailyLimitMicroUSD: 15_000_000, monthlyLimitMicroUSD: 100_000_000, perCallLimitMicroUSD: 5_000_000, allowedNetworks: [.base, .tempo]); let encoded = try JSONEncoder().encode(policy); let json = try #require(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        #expect(json["perCallLimitMicroUSD"] as? UInt64 == 5_000_000)
        #expect(json["dailyLimitMicroUSD"] as? UInt64 == 15_000_000)
        // Companion Golden JSON contract decode + redaction (allowing txHash while blocking path leaks) + FFI fail-closed
        let golden = """
        {"version":1,"platform":"macos","deviceName":"Sean's Mac Studio","securityProfile":"privateCloud","appsPaused":false,"connectedAppCount":2,"earn":{"providers":[{"id":"darkbloom","name":"Darkbloom","status":"serving","canControl":true,"activeModel":"Qwen 3.8 27B","pausedByQoS":false,"requestsServed":42,"earnedMicroUSD":3400000,"formattedEarnedUSD":"$3.40","settlement":"0% Regents cut · EigenLayer","detail":"Serving idle compute"},{"id":"antseed","name":"Antseed","status":"coming_soon","canControl":false,"pausedByQoS":false,"requestsServed":0,"settlement":"P2P USDC on Base","detail":"Peer-to-peer AI inference marketplace"}]},"taskmarket":{"status":"running","canControl":true,"workerEnabled":true,"autoAccept":false,"pausedByQoS":false,"activeTaskCount":1,"queuedTaskCount":1,"completedTaskCount":14,"totalEarnedMicroUSD":42500000,"formattedEarnedUSD":"$42.50","pendingEscrowMicroUSD":12000000,"formattedPendingUSD":"$12.00","settlement":"Tempo OUSD · MPP","activeModel":"Qwen 3.8 27B","detail":"1 active · 1 awaiting approval","activeTasks":[{"id":"6f9619ff-8b86-d011-b42d-00cf4fc964ff","title":"Claim task TM-8942","requester":"daydreams-ops","status":"offered","rewardMicroUSD":4500000,"formattedRewardUSD":"$4.50","progress":null,"canCancel":true,"canAccept":true,"createdAt":"2026-12-09T19:40:00Z","expiresAt":"2026-12-09T19:55:00Z","txHash":"0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","detail":"Awaiting Face ID","pendingApprovalId":"6f9619ff-8b86-d011-b42d-00cf4fc964fe","opKind":"claimTask"}]},"updatedAt":"2026-12-09T19:55:00Z"}
        """
        let decoded = try JSONDecoder().decode(CloakCompanionControlStatus.self, from: Data(golden.utf8))
        #expect(decoded.taskmarket?.activeTasks.first?.pendingApprovalId == "6f9619ff-8b86-d011-b42d-00cf4fc964fe")
        #expect((try? CloakCompanionRedactor.validatedControlStatusData(decoded)) != nil)
        struct TmCtrlReq: Encodable { let dataDir, securityProfile, action: String }
        struct TmCtrlOut: Decodable { let statusCode: Int; let error: String? }
        let blocked: TmCtrlOut = try CloakFFI.invoke("taskmarket.companion_control", params: TmCtrlReq(dataDir: dir.path, securityProfile: "localOnly", action: "start"))
        #expect(blocked.statusCode == 403 && blocked.error == "security_profile_blocked")
    }
    @Test("Wave 2 FFI: Clean-Room Abstraction, Private Holdout Sealing, and Drift-Guarded Re-Integration")
    func wave2CleanRoomAndPrivateHoldoutsFFI() throws {
        let dir = try makeTempDir()
        let repo = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir); try? FileManager.default.removeItem(at: repo) }
        struct EnablePatch: Encodable { let dataDir: String; let enabled: Bool }
        let _: SnapshotDTO = try CloakFFI.invoke("taskmarket.update_config", params: EnablePatch(dataDir: dir.path, enabled: true))

        // 1. Compile Clean-Room abstraction via FFI
        struct AbsOut: Decodable { let cleanRoomId, abstractedBrief, honestBoundaryNote: String; let aliasCount, replacementsApplied: Int }
        let absRaw = """
        {"dataDir":\(String(data: try JSONEncoder().encode(dir.path), encoding: .utf8)!),"brief":"Optimize ProjectOrion solver","customAliases":[{"original":"ProjectOrion","alias":"KernelAlpha","category":"symbol"}],"stripComments":true}
        """
        let abs: AbsOut = try JSONDecoder().decode(AbsOut.self, from: try CloakFFI.invokeRawJSONData("taskmarket.abstract_task", rawParamsJSON: absRaw))
        #expect(abs.abstractedBrief == "Optimize KernelAlpha solver")
        #expect(abs.aliasCount == 1 && abs.replacementsApplied == 1)

        // 2. Draft task with cleanRoomId + Private Holdout Suite -> NEVER leaked in public requestBody!
        let draftRaw = """
        {"dataDir":\(String(data: try JSONEncoder().encode(dir.path), encoding: .utf8)!),"title":"Optimize KernelAlpha","description":\(String(data: try JSONEncoder().encode(abs.abstractedBrief), encoding: .utf8)!),"tags":["math"],"rewardMicroUsd":2000000,"durationSecs":3600,"cleanRoomId":\(String(data: try JSONEncoder().encode(abs.cleanRoomId), encoding: .utf8)!),"privateHoldoutChecks":[{"id":"h1","label":"Hidden metric","spec":{"kind":"jsonPointerEquals","pointer":"/secretMetric","expected":"gold_holdout_99"}}],"holdoutPassThresholdPct":100}
        """
        let draftData = try CloakFFI.invokeRawJSONData("taskmarket.draft_task_request", rawParamsJSON: draftRaw)
        let draftObj = try #require(JSONSerialization.jsonObject(with: draftData) as? [String: Any])
        #expect(draftObj["readyToPropose"] as? Bool == true)
        #expect(draftObj["holdoutCheckCount"] as? Int == 1)
        let publicBodyStr = String(data: try JSONSerialization.data(withJSONObject: draftObj["requestBody"] ?? [:]), encoding: .utf8) ?? ""
        #expect(!publicBodyStr.contains("gold_holdout_99"))

        // 3. De-abstract & drift-guarded re-integration into local repo
        let targetFile = repo.appendingPathComponent("solver.py")
        try "def f(): return ProjectOrion()\n".write(to: targetFile, atomically: true, encoding: .utf8)
        struct DeabsOut: Decodable { struct Manifest: Decodable { let manifestSha256: String }; let totalRestored: Int; let stagedSessionId: String?; let stagedDiffManifest: Manifest? }
        let deabsRaw = """
        {"dataDir":\(String(data: try JSONEncoder().encode(dir.path), encoding: .utf8)!),"cleanRoomOrTaskId":\(String(data: try JSONEncoder().encode(abs.cleanRoomId), encoding: .utf8)!),"files":[{"fileName":"solver.py","content":"def f(): return KernelAlpha() * 2\\n"}],"projectRoot":\(String(data: try JSONEncoder().encode(repo.path), encoding: .utf8)!)}
        """
        let deabs = try JSONDecoder().decode(DeabsOut.self, from: try CloakFFI.invokeRawJSONData("taskmarket.deabstract_submission", rawParamsJSON: deabsRaw))
        #expect(deabs.totalRestored == 1)
        let sessID = try #require(deabs.stagedSessionId)
        let sha = try #require(deabs.stagedDiffManifest?.manifestSha256)
        // Original untouched before explicit apply!
        #expect(try String(contentsOf: targetFile, encoding: .utf8) == "def f(): return ProjectOrion()\n")
        struct ApplyReq: Encodable { let dataDir, sessionId, approvedManifestSha256: String }
        struct ApplyOut: Decodable { let appliedPaths: [String] }
        let applied: ApplyOut = try CloakFFI.invoke("taskmarket.apply_reintegration", params: ApplyReq(dataDir: dir.path, sessionId: sessID, approvedManifestSha256: sha))
        #expect(applied.appliedPaths == ["solver.py"])
        #expect(try String(contentsOf: targetFile, encoding: .utf8).contains("ProjectOrion() * 2"))
    }
    @Test("Wave 3 FFI: LoRA Flywheel, 4-Tier Compute Arbiter, Economy Auto-Escalation, and Anti-Basin Dead-Ends")
    func wave3LoRAFlywheelComputeArbiterEconomyAndDeadEndsFFI() throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        struct EnablePatch: Encodable { let dataDir: String; let enabled: Bool }
        let _: SnapshotDTO = try CloakFFI.invoke("taskmarket.update_config", params: EnablePatch(dataDir: dir.path, enabled: true))

        // 1. Record 5 wins -> prepare LoRA dataset + RAM plan -> promote & rollback
        struct RecOutReq: Encodable { let dataDir, taskId, category, modelId, winningNotes: String; let tags: [String]; let accepted: Bool; let rating: Int; let netRewardMicroUsd, bonusMicroUsd, cloudSpendMicroUsd, feesMicroUsd, computeSecs: UInt64 }
        struct RecOutRes: Decodable { let playbookCount: Int }
        for i in 1...5 {
            let _: RecOutRes = try CloakFFI.invoke("taskmarket.record_outcome", params: RecOutReq(dataDir: dir.path, taskId: "tm-w3-\(i)", category: "solidity-audit", modelId: "qwen3-14b-q4", winningNotes: "Check reentrancy guard #\(i)", tags: ["solidity"], accepted: true, rating: 95, netRewardMicroUsd: 10_000_000, bonusMicroUsd: 0, cloudSpendMicroUsd: 0, feesMicroUsd: 20_000, computeSecs: 180))
        }
        struct PrepLoraReq: Encodable { let dataDir, category: String; let hostRamBytes: UInt64 }
        struct PrepLoraRes: Decodable { struct DS: Decodable { let rowCount: Int; let datasetSha256: String }; let category: String; let dataset: DS }
        let prep: PrepLoraRes = try CloakFFI.invoke("taskmarket.prepare_lora_flywheel", params: PrepLoraReq(dataDir: dir.path, category: "solidity-audit", hostRamBytes: 48 * 1_073_741_824))
        #expect(prep.dataset.rowCount == 5 && !prep.dataset.datasetSha256.isEmpty)

        struct ProReq: Encodable { let dataDir, category, baseModelId, adapterId: String; let basePassPct, adapterPassPct, baseTps, adapterTps: Double }
        struct ProRes: Decodable { struct Dec: Decodable { let promoteRecommended: Bool }; let decision: Dec }
        let regressed: ProRes = try CloakFFI.invoke("taskmarket.promote_specialist_adapter", params: ProReq(dataDir: dir.path, category: "solidity-audit", baseModelId: "qwen3-14b-q4", adapterId: "sol-bad", basePassPct: 80, adapterPassPct: 70, baseTps: 25, adapterTps: 25))
        #expect(!regressed.decision.promoteRecommended)
        let promoted: ProRes = try CloakFFI.invoke("taskmarket.promote_specialist_adapter", params: ProReq(dataDir: dir.path, category: "solidity-audit", baseModelId: "qwen3-14b-q4", adapterId: "sol-v1", basePassPct: 70, adapterPassPct: 88, baseTps: 25, adapterTps: 24))
        #expect(promoted.decision.promoteRecommended)

        struct RollReq: Encodable { let dataDir, category: String }
        struct RollRes: Decodable { let rolledBack: Bool }
        let rolled: RollRes = try CloakFFI.invoke("taskmarket.rollback_specialist_adapter", params: RollReq(dataDir: dir.path, category: "solidity-audit"))
        #expect(rolled.rolledBack)

        // 2. 4-Tier Compute Arbiter + Economy classifier
        struct ArbReq: Encodable { let hostRamBytes, freeRamBytes, userIdleSecs: UInt64; let memoryPressure: String; let foregroundHumanActive, onAcPower, thermalNominal: Bool }
        struct ArbRes: Decodable { let winningTier: String; let pauseDarkbloom, pauseYukon: Bool }
        let gib: UInt64 = 1_073_741_824
        let fg: ArbRes = try CloakFFI.invoke("taskmarket.evaluate_compute_arbitration", params: ArbReq(hostRamBytes: 48 * gib, freeRamBytes: 24 * gib, userIdleSecs: 0, memoryPressure: "normal", foregroundHumanActive: true, onAcPower: true, thermalNominal: true))
        #expect(fg.winningTier == "tier0ForegroundHuman" && fg.pauseDarkbloom && fg.pauseYukon)

        let routine = try CloakFFI.classifyEconomyRoute(requestJSON: #"{"model":"cloak-auto-economy","messages":[{"role":"user","content":"Format CSV"}]}"#, securityProfile: "privateCloud", offlineEnforced: false, appLocalOnly: false, localAvailable: true, cloudAvailable: true, priorLocalFailures: 0, taskMarginAllowsCloud: true)
        #expect(routine.decision == "localZeroCost" && routine.preferLocalFirst)
        let complex = try CloakFFI.classifyEconomyRoute(requestJSON: #"{"model":"cloak-auto-economy","messages":[{"role":"user","content":"Architect multi-file security audit for race condition"}]}"#, securityProfile: "privateCloud", offlineEnforced: false, appLocalOnly: false, localAvailable: true, cloudAvailable: true, priorLocalFailures: 1, taskMarginAllowsCloud: true)
        #expect(complex.decision == "escalatePrivateCloud" && !complex.preferLocalFirst)

        // 3. Cross-harness Dead-End record & search
        struct DEReq: Encodable { let dataDir, scope, title, attemptedApproach, failureSymptom, avoidanceRule: String; let tags: [String] }
        struct DERes: Decodable { let id, scope: String }
        let de: DERes = try CloakFFI.invoke("taskmarket.record_dead_end", params: DEReq(dataDir: dir.path, scope: "solidity-audit", title: "Avoid raw delegatecall", attemptedApproach: "Used raw delegatecall", failureSymptom: "Storage collision", avoidanceRule: "Use explicit storage slots.", tags: ["evm"]))
        #expect(de.id.hasPrefix("de-"))
        struct SearchReq: Encodable { let dataDir, scope, query: String }
        struct SearchRes: Decodable { let knownDeadEnds: [DERes] }
        let found: SearchRes = try CloakFFI.invoke("taskmarket.search_playbooks", params: SearchReq(dataDir: dir.path, scope: "solidity-audit", query: "storage slots"))
        #expect(found.knownDeadEnds.count == 1)
    }
}
