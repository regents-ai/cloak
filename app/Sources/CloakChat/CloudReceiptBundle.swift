import CloakControl
import CryptoKit
import Foundation

/// Tamper-evident, strictly redacted audit receipt bundle exported from Cloak's
/// in-memory `SentCloudReceipt` records and live build verification posture.
///
/// Privacy invariants (enforced structurally by the schema):
/// - NEVER exports raw unredacted personal details (`CloudRequestReplacement.original`).
/// - NEVER exports plaintext prompts or wire messages — only the SHA-256 digest of
///   the redacted outbound text (`outgoingTextSHA256`) and placeholder kinds (`["PERSON", "EMAIL"]`).
/// - NEVER exports wallet private keys, API keys, or local file paths.
public struct CloudReceiptBundle: Codable, Equatable, Sendable {
    public struct BuildPosture: Codable, Equatable, Sendable {
        public let release: String
        public let securityProfile: String
        public let binarySHA256: String?
        public let appleCDHash: String?
        public let appleTeamID: String?
        public let pqKeyFingerprint: String?

        public init(
            release: String,
            securityProfile: String,
            binarySHA256: String? = nil,
            appleCDHash: String? = nil,
            appleTeamID: String? = nil,
            pqKeyFingerprint: String? = nil
        ) {
            self.release = release
            self.securityProfile = securityProfile
            self.binarySHA256 = binarySHA256
            self.appleCDHash = appleCDHash
            self.appleTeamID = appleTeamID
            self.pqKeyFingerprint = pqKeyFingerprint
        }
    }

    public struct AttestationSummary: Codable, Equatable, Sendable {
        public let modelID: String
        public let checkedAt: Date
        public let tlsProtocol: String?
        public let tlsKeyExchange: String?
        public let isHybridPostQuantumTLS: Bool

        public init(
            modelID: String,
            checkedAt: Date,
            tlsProtocol: String? = nil,
            tlsKeyExchange: String? = nil,
            isHybridPostQuantumTLS: Bool = false
        ) {
            self.modelID = modelID
            self.checkedAt = checkedAt
            self.tlsProtocol = tlsProtocol
            self.tlsKeyExchange = tlsKeyExchange
            self.isHybridPostQuantumTLS = isHybridPostQuantumTLS
        }
    }

    public struct SignatureSummary: Codable, Equatable, Sendable {
        public let kind: String
        public let verified: Bool
        public let signingAlgo: String?
        public let signingAddress: String?
        public let requestHash: String?
        public let responseHash: String?
        public let chatId: String?

        public init(from signature: NearResponseSignature) {
            self.kind = signature.kind?.rawValue ?? "unverified"
            self.verified = signature.isVerified
            self.signingAlgo = signature.signingAlgo
            self.signingAddress = signature.signingAddress
            self.requestHash = signature.requestHash
            self.responseHash = signature.responseHash
            self.chatId = signature.chatId
        }
    }

    public struct Entry: Codable, Equatable, Identifiable, Sendable {
        public var id: UUID { receiptID }
        public let receiptID: UUID
        public let sentAt: Date
        public let providerName: String
        public let modelName: String
        public let destination: String
        public let transport: String
        public let rewrittenLocally: Bool
        public let replacementCount: Int
        /// Placeholder categories only (e.g. `"PERSON"`, `"EMAIL"`) — never raw values.
        public let replacedKinds: [String]
        public let restoredPlaceholderCount: Int
        /// SHA-256 hex digest of the redacted outbound prompt text (never plaintext).
        public let outgoingTextSHA256: String
        public let priorTurnCount: Int
        public let spendingMethod: String
        public let spendingDetail: String
        public let degradedNotice: String?
        public let nearSignature: SignatureSummary?
        /// Normalized structured credit/usage receipt (DIEM, USD/bundled credits, wallet
        /// payments, zkAPI ETH, estimates, or explicit unknown/unresolved status).
        /// Optional for backwards compatibility with legacy v1 receipt bundles.
        public let usage: CloudUsageReceipt?

