#if CLOAK_SHIELDED_WALLET_DEV || DEBUG
import Foundation

public enum PqFramesProfile: String, Codable, Equatable, Sendable {
    case daisugiDemo = "daisugi_demo", eip8141ProofFrame = "eip8141_proof_frame", standardEip1559 = "standard_eip1559"
}

public enum PqFramesFrameMode: String, Codable, Equatable, Sendable {
    case `default` = "Default", verify = "Verify", sender = "Sender", proof = "Proof"
}

public enum PqFramesReceiptStatus: String, Codable, Equatable, Sendable {
    case reverted = "reverted", succeeded = "succeeded", skippedAtomicBatch = "skipped_atomic_batch"
}

public enum PqFramesOutcomeSummary: Equatable, Sendable {
    case allSucceeded(frameCount: Int)
    case partialRevert(succeededIndices: [Int], revertedIndices: [Int], skippedIndices: [Int])
    case allFailed(revertedIndices: [Int], skippedIndices: [Int])

    public var isCleanSuccess: Bool { if case .allSucceeded = self { true } else { false } }

    public var userFacingStatusLine: String {
        switch self {
        case .allSucceeded(let n): "Confirmed: all \(n) EIP-8141 frames succeeded."
        case .partialRevert(let ok, let rev, let skip):
            "PARTIAL REVERT: \(ok.count) frame(s) succeeded, \(rev.count) reverted, \(skip.count) skipped. Do not treat as a clean success."
        case .allFailed(let rev, let skip): "Failed: \(rev.count) frame(s) reverted, \(skip.count) skipped."
        }
    }
}

public enum PqFramesDisclosure {
    public static let honestSecurityLabel = "Experimental post-quantum account signing (disposable software-held devnet keys)"
    public static let pinnedProtocolVersion: UInt32 = 5
    public static let pinnedSignatureBytes: Int = 7_740
    public static let pinnedPublicKeyBytes: Int = 32
    public static let pinnedDaisugiChainId: UInt64 = 701_563_864
    public static let firstUseDeploymentNotice = "Includes automatic first-use smart-account CREATE2 deployment frame before execution."
    public static let atomicBatchNotice = "Atomic batch enabled (EIP-8141 ATOMIC_BATCH_FLAG): if any batched sender frame reverts, subsequent frames in the batch are skipped."
    public static let nonAtomicBatchNotice = "Non-atomic frames: earlier frames can succeed even if a later frame reverts (per-frame receipt status is tracked individually)."
    public static let partialRevertWarning = "One or more EIP-8141 frames reverted or were skipped. Inspect per-frame statuses before retrying."
}

public struct PqFramesCapabilitiesReply: Codable, Equatable, Sendable {
    public let chainId: UInt64
    public let nativeFrames: Bool
    public let allowedFramesProfiles: [PqFramesProfile]
    public let protocolVersion: UInt32
    public let signatureBytes, publicKeyBytes: Int
    public let atomicBatching, firstUseDeployment, sponsorship, poolCompatibility: Bool
    public let honestLabel: String
}

public struct PqFramesFrameSummary: Codable, Equatable, Sendable {
    public let index: Int
    public let mode: PqFramesFrameMode
    public let flags: UInt8
    public let target, valueWei: String
    public let calldataBytes: Int
    public let selectorHex: String?
    public let label: String

    public init(index: Int, mode: PqFramesFrameMode, flags: UInt8, target: String, valueWei: String, calldataBytes: Int, selectorHex: String?, label: String) {
        self.index = index; self.mode = mode; self.flags = flags; self.target = target
        self.valueWei = valueWei; self.calldataBytes = calldataBytes; self.selectorHex = selectorHex; self.label = label
    }
}

public struct PqFramesIntentReviewModel: Codable, Equatable, Sendable {
    public let opId: String
    public let chainId: UInt64
    public let framesProfile: PqFramesProfile
    public let protocolVersion: UInt32
    public let routingAddress, authorizedPqPubkeyHex, authorizedPqPubkeyFingerprint: String
    public let accountDeployed, includesFirstUseDeployment: Bool
    public let nonce: UInt64
    public let atomicBatch: Bool
    public let feePayer: String
    public let maxFeePerGasWei, maxPriorityFeePerGasWei, estimatedFeeCeilingWei: UInt64
    public let frameSummaries: [PqFramesFrameSummary]
    public let sigHashHex, approvedIntentSha256, honestLabel: String

