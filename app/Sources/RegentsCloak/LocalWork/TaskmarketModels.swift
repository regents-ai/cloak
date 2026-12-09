import CloakChat
import CloakControl
import Foundation

// MARK: - Typed Taskmarket Domain Enums (write-swift value types)

enum TaskmarketNetwork: UInt64, CaseIterable, Identifiable, Sendable {
    case baseSepolia = 84532
    case base = 8453
    case tempo = 4217
    case tempoModerato = 42431

    var id: UInt64 { rawValue }

    var displayLabel: String {
        switch self {
        case .baseSepolia: "Base Sepolia (84532 · Test Default)"
        case .base: "Base (8453)"
        case .tempo: "Tempo (4217 · OUSD MPP)"
        case .tempoModerato: "Tempo Moderato (42431 · Test MPP)"
        }
    }

    var badgeLabel: String {
        switch self {
        case .baseSepolia: "Base Sepolia (84532)"
        case .base: "Base (8453)"
        case .tempo: "Tempo (4217)"
        case .tempoModerato: "Tempo Moderato (42431)"
        }
    }

    var stableSymbol: String {
        switch self {
        case .tempo, .tempoModerato: "OUSD"
        case .base, .baseSepolia: "USDC"
        }
    }

    static func badge(for chainID: UInt64) -> String {
        TaskmarketNetwork(rawValue: chainID)?.badgeLabel ?? "Chain \(chainID)"
    }
}

/// Live OpenAPI `POST /tasks` terms presets (`standard | fast | flexible`; never `"strict"`).
enum TaskmarketTermsPreset: String, CaseIterable, Identifiable, Sendable {
    case standard
    case fast
    case flexible

    var id: String { rawValue }
}

/// Live OpenAPI artifact role enum (`final | attachment | preview | source`).
enum TaskmarketArtifactRole: String, CaseIterable, Identifiable, Sendable {
    case final
    case attachment
    case preview
    case source

    var id: String { rawValue }
}

/// Mutually exclusive modal sheet state — eliminates overlapping `.sheet` modifiers & 60ms sleep hacks.
enum TaskmarketSheet: Identifiable {
    case approval(TMOp)
    case inspector(TMInspectState)
    case postTask
    case reviewSubmissions
    case legalConsent
    case recoveryCode(TMRecoveryCodeInfo)
    case withdraw

    var id: String {
        switch self {
        case .approval(let op): "approval-\(op.opId)"
        case .inspector(let st): "inspector-\(st.id)"
        case .postTask: "postTask"
        case .reviewSubmissions: "reviewSubmissions"
        case .legalConsent: "legalConsent"
        case .recoveryCode(let info): "recoveryCode-\(info.chainID)-\(info.address)"
        case .withdraw: "withdraw"
        }
    }
}

struct TMRecoveryCodeInfo: Sendable, Equatable {
    let chainID: UInt64
    let address: String
    let code: String
}

/// Encodes Cloak's real user `SpendPolicy` into Rust `cloak_core::spend_guard::SpendPolicy`.
struct TMFFISpendPolicy: Encodable, Sendable {
    let enabled: Bool
    let dailyLimitMicroUSD: UInt64
    let monthlyLimitMicroUSD: UInt64?
    let perCallLimitMicroUSD: UInt64
    let allowedNetworks: [String]
    let allowedProviders: [String]
    let allowedRecipients: [String]

    init(from policy: SpendPolicy) {
        self.enabled = policy.enabled
        self.dailyLimitMicroUSD = policy.dailyLimitMicroUSD
        self.monthlyLimitMicroUSD = policy.monthlyLimitMicroUSD
        self.perCallLimitMicroUSD = policy.perCallLimitMicroUSD
        self.allowedNetworks = policy.allowedNetworks.map(\.rawValue).sorted()
        self.allowedProviders = Array(policy.allowedProviders).sorted()
        self.allowedRecipients = Array(policy.allowedRecipients).sorted()
    }
}

/// Manual operation choices supporting all live Taskmarket worker & requester lifecycle exits.
enum TaskmarketManualAction: String, CaseIterable, Identifiable, Sendable {
    case claimTask
    case submitWork
    case acceptSubmission
    case rejectDelivery
    case rejectSubmission
    case requestRevision
    case settleTask
    case refundExpired
    case requesterTimeout
    case forfeitClaim
    case releaseTask
    case cancelTask
    case rateTask
    case declineHire
    case startReview

    var id: String { rawValue }