        public init(from receipt: SentCloudReceipt) {
            self.receiptID = receipt.turnID
            self.sentAt = receipt.sentAt
            self.providerName = receipt.providerName
            self.modelName = receipt.modelName
            self.destination = receipt.destination
            self.transport = receipt.transport
            self.rewrittenLocally = receipt.rewrittenLocally
            self.replacementCount = receipt.replacementCount
            self.replacedKinds = Array(Set(receipt.replacements.map(\.kind))).sorted()
            self.restoredPlaceholderCount = receipt.restoredPlaceholderCount
            self.outgoingTextSHA256 = CloudReceiptBundleExporter.sha256Hex(receipt.outgoingText)
            self.priorTurnCount = receipt.includedContext.priorTurnCount
            self.spendingMethod = receipt.spending.method
            self.spendingDetail = receipt.spending.detail
            self.degradedNotice = receipt.degradedNotice
            self.nearSignature = receipt.nearSignature.map(SignatureSummary.init(from:))
            self.usage = receipt.usage
        }
    }

    public let schemaVersion: Int
    public let exportedAt: Date
    public let redactionPolicy: String
    public let build: BuildPosture
    public let teeAttestation: AttestationSummary?
    public let entries: [Entry]
    /// Deterministic SHA-256 digest over canonical payload fields (excluding `bundleSHA256`).
    public let bundleSHA256: String

    public init(
        exportedAt: Date = .now,
        build: BuildPosture,
        teeAttestation: AttestationSummary? = nil,
        entries: [Entry]
    ) {
        self.schemaVersion = 1
        self.exportedAt = exportedAt
        self.redactionPolicy = "Redacted audit metadata only: raw PII originals, secrets, and plaintext prompts are omitted."
        self.build = build
        self.teeAttestation = teeAttestation
        self.entries = entries.sorted { $0.sentAt > $1.sentAt }
        self.bundleSHA256 = CloudReceiptBundleExporter.computeDigest(
            schemaVersion: 1,
            exportedAt: exportedAt,
            build: build,
            teeAttestation: teeAttestation,
            entries: self.entries)
    }

    /// Recomputes and checks `bundleSHA256` to verify the bundle has not been modified.
    public var hasValidIntegrityDigest: Bool {
        let expected = CloudReceiptBundleExporter.computeDigest(
            schemaVersion: schemaVersion,
            exportedAt: exportedAt,
            build: build,
            teeAttestation: teeAttestation,
            entries: entries)
        return expected == bundleSHA256
    }

    /// Total provider-reported DIEM credits across entries carrying structured usage.
    public var totalReportedDiemMicroUSD: UInt64 {
        entries.reduce(0) { $0.saturatingAdd($1.usage?.diemCreditsMicroUSD ?? 0) }
    }

    /// Total provider-reported USD/bundled credits across entries carrying structured usage.
    public var totalReportedUSDCreditsMicroUSD: UInt64 {
        entries.reduce(0) { $0.saturatingAdd($1.usage?.usdCreditsMicroUSD ?? 0) }
    }

    /// Total normalized compute value across entries with settled or estimated usage.
    public var totalComputeValueMicroUSD: UInt64 {
        entries.reduce(0) { $0.saturatingAdd($1.usage?.computeValueMicroUSD ?? 0) }
    }

    /// Total observed zkAPI ETH deducted in gwei across entries carrying structured usage.
    public var totalEthSpentGwei: UInt64 {
        entries.reduce(0) { $0.saturatingAdd($1.usage?.ethSpentGwei ?? 0) }
    }

    /// Count of entries whose structured usage is unresolved or unknown.
    public var unresolvedUsageCount: Int {
        entries.filter {
            guard let usage = $0.usage else { return false }
            return usage.status == .unresolved || usage.costSource == .unknown
        }.count
    }

    /// Count of entries explicitly funded by provider account credits (no wallet transfer).
    public var accountCreditEntryCount: Int {
        entries.filter { $0.usage?.fundingKind == .accountCredit }.count
    }

    /// Count of entries explicitly funded by wallet / on-chain payment rails.
    public var walletPaymentEntryCount: Int {
        entries.filter { $0.usage?.fundingKind == .walletPayment }.count
    }