    public init(
        opId: String, chainId: UInt64, framesProfile: PqFramesProfile, protocolVersion: UInt32,
        routingAddress: String, authorizedPqPubkeyHex: String, authorizedPqPubkeyFingerprint: String,
        accountDeployed: Bool, includesFirstUseDeployment: Bool, nonce: UInt64, atomicBatch: Bool,
        feePayer: String, maxFeePerGasWei: UInt64, maxPriorityFeePerGasWei: UInt64, estimatedFeeCeilingWei: UInt64,
        frameSummaries: [PqFramesFrameSummary], sigHashHex: String, approvedIntentSha256: String, honestLabel: String
    ) {
        self.opId = opId; self.chainId = chainId; self.framesProfile = framesProfile; self.protocolVersion = protocolVersion
        self.routingAddress = routingAddress; self.authorizedPqPubkeyHex = authorizedPqPubkeyHex
        self.authorizedPqPubkeyFingerprint = authorizedPqPubkeyFingerprint; self.accountDeployed = accountDeployed
        self.includesFirstUseDeployment = includesFirstUseDeployment; self.nonce = nonce; self.atomicBatch = atomicBatch
        self.feePayer = feePayer; self.maxFeePerGasWei = maxFeePerGasWei
        self.maxPriorityFeePerGasWei = maxPriorityFeePerGasWei; self.estimatedFeeCeilingWei = estimatedFeeCeilingWei
        self.frameSummaries = frameSummaries; self.sigHashHex = sigHashHex
        self.approvedIntentSha256 = approvedIntentSha256; self.honestLabel = honestLabel
    }

    public var senderFrames: [PqFramesFrameSummary] { frameSummaries.filter { $0.mode == .sender } }
    public var batchingDisclosure: String { atomicBatch ? PqFramesDisclosure.atomicBatchNotice : PqFramesDisclosure.nonAtomicBatchNotice }
}

public struct PqFramesPreflightDecision: Equatable, Sendable {
    public let isAllowed: Bool
    public let blockCode: String?
    public let disclosures: [String]
}

public enum PqFramesClientPolicy {
    public static let blockedMainnetAndPublicTestnetChainIds: Set<UInt64> = [1, 8_453, 11_155_111]

    public static func evaluatePlanForSigning(
        plan: PqFramesIntentReviewModel, ownerAuthenticated: Bool, reviewedIntentSha256: String, reviewedSenderFrameCount: Int
    ) -> PqFramesPreflightDecision {
        func block(_ code: String) -> PqFramesPreflightDecision { .init(isAllowed: false, blockCode: code, disclosures: []) }
        if (plan.framesProfile == .daisugiDemo || plan.framesProfile == .eip8141ProofFrame), blockedMainnetAndPublicTestnetChainIds.contains(plan.chainId) {
            return block("frames_profile_not_activated")
        }
        guard plan.chainId == PqFramesDisclosure.pinnedDaisugiChainId, plan.framesProfile == .daisugiDemo else { return block("frames_profile_chain_mismatch") }
        guard plan.protocolVersion == PqFramesDisclosure.pinnedProtocolVersion else { return block("pq_signer_protocol_mismatch") }
        guard ownerAuthenticated else { return block("frames_owner_auth_required") }
        guard !plan.senderFrames.isEmpty, reviewedSenderFrameCount == plan.senderFrames.count else { return block("frames_incomplete_intent_review") }
        guard reviewedIntentSha256 == plan.approvedIntentSha256, !plan.approvedIntentSha256.isEmpty else { return block("pq_intent_changed_review_required") }
        var disclosures = [PqFramesDisclosure.honestSecurityLabel, plan.batchingDisclosure]
        if plan.includesFirstUseDeployment { disclosures.append(PqFramesDisclosure.firstUseDeploymentNotice) }
        return .init(isAllowed: true, blockCode: nil, disclosures: disclosures)
    }

    public static func summarizeReceipts(_ statuses: [PqFramesReceiptStatus]) -> PqFramesOutcomeSummary? {
        guard !statuses.isEmpty else { return nil }
        var ok: [Int] = [], rev: [Int] = [], skip: [Int] = []
        for (i, st) in statuses.enumerated() {
            switch st { case .succeeded: ok.append(i); case .reverted: rev.append(i); case .skippedAtomicBatch: skip.append(i) }
        }
        if rev.isEmpty && skip.isEmpty { return .allSucceeded(frameCount: statuses.count) }
        return ok.isEmpty ? .allFailed(revertedIndices: rev, skippedIndices: skip) : .partialRevert(succeededIndices: ok, revertedIndices: rev, skippedIndices: skip)
    }
}
#endif