    var label: String {
        switch self {
        case .claimTask: "Claim Task"
        case .submitWork: "Submit Work"
        case .acceptSubmission: "Accept Submission"
        case .rejectDelivery: "Reject Delivery (Claim)"
        case .rejectSubmission: "Reject Entry (Bounty)"
        case .requestRevision: "Request Revision"
        case .settleTask: "Settle Lapsed Review"
        case .refundExpired: "Refund Expired"
        case .requesterTimeout: "Requester Timeout"
        case .forfeitClaim: "Forfeit Expired Claim"
        case .releaseTask: "Release Claim"
        case .cancelTask: "Cancel Task"
        case .rateTask: "Rate Task"
        case .declineHire: "Decline Hire"
        case .startReview: "Start Review (Legacy)"
        }
    }

    /// Bug 29.4: Builds the exact live OpenAPI JSON request body for each manual action kind.
    func requestBodyJSON(worker: String, note: String) -> String {
        let trimmedWorker = worker.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedNote = note.trimmingCharacters(in: .whitespacesAndNewlines)
        var obj: [String: Any] = [:]
        switch self {
        case .acceptSubmission:
            if !trimmedWorker.isEmpty { obj["worker"] = trimmedWorker }
        case .rejectSubmission:
            if !trimmedWorker.isEmpty { obj["worker"] = trimmedWorker }
            if !trimmedNote.isEmpty { obj["reason"] = trimmedNote }
        case .rejectDelivery:
            if !trimmedNote.isEmpty { obj["reason"] = trimmedNote }
        case .requestRevision:
            if !trimmedNote.isEmpty { obj["feedback"] = trimmedNote }
        case .rateTask:
            obj["rating"] = Int(trimmedNote) ?? 5
        case .claimTask, .submitWork, .settleTask, .refundExpired, .requesterTimeout,
             .forfeitClaim, .releaseTask, .cancelTask, .declineHire, .startReview:
            break
        }
        guard !obj.isEmpty,
              let data = try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys]),
              let json = String(data: data, encoding: .utf8)
        else { return "{}" }
        return json
    }
}

// MARK: - Taskmarket FFI DTOs

struct TMSpendCorruptState: Codable, Sendable {
    let quarantinedFile: String?
    let reason: String
}

struct TMSpendSnapshot: Codable, Sendable {
    let spentTodayMicroUSD: UInt64?
    let reservedMicroUSD: UInt64?
    let corruption: TMSpendCorruptState?
}

struct TMSnapshot: Codable, Sendable {
    let config: TMConfig
    let networkGate: TMGate
    let capabilities: TMCaps
    let walletStatus: TMWalletStatus?
    let operations: [TMOp]
    let artifacts: [TMArtifact]
    let events: [TMEvent]
    let queuedNotificationIds: [String]?
    let spendSnapshot: TMSpendSnapshot?
    let lastSpendPersistenceError: String?
    let modelLeaderboard: [TMModelTrack]
    let playbookCount: Int
    let hasLegalReceipt: Bool?
}

struct TMWalletStatus: Codable, Sendable {
    let configured, keyStoredInVault, dedicatedTaskmarketWallet: Bool
    let walletAddress: String?
    let secretBacking: String
}

struct TMConfig: Codable, Sendable {
    let enabled, paused, requireTor, requireBiometricOnFinancialOps: Bool
    let adapter, baseUrl, securityProfile, computePolicy: String
    let chainId: UInt64
    let torSocksPort: UInt16?
    let torSocksUnixPath: String?
    let wallet: TMWallet
    let grant: TMGrant
    let withdrawalPins: [String: TMPin]
    let bundledCliPath, bundledCliWalletDir: String?
}

struct TMSubmissionSummary: Codable, Identifiable, Sendable {
    let submissionId, workerAddress, status, rejectedAt, submittedAt: String?
    let isRejected: Bool?
    let artifactCount: Int?
    var id: String { submissionId ?? "\(workerAddress ?? "sub")-\(submittedAt ?? "")" }
    var rejected: Bool { isRejected == true || rejectedAt != nil || status == "rejected" }
}

struct TMSubmissionsRes: Codable, Sendable {
    let taskId: String
    let count: Int
    let submissions: [TMSubmissionSummary]
}

struct TMManifestArtifact: Codable, Identifiable, Sendable {
    let key, fileName, mimeType, role, kind, sha256, keccak256: String?
    let sizeBytes: UInt64?
    let hasSha256: Bool
    var id: String { key ?? fileName ?? sha256 ?? "art" }
}

