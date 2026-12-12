import CloakChat
import CloakControl
import Foundation
extension Notification.Name { static let cloakTaskmarketProposalQueued = Notification.Name("sh.regents.cloak.taskmarketProposalQueued") }
// MARK: - Typed Taskmarket Domain Enums (write-swift value types)
enum TaskmarketNetwork: UInt64, CaseIterable, Identifiable, Sendable {
    case base = 8453, tempo = 4217, baseSepolia = 84532, tempoModerato = 42431
    var id: UInt64 { rawValue }; var isTestnet: Bool { self == .baseSepolia || self == .tempoModerato }
    var displayLabel: String { switch self { case .base: "Base Mainnet (8453 · Default)"; case .tempo: "Tempo Mainnet (4217 · OUSD MPP)"; case .baseSepolia: "Base Sepolia (84532 · Testnet)"; case .tempoModerato: "Tempo Moderato (42431 · Test MPP)" } }
    var badgeLabel: String { switch self { case .base: "Base Mainnet"; case .tempo: "Tempo"; case .baseSepolia: "Base Sepolia · Testnet"; case .tempoModerato: "Tempo Moderato · Testnet" } }
    var name: String { switch self { case .base: "Base"; case .tempo: "Tempo"; case .baseSepolia: "Base Sepolia"; case .tempoModerato: "Tempo Moderato" } }
    var stableSymbol: String { switch self { case .tempo, .tempoModerato: "OUSD"; case .base, .baseSepolia: "USDC" } }
    static func badge(for chainID: UInt64) -> String { TaskmarketNetwork(rawValue: chainID)?.badgeLabel ?? "Chain \(chainID)" }
}
struct ExistingCloakBaseWallet: Identifiable, Sendable, Equatable { enum Kind: String, Sendable { case venice, surplus, openGradient }; let id, label, address: String; let kind: Kind }
enum TaskmarketTermsPreset: String, CaseIterable, Identifiable, Sendable { case standard, fast, flexible; var id: String { rawValue } }
enum TaskmarketArtifactRole: String, CaseIterable, Identifiable, Sendable { case final, attachment, preview, source; var id: String { rawValue } }
enum TaskmarketGrantExpiryPreset: String, CaseIterable, Identifiable, Sendable { case h24 = "24h", d7 = "7d", d30 = "30d", never = "Never", custom = "Custom"; var id: String { rawValue } }
enum TaskmarketSubTab: String, CaseIterable, Identifiable, Sendable {
    case earn = "Earn", request = "Request", agents = "Agents & Activity", settings = "Wallet & Settings"
    var id: String { rawValue }
}
enum PrivateDepositRailChoice: String, CaseIterable, Identifiable, Sendable {
    case privacyPoolsV2 = "ppv2", railgun = "railgun"; var id: Self { self }
    var title: String { self == .privacyPoolsV2 ? "Privacy Pools v2 (Base)" : "RAILGUN 0zk (Ethereum)" }
    var shortTitle: String { self == .privacyPoolsV2 ? "Privacy Pools v2" : "RAILGUN" }
    var subtitle: String { self == .privacyPoolsV2 ? "Native on Base (USDC / ETH) · per-tx Tor circuit · bulk ASP verification" : "Bridges Base USDC gaslessly to Ethereum over Tor via Relay.link · 0zk pool" }
    private static let prefKey = "sh.regents.cloak.privateDepositRail.v1"
    static var saved: Self { get { UserDefaults.standard.string(forKey: prefKey).flatMap(Self.init(rawValue:)) ?? .privacyPoolsV2 } set { UserDefaults.standard.set(newValue.rawValue, forKey: prefKey) } }
}
enum TaskmarketSheet: Identifiable {
    case approval(TMOp), inspector(TMInspectState), reviewSubmissions, legalConsent, tour, sendToPrivate, recoveryCode(TMRecoveryCodeInfo), withdraw
    var id: String { switch self { case .approval(let op): "approval-\(op.opId)"; case .inspector(let st): "inspector-\(st.id)"; case .reviewSubmissions: "reviewSubmissions"; case .legalConsent: "legalConsent"; case .tour: "tour"; case .sendToPrivate: "sendToPrivate"; case .recoveryCode(let info): "recoveryCode-\(info.chainID)-\(info.address)"; case .withdraw: "withdraw" } }
}
struct TMRecoveryCodeInfo: Sendable, Equatable { let chainID: UInt64; let address: String; let code: String }
/// Encodes Cloak's real user `SpendPolicy` into Rust `cloak_core::spend_guard::SpendPolicy`.
struct TMFFISpendPolicy: Encodable, Sendable {
    let enabled: Bool; let dailyLimitMicroUSD: UInt64; let monthlyLimitMicroUSD: UInt64?; let perCallLimitMicroUSD: UInt64; let allowedNetworks: [String]; let allowedProviders: [String]; let allowedRecipients: [String]
    init(from policy: SpendPolicy) {
        self.enabled = policy.enabled; self.dailyLimitMicroUSD = policy.dailyLimitMicroUSD; self.monthlyLimitMicroUSD = policy.monthlyLimitMicroUSD; self.perCallLimitMicroUSD = policy.perCallLimitMicroUSD
        self.allowedNetworks = policy.allowedNetworks.map(\.rawValue).sorted(); self.allowedProviders = Array(policy.allowedProviders).sorted(); self.allowedRecipients = Array(policy.allowedRecipients).sorted()
    }
}
/// Manual operation choices supporting all live Taskmarket worker & requester lifecycle exits.
enum TaskmarketManualAction: String, CaseIterable, Identifiable, Sendable {
    case claimTask, submitWork
    case acceptSubmission, rejectDelivery
    case rejectSubmission, requestRevision
    case settleTask, refundExpired
    case requesterTimeout, forfeitClaim
    case releaseTask, cancelTask
    case rateTask, declineHire, startReview
    var id: String { rawValue }
    var label: String {
        switch self {
        case .claimTask: "Claim Task"; case .submitWork: "Submit Work"; case .acceptSubmission: "Accept Submission"; case .rejectDelivery: "Reject Delivery (Claim)"; case .rejectSubmission: "Reject Entry (Bounty)"; case .requestRevision: "Request Revision"; case .settleTask: "Settle Lapsed Review"; case .refundExpired: "Refund Expired"
        case .requesterTimeout: "Requester Timeout"; case .forfeitClaim: "Forfeit Expired Claim"; case .releaseTask: "Release Claim"; case .cancelTask: "Cancel Task"; case .rateTask: "Rate Task"; case .declineHire: "Decline Hire"; case .startReview: "Start Review (Legacy)"
        }
    }
    /// Bug 29.4: Builds the exact live OpenAPI JSON request body for each manual action kind.
    func requestBodyJSON(worker: String, note: String) -> String {
        let w = worker.trimmingCharacters(in: .whitespacesAndNewlines), n = note.trimmingCharacters(in: .whitespacesAndNewlines); var obj: [String: Any] = [:]
        switch self {
        case .acceptSubmission: if !w.isEmpty { obj["worker"] = w }
        case .rejectSubmission: if !w.isEmpty { obj["worker"] = w }; if !n.isEmpty { obj["reason"] = n }
        case .rejectDelivery: if !n.isEmpty { obj["reason"] = n }
        case .requestRevision: if !n.isEmpty { obj["feedback"] = n }
        case .rateTask: obj["rating"] = Int(n) ?? 5
        default: break
        }
        guard !obj.isEmpty, let data = try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys]), let json = String(data: data, encoding: .utf8) else { return "{}" }
        return json
    }
}
// MARK: - Taskmarket FFI DTOs
struct TMSpendCorruptState: Codable, Sendable { let quarantinedFile: String?; let reason: String }
struct TMSpendSnapshot: Codable, Sendable { let spentTodayMicroUSD: UInt64?; let reservedMicroUSD: UInt64?; let corruption: TMSpendCorruptState? }
struct TMTaskMarginBudget: Codable, Sendable { let taskId: String; let rewardMicroUsd, maxCloudSpendMicroUsd, spentCloudMicroUsd: UInt64; let harnessId: String? }
struct TMSnapshot: Codable, Sendable {
    let config: TMConfig; let networkGate: TMGate; let capabilities: TMCaps; let walletStatus: TMWalletStatus?; let operations: [TMOp]; let artifacts: [TMArtifact]; let events: [TMEvent]; let queuedNotificationIds: [String]?; let spendSnapshot: TMSpendSnapshot?; let lastSpendPersistenceError: String?; let modelLeaderboard: [TMModelTrack]; let playbookCount: Int; let hasLegalReceipt: Bool?; let taskBudgets: [String: TMTaskMarginBudget]?; let cleanRooms: [TMCleanRoomSummary]?; let holdoutSuites: [TMHoldoutSuiteSummary]?; let loraCandidates: [TMLoraCandidate]?; let promotedAdapters: [TMPromotedAdapter]?; let deadEnds: [TMDeadEnd]?; let scoutAlerts: [TMScoutAlert]?
}
// MARK: - Wave 3: LoRA Flywheel, Anti-Basin Dead-Ends & Cloud Scout DTOs
struct TMPromotedAdapter: Codable, Identifiable, Sendable { let category, baseModelId, adapterId, promotedAt: String; let adapterPath, datasetSha256: String?; let basePassPct, adapterPassPct, baseTps, adapterTps, qualityDeltaPct, speedRatio: Double; var id: String { "\(category)-\(adapterId)" } }
struct TMLoraCandidate: Codable, Identifiable, Sendable { let category, topBaseModel, headline: String; let acceptedCount, threshold: Int; let avgRating: Double; let avgNetProfitMicroUsd: Int64; let readyToTrain: Bool; let promotedAdapter: TMPromotedAdapter?; var id: String { category } }
struct TMLoraFlywheelPrep: Codable, Sendable {
    struct Dataset: Codable, Sendable { let rowCount: Int; let datasetSha256, mlxLoraCommand: String; let outputPath: String? }
    struct RamPlan: Codable, Sendable { let fits, evictResidentChatFirst: Bool; let recommendedRank, recommendedMaxSeqLen: Int; let summary, mlxCommand: String }
    let category, baseModelId, honestNote: String; let appleSiliconHost: Bool; let dataset: Dataset; let ramPlan: RamPlan
}
struct TMPromoteAdapterRes: Codable, Sendable {
    struct Decision: Codable, Sendable { let promoteRecommended: Bool; let qualityDeltaPct, speedRatio: Double; let summary: String }
    let decision: Decision; let promotedAdapter: TMPromotedAdapter?
}
struct TMDeadEnd: Codable, Identifiable, Sendable { let id, scope, title, attemptedApproach, failureSymptom, avoidanceRule, createdAt: String; let tags: [String]; let harnessId, modelId: String? }
struct TMScoutAlert: Codable, Identifiable, Sendable { let alertId, taskId, title, safetyRiskLevel, scoutLabel, scoutReason, createdAt: String; let category, estimatedFit: String?; let netRewardMicroUsd: UInt64; let eligible, verifiedLocally, dismissed: Bool; var id: String { alertId } }
// MARK: - Wave 2: Clean-Room Abstraction & Private Local Holdout DTOs
struct TMCleanRoomAliasEntry: Codable, Identifiable, Sendable { let original, alias, category: String; var id: String { "\(original)->\(alias)" } }
struct TMCleanRoomFileSlice: Codable, Sendable { let fileName, content: String }
struct TMCleanRoomSummary: Codable, Identifiable, Sendable { let cleanRoomId: String; let draftId, taskId: String?; let aliasCount, strippedCommentCount: Int; let createdAt: String; var id: String { cleanRoomId } }
struct TMCleanRoomAbstractResult: Codable, Sendable { let cleanRoomId, abstractedBrief: String; let abstractedFiles: [TMCleanRoomFileSlice]; let aliasCount, replacementsApplied, strippedCommentCount: Int; let aliasPreview: [TMCleanRoomAliasEntry]; let residualDisclosureScan: TMLeakScan; let honestBoundaryNote: String }
struct TMStagedFileDiff: Codable, Identifiable, Sendable { let relativePath, kind, previewDiff: String; let baselineSha256, stagedSha256: String?; var id: String { relativePath } }
struct TMStagedDiffManifest: Codable, Sendable { let sessionId, manifestSha256: String; let changes: [TMStagedFileDiff] }
struct TMStagedApplyOutcome: Codable, Sendable { let appliedPaths, deletedPaths: [String]; let manifestSha256: String }
struct TMCleanRoomDeabstractFile: Codable, Identifiable, Sendable { let fileName, targetRelativePath, deabstractedContent: String; let replacementsRestored: Int; let safety: TMBriefSafety; var id: String { fileName } }
struct TMCleanRoomDeabstractResult: Codable, Sendable { let cleanRoomId: String; let files: [TMCleanRoomDeabstractFile]; let totalRestored: Int; let safetyRiskLevel: String; let safetyReasons: [String]; let stagedSessionId: String?; let stagedDiffManifest: TMStagedDiffManifest?; let untrustedDataWarning: String }
struct TMHoldoutSuiteSummary: Codable, Identifiable, Sendable { let suiteId: String; let draftId, taskId: String?; let checkCount, passThresholdPct: Int; let createdAt: String; var id: String { suiteId } }
struct TMHoldoutCheckResult: Codable, Identifiable, Sendable { let id, label, status, detail: String; let fileName: String?; let weight: Int }
struct TMHoldoutEvalReport: Codable, Sendable { let suiteId: String; let passedCount, failedCount, unsupportedCount, totalCount: Int; let earnedWeight, totalWeight: UInt64; let scorePct, thresholdPct: Int; let passed: Bool; let executionBoundary: String; let results: [TMHoldoutCheckResult] }
struct TMQuarantinedFile: Codable, Identifiable, Sendable { let fileName, actualSha256: String; let sizeBytes: UInt64; let hashMatched: Bool; let checkReport: TMCheckReport; let safety: TMBriefSafety; let previewText: String?; let previewTruncated: Bool; var id: String { "\(fileName)-\(actualSha256)" } }
struct TMQuarantinedReport: Codable, Sendable { let taskId, submissionId, verificationLevel, safetyRiskLevel, untrustedDataWarning: String; let commitmentVerified, allChecksPassed, allHashesMatched: Bool; let safetyReasons: [String]; let files: [TMQuarantinedFile]; let holdoutReport: TMHoldoutEvalReport? }
struct TMTaskRequestDraft: Codable, Sendable { let draftId, draftSha256, publicVisibilityWarning: String; let readyToPropose: Bool; let disclosureScan: TMLeakScan; let cleanRoomId, holdoutSuiteId: String?; let holdoutCheckCount: Int? }
struct TMHoldoutDraftItem: Identifiable, Sendable, Equatable {
    let id: String
    var label, kind, target, expected, maxVal, fileGlob: String
    var weight: Int
    func toWireObject() -> [String: Any] {
        var spec: [String: Any]
        switch kind {
        case "jsonPointerEquals":
            let expVal: Any = (expected.data(using: .utf8).flatMap { try? JSONSerialization.jsonObject(with: $0) }) ?? expected
            spec = ["kind": "jsonPointerEquals", "pointer": target, "expected": expVal]
        case "jsonNumericRange":
            spec = ["kind": "jsonNumericRange", "pointer": target]
            if let lo = Double(expected.trimmingCharacters(in: .whitespaces)), lo.isFinite { spec["min"] = lo }
            if let hi = Double(maxVal.trimmingCharacters(in: .whitespaces)), hi.isFinite { spec["max"] = hi }
        case "csvCellEquals":
            let parts = target.split(separator: ":", maxSplits: 1).map(String.init)
            let row = Int(parts.first ?? "1") ?? 1
            let col = parts.count > 1 ? parts[1] : "0"
            spec = ["kind": "csvCellEquals", "row": max(1, row), "column": col, "expected": expected]
        case "regexMatch":
            spec = ["kind": "regexMatch", "pattern": expected, "mustMatch": true]
        case "exactSha256":
            spec = ["kind": "exactSha256", "expectedSha256": expected]
        default:
            spec = ["kind": "containsText", "needle": expected, "caseSensitive": false, "mustContain": true]
        }
        var out: [String: Any] = ["id": id, "label": label, "weight": max(1, weight), "spec": spec]
        let g = fileGlob.trimmingCharacters(in: .whitespacesAndNewlines)
        if !g.isEmpty { out["fileGlob"] = g }
        return out
    }
}
struct TMWalletStatus: Codable, Sendable {
    let configured, keyStoredInVault, dedicatedTaskmarketWallet: Bool
    let walletAddress: String?
    let secretBacking: String
    let secretBackingOsManaged: Bool?
    var isOsManagedBacking: Bool {
        if let managed = secretBackingOsManaged { return managed }
        return secretBacking == "macOS Keychain" || secretBacking == "Windows DPAPI" || secretBacking == "Linux Secret Service"
    }
}
struct TMConfig: Codable, Sendable { let enabled, paused, requireTor, requireBiometricOnFinancialOps: Bool; let workerPaused, agentRequesterEnabled: Bool?; let maxAgentProposedEscrowMicroUsd: UInt64?; let workerMarginCapBps: UInt16?; let disclosureReviewRule, defaultAgentHarness: String?; let adapter, baseUrl, securityProfile, computePolicy: String; let chainId: UInt64; let torSocksPort: UInt16?; let torSocksUnixPath: String?; let wallet: TMWallet; let grant: TMGrant; let withdrawalPins: [String: TMPin]; let bundledCliPath, bundledCliWalletDir: String? }
struct TMSubmissionSummary: Codable, Identifiable, Sendable { let submissionId, workerAddress, status, rejectedAt, submittedAt: String?; let isRejected: Bool?; let artifactCount: Int?; var id: String { submissionId ?? "\(workerAddress ?? "sub")-\(submittedAt ?? "")" }; var rejected: Bool { isRejected == true || rejectedAt != nil || status == "rejected" } }
struct TMSubmissionsRes: Codable, Sendable { let taskId: String; let count: Int; let submissions: [TMSubmissionSummary] }
struct TMManifestArtifact: Codable, Identifiable, Sendable { let key, fileName, mimeType, role, kind, sha256, keccak256: String?; let sizeBytes: UInt64?; let hasSha256: Bool; var id: String { "\(key ?? "")|\(fileName ?? "")|\(sha256 ?? "")|\(sizeBytes ?? 0)" } }
struct TMSubmissionManifest: Codable, Sendable { let taskId, submissionId: String; let artifacts: [TMManifestArtifact]; let allArtifactsHaveSha256: Bool; let deliverableHash, computedManifestHash, hashFunction, submitTxHash, verificationLevel: String?; let commitmentVerified: Bool? }
struct TMWallet: Codable, Sendable { let walletAddress: String?; let singleAuthoritativeComputer, dedicatedTaskmarketWallet: Bool }
struct TMGrant: Codable, Sendable { let allowedCategories: [String]; let rollingFeeAllowanceMicroUsd, feeSpentMicroUsd: UInt64; let expiresAt: String?; let maxActiveCommitments: Int; let autoPublishArtifacts: Bool? }
struct TMPin: Codable, Sendable { let chainId: UInt64; let pinnedAddress, pinnedAt: String }
struct TMGate: Codable, Sendable { let allowed, requireTor: Bool; let securityProfile, computePolicy: String; let torSocksPort: UInt16?; let torSocksUnixPath: String?; let reason: String? }
struct TMCaps: Codable, Sendable { let browse, prepare, claim, submit, fund, accept, reject, release, stake, paidBid, withdraw: String; let xmtpEnabled: Bool }
struct TMOp: Codable, Identifiable, Sendable {
    let opId, kind, phase, idempotencyKey, approvalSummary, exactEffect: String; let chainId, approvedMaxMicroUsd, escrowMicroUsd, feeCeilingMicroUsd: UInt64; let taskId, workerAddress, submissionId, artifactId, approvedArtifactSha256, requestBodyJson: String?; let paymentTxHash, remoteIntentId, remoteIntentStatus, refundTxHash, userMessage, lastError: String?
    let approvalExpiresAt, inspectedTermsDigest, acceptanceScope, proposedBy, errorClass, financialCertainty: String?; let retryAfterSecs: UInt64?
    let approvedByHuman, biometricVerified: Bool; let paymentOutcome, taskActionOutcome, indexingOutcome, refundOutcome: String; var id: String { opId }
    var createTaskDescriptionPreview: String? {
        guard kind == "createTask", let raw = requestBodyJson, let data = raw.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let desc = obj["description"] as? String, !desc.isEmpty else { return nil }
        return desc
    }
}
struct TMCheckResult: Codable, Identifiable, Sendable { let check, status, detail: String; var id: String { "\(check)-\(detail)" } }
struct TMCheckReport: Codable, Sendable { let passed, hasUnsupported: Bool; let results: [TMCheckResult] }
struct TMCorpusOverlapHit: Codable, Identifiable, Sendable { let sourceLabel: String; let matchedWords: Int; let snippet: String; var id: String { "\(sourceLabel)-\(matchedWords)-\(snippet.prefix(24))" } }
struct TMLeakScan: Codable, Sendable { let passed: Bool; let secretCount, piiCount: Int; let binaryUnscanned: Bool?; let privateTermHits: [String]?; let corpusOverlapHits: [TMCorpusOverlapHit]?; let advisoryDisclaimer: String?; let findings: [String]; var isBinaryUnscanned: Bool { binaryUnscanned == true } }
struct TMMetadataScrubReport: Codable, Sendable { let scrubbed: Bool; let format: String; let removedFields: [String]; let warning: String? }
struct TMArtifact: Codable, Identifiable, Sendable { let artifactId, taskId, fileName, mimeType, role, frozenSha256, verificationLevel: String; let frozenKeccak256: String?; let sizeBytes: UInt64; let checkReport: TMCheckReport; let leakScan: TMLeakScan; let metadataScrubbed: TMMetadataScrubReport?; let uploadedKey: String?; var id: String { artifactId } }
struct TMEvent: Codable, Identifiable, Sendable { let id, kind: String; let taskId, address, createdAt: String?; let chainId: UInt64? }
struct TMVerifyRes: Codable, Sendable { let verified: Bool; let pinnedAddress, reason: String? }
struct TMPollRes: Codable, Sendable { let added: [TMEvent]; let snapshot: TMSnapshot }
struct TMAckNotifsRes: Codable, Sendable { let cleared: Int; let snapshot: TMSnapshot }
struct TMLegalPolicyLink: Codable, Identifiable, Sendable { let key, url: String; let version, sha256: String?; var id: String { key } }
struct TMLegalDocumentSection: Codable, Identifiable, Sendable { let key, title, url, markdown: String; let version, sha256: String?; let sha256Verified: Bool; var id: String { key } }
struct TMCombinedLegalDocument: Codable, Sendable { let bundleVersion, bundleDigest, combinedMarkdown: String; let bundleStatus, effectiveAt, publishedAt, acceptanceStatement: String?; let acceptanceAvailable, enforcementEnabled: Bool; let sections: [TMLegalDocumentSection]; let fromCache, versionChangedSinceCache, enforcementActivatedSinceCache: Bool?; var isDraftNotRequired: Bool { !acceptanceAvailable && !enforcementEnabled } }
struct TMBaseTorTransferReceipt: Codable, Sendable { let txHash, from, to, asset, amountAtomic: String; let chainId: UInt64; let viaTor: Bool; let gasSponsoredBy: String? }
struct TMRelayBasePermitReceipt: Codable, Sendable { let requestId, status, from, to, destinationAsset, amountOutFormatted: String; let destinationChainId, amountInMicroUsd: UInt64; let viaTor: Bool }
struct TMLegalStatus: Codable, Sendable {
    let accepted, hasLocalReceipt: Bool; let walletAddress, currentBundleVersion, currentBundleDigest, localBundleDigest, bundleStatus, acceptanceStatement, cachedBundleVersion: String?; let policies: [TMLegalPolicyLink]; let acceptanceAvailable, enforcementEnabled, versionChanged, enforcementActivated: Bool?
    var isAcceptanceAvailable: Bool { acceptanceAvailable ?? true }; var isEnforcementEnabled: Bool { enforcementEnabled ?? true }; var isDraftNotRequired: Bool { !accepted && !isAcceptanceAvailable && !isEnforcementEnabled }
}
struct TMActionQueueItem: Codable, Identifiable, Sendable { let taskId, command, action, priority, reason: String?; var id: String { "\(taskId ?? "item")-\(command ?? action ?? "")-\(reason ?? "")" } }
struct TMActionQueueRes: Codable, Sendable { let address: String?; let items: [TMActionQueueItem]? }
struct TMDirReq: Encodable, Sendable { let dataDir: String }
struct TMBriefSafety: Codable, Sendable { let flagged: Bool; let riskLevel: String; let reasons: [String] }
struct TMEligibility: Codable, Sendable { let eligible: Bool; let reasons: [String] }
struct TMSettlement: Codable, Sendable { let requester, requesterDisplayName, requesterActorType, rejectOutcome, escrowTxHash: String?; let evaluator, reviewDeadline, decisionDeadline: String?; let reviewWindowSecs, decisionWindowSecs, maxRevisions, rejectFeeBps, releaseGraceBps: UInt64?; let releaseAllowed: Bool?; let webUrl: String }
struct TMRichTaskSummary: Codable, Identifiable, Sendable {
    var network: TaskmarketNetwork? { chainId.flatMap(TaskmarketNetwork.init(rawValue:)) }
    var displayTitle: String { TaskmarketHelpers.nonEmpty(title) ?? TaskmarketHelpers.nonEmpty(referenceCode ?? "") ?? id }
    var isOpenClaim: Bool { mode == "claim" && status == "open" && claimedBy == nil && (expiryRemainingSecs.map { $0 > 0 } ?? true) }
    let id: String; let referenceCode, category, mode, status, phase, claimedBy: String?; let title, descriptionPreview: String; let chainId: UInt64?; let tags: [String]; let rewardMicroUsd, netRewardMicroUsd, platformFeeBps, evaluatorFeeBps: UInt64; let netRewardUnknown: Bool?; let estimatedWorkerUsdBonus, estimatedWorkerDreamsBonus: UInt64
    let hasSponsoredRewards: Bool; let submissionCount, pitchCount, auctionBidCount, awardCount: UInt64; let currentAuctionPrice: UInt64?; let submissionWindowOpen: Bool; let expiryRemainingSecs: Int64?; let eligibility: TMEligibility; let settlement: TMSettlement; let briefSafety: TMBriefSafety
}
/// Keep each task paired with the original brief used to start work.
struct TMTaskListing: Identifiable, Sendable {
    let summary: TMRichTaskSummary
    let rawJSON: String?
    var id: String { summary.id }

