#if CLOAK_SHIELDED_WALLET_DEV || DEBUG
import Foundation

// MARK: - Dev-Only Experimental PQ LeanSPHINCS + EIP-8141 Frames Surface (0 Production Symbols/Artifacts)

public enum PqFramesProfile: String, Codable, Equatable, Sendable {
    case daisugiDemo = "daisugi_demo"
    case eip8141ProofFrame = "eip8141_proof_frame"
    case standardEip1559 = "standard_eip1559"
}

public enum PqFramesFrameMode: String, Codable, Equatable, Sendable {
    case `default` = "Default"
    case verify = "Verify"
    case sender = "Sender"
    case proof = "Proof"
}

public enum PqFramesReceiptStatus: String, Codable, Equatable, Sendable {
    case reverted = "reverted"
    case succeeded = "succeeded"
    case skippedAtomicBatch = "skipped_atomic_batch"
}

public enum PqFramesOutcomeSummary: Equatable, Sendable {
    case allSucceeded(frameCount: Int)
    case partialRevert(succeededIndices: [Int], revertedIndices: [Int], skippedIndices: [Int])
    case allFailed(revertedIndices: [Int], skippedIndices: [Int])

    public var isCleanSuccess: Bool {
        if case .allSucceeded = self { return true }
        return false
    }

    public var userFacingStatusLine: String {
        switch self {
        case .allSucceeded(let count):
            return "Confirmed: all \(count) EIP-8141 frames succeeded."
        case .partialRevert(let ok, let rev, let skip):
            return "PARTIAL REVERT: \(ok.count) frame(s) succeeded, \(rev.count) reverted, \(skip.count) skipped. Do not treat as a clean success."
        case .allFailed(let rev, let skip):
            return "Failed: \(rev.count) frame(s) reverted, \(skip.count) skipped."
        }
    }
}

/// Honest security & scope disclosures required on every dev-gated PQ Frames surface.
public enum PqFramesDisclosure {
    public static let honestSecurityLabel =
        "Experimental post-quantum account signing (disposable software-held devnet keys)"

    public static let pinnedProtocolVersion: UInt32 = 5
    public static let pinnedSignatureBytes: Int = 7_740
    public static let pinnedPublicKeyBytes: Int = 32
    public static let pinnedDaisugiChainId: UInt64 = 701_563_864

    public static let firstUseDeploymentNotice =
        "Includes automatic first-use smart-account CREATE2 deployment frame before execution."

    public static let atomicBatchNotice =
        "Atomic batch enabled (EIP-8141 ATOMIC_BATCH_FLAG): if any batched sender frame reverts, subsequent frames in the batch are skipped."

    public static let nonAtomicBatchNotice =
        "Non-atomic frames: earlier frames can succeed even if a later frame reverts (per-frame receipt status is tracked individually)."

    public static let partialRevertWarning =
        "One or more EIP-8141 frames reverted or were skipped. Inspect per-frame statuses before retrying."
}

/// Wire contract matching `cloak-wallet` `pqFramesCapabilities` JSON-RPC reply.
public struct PqFramesCapabilitiesReply: Codable, Equatable, Sendable {
    public let chainId: UInt64
    public let nativeFrames: Bool
    public let allowedFramesProfiles: [PqFramesProfile]
    public let protocolVersion: UInt32
    public let signatureBytes: Int
    public let publicKeyBytes: Int
    public let atomicBatching: Bool
    public let firstUseDeployment: Bool
    public let sponsorship: Bool
    public let poolCompatibility: Bool
    public let honestLabel: String
}

/// Reviewable summary for one frame inside a complete EIP-8141 intent.
public struct PqFramesFrameSummary: Codable, Equatable, Sendable {
    public let index: Int
    public let mode: PqFramesFrameMode
    public let flags: UInt8
    public let target: String
    public let valueWei: String
    public let calldataBytes: Int
    public let selectorHex: String?
    public let label: String

    public init(
        index: Int,
        mode: PqFramesFrameMode,
        flags: UInt8,
        target: String,
        valueWei: String,
        calldataBytes: Int,
        selectorHex: String?,
        label: String
    ) {
        self.index = index
        self.mode = mode
        self.flags = flags
        self.target = target
        self.valueWei = valueWei
        self.calldataBytes = calldataBytes
        self.selectorHex = selectorHex
        self.label = label
    }
}

/// Complete-intent review model matching `cloak-wallet` `pqFramesPlanPreview` / `PreparedFramesPlan`.
/// Covers every frame (proof, optional first-use deployment, verify, and all subsequent sender frames)
/// alongside the distinct 20-byte routing address and 32-byte authorized `LeanSPHINCS` public key.
public struct PqFramesIntentReviewModel: Codable, Equatable, Sendable {
    public let opId: String
    public let chainId: UInt64
    public let framesProfile: PqFramesProfile
    public let protocolVersion: UInt32
    public let routingAddress: String
    public let authorizedPqPubkeyHex: String
    public let authorizedPqPubkeyFingerprint: String
    public let accountDeployed: Bool
    public let includesFirstUseDeployment: Bool
    public let nonce: UInt64
    public let atomicBatch: Bool
    public let feePayer: String
    public let maxFeePerGasWei: UInt64
    public let maxPriorityFeePerGasWei: UInt64
    public let estimatedFeeCeilingWei: UInt64
    public let frameSummaries: [PqFramesFrameSummary]
    public let sigHashHex: String
    public let approvedIntentSha256: String
    public let honestLabel: String