struct TMSubmissionManifest: Codable, Sendable {
    let taskId, submissionId: String
    let artifacts: [TMManifestArtifact]
    let allArtifactsHaveSha256: Bool
    let deliverableHash, computedManifestHash, hashFunction, submitTxHash, verificationLevel: String?
    let commitmentVerified: Bool?
}

struct TMWallet: Codable, Sendable {
    let walletAddress: String?
    let singleAuthoritativeComputer, dedicatedTaskmarketWallet: Bool
}

struct TMGrant: Codable, Sendable {
    let allowedCategories: [String]
    let rollingFeeAllowanceMicroUsd, feeSpentMicroUsd: UInt64
    let expiresAt: String?
    let maxActiveCommitments: Int
}

struct TMPin: Codable, Sendable {
    let chainId: UInt64
    let pinnedAddress, pinnedAt: String
}

struct TMGate: Codable, Sendable {
    let allowed, requireTor: Bool
    let securityProfile, computePolicy: String
    let torSocksPort: UInt16?
    let torSocksUnixPath: String?
    let reason: String?
}

struct TMCaps: Codable, Sendable {
    let browse, prepare, claim, submit, fund, accept, reject, release, stake, paidBid, withdraw: String
    let xmtpEnabled: Bool
}

struct TMOp: Codable, Identifiable, Sendable {
    let opId, kind, phase, idempotencyKey, approvalSummary, exactEffect: String
    let chainId, approvedMaxMicroUsd, escrowMicroUsd, feeCeilingMicroUsd: UInt64
    let taskId, workerAddress, submissionId, artifactId, approvedArtifactSha256: String?
    let paymentTxHash, remoteIntentId, remoteIntentStatus, refundTxHash, userMessage, lastError: String?
    let approvedByHuman, biometricVerified: Bool
    let paymentOutcome, taskActionOutcome, indexingOutcome, refundOutcome: String
    var id: String { opId }
}

struct TMCheckResult: Codable, Identifiable, Sendable {
    let check, status, detail: String
    var id: String { "\(check)-\(detail)" }
}

struct TMCheckReport: Codable, Sendable {
    let passed, hasUnsupported: Bool
    let results: [TMCheckResult]
}

struct TMLeakScan: Codable, Sendable {
    let passed: Bool
    let secretCount, piiCount: Int
    let binaryUnscanned: Bool?
    let findings: [String]
    var isBinaryUnscanned: Bool { binaryUnscanned == true }
}

struct TMArtifact: Codable, Identifiable, Sendable {
    let artifactId, taskId, fileName, mimeType, role, frozenSha256, verificationLevel: String
    let frozenKeccak256: String?
    let sizeBytes: UInt64
    let checkReport: TMCheckReport
    let leakScan: TMLeakScan
    let uploadedKey: String?
    var id: String { artifactId }
}

struct TMEvent: Codable, Identifiable, Sendable {
    let id, kind: String
    let taskId, address, createdAt: String?
    let chainId: UInt64?
}

struct TMVerifyRes: Codable, Sendable {
    let verified: Bool
    let pinnedAddress, reason: String?
}

struct TMPollRes: Codable, Sendable {
    let added: [TMEvent]
    let snapshot: TMSnapshot
}

struct TMAckNotifsRes: Codable, Sendable {
    let cleared: Int
    let snapshot: TMSnapshot
}

struct TMLegalPolicyLink: Codable, Identifiable, Sendable {
    let key, url: String
    let version, sha256: String?
    var id: String { key }
}

struct TMLegalStatus: Codable, Sendable {
    let accepted, hasLocalReceipt: Bool
    let walletAddress, currentBundleVersion, currentBundleDigest, localBundleDigest: String?
    let policies: [TMLegalPolicyLink]
}

struct TMActionQueueItem: Codable, Identifiable, Sendable {
    let taskId, command, action, priority, reason: String?
    var id: String { "\(taskId ?? "item")-\(command ?? action ?? "")-\(reason ?? "")" }
}

struct TMActionQueueRes: Codable, Sendable {
    let address: String?
    let items: [TMActionQueueItem]?
}

struct TMDirReq: Encodable, Sendable { let dataDir: String }

struct TMBriefSafety: Codable, Sendable {
    let flagged: Bool
    let riskLevel: String
    let reasons: [String]
}

struct TMEligibility: Codable, Sendable {
    let eligible: Bool
    let reasons: [String]
}