    /// Concise human-readable usage summary for bundle verification notices, or `nil`
    /// when no entries carry structured usage metadata.
    public var usageSummaryLine: String? {
        guard entries.contains(where: { $0.usage != nil }) else { return nil }
        var parts: [String] = []
        if totalReportedDiemMicroUSD > 0 {
            parts.append("\(SpendReceipt.formatDIEM(microUnits: totalReportedDiemMicroUSD)) DIEM")
        }
        if totalReportedUSDCreditsMicroUSD > 0 {
            parts.append("\(ArcUSDC(microUnits: totalReportedUSDCreditsMicroUSD).formattedUSD) credits")
        }
        if totalEthSpentGwei > 0 {
            parts.append(UnifiedBalanceSummary.formatETH(gwei: totalEthSpentGwei))
        }
        if totalComputeValueMicroUSD > 0 {
            parts.append("\(ArcUSDC(microUnits: totalComputeValueMicroUSD).formattedUSD) compute")
        }
        if unresolvedUsageCount > 0 {
            parts.append("\(unresolvedUsageCount) unresolved")
        }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }
}

/// Builds, serializes, verifies, and atomically writes `0o600` redacted audit bundles.
public enum CloudReceiptBundleExporter {
    public struct VerificationResult: Equatable, Sendable {
        public let bundle: CloudReceiptBundle
        public let digestMatches: Bool
        public let unsupportedSchemaVersion: Bool

        public var isValid: Bool {
            digestMatches && !unsupportedSchemaVersion
        }

        public var verifiedNearSignatureCount: Int {
            bundle.entries.filter { $0.nearSignature?.verified == true }.count
        }
    }

    public static func makeBundle(
        receipts: [SentCloudReceipt],
        build: CloudReceiptBundle.BuildPosture,
        teeAttestation: CloudReceiptBundle.AttestationSummary? = nil,
        exportedAt: Date = .now
    ) -> CloudReceiptBundle {
        // Deduplicate by turnID while preserving newest-first ordering.
        var seen = Set<UUID>()
        var uniqueEntries: [CloudReceiptBundle.Entry] = []
        for receipt in receipts.sorted(by: { $0.sentAt > $1.sentAt }) {
            guard seen.insert(receipt.turnID).inserted else { continue }
            uniqueEntries.append(CloudReceiptBundle.Entry(from: receipt))
        }
        return CloudReceiptBundle(
            exportedAt: exportedAt,
            build: build,
            teeAttestation: teeAttestation,
            entries: uniqueEntries)
    }