    public init(
        opId: String,
        chainId: UInt64,
        framesProfile: PqFramesProfile,
        protocolVersion: UInt32,
        routingAddress: String,
        authorizedPqPubkeyHex: String,
        authorizedPqPubkeyFingerprint: String,
        accountDeployed: Bool,
        includesFirstUseDeployment: Bool,
        nonce: UInt64,
        atomicBatch: Bool,
        feePayer: String,
        maxFeePerGasWei: UInt64,
        maxPriorityFeePerGasWei: UInt64,
        estimatedFeeCeilingWei: UInt64,
        frameSummaries: [PqFramesFrameSummary],
        sigHashHex: String,
        approvedIntentSha256: String,
        honestLabel: String
    ) {
        self.opId = opId
        self.chainId = chainId
        self.framesProfile = framesProfile
        self.protocolVersion = protocolVersion
        self.routingAddress = routingAddress
        self.authorizedPqPubkeyHex = authorizedPqPubkeyHex
        self.authorizedPqPubkeyFingerprint = authorizedPqPubkeyFingerprint
        self.accountDeployed = accountDeployed
        self.includesFirstUseDeployment = includesFirstUseDeployment
        self.nonce = nonce
        self.atomicBatch = atomicBatch
        self.feePayer = feePayer
        self.maxFeePerGasWei = maxFeePerGasWei
        self.maxPriorityFeePerGasWei = maxPriorityFeePerGasWei
        self.estimatedFeeCeilingWei = estimatedFeeCeilingWei
        self.frameSummaries = frameSummaries
        self.sigHashHex = sigHashHex
        self.approvedIntentSha256 = approvedIntentSha256
        self.honestLabel = honestLabel
    }

    public var senderFrames: [PqFramesFrameSummary] {
        frameSummaries.filter { $0.mode == .sender }
    }

    public var batchingDisclosure: String {
        atomicBatch ? PqFramesDisclosure.atomicBatchNotice : PqFramesDisclosure.nonAtomicBatchNotice
    }
}

public struct PqFramesPreflightDecision: Equatable, Sendable {
    public let isAllowed: Bool
    public let blockCode: String?
    public let disclosures: [String]
}

/// Client-side fail-closed policy evaluator mirroring Rust `AccountCapabilityRegistry`,
/// `FramesAccountAdapter`, and `formal/models/PqFramesAccountLifecycle.tla`.
public enum PqFramesClientPolicy {
    public static let blockedMainnetAndPublicTestnetChainIds: Set<UInt64> = [1, 8_453, 11_155_111]

    public static func evaluatePlanForSigning(
        plan: PqFramesIntentReviewModel,
        ownerAuthenticated: Bool,
        reviewedIntentSha256: String,
        reviewedSenderFrameCount: Int
    ) -> PqFramesPreflightDecision {
        if (plan.framesProfile == .daisugiDemo || plan.framesProfile == .eip8141ProofFrame),
           blockedMainnetAndPublicTestnetChainIds.contains(plan.chainId)
        {
            return PqFramesPreflightDecision(
                isAllowed: false,
                blockCode: "frames_profile_not_activated",
                disclosures: []
            )
        }
        guard plan.chainId == PqFramesDisclosure.pinnedDaisugiChainId,
              plan.framesProfile == .daisugiDemo
        else {
            return PqFramesPreflightDecision(
                isAllowed: false,
                blockCode: "frames_profile_chain_mismatch",
                disclosures: []
            )
        }
        guard plan.protocolVersion == PqFramesDisclosure.pinnedProtocolVersion else {
            return PqFramesPreflightDecision(
                isAllowed: false,
                blockCode: "pq_signer_protocol_mismatch",
                disclosures: []
            )
        }
        guard ownerAuthenticated else {
            return PqFramesPreflightDecision(
                isAllowed: false,
                blockCode: "frames_owner_auth_required",
                disclosures: []
            )
        }
        guard !plan.senderFrames.isEmpty, reviewedSenderFrameCount == plan.senderFrames.count else {
            return PqFramesPreflightDecision(
                isAllowed: false,
                blockCode: "frames_incomplete_intent_review",
                disclosures: []
            )
        }
        guard reviewedIntentSha256 == plan.approvedIntentSha256, !plan.approvedIntentSha256.isEmpty else {
            return PqFramesPreflightDecision(
                isAllowed: false,
                blockCode: "pq_intent_changed_review_required",
                disclosures: []
            )
        }

        var disclosures = [PqFramesDisclosure.honestSecurityLabel, plan.batchingDisclosure]
        if plan.includesFirstUseDeployment {
            disclosures.append(PqFramesDisclosure.firstUseDeploymentNotice)
        }
        return PqFramesPreflightDecision(
            isAllowed: true,
            blockCode: nil,
            disclosures: disclosures
        )
    }

    /// Derives overall outcome across all EIP-8141 per-frame receipts so partial reverts
    /// are NEVER falsely displayed as a clean success.
    public static func summarizeReceipts(_ statuses: [PqFramesReceiptStatus]) -> PqFramesOutcomeSummary? {
        guard !statuses.isEmpty else { return nil }
        var ok: [Int] = []
        var rev: [Int] = []
        var skip: [Int] = []
        for (idx, st) in statuses.enumerated() {
            switch st {
            case .succeeded: ok.append(idx)
            case .reverted: rev.append(idx)
            case .skippedAtomicBatch: skip.append(idx)
            }
        }
        if rev.isEmpty && skip.isEmpty {
            return .allSucceeded(frameCount: statuses.count)
        }
        if ok.isEmpty {
            return .allFailed(revertedIndices: rev, skippedIndices: skip)
        }
        return .partialRevert(succeededIndices: ok, revertedIndices: rev, skippedIndices: skip)
    }
}
#endif