    static func decode(_ data: Data) throws -> [Self] {
        struct Page: Decodable { let tasks: [TMRichTaskSummary] }
        let page = try JSONDecoder().decode(Page.self, from: data)
        let raw = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["raw"]
        let wrapper = raw as? [String: Any]
        let rows = raw as? [[String: Any]] ?? wrapper?["tasks"] as? [[String: Any]]
            ?? wrapper?["data"] as? [[String: Any]] ?? wrapper?["items"] as? [[String: Any]] ?? []
        var byID: [String: String] = [:]
        for row in rows {
            if let id = (row["id"] ?? row["taskId"] ?? row["task_id"]) as? String,
               let json = try? JSONSerialization.data(withJSONObject: row, options: [.prettyPrinted, .sortedKeys]) {
                byID[id] = String(decoding: json, as: UTF8.self)
            }
        }
        return page.tasks.map { Self(summary: $0, rawJSON: byID[$0.id]) }
    }
}

struct TMBrowseResult: Sendable {
    let mode, query: String
    let tasks: [TMTaskListing]
    let recommendations: [String: TMModelRec]
}

struct TMTaskCheckSpec: Codable, Identifiable, Sendable {
    let kind: String; let keys, expectedHeaders: [String]?; let minRows, maxRows: Int?; let minBytes, maxBytes: UInt64?; let command: String?; var id: String { "\(kind)-\(command ?? keys?.joined() ?? expectedHeaders?.joined() ?? "")-\(minRows ?? 0)-\(maxBytes ?? 0)" }
    var summaryLine: String {
        switch kind {
        case "jsonRequiredKeys": "JSON required keys: \((keys ?? []).joined(separator: ", "))"; case "csvNormalized": "Normalized CSV (\((expectedHeaders ?? []).joined(separator: ", ")))"
        case "rowCountRange": "Rows: \(TaskmarketHelpers.formatCount(minRows ?? 0))...\(TaskmarketHelpers.formatCount(maxRows ?? 0))"; case "fileSizeBounds": "File size: \(TaskmarketHelpers.formatCount(minBytes ?? 0))...\(TaskmarketHelpers.formatCount(maxBytes ?? 0)) B"; case "commandCheck": "Command (blocked — no host shell): \(command ?? "")"
        default: kind
        }
    }
}
struct TMRichTaskDetail: Decodable, Identifiable, Sendable {
    let summary: TMRichTaskSummary; let description: String; let feedback, metricDescription, metricTarget: String?; let checks: [TMTaskCheckSpec]; let pendingActions: [String]; var id: String { summary.id }
    private enum CodingKeys: String, CodingKey {
        case description, feedback, checks, metricDescription, metricTarget, pendingActions
    }
    init(from decoder: Decoder) throws {
        summary = try TMRichTaskSummary(from: decoder)
        let c = try decoder.container(keyedBy: CodingKeys.self)
        description = try c.decodeIfPresent(String.self, forKey: .description) ?? ""; feedback = try c.decodeIfPresent(String.self, forKey: .feedback)
        checks = try c.decodeIfPresent([TMTaskCheckSpec].self, forKey: .checks) ?? []; metricDescription = try c.decodeIfPresent(String.self, forKey: .metricDescription)
        metricTarget = try c.decodeIfPresent(String.self, forKey: .metricTarget)
        pendingActions = try c.decodeIfPresent([String].self, forKey: .pendingActions) ?? []
    }
}
struct TMWalletBalance: Codable, Sendable { let chainId: UInt64; let walletAddress, nativeSymbol, nativeWei, stableSymbol: String; let stableMicroUsd: UInt64; let rpcError: String? }
struct TMIsolatedWorkspace: Codable, Sendable { let taskId, workspacePath, briefPath, checksPath, promptSeed: String; let playbookHintsPath, envPath: String? }
struct TMModelRec: Codable, Sendable { let category, modelId, rationale: String; let adapterId, missingCapability: String?; let estimatedComputeCostUsd: Double; let estimatedLatencySecs: UInt64; let fitsHardware, installed: Bool }
struct TMPlaybookEntry: Codable, Identifiable, Sendable { let id, taskId, category, modelId, winningNotes, recordedAt: String; let tags: [String]; let adapterId, harnessId: String?; let accepted: Bool; let rating: Int; let netRewardMicroUsd, bonusMicroUsd, cloudSpendMicroUsd, feesMicroUsd, computeSecs: UInt64; let trueNetProfitMicroUsd: Int64 }
struct TMModelTrack: Codable, Identifiable, Sendable { let modelId, category: String; let adapterId, harnessId: String?; let attempts, accepted: UInt64; let acceptRatePct, avgRating, netUsdPerHour: Double; let totalNetProfitMicroUsd: Int64; var id: String { "\(harnessId ?? "")|\(modelId)|\(adapterId ?? "")|\(category)" } }
struct TMMatchPlaybookRes: Codable, Sendable { let matches: [TMPlaybookEntry]; let leaderboard: [TMModelTrack] }
struct TMExportLoraRes: Codable, Sendable { let outputPath: String; let exportedCount: Int }
struct TMRecordOutcomeRes: Codable, Sendable { let entry: TMPlaybookEntry; let leaderboard: [TMModelTrack]; let playbookCount: Int }
struct TMInspectState: Identifiable, Sendable { let detail: TMRichTaskDetail; let rawJSON: String; let recommendation: TMModelRec?; let playbookMatches: [TMPlaybookEntry]; var id: String { detail.id } }
// MARK: - Pure Helpers
enum TaskmarketHelpers {
    static let financialOps: Set<String> = [
        "createTask", "create_task", "claimTask", "claim_task", "submitWork", "submit_work",
        "acceptSubmission", "accept_submission", "acceptSubmissions", "accept_submissions",
        "settleTask", "settle_task", "rejectDelivery", "reject_delivery",
        "rejectSubmission", "reject_submission", "cancelTask", "cancel_task",
        "refundExpired", "refund_expired", "requesterTimeout", "requester_timeout",
        "rateTask", "rate_task", "setWithdrawalAddress", "set_withdrawal_address", "withdraw",
    ]
    static let recoverablePhases: Set<String> = ["challengeRequested", "paymentSigned", "dispatched", "reconciling",]; static let cancelablePhases: Set<String> = ["prepared", "approved", "failed", "challengeRequested",]
    static func isFinancial(_ kind: String) -> Bool { financialOps.contains(kind) }
    static func isRecoverable(_ phase: String) -> Bool { recoverablePhases.contains(phase) }
    static func isCancelable(_ phase: String) -> Bool { cancelablePhases.contains(phase) }
    static func checkSpecJSON(for checkKind: String) -> String {
        switch checkKind {
        case "jsonValid": "[{\"kind\":\"jsonValid\"}]"; case "csvNormalized": "[{\"kind\":\"csvNormalized\",\"expectedHeaders\":[],\"minRows\":1}]"; case "fileSizeBounds": "[{\"kind\":\"fileSizeBounds\",\"minBytes\":1,\"maxBytes\":5242880}]"
        default: "[{\"kind\":\"nonEmptyText\"}]"
        }
    }
    static func extractRecoveryCode(fromExecuteOpData data: Data) -> (code: String, address: String?)? {
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let resp = root["responseJson"] as? [String: Any]
        else { return nil }
        let code = (resp["accountRecoveryCode"] as? String) ?? (resp["recoveryCode"] as? String)
        guard let clean = code?.trimmingCharacters(in: .whitespacesAndNewlines), !clean.isEmpty else { return nil }
        let addr = resp["withdrawalAddress"] as? String; return (clean, addr)
    }
    static func nonEmpty(_ s: String) -> String? { let trimmed = s.trimmingCharacters(in: .whitespacesAndNewlines); return trimmed.isEmpty ? nil : trimmed }
    /// Safe USD decimal parser (never traps `UInt64(Double)` on negative, NaN, Inf, or overflow).
    static func parseMicro(_ s: String) -> UInt64 { ArcUSDC.parseUSD(s)?.microUnits ?? 0 }
    /// Safe positive duration hours -> seconds parser (`60s` min, `87,600h` max; never traps).
    static func parseDurationSeconds(_ hoursText: String) -> UInt64? {
        guard let h = Double(hoursText.trimmingCharacters(in: .whitespacesAndNewlines)), h.isFinite, h > 0, h <= 87_600 else { return nil }
        return max(60, UInt64((h * 3600).rounded()))
    }
    /// Strict HTTPS-only URL validator for untrusted Taskmarket API links before `NSWorkspace.shared.open`.
    static func safeHttpsURL(_ raw: String?) -> URL? {
        guard let raw = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty,
              let url = URL(string: raw),
              url.scheme?.lowercased() == "https",
              let host = url.host, !host.isEmpty
        else { return nil }
        return url
    }
    static func formatCount(_ n: UInt64) -> String { n.formatted(.number.locale(Locale(identifier: "en_US"))) }
    static func formatCount(_ n: Int) -> String { n.formatted(.number.locale(Locale(identifier: "en_US"))) }
    static func formatCompactCount(_ n: UInt64) -> String {
        n < 1_000 ? String(n) : n.formatted(.number.notation(.compactName).precision(.fractionLength(0...1)).locale(Locale(identifier: "en_US")))
    }
    static func formatMicro(_ v: UInt64) -> String {
        if v == 0 { return "$0.00" }
        if v < 100 { return "<$0.0001" }
        let dollars = v / 1_000_000, rem = v % 1_000_000
        let whole = dollars.formatted(.number.locale(Locale(identifier: "en_US")))
        if rem % 10_000 == 0 { return "$\(whole)." + String(format: "%02llu", rem / 10_000) }
        var frac = String(format: "%06llu", rem)
        while frac.count > 2 && frac.last == "0" { frac.removeLast() }
        return "$\(whole).\(frac)"
    }
    static func formatSignedMicro(_ v: Int64) -> String { (v < 0 ? "-" : "") + formatMicro(UInt64(v.magnitude)) }
    static func formatSignedUsdPerHour(_ v: Double) -> String {
        guard v.isFinite else { return "$0.00/hr" }
        let sign = v < 0 ? "-" : ""
        let mag = abs(v).formatted(.number.precision(.fractionLength(2)).locale(Locale(identifier: "en_US")))
        return "\(sign)$\(mag)/hr"
    }
    static func formatWei(_ wei: String) -> String {
        guard let raw = Double(wei), raw.isFinite else { return "0.0000" }
        return (raw / 1e18).formatted(.number.precision(.fractionLength(4)).locale(Locale(identifier: "en_US")))
    }
    static func formatExpiry(_ secs: Int64) -> String { guard secs > 0 else { return "Expired" }; let h = secs / 3600, m = (secs % 3600) / 60; return h >= 24 ? "\(formatCount(UInt64(h / 24)))d \(h % 24)h left" : (h > 0 ? "\(h)h \(m)m left" : "\(max(1, m))m left") }
    static func formatIsoShort(_ iso: String?) -> String {
        guard let raw = iso?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else { return "Never" }
        let frac = ISO8601DateFormatter(); frac.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let plain = ISO8601DateFormatter(); plain.formatOptions = [.withInternetDateTime]
        guard let date = frac.date(from: raw) ?? plain.date(from: raw) else { return raw }
        return date.formatted(.dateTime.month(.abbreviated).day().year().hour().minute().locale(Locale(identifier: "en_US")))
    }
    static func formatReviewWindow(_ secs: UInt64) -> String {
        secs < 3600 ? "\(max(1, (secs + 30) / 60))m" : "\(max(1, (secs + 1800) / 3600))h"
    }
    static func settlementSummaryText(_ s: TMSettlement) -> String {
        var parts: [String] = []
        if let n = nonEmpty(s.requesterDisplayName ?? "") ?? nonEmpty(s.requester ?? "") { parts.append("Req: \(n)") }
        if let rw = s.reviewWindowSecs, rw > 0 { parts.append("Review: \(formatReviewWindow(rw))") }
        if let mr = s.maxRevisions { parts.append("Rev: \(formatCount(mr))") }
        if let rel = s.releaseAllowed { parts.append(rel ? "Release OK" : "No release") }
        if s.evaluator != nil { parts.append("Evaluator") }
        return parts.joined(separator: " · ")
    }
    static func jsonString(_ s: String) -> String { (try? String(data: JSONEncoder().encode(s), encoding: .utf8)) ?? "\"\"" }
}