struct TMSettlement: Codable, Sendable {
    let requester, requesterDisplayName, requesterActorType, rejectOutcome, escrowTxHash: String?
    let evaluator, reviewDeadline, decisionDeadline: String?
    let reviewWindowSecs, decisionWindowSecs, maxRevisions, rejectFeeBps, releaseGraceBps: UInt64?
    let releaseAllowed: Bool?
    let webUrl: String
}

struct TMRichTaskSummary: Codable, Identifiable, Sendable {
    let id: String
    let referenceCode, category, mode, status, phase, claimedBy: String?
    let title, descriptionPreview: String
    let chainId: UInt64?
    let tags: [String]
    let rewardMicroUsd, netRewardMicroUsd, platformFeeBps, evaluatorFeeBps: UInt64
    let netRewardUnknown: Bool?
    let estimatedWorkerUsdBonus, estimatedWorkerDreamsBonus: UInt64
    let hasSponsoredRewards: Bool
    let submissionCount, pitchCount, auctionBidCount, awardCount: UInt64
    let currentAuctionPrice: UInt64?
    let submissionWindowOpen: Bool
    let expiryRemainingSecs: Int64?
    let eligibility: TMEligibility
    let settlement: TMSettlement
    let briefSafety: TMBriefSafety
}

struct TMTaskCheckSpec: Codable, Identifiable, Sendable {
    let kind: String
    let keys, expectedHeaders: [String]?
    let minRows, maxRows: Int?
    let minBytes, maxBytes: UInt64?
    let command: String?
    var id: String { "\(kind)-\(command ?? keys?.joined() ?? expectedHeaders?.joined() ?? "")-\(minRows ?? 0)-\(maxBytes ?? 0)" }
    var summaryLine: String {
        switch kind {
        case "jsonRequiredKeys": "JSON required keys: \((keys ?? []).joined(separator: ", "))"
        case "csvNormalized": "Normalized CSV (\((expectedHeaders ?? []).joined(separator: ", ")))"
        case "rowCountRange": "Rows: \(minRows ?? 0)...\(maxRows ?? 0)"
        case "fileSizeBounds": "File size: \(minBytes ?? 0)...\(maxBytes ?? 0) B"
        case "commandCheck": "Command (blocked — no host shell): \(command ?? "")"
        default: kind
        }
    }
}

struct TMRichTaskDetail: Decodable, Identifiable, Sendable {
    let summary: TMRichTaskSummary
    let description: String
    let feedback, metricDescription, metricTarget: String?
    let checks: [TMTaskCheckSpec]
    let pendingActions: [String]
    var id: String { summary.id }

    private enum CodingKeys: String, CodingKey {
        case description, feedback, checks, metricDescription, metricTarget, pendingActions
    }

    init(from decoder: Decoder) throws {
        summary = try TMRichTaskSummary(from: decoder)
        let c = try decoder.container(keyedBy: CodingKeys.self)
        description = try c.decodeIfPresent(String.self, forKey: .description) ?? ""
        feedback = try c.decodeIfPresent(String.self, forKey: .feedback)
        checks = try c.decodeIfPresent([TMTaskCheckSpec].self, forKey: .checks) ?? []
        metricDescription = try c.decodeIfPresent(String.self, forKey: .metricDescription)
        metricTarget = try c.decodeIfPresent(String.self, forKey: .metricTarget)
        pendingActions = try c.decodeIfPresent([String].self, forKey: .pendingActions) ?? []
    }
}

struct TMWalletBalance: Codable, Sendable {
    let chainId: UInt64
    let walletAddress, nativeSymbol, nativeWei, stableSymbol: String
    let stableMicroUsd: UInt64
    let rpcError: String?
}

struct TMIsolatedWorkspace: Codable, Sendable {
    let taskId, workspacePath, briefPath, checksPath, promptSeed: String
}

struct TMModelRec: Codable, Sendable {
    let category, modelId, rationale: String
    let adapterId, missingCapability: String?
    let estimatedComputeCostUsd: Double
    let estimatedLatencySecs: UInt64
    let fitsHardware, installed: Bool
}

struct TMPlaybookEntry: Codable, Identifiable, Sendable {
    let id, taskId, category, modelId, winningNotes, recordedAt: String
    let tags: [String]
    let adapterId: String?
    let accepted: Bool
    let rating: Int
    let netRewardMicroUsd, bonusMicroUsd, cloudSpendMicroUsd, feesMicroUsd, computeSecs: UInt64
    let trueNetProfitMicroUsd: Int64
}

struct TMModelTrack: Codable, Identifiable, Sendable {
    let modelId, category: String
    let adapterId: String?
    let attempts, accepted: UInt64
    let acceptRatePct, avgRating, netUsdPerHour: Double
    let totalNetProfitMicroUsd: Int64
    var id: String { "\(modelId)|\(adapterId ?? "")|\(category)" }
}

