import AppKit
import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import Foundation
import LocalAuthentication
import Observation
import UniformTypeIdentifiers
/// Dedicated cooperative actor running synchronous Rust FFI off the `@MainActor` while inheriting caller cancellation.
private actor TaskmarketFFIExecutor {
    func run<T: Sendable>(_ work: @Sendable () throws -> T) throws -> T {
        try Task.checkCancellation()
        return try work()
    }
}

/// `@MainActor @Observable` state owner for native macOS Taskmarket.
/// Replaces 38 loose `@State` properties, enforces single-sheet exclusivity, passes Cloak's real
/// `SpendPolicy` + live `supervisor.torSocket` into Rust, and eliminates all `Task.sleep` sheet races.
@MainActor
@Observable
final class TaskmarketStore {
    let settings: AppSettings; let supervisor: Supervisor
    private let ffi = TaskmarketFFIExecutor()
    // Core snapshot & status
    var snap: TMSnapshot?; var walletBalance: TMWalletBalance?; var legalStatus: TMLegalStatus?; var actionQueue: [TMActionQueueItem] = []; var notice: String?; var errorText: String?; var activeSheet: TaskmarketSheet?; var selectedSubTab: TaskmarketSubTab = .earn
    // Counter-based busy flag avoids concurrent async tasks stomping a single Bool
    private var inFlightCount = 0
    private var lastSyncedGrantCategories: String?
    private var lastSyncedFeeCapUSD: String?
    var isBusy: Bool { inFlightCount > 0 }
    // Wallet & connection form inputs
    var torPortText = ""; var showImportWallet = false; var importKeyHex = ""; var cliPathText = ""; var cliWalletDirText = ""
    // Grants & withdrawal pin inputs
    var feeCapUSD = "0.50"; var grantCategoriesText = "data-cleaning, json-extraction, csv-normalization, text-summary"; var grantExpiryPreset: TaskmarketGrantExpiryPreset = .h24; var grantExpiryHours = "24"; var pinAddressText = ""; var pinVerifyNote: String?; var withdrawAmountUSD = "1.00"; var legalHumanConfirmed = false; var recoverySavedAcknowledged = false
    // Browse & recommendations
    var browseModeFilter = "claim"; var browseSearchQuery = ""; var browseTasks: [TMRichTaskSummary] = []; var browseRawById: [String: String] = [:]; var recommendations: [String: TMModelRec] = [:]
    // Post task draft
    var postDescription = ""; var postRewardUSD = "1.00"; var postFeeUSD = "0.05"; var postDurationHours = "24"; var postTags = "data-cleaning, json-extraction"; var postChain: TaskmarketNetwork = .baseSepolia; var postMode = "claim"; var postTermsPreset: TaskmarketTermsPreset = .standard
    // Review submissions draft
    var reviewTaskID = ""; var reviewSubmissions: [TMSubmissionSummary] = []; var selectedSubmission: TMSubmissionSummary?; var reviewedManifest: TMSubmissionManifest?; var reviewEscrowUSD = "1.00"; var reviewFeeUSD = "0.05"; var reviewFeedback = ""
    // Manual operation & artifact staging draft
    var manualAction: TaskmarketManualAction = .claimTask; var actionTaskID = ""; var actionWorker = ""; var actionNote = ""; var actionArtifactID = ""; var actionEscrowUSD = "0.00"; var actionFeeUSD = "0.05"; var stageTaskID = ""; var stageCheckKind = "nonEmptyText"; var stageRole: TaskmarketArtifactRole = .final
    // Playbook outcome draft
    var outcomeTaskID = ""; var outcomeCategory = "json-extraction"; var outcomeTags = ""; var outcomeModelID = "inkling-mini-ora-2.6bpw"; var outcomeAdapterID = ""; var outcomeAccepted = true; var outcomeRating = "90"; var outcomeNetUSD = "1.00"; var outcomeBonusUSD = "0.00"; var outcomeCloudUSD = "0.00"; var outcomeFeesUSD = "0.02"; var outcomeSecs = "60"; var outcomeNotes = ""
    init(settings: AppSettings, supervisor: Supervisor) { self.settings = settings; self.supervisor = supervisor; if let cur = settings.answerModel, !cur.isEmpty { self.outcomeModelID = cur } }
    // Derived state
    var dataDir: String { Launch.layout.support.path }; var hostRamGiB: UInt64 { max(1, UInt64(ProcessInfo.processInfo.physicalMemory / (1024 * 1024 * 1024))) }; var installedModelIDs: [String] { (AppDelegate.current?.downloads ?? []).filter { $0.state == .installed }.map(\.model.name) }; var interruptedOps: [TMOp] { (snap?.operations ?? []).filter { TaskmarketHelpers.isRecoverable($0.phase) } }; var pendingApprovals: [TMOp] { (snap?.operations ?? []).filter { $0.phase == "prepared" } }
    var vaultWalletSealed: Bool { snap?.walletStatus?.keyStoredInVault == true }; var walletAddr: String? { snap?.walletStatus?.walletAddress ?? snap?.config.wallet.walletAddress }; var activeChainID: UInt64 { snap?.config.chainId ?? TaskmarketNetwork.baseSepolia.rawValue }; var activePin: TMPin? { snap?.config.withdrawalPins[String(activeChainID)] }
    var isLegalAcceptanceError: Bool {
        if (snap?.operations ?? []).first?.errorClass == "legalAcceptanceRequired" { return true }
        guard let err = errorText else { return false }
        return err.localizedCaseInsensitiveContains("LEGAL_ACCEPTANCE_REQUIRED") || err.localizedCaseInsensitiveContains("legal_acceptance_required")
    }
    var hasCorruptSpendLedger: Bool { snap?.lastSpendPersistenceError != nil || snap?.spendSnapshot?.corruption != nil }
    var agentMcpEndpoint: String { "http://127.0.0.1:\(settings.doorPort)/v1/context/mcp" }
    var agentMcpConfigJSON: String {
        """
        {
          "mcpServers": {
            "cloak-taskmarket": {
              "type": "http",
              "url": "\(agentMcpEndpoint)",
              "headers": { "Authorization": "Bearer <YOUR_CLOAK_APP_KEY>" }
            }
          }
        }
        """
    }
    var agentCliQuickstart: String {
        "cloak taskmarket status\ncloak taskmarket browse\ncloak taskmarket workspace --task-id <TASK_ID>\ncloak taskmarket stage --task-id <TASK_ID> --file ./out.csv\ncloak taskmarket propose --kind submitWork --task-id <TASK_ID> --artifact-id <ARTIFACT_ID>"
    }
    // MARK: - Sync & Config
    /// Bug 29.2: Syncs BOTH `settings.securityProfile` AND live `supervisor.torSocket` (`torSocksUnixPath`)!
    func syncProfileAndLoad() async {
        let dir = dataDir; let profile = settings.securityProfile.rawValue; let port = UInt16(torPortText.trimmingCharacters(in: .whitespaces)); let torUnix = supervisor.torSocket
        await runFFI {
            struct P: Encodable { let dataDir, securityProfile: String; let torSocksPort: UInt16?; let torSocksUnixPath: String? }
            return try CloakFFI.invoke("taskmarket.update_config", params: P(dataDir: dir, securityProfile: profile, torSocksPort: port, torSocksUnixPath: torUnix)) as TMSnapshot
        } onSuccess: { s in
            applySnapshot(s)
            if s.networkGate.allowed, walletAddr != nil { await refreshWalletBalance() }
        }
    }
    @discardableResult
    func patchConfig(
        enabled: Bool? = nil,
        paused: Bool? = nil,
        adapter: String? = nil,
        chainId: UInt64? = nil,
        requireTor: Bool? = nil,
        torSocksPort: UInt16?? = nil,
        torSocksUnixPath: String?? = nil,
        requireBiometricOnFinancialOps: Bool? = nil,
        walletAddress: String? = nil,
        bundledCliPath: String? = nil,
        bundledCliWalletDir: String? = nil
    ) async -> Bool {
        let dir = dataDir; var ok = false
        await runFFI {
            struct P: Encodable { let dataDir: String; let enabled, paused, requireTor, requireBiometricOnFinancialOps: Bool?; let adapter, walletAddress, bundledCliPath, bundledCliWalletDir: String?; let chainId: UInt64?; let torSocksPort: UInt16??; let torSocksUnixPath: String?? }
            return try CloakFFI.invoke(
                "taskmarket.update_config",
                params: P(dataDir: dir, enabled: enabled, paused: paused, requireTor: requireTor, requireBiometricOnFinancialOps: requireBiometricOnFinancialOps, adapter: adapter, walletAddress: walletAddress, bundledCliPath: bundledCliPath, bundledCliWalletDir: bundledCliWalletDir, chainId: chainId, torSocksPort: torSocksPort, torSocksUnixPath: torSocksUnixPath)
            ) as TMSnapshot
        } onSuccess: { s in
            applySnapshot(s)
            notice = "Saved Taskmarket configuration."; ok = true
        }
        return ok
    }
    private func applySnapshot(_ s: TMSnapshot) {
        let prevChain = snap?.config.chainId, prevProfile = snap?.config.securityProfile; snap = s
        if let p = s.config.torSocksPort { torPortText = String(p) }
        cliPathText = s.config.bundledCliPath ?? ""; cliWalletDirText = s.config.bundledCliWalletDir ?? ""
        let incomingFee = String(format: "%.2f", Double(s.config.grant.rollingFeeAllowanceMicroUsd) / 1_000_000)
        if lastSyncedFeeCapUSD == nil || feeCapUSD == lastSyncedFeeCapUSD { feeCapUSD = incomingFee }
        lastSyncedFeeCapUSD = incomingFee
        let incomingCats = s.config.grant.allowedCategories.sorted().joined(separator: ", ")
        if lastSyncedGrantCategories == nil || grantCategoriesText == lastSyncedGrantCategories { grantCategoriesText = incomingCats }
        lastSyncedGrantCategories = incomingCats
        // Hydrate grant expiry preset/hours from persisted expiresAt so saving feeCap never silently resets expiry.
        if let expISO = s.config.grant.expiresAt, let expDate = ISO8601DateFormatter().date(from: expISO) {
            let remHrs = max(1, Int((expDate.timeIntervalSinceNow / 3600).rounded()))
            if abs(remHrs - 24) <= 1 { grantExpiryPreset = .h24; grantExpiryHours = "24" }
            else if abs(remHrs - 168) <= 2 { grantExpiryPreset = .d7; grantExpiryHours = "168" }
            else if abs(remHrs - 720) <= 6 { grantExpiryPreset = .d30; grantExpiryHours = "720" }
            else { grantExpiryPreset = .custom; grantExpiryHours = String(remHrs) }
        } else {
            grantExpiryPreset = .never; grantExpiryHours = "24"
        }
        // Reset pin text & stale chain/profile-bound browse lists when chain or profile changes.
        if prevChain != s.config.chainId || prevProfile != s.config.securityProfile {
            if prevChain != nil || prevProfile != nil { browseTasks = []; browseRawById = [:]; recommendations = [:]; actionQueue = [] }
            pinAddressText = s.config.withdrawalPins[String(s.config.chainId)]?.pinnedAddress ?? ""; pinVerifyNote = nil
        }
    }
    // MARK: - Wallet, Legal & Withdrawal Pin
    func refreshWalletBalance() async {
        guard let addr = walletAddr, !addr.isEmpty else { return }
        let dir = dataDir, cid = activeChainID
        await runFFI {
            struct P: Encodable { let dataDir: String; let chainId: UInt64; let walletAddress: String }
            return try CloakFFI.invoke("taskmarket.wallet_balance", params: P(dataDir: dir, chainId: cid, walletAddress: addr)) as TMWalletBalance
        } onSuccess: { walletBalance = $0 }
    }
    func createDedicatedWallet() async {
        let dir = dataDir
        await runFFI { let st: TMWalletStatus = try CloakFFI.invoke("taskmarket.create_wallet", params: TMDirReq(dataDir: dir)); let s: TMSnapshot = try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)); return (st, s) } onSuccess: { st, s in
            applySnapshot(s)
            notice = "Vault-sealed wallet ready: \(st.walletAddress ?? "") (\(st.secretBacking))."
            if s.networkGate.allowed { await refreshWalletBalance() }
        }
    }
    func importDedicatedWallet() async {
        let key = importKeyHex.trimmingCharacters(in: .whitespacesAndNewlines)
        importKeyHex = ""
        guard !key.isEmpty else { return }
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir, privateKeyHex: String }
            let st: TMWalletStatus = try CloakFFI.invoke("taskmarket.import_wallet", params: P(dataDir: dir, privateKeyHex: key)); let s: TMSnapshot = try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)); return (st, s)
        } onSuccess: { st, s in
            applySnapshot(s)
            showImportWallet = false; notice = "Sealed imported wallet \(st.walletAddress ?? "") in vault (\(st.secretBacking))."
            if s.networkGate.allowed { await refreshWalletBalance() }
        }
    }
    func openLegalConsent() { legalHumanConfirmed = false; activeSheet = .legalConsent; Task { await loadLegalStatus() } }
    func loadLegalStatus() async { let dir = dataDir; await runFFI { try CloakFFI.invoke("taskmarket.legal_status", params: TMDirReq(dataDir: dir)) as TMLegalStatus } onSuccess: { legalStatus = $0 } }
    func acceptLegalBundle() async {
        guard legalHumanConfirmed else { return }
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir: String; let confirmedByHuman: Bool }
            let st: TMLegalStatus = try CloakFFI.invoke("taskmarket.legal_accept", params: P(dataDir: dir, confirmedByHuman: true)); let s: TMSnapshot = try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)); return (st, s)
        } onSuccess: { st, s in
            legalStatus = st; applySnapshot(s)
            activeSheet = nil; notice = "Accepted Taskmarket legal terms & sealed receipt."
        }
    }
    func pinWithdrawal(chainID: UInt64) async {
        let dir = dataDir, addr = pinAddressText.trimmingCharacters(in: .whitespaces)
        await runFFI {
            struct P: Encodable { let dataDir, address: String; let chainId: UInt64 }
            let _: TMPin = try CloakFFI.invoke("taskmarket.pin_withdrawal", params: P(dataDir: dir, address: addr, chainId: chainID)); return try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot
        } onSuccess: {
            applySnapshot($0)
            notice = "Pinned withdrawal address locally for chain \(chainID)."
        }
    }
    /// Bug 21: ALWAYS passes `serverReported: nil` so Rust queries the live Taskmarket server!
    func verifyWithdrawalAgainstServer(chainID: UInt64) async {
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir: String; let chainId: UInt64 }
            return try CloakFFI.invoke("taskmarket.verify_withdrawal", params: P(dataDir: dir, chainId: chainID)) as TMVerifyRes
        } onSuccess: {
            pinVerifyNote = $0.verified ? "Verified against live server & local pin: \($0.pinnedAddress ?? "")" : "Server pin mismatch: \($0.reason ?? "unverified")"
        }
    }
    func resetCorruptSpendLedger() async { let dir = dataDir; await runFFI { try CloakFFI.invoke("taskmarket.reset_corrupt_spend_ledger", params: TMDirReq(dataDir: dir)) as TMSnapshot } onSuccess: { applySnapshot($0); notice = "Reset corrupt spend ledger quarantine." } }
    // MARK: - Grants
    func saveGrant() async {
        let expiresISO: String?
        switch grantExpiryPreset {
        case .never: expiresISO = nil
        case .h24: expiresISO = ISO8601DateFormatter().string(from: Date.now.addingTimeInterval(24 * 3600))
        case .d7: expiresISO = ISO8601DateFormatter().string(from: Date.now.addingTimeInterval(168 * 3600))
        case .d30: expiresISO = ISO8601DateFormatter().string(from: Date.now.addingTimeInterval(720 * 3600))
        case .custom:
            guard let secs = TaskmarketHelpers.parseDurationSeconds(grantExpiryHours) else {
                errorText = "Enter valid custom grant expiry hours (e.g. 24)."
                return
            }
            expiresISO = ISO8601DateFormatter().string(from: Date.now.addingTimeInterval(Double(secs)))
        }
        let cats = grantCategoriesText.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        lastSyncedGrantCategories = nil; lastSyncedFeeCapUSD = nil
        await updateGrant(allowedCategories: cats.isEmpty ? nil : cats, feeMicro: TaskmarketHelpers.parseMicro(feeCapUSD), expiresAt: expiresISO, clearExpiry: grantExpiryPreset == .never)
    }
    func updateGrant(allowedCategories: [String]? = nil, feeMicro: UInt64? = nil, expiresAt: String? = nil, clearExpiry: Bool = false, maxCommitments: Int? = nil) async {
        let dir = dataDir
        let expiryParam: String?? = clearExpiry ? .some(nil) : (expiresAt != nil ? .some(expiresAt) : nil)
        await runFFI {
            struct P: Encodable { let dataDir: String; let allowedCategories: [String]?; let rollingFeeAllowanceMicroUsd: UInt64?; let expiresAt: String??; let maxActiveCommitments: Int? }
            return try CloakFFI.invoke("taskmarket.update_grant", params: P(dataDir: dir, allowedCategories: allowedCategories, rollingFeeAllowanceMicroUsd: feeMicro, expiresAt: expiryParam, maxActiveCommitments: maxCommitments)) as TMSnapshot
        } onSuccess: {
            applySnapshot($0)
            notice = "Updated Taskmarket device grant."
        }
    }
    // MARK: - Browse, Inspect, Submissions, Post & Stage
    func browsePublicTasks() async {
        let dir = dataDir, cid = activeChainID, mode = browseModeFilter, query = browseSearchQuery.trimmingCharacters(in: .whitespacesAndNewlines), ram = hostRamGiB, installed = installedModelIDs
        let modePart = mode.isEmpty ? "" : ",\"mode\":\(TaskmarketHelpers.jsonString(mode))"
        let queryPart = query.isEmpty ? "" : ",\"q\":\(TaskmarketHelpers.jsonString(query))"
        let raw = "{\"dataDir\":\(TaskmarketHelpers.jsonString(dir)),\"filter\":{\"chainId\":\(cid),\"status\":\"open\"\(modePart)\(queryPart),\"limit\":50}}"
        await runFFI { () -> ([TMRichTaskSummary], [String: String], [String: TMModelRec]) in
            let data = try CloakFFI.invokeRawJSONData("taskmarket.browse_tasks", rawParamsJSON: raw)
            struct BrowseOut: Decodable { let tasks: [TMRichTaskSummary] }
            let decoded = try JSONDecoder().decode(BrowseOut.self, from: data); var rawMap: [String: String] = [:]
            if let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
                let rawRoot = root["raw"]; let rawList = (rawRoot as? [[String: Any]])
                    ?? ((rawRoot as? [String: Any])?["tasks"] as? [[String: Any]])
                    ?? ((rawRoot as? [String: Any])?["data"] as? [[String: Any]])
                    ?? ((rawRoot as? [String: Any])?["items"] as? [[String: Any]]) ?? []
                for item in rawList {
                    if let id = (item["id"] as? String) ?? (item["taskId"] as? String) ?? (item["task_id"] as? String),
                       let jd = try? JSONSerialization.data(withJSONObject: item, options: [.prettyPrinted, .sortedKeys]),
                       let js = String(data: jd, encoding: .utf8) { rawMap[id] = js }
                }
            }
            struct RecP: Encodable { let dataDir: String; let rawTask: CloakFFIRawValue; let hostRamGib: UInt64; let installedModels: [String] }
            var recs: [String: TMModelRec] = [:]
            for t in decoded.tasks.prefix(12) {
                if Task.isCancelled { break }
                let rj = rawMap[t.id] ?? ((try? String(data: JSONEncoder().encode(t), encoding: .utf8)) ?? "{}")
                if let r: TMModelRec = try? CloakFFI.invoke("taskmarket.recommend_model", params: RecP(dataDir: dir, rawTask: CloakFFIRawValue(rj), hostRamGib: ram, installedModels: installed)) { recs[t.id] = r }
            }
            return (decoded.tasks, rawMap, recs)
        } onSuccess: { tasks, rawMap, recs in
            browseTasks = tasks; browseRawById = rawMap; recommendations = recs; notice = "Loaded \(TaskmarketHelpers.formatCount(tasks.count)) public \(tasks.count == 1 ? "task" : "tasks")."
        }
    }
    func inspectTask(_ taskID: String) async {
        let dir = dataDir, ram = hostRamGiB, installed = installedModelIDs; let req = "{\"dataDir\":\(TaskmarketHelpers.jsonString(dir)),\"taskId\":\(TaskmarketHelpers.jsonString(taskID))}"
        await runFFI { () -> TMInspectState in
            let data = try CloakFFI.invokeRawJSONData("taskmarket.get_task", rawParamsJSON: req); let detail = try JSONDecoder().decode(TMRichTaskDetail.self, from: data)
            let pretty = (try? JSONSerialization.jsonObject(with: data)).flatMap { try? JSONSerialization.data(withJSONObject: $0, options: [.prettyPrinted, .sortedKeys]) }.flatMap { String(data: $0, encoding: .utf8) } ?? String(decoding: data, as: UTF8.self)
            struct RecP: Encodable { let dataDir: String; let rawTask: CloakFFIRawValue; let hostRamGib: UInt64; let installedModels: [String] }
            let rec: TMModelRec? = try? CloakFFI.invoke("taskmarket.recommend_model", params: RecP(dataDir: dir, rawTask: CloakFFIRawValue(pretty), hostRamGib: ram, installedModels: installed))
            struct MatchP: Encodable { let dataDir, category: String; let tags: [String]; let limit: Int }
            let matched: TMMatchPlaybookRes? = try? CloakFFI.invoke("taskmarket.match_playbook", params: MatchP(dataDir: dir, category: detail.summary.category ?? "general", tags: detail.summary.tags, limit: 3)); return TMInspectState(detail: detail, rawJSON: pretty, recommendation: rec, playbookMatches: matched?.matches ?? [])
        } onSuccess: { activeSheet = .inspector($0) }
    }
    func workInIsolatedChat(taskID: String, rawJSON: String?) async {
        let dir = dataDir
        await runFFI {
            if let rawJSON {
                struct P: Encodable { let dataDir: String; let rawTask: CloakFFIRawValue }
                return try CloakFFI.invoke("taskmarket.create_isolated_workspace", params: P(dataDir: dir, rawTask: CloakFFIRawValue(rawJSON))) as TMIsolatedWorkspace
            } else {
                struct P: Encodable { let dataDir, taskId: String }
                return try CloakFFI.invoke("taskmarket.create_isolated_workspace", params: P(dataDir: dir, taskId: taskID)) as TMIsolatedWorkspace
            }
        } onSuccess: { ws in
            activeSheet = nil; notice = "Prepared isolated workspace at \(ws.workspacePath)."; AppDelegate.current?.openLocalChatWithDraft(ws.promptSeed)
        }
    }
    func openPostTaskSheet() { postChain = TaskmarketNetwork(rawValue: activeChainID) ?? .baseSepolia; activeSheet = .postTask }
    /// Bug 29.1 & 29.3: Validates preset (`standard | fast | flexible`), safe duration & reward, awaits chain switch error-checked.
    func submitPostTaskDraft() async {
        let rewardMicro = TaskmarketHelpers.parseMicro(postRewardUSD); let feeMicro = TaskmarketHelpers.parseMicro(postFeeUSD)
        guard let durSecs = TaskmarketHelpers.parseDurationSeconds(postDurationHours) else { errorText = "Enter a valid positive duration in hours (e.g. 24)."; return }
        let tags = postTags.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        let desc = postDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !desc.isEmpty, rewardMicro > 0 else { errorText = "Enter a task description and a positive reward amount."; return }
        if activeChainID != postChain.rawValue { guard await patchConfig(chainId: postChain.rawValue) else { return } }
        struct Body: Encodable { let description, reward, mode, termsPreset: String; let duration, chainId: UInt64; let tags: [String] }
        let payload = Body(description: desc, reward: String(rewardMicro), mode: postMode, termsPreset: postTermsPreset.rawValue, duration: durSecs, chainId: postChain.rawValue, tags: tags.isEmpty ? ["general"] : tags); let bodyJSON = (try? String(data: JSONEncoder().encode(payload), encoding: .utf8)) ?? "{}"
        await prepareOp(kind: "createTask", taskID: nil, worker: nil, submissionID: nil, artifactID: nil, bodyJSON: bodyJSON, escrowMicro: rewardMicro, feeMicro: feeMicro)
    }
    func openReviewSubmissions(taskID: String, rewardMicro: UInt64?) {
        reviewTaskID = taskID; reviewSubmissions = []; selectedSubmission = nil; reviewedManifest = nil; reviewFeedback = ""
        if let r = rewardMicro, r > 0 { reviewEscrowUSD = String(format: "%.2f", Double(r) / 1_000_000) }
        activeSheet = .reviewSubmissions
        if !taskID.trimmingCharacters(in: .whitespaces).isEmpty { Task { await loadSubmissions() } }
    }
    func loadSubmissions() async {
        let dir = dataDir, tid = reviewTaskID.trimmingCharacters(in: .whitespaces)
        guard !tid.isEmpty else { return }
        await runFFI {
            struct P: Encodable { let dataDir, taskId: String }
            return try CloakFFI.invoke("taskmarket.list_submissions", params: P(dataDir: dir, taskId: tid)) as TMSubmissionsRes
        } onSuccess: { res in
            reviewSubmissions = res.submissions; selectedSubmission = res.submissions.first; reviewedManifest = nil
            if let sid = res.submissions.first?.submissionId { await loadSubmissionManifest(taskID: tid, submissionID: sid) }
        }
    }
    func loadSubmissionManifest(taskID: String, submissionID: String) async {
        let dir = dataDir, tid = taskID.trimmingCharacters(in: .whitespaces)
        await runFFI {
            struct P: Encodable { let dataDir, taskId, submissionId: String }
            return try CloakFFI.invoke("taskmarket.get_submission_manifest", params: P(dataDir: dir, taskId: tid, submissionId: submissionID)) as TMSubmissionManifest
        } onSuccess: { reviewedManifest = $0 }
    }
    func pickAndStageArtifact() async {
        NSApp.activate(ignoringOtherApps: true)
        let panel = NSOpenPanel()
        panel.canChooseFiles = true; panel.allowsMultipleSelection = false
        let response: NSApplication.ModalResponse = if let win = NSApp.keyWindow { await panel.beginSheetModal(for: win) } else { await panel.begin() }
        guard response == .OK, let url = panel.url else { return }
        let checkJSON = TaskmarketHelpers.checkSpecJSON(for: stageCheckKind); let mime = UTType(filenameExtension: url.pathExtension)?.preferredMIMEType ?? "application/octet-stream"; let dir = dataDir, tid = stageTaskID.trimmingCharacters(in: .whitespaces); let src = url.path, name = url.lastPathComponent, role = stageRole.rawValue
        await runFFI {
            struct P: Encodable { let dataDir, taskId, sourcePath, fileName, mimeType, role: String; let checks: CloakFFIRawValue }
            let _: TMArtifact = try CloakFFI.invoke("taskmarket.stage_and_check_artifact", params: P(dataDir: dir, taskId: tid, sourcePath: src, fileName: name, mimeType: mime, role: role, checks: CloakFFIRawValue(checkJSON))); return try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot
        } onSuccess: {
            applySnapshot($0)
            notice = "Staged, checked, and leak-scanned \(name) (role: \(role))."
        }
    }
    // MARK: - Operations (Prepare, Approve, Execute with real SpendPolicy, Cancel, Reconcile)
    func prepareOp(
        kind: String,
        taskID: String?,
        worker: String?,
        submissionID: String? = nil,
        artifactID: String?,
        bodyJSON: String,
        escrowMicro: UInt64,
        feeMicro: UInt64
    ) async {
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir, kind: String; let taskId, workerAddress, submissionId, artifactId: String?; let body: CloakFFIRawValue; let escrowMicroUsd, feeCeilingMicroUsd: UInt64 }
            let op: TMOp = try CloakFFI.invoke("taskmarket.prepare_op", params: P(dataDir: dir, kind: kind, taskId: taskID, workerAddress: worker, submissionId: submissionID, artifactId: artifactID, body: CloakFFIRawValue(bodyJSON), escrowMicroUsd: escrowMicro, feeCeilingMicroUsd: feeMicro))
            let s: TMSnapshot = try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)); return (op, s)
        } onSuccess: { op, s in
            applySnapshot(s)
            activeSheet = .approval(op)
        }
    }
    func approveOp(_ op: TMOp, executeAfter: Bool) async -> Bool {
        guard op.phase == "prepared" else { errorText = "Operation \(op.opId.prefix(8)) is already \(op.phase)."; return false }
        var biometricVerified = false
        if (snap?.config.requireBiometricOnFinancialOps ?? true) && TaskmarketHelpers.isFinancial(op.kind) {
            do { guard try await LAContext().evaluatePolicy(.deviceOwnerAuthentication, localizedReason: "Approve Taskmarket financial action: \(op.exactEffect)") else { errorText = "Biometric authentication did not succeed — action was NOT approved."; return false }; biometricVerified = true } catch {
                errorText = "Biometric / password authentication cancelled or failed (\(error.localizedDescription)) — action was NOT approved."; return false
            }
        }
        let dir = dataDir, opID = op.opId, artID = op.artifactId, bio = biometricVerified; var succeeded = false
        await runFFI {
            struct P: Encodable { let dataDir, opId: String; let artifactId: String?; let biometricVerified: Bool }
            let _: TMOp = try CloakFFI.invoke("taskmarket.approve_op", params: P(dataDir: dir, opId: opID, artifactId: artID, biometricVerified: bio)); return try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot
        } onSuccess: { s in
            applySnapshot(s)
            notice = "Approved action \(opID.prefix(8))."; succeeded = true
            if executeAfter { await executeOp(opID) } else { activeSheet = nil }
        }
        return succeeded
    }
    /// Passes Cloak's shared SpendPolicy aligned against the main Door/QuickBar ledger (no duplicate daily/monthly cap).
    func executeOp(_ opID: String) async {
        guard vaultWalletSealed else { errorText = "No vault-sealed Taskmarket wallet yet. Click \"Create Dedicated Wallet\" at the top of Taskmarket first."; return }
        var effectivePolicy = AppSettings.spendPolicy(in: .standard)
        if effectivePolicy.enabled, let door = AppDelegate.current?.door {
            await door.refreshSpendSnapshot(); let shared = door.spendSnapshot
            if shared.corruption != nil { errorText = "Blocked by Cloak Spend Guardrails: shared spending ledger could not be verified. Recover it in Connected Apps first."; return }
            let (tSum, tOv) = shared.spentTodayMicroUSD.addingReportingOverflow(shared.reservedMicroUSD); let otherToday = tOv ? UInt64.max : tSum
            effectivePolicy.dailyLimitMicroUSD = effectivePolicy.dailyLimitMicroUSD > otherToday ? effectivePolicy.dailyLimitMicroUSD - otherToday : 0
            if let mLim = effectivePolicy.monthlyLimitMicroUSD {
                let (mSum, mOv) = shared.spentThisMonthMicroUSD.addingReportingOverflow(shared.reservedThisMonthMicroUSD); let otherMonth = mOv ? UInt64.max : mSum
                effectivePolicy.monthlyLimitMicroUSD = mLim > otherMonth ? mLim - otherMonth : 0
            }
        }
        let dir = dataDir; let spendPolicy = TMFFISpendPolicy(from: effectivePolicy); let fallbackPin = pinAddressText
        await runFFI { () -> (TMOp, Data, TMSnapshot) in
            struct P: Encodable { let dataDir, opId: String; let spendPolicy: TMFFISpendPolicy }
            let encoded = try JSONEncoder().encode(P(dataDir: dir, opId: opID, spendPolicy: spendPolicy)); let rawParams = String(decoding: encoded, as: UTF8.self); let opData = try CloakFFI.invokeRawJSONData("taskmarket.execute_op", rawParamsJSON: rawParams); let op = try JSONDecoder().decode(TMOp.self, from: opData)
            let s: TMSnapshot = try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)); return (op, opData, s)
        } onSuccess: { op, opData, s in
            applySnapshot(s)
            notice = "Executed action \(opID.prefix(8)) (\(op.phase))."; if op.kind == "setWithdrawalAddress",
               let rec = TaskmarketHelpers.extractRecoveryCode(fromExecuteOpData: opData) { recoverySavedAcknowledged = false; activeSheet = .recoveryCode(TMRecoveryCodeInfo(chainID: op.chainId, address: rec.address ?? fallbackPin, code: rec.code)) } else { activeSheet = nil }
        }
    }
    func retryOp(_ opID: String) async {
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir, opId: String }
            let _: TMOp = try CloakFFI.invoke("taskmarket.retry_op", params: P(dataDir: dir, opId: opID)); return try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot
        } onSuccess: {
            applySnapshot($0)
            notice = "Reconciled action \(opID.prefix(8)) via GET /api/intents & frozen idempotency key."
        }
    }
    func cancelOp(_ opID: String) async {
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir, opId: String }
            let _: TMOp = try CloakFFI.invoke("taskmarket.cancel_op", params: P(dataDir: dir, opId: opID)); return try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot
        } onSuccess: {
            applySnapshot($0)
            notice = "Cancelled operation \(opID.prefix(8))."
        }
    }
    // MARK: - Events, Action Queue & Playbook
    func pollEvents() async {
        let dir = dataDir; let tids = Array(Set((snap?.operations ?? []).compactMap(\.taskId)))
        await runFFI {
            struct P: Encodable { let dataDir: String; let trackedTaskIds: [String] }
            return try CloakFFI.invoke("taskmarket.poll_events", params: P(dataDir: dir, trackedTaskIds: tids)) as TMPollRes
        } onSuccess: {
            applySnapshot($0.snapshot)
            notice = "Polled HTTP event feed: \($0.added.count) new event(s)."
        }
    }
    func ackNotifications() async {
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir: String; let ids: [String] }
            return try CloakFFI.invoke("taskmarket.ack_notifications", params: P(dataDir: dir, ids: [])) as TMAckNotifsRes
        } onSuccess: {
            applySnapshot($0.snapshot)
            notice = "Cleared \($0.cleared) queued notification(s)."
        }
    }
    func loadActionQueue() async {
        let dir = dataDir
        await runFFI {
            struct P: Encodable { let dataDir: String; let limit: UInt32 }
            return try CloakFFI.invoke("taskmarket.action_queue", params: P(dataDir: dir, limit: 20)) as TMActionQueueRes
        } onSuccess: {
            actionQueue = $0.items ?? []; notice = "Loaded \(actionQueue.count) action-queue item(s)."
        }
    }
    func recordOutcome() async {
        let dir = dataDir; let tags = outcomeTags.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        let tid = outcomeTaskID.trimmingCharacters(in: .whitespaces), cat = outcomeCategory.trimmingCharacters(in: .whitespaces); let mid = outcomeModelID.trimmingCharacters(in: .whitespaces), adp = TaskmarketHelpers.nonEmpty(outcomeAdapterID)
        let acc = outcomeAccepted, rating = min(100, max(0, Int(outcomeRating) ?? 0)); let net = TaskmarketHelpers.parseMicro(outcomeNetUSD), bonus = TaskmarketHelpers.parseMicro(outcomeBonusUSD)
        let cloud = TaskmarketHelpers.parseMicro(outcomeCloudUSD), fees = TaskmarketHelpers.parseMicro(outcomeFeesUSD); let secs = UInt64(outcomeSecs.trimmingCharacters(in: .whitespaces)) ?? 0, notes = outcomeNotes
        await runFFI {
            struct P: Encodable { let dataDir, taskId, category, modelId, winningNotes: String; let tags: [String]; let adapterId: String?; let accepted: Bool; let rating: Int; let netRewardMicroUsd, bonusMicroUsd, cloudSpendMicroUsd, feesMicroUsd, computeSecs: UInt64 }
            let _: TMRecordOutcomeRes = try CloakFFI.invoke("taskmarket.record_outcome", params: P(dataDir: dir, taskId: tid, category: cat, modelId: mid, winningNotes: notes, tags: tags, adapterId: adp, accepted: acc, rating: rating, netRewardMicroUsd: net, bonusMicroUsd: bonus, cloudSpendMicroUsd: cloud, feesMicroUsd: fees, computeSecs: secs))
            return try CloakFFI.invoke("taskmarket.snapshot", params: TMDirReq(dataDir: dir)) as TMSnapshot
        } onSuccess: {
            applySnapshot($0)
            outcomeTaskID = ""; outcomeNotes = ""; notice = "Recorded outcome in local Taskmarket playbook."
        }
    }
    func exportLoraJSONL() async {
        NSApp.activate(ignoringOtherApps: true)
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "taskmarket-lora-training.jsonl"; panel.allowedContentTypes = [.plainText]
        let response: NSApplication.ModalResponse = if let win = NSApp.keyWindow { await panel.beginSheetModal(for: win) } else { await panel.begin() }
        guard response == .OK, let url = panel.url else { return }
        let dir = dataDir, outPath = url.path
        await runFFI {
            struct P: Encodable { let dataDir, outputPath: String }
            return try CloakFFI.invoke("taskmarket.export_lora_jsonl", params: P(dataDir: dir, outputPath: outPath)) as TMExportLoraRes
        } onSuccess: { notice = "Exported \(TaskmarketHelpers.formatCount($0.exportedCount)) LoRA training \($0.exportedCount == 1 ? "row" : "rows") to \($0.outputPath)." }
    }
    func copyToPasteboard(_ text: String, label: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        notice = label
    }
    // MARK: - FFI Runner (structured cooperative concurrency via dedicated executor actor)
    private func runFFI<T: Sendable>(_ work: @escaping @Sendable () throws -> T, onSuccess: @MainActor (T) async -> Void) async {
        inFlightCount += 1; errorText = nil; defer { inFlightCount = max(0, inFlightCount - 1) }
        do {
            let result = try await ffi.run(work)
            guard !Task.isCancelled else { return }
            await onSuccess(result)
        } catch is CancellationError {
            return
        } catch {
            errorText = error.localizedDescription
        }
    }
}