    public static func encodeJSON(_ bundle: CloudReceiptBundle) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        encoder.dateEncodingStrategy = .iso8601
        return try encoder.encode(bundle)
    }

    public static func decodeAndVerify(data: Data) throws -> VerificationResult {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        let bundle = try decoder.decode(CloudReceiptBundle.self, from: data)
        return VerificationResult(
            bundle: bundle,
            digestMatches: bundle.hasValidIntegrityDigest,
            unsupportedSchemaVersion: bundle.schemaVersion != 1)
    }

    public static func verifyFile(at url: URL) throws -> VerificationResult {
        let data = try Data(contentsOf: url)
        return try decodeAndVerify(data: data)
    }

    public static func saveOwnerOnly(_ bundle: CloudReceiptBundle, to url: URL) throws {
        let data = try encodeJSON(bundle)
        try Places.writeOwnerOnlyAtomically(data, to: url)
    }

    public static func sha256Hex(_ text: String) -> String {
        SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    static func computeDigest(
        schemaVersion: Int,
        exportedAt: Date,
        build: CloudReceiptBundle.BuildPosture,
        teeAttestation: CloudReceiptBundle.AttestationSummary?,
        entries: [CloudReceiptBundle.Entry]
    ) -> String {
        struct CanonicalPayload: Encodable {
            let schemaVersion: Int
            let exportedAt: Date
            let build: CloudReceiptBundle.BuildPosture
            let teeAttestation: CloudReceiptBundle.AttestationSummary?
            let entries: [CloudReceiptBundle.Entry]
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        encoder.dateEncodingStrategy = .iso8601
        let payload = CanonicalPayload(
            schemaVersion: schemaVersion,
            exportedAt: exportedAt,
            build: build,
            teeAttestation: teeAttestation,
            entries: entries)
        let bytes = (try? encoder.encode(payload)) ?? Data()
        return SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined()
    }
}

/// Reviewed summary of Cloak's design-time formal state-machine and containment specs in `formal/`.
public enum FormalVerificationCatalog {
    public struct SpecItem: Identifiable, Equatable, Sendable {
        public let id: String
        public let name: String
        public let engine: String
        public let mappedCode: String
        public let invariants: [String]
    }

    public static let tlaConfigCount = 89
    public static let z3EvaluatedCount = 6
    public static let z3UnsupportedCount = 0

    public static let z3SummaryNote =
        "6 OpenShell Z3 checks pass in repo CI with zero unsupported outcomes: 4 against cloak-guest-boundary.yaml (valid candidate + network/L4/root rejections) and 2 read-only filesystem write-denial checks against cloak-guest-readonly-boundary.yaml (/opt/cloak/wrapper and /var/lib/cloak-pay). Writable /workspace + /tmp isolation with symlink canonicalization is modeled in GuestFilesystemIsolation.tla."

    public static let scopeDisclaimer =
        "These Everystate TLA+ and OpenShell Z3 specs are verified in the repository's formal/ suite at build/review time, not executed inside the Mac app at runtime. Bounded checks verify stated invariants inside each spec's model bounds; they do not prove the Swift/Rust/Linux code bug-free or replace a security audit."

    public static let stateMachines: [SpecItem] = [
        SpecItem(
            id: "ModeIsolation",
            name: "ModeIsolation.tla",
            engine: "Everystate TLA+",
            mappedCode: "Conversation.swift · LocalContext.swift",
            invariants: ["ModeLockedAfterFirstTurn", "NoLocalAccessToCloud"]
        ),
        SpecItem(
            id: "CloakDoorFailClosed",
            name: "CloakDoorFailClosed.tla",
            engine: "Everystate TLA+",
            mappedCode: "CloakDoor/Door.swift · PrivacyShield.swift",
            invariants: [
                "NoSecretLeakOrSpend",
                "NoRawFallbackOnRewriterError",
                "NeuralPiiFailClosed",
                "NoAliasRestoreInToolArgs",
            ]
        ),
        SpecItem(
            id: "ZkApiExpiryGuard",
            name: "ZkApiExpiryGuard.tla",
            engine: "Everystate TLA+",
            mappedCode: "CloakChat/ExpiryGuard.swift · Payer.swift",
            invariants: [
                "NoGasShortfallFreeze",
                "NoWithdrawWhileTurnActive",
                "NoActiveEscrowWhenWithdrawn",
            ]
        ),
        SpecItem(
            id: "TempoChannel",
            name: "TempoChannel.tla",
            engine: "Everystate TLA+",
            mappedCode: "guest/sender · mpp 0.20.0",
            invariants: ["WithinDeposit", "SingleSettlement", "GracePeriodRespected", "NoSpendAfterClose"]
        ),
        SpecItem(
            id: "SessionHistoryIsolation",
            name: "SessionHistoryIsolation.tla",
            engine: "Everystate TLA+",
            mappedCode: "guest/runner · cloak-session-guard.ts",
            invariants: ["NoRawSecretInSessionStore", "NoEncodedRedactionBypass"]
        ),
        SpecItem(
            id: "GuestFilesystemIsolation",
            name: "GuestFilesystemIsolation.tla",
            engine: "Everystate TLA+",
            mappedCode: "reference/wrapper/sandbox · guest/image/init · guest/runner/main.go",
            invariants: [
                "WrapperReadOnlyPreserved",
                "PayDiskIsolatedFromSandbox",
                "NoSymlinkEscapeToProtectedPath",
            ]
        ),
        SpecItem(
            id: "SpendLedger",
            name: "SpendLedger.tla",
            engine: "Everystate TLA+ (safety + liveness)",
            mappedCode: "CloakChat/SpendGuard.swift · CloakDoor/Door.swift",
            invariants: [
                "NoSpendPastDailyCap",
                "NoSpendWhileCorrupt",
                "NoPostDispatchReleaseBypass",
                "NoDoubleChargeOnIdempotencyReplay",
                "EveryReservationTerminates",
            ]
        ),
        SpecItem(
            id: "ArcBridgeJournal",
            name: "ArcBridgeJournal.tla",
            engine: "Everystate TLA+ (safety + liveness)",
            mappedCode: "CloakChat/ArcWallet.swift · CrossRailBridge.swift · ArcMode.swift",
            invariants: [
                "NoDoubleClaim",
                "NoLostPendingBurnOnCorruptJournal",
                "NoLostPendingBurnOnOverflow",
                "NoMintWithoutReadyAttestation",
                "PersistedBurnEventuallyClaimed",
            ]
        ),
        SpecItem(
            id: "SecurityProfileGate",
            name: "SecurityProfileGate.tla",
            engine: "Everystate TLA+ (safety + liveness)",
            mappedCode: "SecurityProfile.swift · Supervisor.swift · DirectSender.swift · AppDelegate+Launch.swift",
            invariants: [
                "NoNewCloudStartUnderLocalOnly",
                "NoDirectCloudOutsidePrivateCloud",
                "LocalOnlyEventuallyStopsCloud",
                "NonPrivateEventuallyStopsDirectSender",
            ]
        ),
        SpecItem(
            id: "ShieldedWallet",
            name: "ShieldedWallet.tla",
            engine: "Everystate TLA+ (safety + liveness)",
            mappedCode: "wallet/engine/src/{session,chain,state}.rs · ShieldedWallet.swift · ShieldedWalletActionSheet.swift",
            invariants: [
                "NoDoubleBroadcastPerQuote",
                "NoBroadcastWhenFeeChanged",
                "NoBroadcastWithoutFullSimulation",
                "NoBroadcastWhenViewOnlyOrOffline",
                "NoBroadcastOnDamagedState",
                "NoLeakedPendingOpsOnFailure",
                "ActiveActionEventuallyCompletes",
            ]
        ),
        SpecItem(
            id: "KeychainKeySafety",
            name: "KeychainKeySafety.tla",
            engine: "Everystate TLA+ (safety + liveness)",
            mappedCode: "CloakControl/KeychainStore.swift · ConversationStore.swift · ShieldedWalletVault.swift",
            invariants: [
                "NoOverwriteOfExistingKey",
                "NoKeyMintOverSealedData",
                "NoLegacyKeychainTouchInIsolatedDev",
                "KeyLookupEventuallyResolves",
            ]
        ),
        SpecItem(
            id: "ShieldedWalletBroadcast",
            name: "ShieldedWalletBroadcast.tla",
            engine: "Everystate TLA+ (safety + liveness)",
            mappedCode: "wallet/engine/src/{broadcast,artifacts,session}.rs · ShieldedWalletPhase1Core.swift",
            invariants: [
                "NoDoublePaymentOnBroadcasterRetry",
                "BroadcasterFeeCapRespected",
                "NoClearnetLeakUnderTorPolicy",
                "NoUnverifiedArtifactInProver",
                "BroadcastAttemptEventuallyResolves",
            ]
        ),
        SpecItem(
            id: "ShieldedWalletPhase3SwapAndAIFund",
            name: "ShieldedWalletPhase3SwapAndAIFund.tla",
            engine: "Everystate TLA+ (safety + liveness)",
            mappedCode: "wallet/engine/src/{phase3_swap_ai,keys,state,session}.rs · ShieldedWalletMultiChain.swift · ShieldedWalletPrivateAIFund.swift",
            invariants: [
                "NoReplayOrTamperedQuoteExecution",
                "NoEphemeralReuseOrEOALinkage",
                "NoExecutionOnStaleOracleOrExcessSlippage",
                "NoClearnetSwapOrAIFundUnderAnon",
                "NoEphemeralSweepToMainEOA",
                "Phase3QuoteEventuallyResolves",
            ]
        ),
        SpecItem(
            id: "SurplusPaymentAndPrivacy",
            name: "SurplusPaymentAndPrivacy.tla",
            engine: "Everystate TLA+",
            mappedCode: "CloakChat/{Surplus,SurplusWallet}.swift · SurplusMode.swift · guest/sender/src/lib.rs",
            invariants: [
                "NoSurplusOutsidePrivateCloud",
                "NoZdrSilentDowngrade",
                "NoDoubleSignWhileUncertain",
                "NeverExceedsTurnSpendCap",
                "Permit2UptoRequiresAllowance",
            ]
        ),
        SpecItem(
            id: "ShieldedWalletHardwareCustody",
            name: "ShieldedWalletHardwareCustody.tla",
            engine: "Everystate TLA+ (safety + liveness)",
            mappedCode: "wallet/engine/src/hardware.rs · ShieldedWalletHardwareCustody.swift · ShieldedWalletHardwareHID.swift · ShieldedWalletVault.swift",
            invariants: [
                "NoBluetoothOrWirelessDerivation",
                "NoUnsafeFirmwareOrAppDerivation",
                "NoUnverifiedSignatureDerivation",
                "NoUndisclosedOrUnwrappedKeyPersistence",
                "HardwareDerivationEventuallyResolves",
            ]
        ),
        SpecItem(
            id: "PrivacyPoolsV2Lifecycle",
            name: "PrivacyPoolsV2Lifecycle.tla",
            engine: "Everystate TLA+ (safety + liveness)",
            mappedCode: "wallet/engine/src/{privacy_pools,privacy_pools_lifecycle}.rs · wallet/privacy-pools-worker",
            invariants: [
                "NoProvingWithMismatchedVerifier",
                "NoSpendOfPendingAspNote",
                "NoSubmitWithExpiredQuoteOrStaleAspRoot",
                "NoSilentSelfRelayOrRagequitFallback",
                "NoDoubleSpendAfterTimeoutOrCrash",
                "InFlightOpEventuallyReconciles",
            ]
        ),
        SpecItem(
            id: "RegentsAccountLink",
            name: "RegentsAccountLink.tla",
            engine: "Everystate TLA+ (safety + liveness)",
            mappedCode: "core/crates/cloak-core/src/regents_account.rs · app/Sources/CloakChat/RegentsAccount.swift · docs/regents-account-privy-spec.md",
            invariants: [
                "NoNetworkInRestrictedProfiles",
                "NoReplayOrExpiredApproval",
                "DisconnectClearsLocalToken",
                "StrictCustodyIsolation",
                "PendingChallengeEventuallyResolves",
            ]
        ),
        SpecItem(
            id: "PqFramesAccountLifecycle",
            name: "PqFramesAccountLifecycle.tla",
            engine: "Everystate TLA+ (safety + liveness · experimental dev-only)",
            mappedCode: "wallet/engine/src/{pq_frames,lean_sphincs,frames_account}.rs · ShieldedWalletPqFrames.swift",
            invariants: [
                "NoSigningWithMismatchedProfileOrVersion",
                "FullIntentApprovalCoversAllFrames",
                "NoFalseSuccessOnPartialFrameRevert",
                "NoDoubleSubmitOrSilentIntentMutation",
                "NoClearnetBrokerBypass",
                "PendingFramesOpEventuallyReconciles",
            ]
        ),
        SpecItem(
            id: "ShieldedWalletLeanPcs",
            name: "ShieldedWalletLeanPcs.tla",
            engine: "Everystate TLA+ (safety + liveness · experimental dev-only · synthetic non-ZK prototype)",
            mappedCode: "wallet/lean-interop/src/{spec_profile,derivation,clear_sign,prover,verifier,aggregator,daisugi_rlp}.rs · wallet/engine/src/{lean_pcs,privacy_rail}.rs",
            invariants: [
                "NoUnboundOrMutatedReviewApproval",
                "NoUnverifiedAggregateTrustedAsFinal",
                "NoSpecOrHidingModeViolation",
                "NoWitnessOrClearnetLeakAcrossInventory",
                "NoStatefulKeyReuseOrIncompleteRecoverySpend",
                "LeanPcsSubmissionEventuallyResolves",
            ]
        ),
    ]

    public static let containmentPolicies: [SpecItem] = [
        SpecItem(
            id: "GuestBoundaryZ3",
            name: "cloak-guest-boundary.yaml (4 Z3 checks)",
            engine: "OpenShell Z3 SMT",
            mappedCode: "guest/image/init · guest/runner/main.go · reference/wrapper/sandbox",
            invariants: [
                "ValidCandidateWithinBoundary",
                "UnsafeEgressExceedsBoundary",
                "UnsafeL4ExfilExceedsBoundary",
                "UnsafeRootExceedsBoundary",
            ]
        ),
        SpecItem(
            id: "GuestReadOnlyBoundaryZ3",
            name: "cloak-guest-readonly-boundary.yaml (2 Z3 filesystem checks)",
            engine: "OpenShell Z3 SMT",
            mappedCode: "reference/wrapper/sandbox · guest/image/init (read_write: [])",
            invariants: [
                "UnsafeWrapperWriteExceedsBoundary",
                "UnsafePayDiskWriteExceedsBoundary",
            ]
        ),
    ]
}