struct TMMatchPlaybookRes: Codable, Sendable {
    let matches: [TMPlaybookEntry]
    let leaderboard: [TMModelTrack]
}

struct TMExportLoraRes: Codable, Sendable {
    let outputPath: String
    let exportedCount: Int
}

struct TMRecordOutcomeRes: Codable, Sendable {
    let entry: TMPlaybookEntry
    let leaderboard: [TMModelTrack]
    let playbookCount: Int
}

struct TMInspectState: Identifiable, Sendable {
    let detail: TMRichTaskDetail
    let rawJSON: String
    let recommendation: TMModelRec?
    let playbookMatches: [TMPlaybookEntry]
    var id: String { detail.id }
}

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

    static let recoverablePhases: Set<String> = [
        "challengeRequested", "paymentSigned", "dispatched", "reconciling",
    ]

    static let cancelablePhases: Set<String> = [
        "prepared", "approved", "failed", "challengeRequested",
    ]

    static func isFinancial(_ kind: String) -> Bool { financialOps.contains(kind) }
    static func isRecoverable(_ phase: String) -> Bool { recoverablePhases.contains(phase) }
    static func isCancelable(_ phase: String) -> Bool { cancelablePhases.contains(phase) }

    static func checkSpecJSON(for checkKind: String) -> String {
        switch checkKind {
        case "jsonValid": "[{\"kind\":\"jsonValid\"}]"
        case "csvNormalized": "[{\"kind\":\"csvNormalized\",\"expectedHeaders\":[],\"minRows\":1}]"
        case "fileSizeBounds": "[{\"kind\":\"fileSizeBounds\",\"minBytes\":1,\"maxBytes\":5242880}]"
        default: "[{\"kind\":\"nonEmptyText\"}]"
        }
    }

    static func extractRecoveryCode(fromExecuteOpData data: Data) -> (code: String, address: String?)? {
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let resp = root["responseJson"] as? [String: Any]
        else { return nil }
        let code = (resp["accountRecoveryCode"] as? String) ?? (resp["recoveryCode"] as? String)
        guard let clean = code?.trimmingCharacters(in: .whitespacesAndNewlines), !clean.isEmpty else { return nil }
        let addr = resp["withdrawalAddress"] as? String
        return (clean, addr)
    }

    static func nonEmpty(_ s: String) -> String? {
        let trimmed = s.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    static func parseMicro(_ s: String) -> UInt64 {
        UInt64(((Double(s.trimmingCharacters(in: .whitespaces)) ?? 0) * 1_000_000).rounded())
    }

    static func formatMicro(_ v: UInt64) -> String { ArcUSDC(microUnits: v).formattedUSD }

    static func formatSignedMicro(_ v: Int64) -> String {
        (v < 0 ? "-" : "") + ArcUSDC(microUnits: UInt64(v.magnitude)).formattedUSD
    }

    static func formatWei(_ wei: String) -> String {
        String(format: "%.4f", (Double(wei) ?? 0) / 1e18)
    }

    static func formatExpiry(_ secs: Int64) -> String {
        guard secs > 0 else { return "Expired" }
        let h = secs / 3600, m = (secs % 3600) / 60
        return h >= 24 ? "\(h / 24)d \(h % 24)h left" : (h > 0 ? "\(h)h \(m)m left" : "\(max(1, m))m left")
    }

    static func settlementSummaryText(_ s: TMSettlement) -> String {
        var parts: [String] = []
        if let n = s.requesterDisplayName ?? s.requester { parts.append("Req: \(n.prefix(14))") }
        if let rw = s.reviewWindowSecs { parts.append("Review: \(max(1, rw / 3600))h") }
        if let mr = s.maxRevisions { parts.append("Rev: \(mr)") }
        if let rel = s.releaseAllowed { parts.append(rel ? "Release OK" : "No release") }
        if s.evaluator != nil { parts.append("Evaluator") }
        return parts.joined(separator: " · ")
    }

    static func jsonString(_ s: String) -> String {
        (try? String(data: JSONEncoder().encode(s), encoding: .utf8)) ?? "\"\""
    }

    static func encodePrettyJSON<T: Encodable>(_ value: T) -> String {
        let enc = JSONEncoder()
        enc.outputFormatting = [.prettyPrinted, .sortedKeys]
        return (try? String(data: enc.encode(value), encoding: .utf8)) ?? "{}"
    }
}
