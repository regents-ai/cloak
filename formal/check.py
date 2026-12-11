"""Run all Regents Cloak TLA+ models, trace conformance suites, and OpenShell Z3 policy checks.

Checks the safety and liveness domains required by AGENTS.md (money, keys,
sandbox/mode isolation, and fail-closed proof before sending):
  1.  ModeIsolation           — turn-1 mode lock + zero Local Access leakage to cloud
  2.  CloakDoorFailClosed     — Secret Tripwire, Neural PII fail-closed, Rewriter REF04, tool-arg aliases
  3.  ZkApiExpiryGuard        — single-deposit escrow + gas-checked idle auto-withdraw
  4.  TempoChannel            — Boundless/Tempo cooperative close vs 15-min unilateral grace
  5.  SessionHistoryIsolation — admission-time redaction + Pi session store isolation (pi-admission)
  6.  GuestFilesystemIsolation — writable `/workspace` + `/tmp` mount isolation + symlink canonicalization
  7.  SpendLedger             — monotonic clock cap enforcement, corrupt quarantine, post-dispatch stop ambiguity, liveness
  8.  ArcBridgeJournal        — corrupt journal quarantine, non-eviction of unminted burns, IRIS readiness, single-claim, liveness
  9.  SecurityProfileGate     — fail-closed Local/Anon profile gates on verify/direct/prepared/restart + downgrade liveness
  10. ShieldedWallet          — single-use quote binding, live pool fee recheck, full simulation, view-only/offline gates, pending-op cleanup
  11. KeychainKeySafety       — unique key non-overwrite, sealed-file lockout guard, isolated dev legacy-keychain block
  12. ShieldedWalletBroadcast — gasless broadcaster fee-cap/oracle pinning, shared-nullifier retry mutual exclusion, Tor fail-closed, SHA-256 artifact integrity
  13. ShieldedWalletPhase3SwapAndAIFund — single-use exact-quote SHA-256 binding, monotonic disjoint ephemeral HD addresses, Chainlink staleness/slippage fail-closed, Tor isolation under Anon
  14. SurplusPaymentAndPrivacy — Private Cloud gate, strict ZDR no-silent-downgrade, x402 single-flight nonce lock, Permit2 upto allowance guard, per-turn spend cap
  15. ShieldedWalletHardwareCustody — USB-only HID derivation, firmware/app allowlist, verified EIP-191 ecrecover, custody disclosure + OS key wrap
  16. PrivacyPoolsV2Lifecycle — verifier codehash pin, ASP-pending spend block, quote/root freshness, no silent self-relay/ragequit fallback, crash/timeout double-spend block
  17. RegentsAccountLink      — zero network outside All modes, single-use expiring QR/PKCE challenge, offline local disconnect wipe, strict custody isolation
  18. PqFramesAccountLifecycle — Daisugi/version pin, full multi-frame intent approval, honest partial-revert reconciliation, nonce replay/mutation block, Tor broker enforcement
  19. ShieldedWalletLeanPcs   — clear-sign tx binding, 5-stage aggregate verification, SpecFingerprint + non-ZK synthetic witness guard, Tor inventory fail-closed, stateful key/recovery guard
  20. RuntimePackLifecycle    — UUID task-token isolation, no extracting->downloading regression, stalePin preserved on cancel, completion liveness
  21. WalletSessionCoordinator — post-auth sessionGeneration guard, no stale-network read overwrite, delete vault before .state2, Tor posture reset
  22. PrivacyPoolsWorkerAndReconcile — unlock before prove after evict/respawn, restart tree-sync guard, deposit revert note/secret purge, safe Ragequit restore
  23. WalletEnginePersistenceAndRetry — recovery gate on all spends, initial CSW2 snapshot metadata persistence, EIP-7702 shared-nullifier retry, persist before refresh
  24. TaskmarketOpPaymentIntent — strict OpPhase transitions, 409/503 SpendLedger hold preservation, HTTP 202 recording_pending indexing, GET /api/intents reconciliation liveness
  25. TaskmarketArtifactUpload  — approved SHA-256 freshness, non-empty submit body on artifact reuse, honest binary leak scan, 24h R2 expiry re-upload
  26. TaskmarketEventCursor     — (baseUrl, chainId, wallet) cursor scoping, atomic persist-before-advance, bounded event & notification queues
  27. TaskmarketSupervisionGate — fail-closed SecurityProfile & Tor across resume/MCP, paused blocks new commitments only, server-verified withdrawal pin, non-destructive wallet create
  28. TaskmarketExecutionAndGuardrails — post-dispatch ambiguity lock, paused/pin/fee guardrails, HTTP 402 resume liveness
  29. DarkbloomAndSglQoS        — SecurityProfile earn gate, burst yield preservation, install close liveness
  30. MemoryGovernorAndKvCache  — single-acquire heavy eviction, sweep_idle_all non-orphan, non-zero sealed KV shred key
  31. ParallelDownloadLifecycle — manifest-accurate paused progress, Range task abort on stop, SHA-256 before commit
  32. OrbioOAuthAndPrivateText — rotating refresh single-authority, broker auth partition, no silent downgrade, no post-dispatch retry, profile gate, verified release
  33. OpenGradientOhttpAndX402 — local RSA-PSS verification before release, zero silent downgrade, PRIVATE settlement non-upgrade, x402 uncertainty lock, profile gate, pinned TLS
  34. EmergencyLockdownPropagation — LocalOnly lockdown across Control, ShieldedWallet, ZcashWallet & Handoff + drain liveness
  35. ZcashWalletLifecycle — single SQLCipher worker, SignAndPersist->Broadcast->outcomeUnknown, lock generation guard, LocalOnly
  36. McpFirewallAndBudgetGrants — JSON-RPC batch/split-frame block, secret scrub + prompt-injection scan, exhausted budget retention
  37. CircleGatewayAndTempoPersistence — burn attestation before gatewayMint, corrupt tempo-deposit fail-closed, cancel write exclusion
  38. MultiWindowHudAndHibernation — WindowReadyState handshake across hibernation, live vs preview isolation, ID-deduped HUD prompts
  39. MacOsModelDownloadAndDirectSender — ModelDownload non-wedge on FFI/cancel, tokenized DirectSender spawn, coalesced Door.open()
  40. PhoneCompanionBrokerAndLock — non-HOL-blocked emergency lock, unpair preserves meshLocked, verified pubkey sig + non-evict pending
  41. ChatTurnAndDraftLifecycle — delete-vs-save non-resurrection fence, per-chat review scoping, single-submit QuickBar
  42. OpenShell Z3 Policies     — 6 formal containment checks (0 undecided) on Cloak's Pi guest & read-only boundary YAML
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
MODELS = HERE / "models"
CONFORMANCE = HERE / "conformance"
POLICIES = HERE / "policies"
EVERYSTATE = HERE / "node_modules" / ".bin" / "everystate"

MODEL_CHECKS = [
    ("ModeIsolation", "ModeIsolation", 0, "ok", None),
    ("ModeIsolation", "ModeIsolationUnsafeLeak", 12, "invariant", "NoLocalAccessToCloud"),
    ("ModeIsolation", "ModeIsolationUnsafeSwitch", 12, "invariant", "ModeLockedAfterFirstTurn"),
    ("CloakDoorFailClosed", "CloakDoorFailClosed", 0, "ok", None),
    ("CloakDoorFailClosed", "CloakDoorUnsafeFallback", 12, "invariant", "NoRawFallbackOnRewriterError"),
    ("CloakDoorFailClosed", "CloakDoorUnsafeNeuralPii", 12, "invariant", "NeuralPiiFailClosed"),
    ("CloakDoorFailClosed", "CloakDoorUnsafeToolAlias", 12, "invariant", "NoAliasRestoreInToolArgs"),
    ("ZkApiExpiryGuard", "ZkApiExpiryGuard", 0, "ok", None),
    ("ZkApiExpiryGuard", "ZkApiExpiryGuardUnsafeGas", 12, "invariant", "NoGasShortfallFreeze"),
    ("ZkApiExpiryGuard", "ZkApiExpiryGuardUnsafeBusy", 12, "invariant", "NoWithdrawWhileTurnActive"),
    ("TempoChannel", "TempoChannel", 0, "ok", None),
    ("TempoChannel", "TempoChannelUnsafeGrace", 12, "invariant", "GracePeriodRespected"),
    ("TempoChannel", "TempoChannelUnsafeSpend", 12, "invariant", "NoSpendAfterClose"),
    ("SessionHistoryIsolation", "SessionHistoryIsolation", 0, "ok", None),
    ("SessionHistoryIsolation", "SessionHistoryUnsafeDiskWrite", 12, "invariant", "NoRawSecretInSessionStore"),
    ("SessionHistoryIsolation", "SessionHistoryUnsafeToolRead", 12, "invariant", "NoEncodedRedactionBypass"),
    ("GuestFilesystemIsolation", "GuestFilesystemIsolation", 0, "ok", None),
    ("GuestFilesystemIsolation", "GuestFilesystemUnsafeWrapper", 12, "invariant", "WrapperReadOnlyPreserved"),
    ("GuestFilesystemIsolation", "GuestFilesystemUnsafePaydisk", 12, "invariant", "PayDiskIsolatedFromSandbox"),
    ("GuestFilesystemIsolation", "GuestFilesystemUnsafeSymlink", 12, "invariant", "NoSymlinkEscapeToProtectedPath"),
    ("SpendLedger", "SpendLedger", 0, "ok", None),
    ("SpendLedger", "SpendLedgerUnsafeClockRollback", 12, "invariant", "NoSpendPastDailyCap"),
    ("SpendLedger", "SpendLedgerUnsafeCorruptReset", 12, "invariant", "NoSpendWhileCorrupt"),
    ("SpendLedger", "SpendLedgerUnsafePostDispatchRelease", 12, "invariant", "NoPostDispatchReleaseBypass"),
    ("SpendLedger", "SpendLedgerUnsafeLivenessStuck", 13, "liveness", "EveryReservationTerminates"),
    ("ArcBridgeJournal", "ArcBridgeJournal", 0, "ok", None),
    ("ArcBridgeJournal", "ArcBridgeUnsafeCorruptDrop", 12, "invariant", "NoLostPendingBurnOnCorruptJournal"),
    ("ArcBridgeJournal", "ArcBridgeUnsafeOverflowEvict", 12, "invariant", "NoLostPendingBurnOnOverflow"),
    ("ArcBridgeJournal", "ArcBridgeUnsafeUnreadyMint", 12, "invariant", "NoMintWithoutReadyAttestation"),
    ("ArcBridgeJournal", "ArcBridgeUnsafeDoubleClaim", 12, "invariant", "NoDoubleClaim"),
    ("ArcBridgeJournal", "ArcBridgeUnsafeLivenessStuck", 13, "liveness", "PersistedBurnEventuallyClaimed"),
    ("SecurityProfileGate", "SecurityProfileGate", 0, "ok", None),
    ("SecurityProfileGate", "SecurityProfileUnsafeVerifyBypass", 12, "invariant", "NoNewCloudStartUnderLocalOnly"),
    ("SecurityProfileGate", "SecurityProfileUnsafeDirectBypass", 12, "invariant", "NoDirectCloudOutsidePrivateCloud"),
    ("SecurityProfileGate", "SecurityProfileUnsafePreparedRace", 12, "invariant", "NoNewCloudStartUnderLocalOnly"),
    ("SecurityProfileGate", "SecurityProfileUnsafeDowngradeStuck", 13, "liveness", "LocalOnlyEventuallyStopsCloud"),
    ("ShieldedWallet", "ShieldedWallet", 0, "ok", None),
    ("ShieldedWallet", "ShieldedWalletUnsafeDoubleSend", 12, "invariant", "NoDoubleBroadcastPerQuote"),
    ("ShieldedWallet", "ShieldedWalletUnsafeFeeDrift", 12, "invariant", "NoBroadcastWhenFeeChanged"),
    ("ShieldedWallet", "ShieldedWalletUnsafeTruncatedSim", 12, "invariant", "NoBroadcastWithoutFullSimulation"),
    ("ShieldedWallet", "ShieldedWalletUnsafeViewOnlyOrOffline", 12, "invariant", "NoBroadcastWhenViewOnlyOrOffline"),
    ("ShieldedWallet", "ShieldedWalletUnsafeLeakedOps", 12, "invariant", "NoLeakedPendingOpsOnFailure"),
    ("KeychainKeySafety", "KeychainKeySafety", 0, "ok", None),
    ("KeychainKeySafety", "KeychainKeyUnsafeOverwrite", 12, "invariant", "NoOverwriteOfExistingKey"),
    ("KeychainKeySafety", "KeychainKeyUnsafeMintOverSealed", 12, "invariant", "NoKeyMintOverSealedData"),
    ("KeychainKeySafety", "KeychainKeyUnsafeDevLegacyTouch", 12, "invariant", "NoLegacyKeychainTouchInIsolatedDev"),
    ("ShieldedWalletBroadcast", "ShieldedWalletBroadcast", 0, "ok", None),
    ("ShieldedWalletBroadcast", "ShieldedWalletBroadcastUnsafeDoublePay", 12, "invariant", "NoDoublePaymentOnBroadcasterRetry"),
    ("ShieldedWalletBroadcast", "ShieldedWalletBroadcastUnsafeFeeCap", 12, "invariant", "BroadcasterFeeCapRespected"),
    ("ShieldedWalletBroadcast", "ShieldedWalletBroadcastUnsafeClearnetLeak", 12, "invariant", "NoClearnetLeakUnderTorPolicy"),
    ("ShieldedWalletBroadcast", "ShieldedWalletBroadcastUnsafeArtifact", 12, "invariant", "NoUnverifiedArtifactInProver"),
    ("ShieldedWalletPhase3SwapAndAIFund", "ShieldedWalletPhase3SwapAndAIFund", 0, "ok", None),
    ("ShieldedWalletPhase3SwapAndAIFund", "ShieldedWalletPhase3UnsafeReplay", 12, "invariant", "NoReplayOrTamperedQuoteExecution"),
    ("ShieldedWalletPhase3SwapAndAIFund", "ShieldedWalletPhase3UnsafeEphemeral", 12, "invariant", "NoEphemeralReuseOrEOALinkage"),
    ("ShieldedWalletPhase3SwapAndAIFund", "ShieldedWalletPhase3UnsafeStaleOracle", 12, "invariant", "NoExecutionOnStaleOracleOrExcessSlippage"),
    ("ShieldedWalletPhase3SwapAndAIFund", "ShieldedWalletPhase3UnsafeAnonClearnet", 12, "invariant", "NoClearnetSwapOrAIFundUnderAnon"),
    ("ShieldedWalletPhase3SwapAndAIFund", "ShieldedWalletPhase3UnsafeSweepToMainEOA", 12, "invariant", "NoEphemeralSweepToMainEOA"),
    ("SurplusPaymentAndPrivacy", "SurplusPaymentAndPrivacy", 0, "ok", None),
    ("SurplusPaymentAndPrivacy", "SurplusUnsafeZdrDowngrade", 12, "invariant", "NoZdrSilentDowngrade"),
    ("SurplusPaymentAndPrivacy", "SurplusUnsafeDoubleNonce", 12, "invariant", "NoDoubleSignWhileUncertain"),
    ("SurplusPaymentAndPrivacy", "SurplusUnsafeSpendCap", 12, "invariant", "NeverExceedsTurnSpendCap"),
    ("ShieldedWalletHardwareCustody", "ShieldedWalletHardwareCustody", 0, "ok", None),
    ("ShieldedWalletHardwareCustody", "ShieldedWalletHardwareUnsafeBluetooth", 12, "invariant", "NoBluetoothOrWirelessDerivation"),
    ("ShieldedWalletHardwareCustody", "ShieldedWalletHardwareUnsafeVersion", 12, "invariant", "NoUnsafeFirmwareOrAppDerivation"),
    ("ShieldedWalletHardwareCustody", "ShieldedWalletHardwareUnsafeSignature", 12, "invariant", "NoUnverifiedSignatureDerivation"),
    ("ShieldedWalletHardwareCustody", "ShieldedWalletHardwareUnsafeDisclosure", 12, "invariant", "NoUndisclosedOrUnwrappedKeyPersistence"),
    ("PrivacyPoolsV2Lifecycle", "PrivacyPoolsV2Lifecycle", 0, "ok", None),
    ("PrivacyPoolsV2Lifecycle", "PrivacyPoolsV2UnsafeVerifier", 12, "invariant", "NoProvingWithMismatchedVerifier"),
    ("PrivacyPoolsV2Lifecycle", "PrivacyPoolsV2UnsafeAspPending", 12, "invariant", "NoSpendOfPendingAspNote"),
    ("PrivacyPoolsV2Lifecycle", "PrivacyPoolsV2UnsafeStaleQuoteAsp", 12, "invariant", "NoSubmitWithExpiredQuoteOrStaleAspRoot"),
    ("PrivacyPoolsV2Lifecycle", "PrivacyPoolsV2UnsafeSilentFallback", 12, "invariant", "NoSilentSelfRelayOrRagequitFallback"),
    ("PrivacyPoolsV2Lifecycle", "PrivacyPoolsV2UnsafeDoubleSpend", 12, "invariant", "NoDoubleSpendAfterTimeoutOrCrash"),
    ("RegentsAccountLink", "RegentsAccountLink", 0, "ok", None),
    ("RegentsAccountLink", "RegentsAccountUnsafeProfileLeak", 12, "invariant", "NoNetworkInRestrictedProfiles"),
    ("RegentsAccountLink", "RegentsAccountUnsafeReplay", 12, "invariant", "NoReplayOrExpiredApproval"),
    ("RegentsAccountLink", "RegentsAccountUnsafeDisconnect", 12, "invariant", "DisconnectClearsLocalToken"),
    ("RegentsAccountLink", "RegentsAccountUnsafeCustodyLeak", 12, "invariant", "StrictCustodyIsolation"),
    ("PqFramesAccountLifecycle", "PqFramesAccountLifecycle", 0, "ok", None),
    ("PqFramesAccountLifecycle", "PqFramesUnsafeProfileVersion", 12, "invariant", "NoSigningWithMismatchedProfileOrVersion"),
    ("PqFramesAccountLifecycle", "PqFramesUnsafeIntentApproval", 12, "invariant", "FullIntentApprovalCoversAllFrames"),
    ("PqFramesAccountLifecycle", "PqFramesUnsafePartialRevert", 12, "invariant", "NoFalseSuccessOnPartialFrameRevert"),
    ("PqFramesAccountLifecycle", "PqFramesUnsafeDoubleSubmit", 12, "invariant", "NoDoubleSubmitOrSilentIntentMutation"),
    ("PqFramesAccountLifecycle", "PqFramesUnsafeClearnetBypass", 12, "invariant", "NoClearnetBrokerBypass"),
    ("ShieldedWalletLeanPcs", "ShieldedWalletLeanPcs", 0, "ok", None),
    ("ShieldedWalletLeanPcs", "ShieldedWalletLeanPcsUnsafeUnboundReview", 12, "invariant", "NoUnboundOrMutatedReviewApproval"),
    ("ShieldedWalletLeanPcs", "ShieldedWalletLeanPcsUnsafeTrustAck", 12, "invariant", "NoUnverifiedAggregateTrustedAsFinal"),
    ("ShieldedWalletLeanPcs", "ShieldedWalletLeanPcsUnsafeNonZkRealWitness", 12, "invariant", "NoSpecOrHidingModeViolation"),
    ("ShieldedWalletLeanPcs", "ShieldedWalletLeanPcsUnsafeClearnetMidFlight", 12, "invariant", "NoWitnessOrClearnetLeakAcrossInventory"),
    ("ShieldedWalletLeanPcs", "ShieldedWalletLeanPcsUnsafeStatefulKeyReuse", 12, "invariant", "NoStatefulKeyReuseOrIncompleteRecoverySpend"),
    ("RuntimePackLifecycle", "RuntimePackLifecycle", 0, "ok", None),
    ("RuntimePackLifecycle", "RuntimePackUnsafeTokenRace", 12, "invariant", "NoStaleTaskClobber"),
    ("RuntimePackLifecycle", "RuntimePackUnsafeProgressRegression", 12, "invariant", "NoExtractingRegressedToDownloading"),
    ("RuntimePackLifecycle", "RuntimePackUnsafeStalePinUpgrade", 12, "invariant", "NoUnverifiedStalePinMarkedInstalled"),
    ("RuntimePackLifecycle", "RuntimePackUnsafeLivenessStuck", 13, "liveness", "BusyInstallEventuallyTerminates"),
    ("WalletSessionCoordinator", "WalletSessionCoordinator", 0, "ok", None),
    ("WalletSessionCoordinator", "WalletSessionUnsafeCrossChainSpend", 12, "invariant", "NoCrossChainSpendAfterAuth"),
    ("WalletSessionCoordinator", "WalletSessionUnsafeStaleOverwrite", 12, "invariant", "NoStaleReadOverwrite"),
    ("WalletSessionCoordinator", "WalletSessionUnsafeForgetOrder", 12, "invariant", "NoStateWipeWithoutVaultDelete"),
    ("WalletSessionCoordinator", "WalletSessionUnsafeTorPosture", 12, "invariant", "NoConnectedTorPostureWhenStopped"),
    ("PrivacyPoolsWorkerAndReconcile", "PrivacyPoolsWorkerAndReconcile", 0, "ok", None),
    ("PrivacyPoolsWorkerAndReconcile", "PrivacyPoolsWorkerUnsafeLockedProve", 12, "invariant", "NoProvingWithLockedWorker"),
    ("PrivacyPoolsWorkerAndReconcile", "PrivacyPoolsWorkerUnsafeRestartSplitBrain", 12, "invariant", "NoPrepareWithoutSyncedTrees"),
    ("PrivacyPoolsWorkerAndReconcile", "PrivacyPoolsWorkerUnsafePhantomDeposit", 12, "invariant", "NoPhantomNoteOrSecretAfterDepositRevert"),
    ("PrivacyPoolsWorkerAndReconcile", "PrivacyPoolsWorkerUnsafeRagequitPromotion", 12, "invariant", "NoRagequitRevertPromotionToApproved"),
    ("WalletEnginePersistenceAndRetry", "WalletEnginePersistenceAndRetry", 0, "ok", None),
    ("WalletEnginePersistenceAndRetry", "WalletEngineUnsafeIncompleteRecovery", 12, "invariant", "NoSpendWhileRecoveryIncomplete"),
    ("WalletEnginePersistenceAndRetry", "WalletEngineUnsafeDroppedMetadata", 12, "invariant", "NoDroppedPreBroadcastMetadata"),
    ("WalletEnginePersistenceAndRetry", "WalletEngineUnsafe7702DisjointRetry", 12, "invariant", "No7702DoubleSpendOnRetry"),
    ("WalletEnginePersistenceAndRetry", "WalletEngineUnsafeLostTransitionOnRefresh", 12, "invariant", "NoLostTransitionOnRefreshFailure"),
    ("TaskmarketOpPaymentIntent", "TaskmarketOpPaymentIntent", 0, "ok", None),
    ("TaskmarketOpPaymentIntent", "TaskmarketOpUnsafeReentry", 12, "invariant", "NoTerminalReentry"),
    ("TaskmarketOpPaymentIntent", "TaskmarketOpUnsafe409Release", 12, "invariant", "NoPrematureSpendRelease"),
    ("TaskmarketOpPaymentIntent", "TaskmarketOpUnsafe202Indexed", 12, "invariant", "NoFalseIndexedOn202"),
    ("TaskmarketOpPaymentIntent", "TaskmarketOpUnsafeReconcileTrap", 13, "liveness", "EveryPendingOpReconciles"),
    ("TaskmarketArtifactUpload", "TaskmarketArtifactUpload", 0, "ok", None),
    ("TaskmarketArtifactUpload", "TaskmarketArtifactUnsafeEmptyBody", 12, "invariant", "NonEmptySubmitBodyAcrossOps"),
    ("TaskmarketArtifactUpload", "TaskmarketArtifactUnsafeBinaryClean", 12, "invariant", "NoSilentBinaryClean"),
    ("TaskmarketArtifactUpload", "TaskmarketArtifactUnsafeExpiredR2", 12, "invariant", "NoExpiredR2Submit"),
    ("TaskmarketArtifactUpload", "TaskmarketArtifactUnsafeHashDrift", 12, "invariant", "ApprovedBytesMatchSubmitted"),
    ("TaskmarketEventCursor", "TaskmarketEventCursor", 0, "ok", None),
    ("TaskmarketEventCursor", "TaskmarketEventUnsafeCrossChain", 12, "invariant", "ChainWalletScopedCursor"),
    ("TaskmarketEventCursor", "TaskmarketEventUnsafeEarlyAdvance", 12, "invariant", "NoLostEventsOnCrash"),
    ("TaskmarketEventCursor", "TaskmarketEventUnsafeUnbounded", 12, "invariant", "BoundedEventAndNotificationState"),
    ("TaskmarketSupervisionGate", "TaskmarketSupervisionGate", 0, "ok", None),
    ("TaskmarketSupervisionGate", "TaskmarketGateUnsafeResumeBypass", 12, "invariant", "ProfileFailClosedAcrossAllOps"),
    ("TaskmarketSupervisionGate", "TaskmarketGateUnsafePausedBypass", 12, "invariant", "PausedBlocksNewCommitmentsOnly"),
    ("TaskmarketSupervisionGate", "TaskmarketGateUnsafeSelfVerifyPin", 12, "invariant", "WithdrawalPinServerVerifiedBeforeSign"),
    ("TaskmarketSupervisionGate", "TaskmarketGateUnsafeWalletOverwrite", 12, "invariant", "NoOverwriteExistingSealedWallet"),
    ("TaskmarketExecutionAndGuardrails", "TaskmarketExecutionAndGuardrails", 0, "ok", None),
    ("TaskmarketExecutionAndGuardrails", "TaskmarketUnsafePostDispatchRelease", 12, "invariant", "NoPostDispatchReleaseBypass"),
    ("TaskmarketExecutionAndGuardrails", "TaskmarketUnsafePausedOrUnpinned", 12, "invariant", "PausedAndPinEnforced"),
    ("TaskmarketExecutionAndGuardrails", "TaskmarketUnsafeResumeStuck", 13, "liveness", "ReconcilingEventuallyResolves"),
    ("DarkbloomAndSglQoS", "DarkbloomAndSglQoS", 0, "ok", None),
    ("DarkbloomAndSglQoS", "DarkbloomQoSUnsafeProfileBypass", 12, "invariant", "NoEarnOutsidePrivateCloud"),
    ("DarkbloomAndSglQoS", "DarkbloomQoSUnsafeBurstWipe", 12, "invariant", "BurstYieldPreservesEarnIntent"),
    ("DarkbloomAndSglQoS", "DarkbloomQoSUnsafeInstallStuck", 13, "liveness", "InstallEventuallyResolves"),
    ("MemoryGovernorAndKvCache", "MemoryGovernorAndKvCache", 0, "ok", None),
    ("MemoryGovernorAndKvCache", "MemoryGovernorUnsafeDoubleAcquire", 12, "invariant", "NoDualHeavyOverBudget"),
    ("MemoryGovernorAndKvCache", "MemoryGovernorUnsafeOrphanEvict", 12, "invariant", "NoOrphanedHeavyProcess"),
    ("MemoryGovernorAndKvCache", "MemoryGovernorUnsafeZeroKvKey", 12, "invariant", "NoAllZeroSealedKvKey"),
    ("ParallelDownloadLifecycle", "ParallelDownloadLifecycle", 0, "ok", None),
    ("ParallelDownloadLifecycle", "ParallelDownloadUnsafePreallocPercent", 12, "invariant", "PausedProgressReflectsCompletedSegments"),
    ("ParallelDownloadLifecycle", "ParallelDownloadUnsafeTaskLeak", 12, "invariant", "NoLeakedRangeTasksAfterStop"),
    ("ParallelDownloadLifecycle", "ParallelDownloadUnsafeUnverifiedCommit", 12, "invariant", "NoCommitWithoutSha256"),
    ("OrbioOAuthAndPrivateText", "OrbioOAuthAndPrivateText", 0, "ok", None),
    ("OrbioOAuthAndPrivateText", "OrbioOAuthUnsafeRefreshReplay", 12, "invariant", "NoRefreshTokenReplay"),
    ("OrbioOAuthAndPrivateText", "OrbioOAuthUnsafeBearerLeak", 12, "invariant", "NoBearerLeakToCollateralHosts"),
    ("OrbioOAuthAndPrivateText", "OrbioOAuthUnsafeSilentDowngrade", 12, "invariant", "NoSilentDowngradeToGateway"),
    ("OrbioOAuthAndPrivateText", "OrbioOAuthUnsafePostDispatchRetry", 12, "invariant", "NoAutoRetryAfterAmbiguousDispatch"),
    ("OrbioOAuthAndPrivateText", "OrbioOAuthUnsafeProfileLeak", 12, "invariant", "ZeroNetworkUnderRestrictedProfile"),
    ("OrbioOAuthAndPrivateText", "OrbioOAuthUnsafeUnverifiedRelease", 12, "invariant", "ReceiptVerifiedBeforeRelease"),
    ("OpenGradientOhttpAndX402", "OpenGradientOhttpAndX402", 0, "ok", None),
    ("OpenGradientOhttpAndX402", "OpenGradientUnsafeUnverifiedRelease", 12, "invariant", "NoUnverifiedRelease"),
    ("OpenGradientOhttpAndX402", "OpenGradientUnsafeSilentDowngrade", 12, "invariant", "NoSilentModeDowngrade"),
    ("OpenGradientOhttpAndX402", "OpenGradientUnsafeSettlementUpgrade", 12, "invariant", "NoSilentSettlementUpgrade"),
    ("OpenGradientOhttpAndX402", "OpenGradientUnsafeDoubleX402Sign", 12, "invariant", "NoDoubleX402SignWhileUncertain"),
    ("OpenGradientOhttpAndX402", "OpenGradientUnsafeProfileLeak", 12, "invariant", "NoProfileLeak"),
    ("OpenGradientOhttpAndX402", "OpenGradientUnsafeUnpinnedTls", 12, "invariant", "NoUnpinnedDirectTls"),
    ("EmergencyLockdownPropagation", "EmergencyLockdownPropagation", 0, "ok", None),
    ("EmergencyLockdownPropagation", "EmergencyLockdownUnsafeZcashLeak", 12, "invariant", "NoZcashOnlineUnderLocalOnly"),
    ("EmergencyLockdownPropagation", "EmergencyLockdownUnsafeHandoffRespawn", 12, "invariant", "NoHandoffRespawnAfterLockdown"),
    ("EmergencyLockdownPropagation", "EmergencyLockdownUnsafeSilentUnlock", 12, "invariant", "NoSilentUnlockOfLockedShieldedWallet"),
    ("ZcashWalletLifecycle", "ZcashWalletLifecycle", 0, "ok", None),
    ("ZcashWalletLifecycle", "ZcashWalletUnsafeDualWorker", 12, "invariant", "SingleSqlcipherWorker"),
    ("ZcashWalletLifecycle", "ZcashWalletUnsafeOutcomeDrop", 12, "invariant", "BroadcastErrorPreservesOutcomeUnknown"),
    ("ZcashWalletLifecycle", "ZcashWalletUnsafeLockRevert", 12, "invariant", "LockedNeverRevertsToReady"),
    ("McpFirewallAndBudgetGrants", "McpFirewallAndBudgetGrants", 0, "ok", None),
    ("McpFirewallAndBudgetGrants", "McpFirewallUnsafeBatchBypass", 12, "invariant", "NoBatchOrSplitFrameBypass"),
    ("McpFirewallAndBudgetGrants", "McpFirewallUnsafeInjectionSkip", 12, "invariant", "SecretScrubNeverSkipsInjectionScan"),
    ("McpFirewallAndBudgetGrants", "McpFirewallUnsafeBudgetFailOpen", 12, "invariant", "ExhaustedBudgetNeverFailsOpen"),
    ("CircleGatewayAndTempoPersistence", "CircleGatewayAndTempoPersistence", 0, "ok", None),
    ("CircleGatewayAndTempoPersistence", "CircleGatewayUnsafeLostAttestation", 12, "invariant", "AttestationPersistedBeforeMint"),
    ("CircleGatewayAndTempoPersistence", "CircleGatewayUnsafeDuplicateTempo", 12, "invariant", "CorruptDepositNeverOpensSecondChannel"),
    ("CircleGatewayAndTempoPersistence", "CircleGatewayUnsafeCancelWriteRace", 12, "invariant", "NoConcurrentDepositWriteAfterCancel"),
    ("MultiWindowHudAndHibernation", "MultiWindowHudAndHibernation", 0, "ok", None),
    ("MultiWindowHudAndHibernation", "MultiWindowHudUnsafeLostBootEvent", 12, "invariant", "NoLostEventOnColdBoot"),
    ("MultiWindowHudAndHibernation", "MultiWindowHudUnsafePreviewClobber", 12, "invariant", "PreviewNeverClobbersLivePrompt"),
    ("MultiWindowHudAndHibernation", "MultiWindowHudUnsafePromptResurrect", 12, "invariant", "ResolvedPromptNeverResurrects"),
    ("MacOsModelDownloadAndDirectSender", "MacOsModelDownloadAndDirectSender", 0, "ok", None),
    ("MacOsModelDownloadAndDirectSender", "MacOsLifecycleUnsafeDownloadWedge", 12, "invariant", "NoPermanentDownloadingWedge"),
    ("MacOsModelDownloadAndDirectSender", "MacOsLifecycleUnsafeDualDirectSender", 12, "invariant", "SingleActiveDirectSender"),
    ("MacOsModelDownloadAndDirectSender", "MacOsLifecycleUnsafeDualDoorListener", 12, "invariant", "NoDuplicateDoorListener"),
    ("PhoneCompanionBrokerAndLock", "PhoneCompanionBrokerAndLock", 0, "ok", None),
    ("PhoneCompanionBrokerAndLock", "PhoneCompanionUnsafeHolBlock", 12, "invariant", "EmergencyLockNotBlockedByChat"),
    ("PhoneCompanionBrokerAndLock", "PhoneCompanionUnsafeUnpairUnlock", 12, "invariant", "UnpairPreservesMeshLock"),
    ("PhoneCompanionBrokerAndLock", "PhoneCompanionUnsafeApprovalBypass", 12, "invariant", "ApprovalRequiresVerifiedPubkeyAndNoPendingEvict"),
    ("ChatTurnAndDraftLifecycle", "ChatTurnAndDraftLifecycle", 0, "ok", None),
    ("ChatTurnAndDraftLifecycle", "ChatLifecycleUnsafeResurrect", 12, "invariant", "DeletedChatNeverResurrects"),
    ("ChatTurnAndDraftLifecycle", "ChatLifecycleUnsafeCrossReview", 12, "invariant", "SwitchNeverCrossesChatReview"),
    ("ChatTurnAndDraftLifecycle", "ChatLifecycleUnsafeDoubleSubmit", 12, "invariant", "NoDoubleSubmitWhileCheckingCloud"),
    ("ShieldedGrantLedger", "ShieldedGrantLedger", 0, "ok", None),
    ("ShieldedGrantLedger", "ShieldedGrantUnsafeRaceOverspend", 12, "invariant", "NoBudgetOverspend"),
    ("ShieldedGrantLedger", "ShieldedGrantUnsafeEvictActive", 12, "invariant", "NoActiveReservationEvicted"),
    ("ShieldedGrantLedger", "ShieldedGrantUnsafeCrashDrop", 12, "invariant", "CrashPreservesHoldAsOutcomeUnknown"),
    ("ShieldedGrantLedger", "ShieldedGrantUnsafeGuardBypass", 12, "invariant", "HostGuardrailEnforcedBeforeReserve"),
    ("EphemeralAllocationAndAck", "EphemeralAllocationAndAck", 0, "ok", None),
    ("EphemeralAllocationAndAck", "EphemeralUnsafePhantomFunded", 12, "invariant", "NoPhantomFundedVault"),
    ("EphemeralAllocationAndAck", "EphemeralUnsafeStaleRiskAck", 12, "invariant", "NoSubmitWithStaleRiskAck"),
    ("EphemeralAllocationAndAck", "EphemeralUnsafeFailOpenCeremony", 12, "invariant", "CeremonyFailClosedAndGenMatch"),
    ("ModelDistributionLifecycle", "ModelDistributionLifecycle", 0, "ok", None),
    ("ModelDistributionLifecycle", "ModelDistributionUnsafeUnverifiedReceipt", 12, "invariant", "NoReceiptWithoutCompleteSha256"),
    ("ModelDistributionLifecycle", "ModelDistributionUnsafeSeedWithoutGrant", 12, "invariant", "NoSeedWithoutCommittedPayloadAndGrant"),
    ("ModelDistributionLifecycle", "ModelDistributionUnsafeGcLiveLease", 12, "invariant", "NoGcOfLiveLease"),
    ("ModelDistributionLifecycle", "ModelDistributionUnsafeRevocationResurrection", 12, "invariant", "NoPermissionResurrectionAfterRevocation"),
    ("ModelDistributionLifecycle", "ModelDistributionUnsafeDualStagingWriter", 12, "invariant", "SingleWriterPerStagingTarget"),
]

CONFORM_CHECKS = [
    ("ModeIsolation", "ModeIsolation", "mode-isolation-valid.jsonl", 0, None),
    ("ModeIsolation", "ModeIsolation", "mode-isolation-leak.jsonl", 20, None),
    ("ModeIsolation", "ModeIsolationUnsafeLeak", "mode-isolation-leak.jsonl", 12, "NoLocalAccessToCloud"),
    ("CloakDoorFailClosed", "CloakDoorFailClosed", "cloakdoor-failclosed-valid.jsonl", 0, None),
    ("CloakDoorFailClosed", "CloakDoorFailClosed", "cloakdoor-fallback-bug.jsonl", 20, None),
    ("CloakDoorFailClosed", "CloakDoorUnsafeFallback", "cloakdoor-fallback-bug.jsonl", 12, "NoRawFallbackOnRewriterError"),
    ("ZkApiExpiryGuard", "ZkApiExpiryGuard", "zkapi-expiry-valid.jsonl", 0, None),
    ("ZkApiExpiryGuard", "ZkApiExpiryGuard", "zkapi-expiry-gas-bug.jsonl", 20, None),
    ("ZkApiExpiryGuard", "ZkApiExpiryGuardUnsafeGas", "zkapi-expiry-gas-bug.jsonl", 12, "NoGasShortfallFreeze"),
    ("TempoChannel", "TempoChannel", "tempo-channel-valid.jsonl", 0, None),
    ("TempoChannel", "TempoChannel", "tempo-channel-early-bug.jsonl", 20, None),
    ("TempoChannel", "TempoChannelUnsafeGrace", "tempo-channel-early-bug.jsonl", 12, "GracePeriodRespected"),
    ("SessionHistoryIsolation", "SessionHistoryIsolation", "session-isolation-valid.jsonl", 0, None),
    ("SessionHistoryIsolation", "SessionHistoryIsolation", "session-isolation-bypass-bug.jsonl", 20, None),
    (
        "SessionHistoryIsolation",
        "SessionHistoryUnsafeToolRead",
        "session-isolation-bypass-bug.jsonl",
        12,
        "NoEncodedRedactionBypass",
    ),
    ("GuestFilesystemIsolation", "GuestFilesystemIsolation", "guest-fs-isolation-valid.jsonl", 0, None),
    ("GuestFilesystemIsolation", "GuestFilesystemIsolation", "guest-fs-symlink-bug.jsonl", 20, None),
    (
        "GuestFilesystemIsolation",
        "GuestFilesystemUnsafeSymlink",
        "guest-fs-symlink-bug.jsonl",
        12,
        "NoSymlinkEscapeToProtectedPath",
    ),
    ("SpendLedger", "SpendLedger", "spend-ledger-valid.jsonl", 0, None),
    ("SpendLedger", "SpendLedger", "spend-ledger-postdispatch-stop-bug.jsonl", 20, None),
    (
        "SpendLedger",
        "SpendLedgerUnsafePostDispatchRelease",
        "spend-ledger-postdispatch-stop-bug.jsonl",
        12,
        "NoPostDispatchReleaseBypass",
    ),
    ("SpendLedger", "SpendLedger", "spend-ledger-clock-rollback-bug.jsonl", 20, None),
    (
        "SpendLedger",
        "SpendLedgerUnsafeClockRollback",
        "spend-ledger-clock-rollback-bug.jsonl",
        12,
        "NoSpendPastDailyCap",
    ),
    ("ArcBridgeJournal", "ArcBridgeJournal", "arc-bridge-valid.jsonl", 0, None),
    ("ArcBridgeJournal", "ArcBridgeJournal", "arc-bridge-double-claim-bug.jsonl", 20, None),
    (
        "ArcBridgeJournal",
        "ArcBridgeUnsafeDoubleClaim",
        "arc-bridge-double-claim-bug.jsonl",
        12,
        "NoDoubleClaim",
    ),
    ("ArcBridgeJournal", "ArcBridgeJournal", "arc-bridge-corrupt-drop-bug.jsonl", 20, None),
    (
        "ArcBridgeJournal",
        "ArcBridgeUnsafeCorruptDrop",
        "arc-bridge-corrupt-drop-bug.jsonl",
        12,
        "NoLostPendingBurnOnCorruptJournal",
    ),
    ("SecurityProfileGate", "SecurityProfileGate", "security-profile-valid.jsonl", 0, None),
    ("SecurityProfileGate", "SecurityProfileGate", "security-profile-direct-bypass-bug.jsonl", 20, None),
    (
        "SecurityProfileGate",
        "SecurityProfileUnsafeDirectBypass",
        "security-profile-direct-bypass-bug.jsonl",
        12,
        "NoDirectCloudOutsidePrivateCloud",
    ),
    ("SecurityProfileGate", "SecurityProfileGate", "security-profile-restart-race-bug.jsonl", 20, None),
    (
        "SecurityProfileGate",
        "SecurityProfileUnsafePreparedRace",
        "security-profile-restart-race-bug.jsonl",
        12,
        "NoNewCloudStartUnderLocalOnly",
    ),
    ("ShieldedWallet", "ShieldedWallet", "shielded-wallet-valid.jsonl", 0, None),
    ("ShieldedWallet", "ShieldedWallet", "shielded-wallet-double-send-bug.jsonl", 20, None),
    (
        "ShieldedWallet",
        "ShieldedWalletUnsafeDoubleSend",
        "shielded-wallet-double-send-bug.jsonl",
        12,
        "NoDoubleBroadcastPerQuote",
    ),
    ("ShieldedWallet", "ShieldedWallet", "shielded-wallet-fee-drift-bug.jsonl", 20, None),
    (
        "ShieldedWallet",
        "ShieldedWalletUnsafeFeeDrift",
        "shielded-wallet-fee-drift-bug.jsonl",
        12,
        "NoBroadcastWhenFeeChanged",
    ),
    ("KeychainKeySafety", "KeychainKeySafety", "keychain-safety-valid.jsonl", 0, None),
    ("KeychainKeySafety", "KeychainKeySafety", "keychain-dev-legacy-bug.jsonl", 20, None),
    (
        "KeychainKeySafety",
        "KeychainKeyUnsafeDevLegacyTouch",
        "keychain-dev-legacy-bug.jsonl",
        12,
        "NoLegacyKeychainTouchInIsolatedDev",
    ),
    ("ShieldedWalletBroadcast", "ShieldedWalletBroadcast", "shielded-broadcast-valid.jsonl", 0, None),
    ("ShieldedWalletBroadcast", "ShieldedWalletBroadcast", "shielded-broadcast-doublepay-bug.jsonl", 20, None),
    (
        "ShieldedWalletBroadcast",
        "ShieldedWalletBroadcastUnsafeDoublePay",
        "shielded-broadcast-doublepay-bug.jsonl",
        12,
        "NoDoublePaymentOnBroadcasterRetry",
    ),
    ("ShieldedWalletBroadcast", "ShieldedWalletBroadcast", "shielded-broadcast-clearnet-bug.jsonl", 20, None),
    (
        "ShieldedWalletBroadcast",
        "ShieldedWalletBroadcastUnsafeClearnetLeak",
        "shielded-broadcast-clearnet-bug.jsonl",
        12,
        "NoClearnetLeakUnderTorPolicy",
    ),
    ("ShieldedWalletPhase3SwapAndAIFund", "ShieldedWalletPhase3SwapAndAIFund", "phase3-swap-ai-valid.jsonl", 0, None),
    ("ShieldedWalletPhase3SwapAndAIFund", "ShieldedWalletPhase3SwapAndAIFund", "phase3-replay-bug.jsonl", 20, None),
    (
        "ShieldedWalletPhase3SwapAndAIFund",
        "ShieldedWalletPhase3UnsafeReplay",
        "phase3-replay-bug.jsonl",
        12,
        "NoReplayOrTamperedQuoteExecution",
    ),
    ("ShieldedWalletPhase3SwapAndAIFund", "ShieldedWalletPhase3SwapAndAIFund", "phase3-ephemeral-reuse-bug.jsonl", 20, None),
    (
        "ShieldedWalletPhase3SwapAndAIFund",
        "ShieldedWalletPhase3UnsafeEphemeral",
        "phase3-ephemeral-reuse-bug.jsonl",
        12,
        "NoEphemeralReuseOrEOALinkage",
    ),
    ("ShieldedWalletPhase3SwapAndAIFund", "ShieldedWalletPhase3SwapAndAIFund", "phase3-sweep-eoa-bug.jsonl", 20, None),
    (
        "ShieldedWalletPhase3SwapAndAIFund",
        "ShieldedWalletPhase3UnsafeSweepToMainEOA",
        "phase3-sweep-eoa-bug.jsonl",
        12,
        "NoEphemeralSweepToMainEOA",
    ),
    ("SurplusPaymentAndPrivacy", "SurplusPaymentAndPrivacy", "surplus-payment-valid.jsonl", 0, None),
    ("SurplusPaymentAndPrivacy", "SurplusPaymentAndPrivacy", "surplus-zdr-downgrade-bug.jsonl", 20, None),
    ("SurplusPaymentAndPrivacy", "SurplusUnsafeZdrDowngrade", "surplus-zdr-downgrade-bug.jsonl", 12, "NoZdrSilentDowngrade"),
    ("ShieldedWalletHardwareCustody", "ShieldedWalletHardwareCustody", "hardware-custody-valid.jsonl", 0, None),
    ("ShieldedWalletHardwareCustody", "ShieldedWalletHardwareCustody", "hardware-custody-unsafe-version-bug.jsonl", 20, None),
    (
        "ShieldedWalletHardwareCustody",
        "ShieldedWalletHardwareUnsafeVersion",
        "hardware-custody-unsafe-version-bug.jsonl",
        12,
        "NoUnsafeFirmwareOrAppDerivation",
    ),
    ("ShieldedWalletHardwareCustody", "ShieldedWalletHardwareCustody", "hardware-custody-bluetooth-bug.jsonl", 20, None),
    (
        "ShieldedWalletHardwareCustody",
        "ShieldedWalletHardwareUnsafeBluetooth",
        "hardware-custody-bluetooth-bug.jsonl",
        12,
        "NoBluetoothOrWirelessDerivation",
    ),
    ("PrivacyPoolsV2Lifecycle", "PrivacyPoolsV2Lifecycle", "privacy-pools-v2-valid.jsonl", 0, None),
    ("PrivacyPoolsV2Lifecycle", "PrivacyPoolsV2Lifecycle", "ppv2-lost-response-recovery-valid.jsonl", 0, None),
    ("PrivacyPoolsV2Lifecycle", "PrivacyPoolsV2Lifecycle", "privacy-pools-v2-asp-pending-bug.jsonl", 20, None),
    (
        "PrivacyPoolsV2Lifecycle",
        "PrivacyPoolsV2UnsafeAspPending",
        "privacy-pools-v2-asp-pending-bug.jsonl",
        12,
        "NoSpendOfPendingAspNote",
    ),
    ("PrivacyPoolsV2Lifecycle", "PrivacyPoolsV2Lifecycle", "privacy-pools-v2-double-spend-bug.jsonl", 20, None),
    (
        "PrivacyPoolsV2Lifecycle",
        "PrivacyPoolsV2UnsafeDoubleSpend",
        "privacy-pools-v2-double-spend-bug.jsonl",
        12,
        "NoDoubleSpendAfterTimeoutOrCrash",
    ),
    ("RegentsAccountLink", "RegentsAccountLink", "regents-account-valid.jsonl", 0, None),
    ("RegentsAccountLink", "RegentsAccountLink", "regents-account-profile-leak-bug.jsonl", 20, None),
    (
        "RegentsAccountLink",
        "RegentsAccountUnsafeProfileLeak",
        "regents-account-profile-leak-bug.jsonl",
        12,
        "NoNetworkInRestrictedProfiles",
    ),
    ("RegentsAccountLink", "RegentsAccountLink", "regents-account-replay-bug.jsonl", 20, None),
    (
        "RegentsAccountLink",
        "RegentsAccountUnsafeReplay",
        "regents-account-replay-bug.jsonl",
        12,
        "NoReplayOrExpiredApproval",
    ),
    ("PqFramesAccountLifecycle", "PqFramesAccountLifecycle", "pq-frames-valid.jsonl", 0, None),
    ("PqFramesAccountLifecycle", "PqFramesAccountLifecycle", "pq-frames-partial-revert-bug.jsonl", 20, None),
    (
        "PqFramesAccountLifecycle",
        "PqFramesUnsafePartialRevert",
        "pq-frames-partial-revert-bug.jsonl",
        12,
        "NoFalseSuccessOnPartialFrameRevert",
    ),
    ("PqFramesAccountLifecycle", "PqFramesAccountLifecycle", "pq-frames-clearnet-bypass-bug.jsonl", 20, None),
    (
        "PqFramesAccountLifecycle",
        "PqFramesUnsafeClearnetBypass",
        "pq-frames-clearnet-bypass-bug.jsonl",
        12,
        "NoClearnetBrokerBypass",
    ),
    ("ShieldedWalletLeanPcs", "ShieldedWalletLeanPcs", "lean-pcs-valid.jsonl", 0, None),
    ("ShieldedWalletLeanPcs", "ShieldedWalletLeanPcs", "lean-pcs-trust-ack-bug.jsonl", 20, None),
    (
        "ShieldedWalletLeanPcs",
        "ShieldedWalletLeanPcsUnsafeTrustAck",
        "lean-pcs-trust-ack-bug.jsonl",
        12,
        "NoUnverifiedAggregateTrustedAsFinal",
    ),
    ("ShieldedWalletLeanPcs", "ShieldedWalletLeanPcs", "lean-pcs-nonzk-real-witness-bug.jsonl", 20, None),
    (
        "ShieldedWalletLeanPcs",
        "ShieldedWalletLeanPcsUnsafeNonZkRealWitness",
        "lean-pcs-nonzk-real-witness-bug.jsonl",
        12,
        "NoSpecOrHidingModeViolation",
    ),
    ("RuntimePackLifecycle", "RuntimePackLifecycle", "runtime-pack-valid.jsonl", 0, None),
    ("RuntimePackLifecycle", "RuntimePackLifecycle", "runtime-pack-token-race-bug.jsonl", 20, None),
    ("RuntimePackLifecycle", "RuntimePackUnsafeTokenRace", "runtime-pack-token-race-bug.jsonl", 12, "NoStaleTaskClobber"),
    ("RuntimePackLifecycle", "RuntimePackLifecycle", "runtime-pack-stalepin-bug.jsonl", 20, None),
    ("RuntimePackLifecycle", "RuntimePackUnsafeStalePinUpgrade", "runtime-pack-stalepin-bug.jsonl", 12, "NoUnverifiedStalePinMarkedInstalled"),
    ("WalletSessionCoordinator", "WalletSessionCoordinator", "wallet-session-valid.jsonl", 0, None),
    ("WalletSessionCoordinator", "WalletSessionCoordinator", "wallet-session-cross-chain-bug.jsonl", 20, None),
    ("WalletSessionCoordinator", "WalletSessionUnsafeCrossChainSpend", "wallet-session-cross-chain-bug.jsonl", 12, "NoCrossChainSpendAfterAuth"),
    ("WalletSessionCoordinator", "WalletSessionCoordinator", "wallet-session-forget-order-bug.jsonl", 20, None),
    ("WalletSessionCoordinator", "WalletSessionUnsafeForgetOrder", "wallet-session-forget-order-bug.jsonl", 12, "NoStateWipeWithoutVaultDelete"),
    ("PrivacyPoolsWorkerAndReconcile", "PrivacyPoolsWorkerAndReconcile", "ppv2-worker-reconcile-valid.jsonl", 0, None),
    ("PrivacyPoolsWorkerAndReconcile", "PrivacyPoolsWorkerAndReconcile", "ppv2-worker-locked-prove-bug.jsonl", 20, None),
    ("PrivacyPoolsWorkerAndReconcile", "PrivacyPoolsWorkerUnsafeLockedProve", "ppv2-worker-locked-prove-bug.jsonl", 12, "NoProvingWithLockedWorker"),
    ("PrivacyPoolsWorkerAndReconcile", "PrivacyPoolsWorkerAndReconcile", "ppv2-worker-phantom-deposit-bug.jsonl", 20, None),
    ("PrivacyPoolsWorkerAndReconcile", "PrivacyPoolsWorkerUnsafePhantomDeposit", "ppv2-worker-phantom-deposit-bug.jsonl", 12, "NoPhantomNoteOrSecretAfterDepositRevert"),
    ("WalletEnginePersistenceAndRetry", "WalletEnginePersistenceAndRetry", "wallet-engine-persistence-valid.jsonl", 0, None),
    ("WalletEnginePersistenceAndRetry", "WalletEnginePersistenceAndRetry", "wallet-engine-dropped-metadata-bug.jsonl", 20, None),
    ("WalletEnginePersistenceAndRetry", "WalletEngineUnsafeDroppedMetadata", "wallet-engine-dropped-metadata-bug.jsonl", 12, "NoDroppedPreBroadcastMetadata"),
    ("WalletEnginePersistenceAndRetry", "WalletEnginePersistenceAndRetry", "wallet-engine-7702-retry-bug.jsonl", 20, None),
    ("WalletEnginePersistenceAndRetry", "WalletEngineUnsafe7702DisjointRetry", "wallet-engine-7702-retry-bug.jsonl", 12, "No7702DoubleSpendOnRetry"),
    ("TaskmarketOpPaymentIntent", "TaskmarketOpPaymentIntent", "taskmarket-op-valid.jsonl", 0, None),
    ("TaskmarketOpPaymentIntent", "TaskmarketOpPaymentIntent", "taskmarket-op-409-release-bug.jsonl", 20, None),
    ("TaskmarketOpPaymentIntent", "TaskmarketOpUnsafe409Release", "taskmarket-op-409-release-bug.jsonl", 12, "NoPrematureSpendRelease"),
    ("TaskmarketOpPaymentIntent", "TaskmarketOpPaymentIntent", "taskmarket-op-reentry-bug.jsonl", 20, None),
    ("TaskmarketOpPaymentIntent", "TaskmarketOpUnsafeReentry", "taskmarket-op-reentry-bug.jsonl", 12, "NoTerminalReentry"),
    ("TaskmarketArtifactUpload", "TaskmarketArtifactUpload", "taskmarket-artifact-valid.jsonl", 0, None),
    ("TaskmarketArtifactUpload", "TaskmarketArtifactUpload", "taskmarket-artifact-empty-body-bug.jsonl", 20, None),
    ("TaskmarketArtifactUpload", "TaskmarketArtifactUnsafeEmptyBody", "taskmarket-artifact-empty-body-bug.jsonl", 12, "NonEmptySubmitBodyAcrossOps"),
    ("TaskmarketArtifactUpload", "TaskmarketArtifactUpload", "taskmarket-artifact-binary-clean-bug.jsonl", 20, None),
    ("TaskmarketArtifactUpload", "TaskmarketArtifactUnsafeBinaryClean", "taskmarket-artifact-binary-clean-bug.jsonl", 12, "NoSilentBinaryClean"),
    ("TaskmarketEventCursor", "TaskmarketEventCursor", "taskmarket-event-valid.jsonl", 0, None),
    ("TaskmarketEventCursor", "TaskmarketEventCursor", "taskmarket-event-cross-chain-bug.jsonl", 20, None),
    ("TaskmarketEventCursor", "TaskmarketEventUnsafeCrossChain", "taskmarket-event-cross-chain-bug.jsonl", 12, "ChainWalletScopedCursor"),
    ("TaskmarketSupervisionGate", "TaskmarketSupervisionGate", "taskmarket-gate-valid.jsonl", 0, None),
    ("TaskmarketSupervisionGate", "TaskmarketSupervisionGate", "taskmarket-gate-self-verify-bug.jsonl", 20, None),
    ("TaskmarketSupervisionGate", "TaskmarketGateUnsafeSelfVerifyPin", "taskmarket-gate-self-verify-bug.jsonl", 12, "WithdrawalPinServerVerifiedBeforeSign"),
    ("TaskmarketSupervisionGate", "TaskmarketSupervisionGate", "taskmarket-gate-wallet-overwrite-bug.jsonl", 20, None),
    ("TaskmarketSupervisionGate", "TaskmarketGateUnsafeWalletOverwrite", "taskmarket-gate-wallet-overwrite-bug.jsonl", 12, "NoOverwriteExistingSealedWallet"),
    ("TaskmarketExecutionAndGuardrails", "TaskmarketExecutionAndGuardrails", "taskmarket-valid.jsonl", 0, None),
    ("TaskmarketExecutionAndGuardrails", "TaskmarketExecutionAndGuardrails", "taskmarket-release-bug.jsonl", 20, None),
    ("TaskmarketExecutionAndGuardrails", "TaskmarketUnsafePostDispatchRelease", "taskmarket-release-bug.jsonl", 12, "NoPostDispatchReleaseBypass"),
    ("TaskmarketExecutionAndGuardrails", "TaskmarketExecutionAndGuardrails", "taskmarket-paused-bug.jsonl", 20, None),
    ("TaskmarketExecutionAndGuardrails", "TaskmarketUnsafePausedOrUnpinned", "taskmarket-paused-bug.jsonl", 12, "PausedAndPinEnforced"),
    ("DarkbloomAndSglQoS", "DarkbloomAndSglQoS", "darkbloom-qos-valid.jsonl", 0, None),
    ("DarkbloomAndSglQoS", "DarkbloomAndSglQoS", "darkbloom-qos-profile-bug.jsonl", 20, None),
    ("DarkbloomAndSglQoS", "DarkbloomQoSUnsafeProfileBypass", "darkbloom-qos-profile-bug.jsonl", 12, "NoEarnOutsidePrivateCloud"),
    ("DarkbloomAndSglQoS", "DarkbloomAndSglQoS", "darkbloom-qos-burst-bug.jsonl", 20, None),
    ("DarkbloomAndSglQoS", "DarkbloomQoSUnsafeBurstWipe", "darkbloom-qos-burst-bug.jsonl", 12, "BurstYieldPreservesEarnIntent"),
    ("MemoryGovernorAndKvCache", "MemoryGovernorAndKvCache", "memory-kv-valid.jsonl", 0, None),
    ("MemoryGovernorAndKvCache", "MemoryGovernorAndKvCache", "memory-kv-zero-key-bug.jsonl", 20, None),
    ("MemoryGovernorAndKvCache", "MemoryGovernorUnsafeZeroKvKey", "memory-kv-zero-key-bug.jsonl", 12, "NoAllZeroSealedKvKey"),
    ("MemoryGovernorAndKvCache", "MemoryGovernorAndKvCache", "memory-kv-orphan-bug.jsonl", 20, None),
    ("MemoryGovernorAndKvCache", "MemoryGovernorUnsafeOrphanEvict", "memory-kv-orphan-bug.jsonl", 12, "NoOrphanedHeavyProcess"),
    ("ParallelDownloadLifecycle", "ParallelDownloadLifecycle", "parallel-download-valid.jsonl", 0, None),
    ("ParallelDownloadLifecycle", "ParallelDownloadLifecycle", "parallel-download-prealloc-bug.jsonl", 20, None),
    ("ParallelDownloadLifecycle", "ParallelDownloadUnsafePreallocPercent", "parallel-download-prealloc-bug.jsonl", 12, "PausedProgressReflectsCompletedSegments"),
    ("ParallelDownloadLifecycle", "ParallelDownloadLifecycle", "parallel-download-leak-bug.jsonl", 20, None),
    ("ParallelDownloadLifecycle", "ParallelDownloadUnsafeTaskLeak", "parallel-download-leak-bug.jsonl", 12, "NoLeakedRangeTasksAfterStop"),
    ("OrbioOAuthAndPrivateText", "OrbioOAuthAndPrivateText", "orbio-valid.jsonl", 0, None),
    ("OrbioOAuthAndPrivateText", "OrbioOAuthAndPrivateText", "orbio-bearer-leak-bug.jsonl", 20, None),
    ("OrbioOAuthAndPrivateText", "OrbioOAuthUnsafeBearerLeak", "orbio-bearer-leak-bug.jsonl", 12, "NoBearerLeakToCollateralHosts"),
    ("OrbioOAuthAndPrivateText", "OrbioOAuthAndPrivateText", "orbio-downgrade-bug.jsonl", 20, None),
    ("OrbioOAuthAndPrivateText", "OrbioOAuthUnsafeSilentDowngrade", "orbio-downgrade-bug.jsonl", 12, "NoSilentDowngradeToGateway"),
    ("OpenGradientOhttpAndX402", "OpenGradientOhttpAndX402", "opengradient-valid.jsonl", 0, None),
    ("OpenGradientOhttpAndX402", "OpenGradientOhttpAndX402", "opengradient-unverified-release-bug.jsonl", 20, None),
    ("OpenGradientOhttpAndX402", "OpenGradientUnsafeUnverifiedRelease", "opengradient-unverified-release-bug.jsonl", 12, "NoUnverifiedRelease"),
    ("OpenGradientOhttpAndX402", "OpenGradientOhttpAndX402", "opengradient-downgrade-bug.jsonl", 20, None),
    ("OpenGradientOhttpAndX402", "OpenGradientUnsafeSilentDowngrade", "opengradient-downgrade-bug.jsonl", 12, "NoSilentModeDowngrade"),
    ("EmergencyLockdownPropagation", "EmergencyLockdownPropagation", "emergency-lockdown-valid.jsonl", 0, None),
    ("EmergencyLockdownPropagation", "EmergencyLockdownPropagation", "emergency-lockdown-handoff-respawn-bug.jsonl", 20, None),
    ("EmergencyLockdownPropagation", "EmergencyLockdownUnsafeHandoffRespawn", "emergency-lockdown-handoff-respawn-bug.jsonl", 12, "NoHandoffRespawnAfterLockdown"),
    ("ZcashWalletLifecycle", "ZcashWalletLifecycle", "zcash-wallet-valid.jsonl", 0, None),
    ("ZcashWalletLifecycle", "ZcashWalletLifecycle", "zcash-wallet-outcome-drop-bug.jsonl", 20, None),
    ("ZcashWalletLifecycle", "ZcashWalletUnsafeOutcomeDrop", "zcash-wallet-outcome-drop-bug.jsonl", 12, "BroadcastErrorPreservesOutcomeUnknown"),
    ("McpFirewallAndBudgetGrants", "McpFirewallAndBudgetGrants", "mcp-firewall-budget-valid.jsonl", 0, None),
    ("McpFirewallAndBudgetGrants", "McpFirewallAndBudgetGrants", "mcp-firewall-injection-skip-bug.jsonl", 20, None),
    ("McpFirewallAndBudgetGrants", "McpFirewallUnsafeInjectionSkip", "mcp-firewall-injection-skip-bug.jsonl", 12, "SecretScrubNeverSkipsInjectionScan"),
    ("CircleGatewayAndTempoPersistence", "CircleGatewayAndTempoPersistence", "circle-gateway-tempo-valid.jsonl", 0, None),
    ("CircleGatewayAndTempoPersistence", "CircleGatewayAndTempoPersistence", "circle-gateway-corrupt-tempo-bug.jsonl", 20, None),
    ("CircleGatewayAndTempoPersistence", "CircleGatewayUnsafeDuplicateTempo", "circle-gateway-corrupt-tempo-bug.jsonl", 12, "CorruptDepositNeverOpensSecondChannel"),
    ("MultiWindowHudAndHibernation", "MultiWindowHudAndHibernation", "multi-window-hud-valid.jsonl", 0, None),
    ("MultiWindowHudAndHibernation", "MultiWindowHudAndHibernation", "multi-window-hud-resurrect-bug.jsonl", 20, None),
    ("MultiWindowHudAndHibernation", "MultiWindowHudUnsafePromptResurrect", "multi-window-hud-resurrect-bug.jsonl", 12, "ResolvedPromptNeverResurrects"),
    ("MacOsModelDownloadAndDirectSender", "MacOsModelDownloadAndDirectSender", "macos-download-sender-valid.jsonl", 0, None),
    ("MacOsModelDownloadAndDirectSender", "MacOsModelDownloadAndDirectSender", "macos-download-wedge-bug.jsonl", 20, None),
    ("MacOsModelDownloadAndDirectSender", "MacOsLifecycleUnsafeDownloadWedge", "macos-download-wedge-bug.jsonl", 12, "NoPermanentDownloadingWedge"),
    ("PhoneCompanionBrokerAndLock", "PhoneCompanionBrokerAndLock", "phone-companion-valid.jsonl", 0, None),
    ("PhoneCompanionBrokerAndLock", "PhoneCompanionBrokerAndLock", "phone-companion-unpair-unlock-bug.jsonl", 20, None),
    ("PhoneCompanionBrokerAndLock", "PhoneCompanionUnsafeUnpairUnlock", "phone-companion-unpair-unlock-bug.jsonl", 12, "UnpairPreservesMeshLock"),
    ("ChatTurnAndDraftLifecycle", "ChatTurnAndDraftLifecycle", "chat-turn-draft-valid.jsonl", 0, None),
    ("ChatTurnAndDraftLifecycle", "ChatTurnAndDraftLifecycle", "chat-turn-resurrect-bug.jsonl", 20, None),
    ("ChatTurnAndDraftLifecycle", "ChatLifecycleUnsafeResurrect", "chat-turn-resurrect-bug.jsonl", 12, "DeletedChatNeverResurrects"),
]

POLICY_BOUNDARY = "cloak-guest-boundary.yaml"
POLICY_READONLY_BOUNDARY = "cloak-guest-readonly-boundary.yaml"
POLICY_CHECKS = [
    (POLICY_BOUNDARY, "cloak-guest-candidate-valid.yaml", 0, "within_boundary", None, None),
    (POLICY_BOUNDARY, "cloak-guest-candidate-unsafe-egress.yaml", 1, "exceeds_boundary", "network", None),
    (POLICY_BOUNDARY, "cloak-guest-candidate-unsafe-l4-exfil.yaml", 1, "exceeds_boundary", "network", None),
    (POLICY_BOUNDARY, "cloak-guest-candidate-unsafe-root.yaml", 1, "exceeds_boundary", "process", None),
    (
        POLICY_READONLY_BOUNDARY,
        "cloak-guest-candidate-unsafe-fs-wrapper.yaml",
        1,
        "exceeds_boundary",
        "filesystem",
        "/opt/cloak/wrapper",
    ),
    (
        POLICY_READONLY_BOUNDARY,
        "cloak-guest-candidate-unsafe-fs-paydisk.yaml",
        1,
        "exceeds_boundary",
        "filesystem",
        "/var/lib/cloak-pay",
    ),
]


def resolve_everystate() -> Path:
    env_bin = os.environ.get("EVERYSTATE_BIN")
    if env_bin and Path(env_bin).is_file():
        return Path(env_bin)
    if EVERYSTATE.is_file():
        return EVERYSTATE
    raise SystemExit(
        f"everystate binary not found at {EVERYSTATE}; run `npm ci --ignore-scripts` in {HERE}"
    )


def resolve_openshell_prover() -> Path | None:
    env_bin = os.environ.get("OPENSHELL_PROVER_BIN")
    if env_bin and Path(env_bin).is_file():
        return Path(env_bin)
    for candidate in (
        shutil.which("openshell-prover"),
        str(Path.home() / ".local" / "bin" / "openshell-prover"),
    ):
        if candidate and Path(candidate).is_file():
            return Path(candidate)
    return None


def run_json(cmd: list[str], cwd: Path) -> tuple[int, dict, float]:
    t0 = time.perf_counter()
    proc = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True)
    dt = time.perf_counter() - t0
    raw = proc.stdout.strip() or proc.stderr.strip()
    if not raw:
        raise RuntimeError(f"command returned no output (exit {proc.returncode}): {cmd}")
    try:
        parsed = json.loads(raw)
    except json.JSONDecodeError:
        lines = [ln for ln in (proc.stdout + "\n" + proc.stderr).splitlines() if ln.strip()]
        parsed = json.loads(lines[-1])
    return proc.returncode, parsed, dt


def check_lean_theorems(require_lean: bool, failures: list[str]) -> None:
    lean_dir = HERE / "lean"
    lake = os.environ.get("LAKE_BIN") or shutil.which("lake")
    if not lean_dir.is_dir():
        if require_lean:
            failures.append(f"Lean 4 directory missing at {lean_dir} (--require-lean set)")
        return
    if not lake or not Path(lake).is_file():
        failures.append("lake binary not found (--require-lean set)") if require_lean else print("\nRegents Cloak — Lean 4 theorems: SKIPPED (lake not on PATH)")
        return
    print(f"\nRegents Cloak — Lean 4 machine-checked PPv2 theorems (via {lake})")
    t0 = time.perf_counter()
    build = subprocess.run([lake, "build"], cwd=lean_dir, capture_output=True, text=True)
    dt = time.perf_counter() - t0
    if build.returncode != 0:
        failures.append(f"Lean 4 `lake build` failed ({build.returncode}): {build.stderr.strip() or build.stdout.strip()}"); return
    ax = subprocess.run([lake, "env", "lean", "CloakPPv2/AxiomsCheck.lean"], cwd=lean_dir, capture_output=True, text=True)
    if ax.returncode != 0:
        failures.append(f"Lean 4 AxiomsCheck failed ({ax.returncode}): {ax.stderr.strip() or ax.stdout.strip()}"); return
    out, allowed = ax.stdout + "\n" + ax.stderr, {"propext", "Quot.sound"}
    theorems = (
        "CloakPPv2.ValueConservation.three_bound_lt_bn254", "CloakPPv2.ValueConservation.integer_value_conservation",
        "CloakPPv2.ValueConservation.output_label_inheritance", "CloakPPv2.ValueConservation.zero_value_output_cannot_forge_label",
        "CloakPPv2.ValueConservation.per_label_out_le_in", "CloakPPv2.ValueConservation.binary_field_xor_breaks_integer_addition",
        "CloakPPv2.ValueConservation.arithmetic_relation_correspondence", "CloakPPv2.SpentNullifierMonotonicity.step_spent_monotone",
        "CloakPPv2.SpentNullifierMonotonicity.spent_set_monotone", "CloakPPv2.SpentNullifierMonotonicity.cannot_accept_spent_note",
        "CloakPPv2.SpentNullifierMonotonicity.verifier_upgrade_cannot_revive_spent_note", "CloakPPv2.SpentNullifierMonotonicity.spend_then_upgrade_rejects_replay",
        "CloakPPv2.SpentNullifierMonotonicity.domain_changing_nullifier_allows_double_spend",
    )
    for name in theorems:
        line = next((ln for ln in out.splitlines() if f"'{name}'" in ln), None)
        if line is None: failures.append(f"Lean 4 axiom check missing theorem {name}")
        elif "sorryAx" in line: failures.append(f"Lean 4 theorem {name} depends on sorryAx: {line}")
        elif "depends on axioms:" in line:
            used = {tok.strip() for tok in line.split("[", 1)[1].rsplit("]", 1)[0].split(",") if tok.strip()}
            if used - allowed: failures.append(f"Lean 4 theorem {name} uses disallowed axioms {sorted(used - allowed)}")
    print(f"  CloakPPv2 (13 theorems, 0 sorry, axioms <= {{propext, Quot.sound}}) {dt:.3f}s")


def main() -> int:
    require_prover = "--require-prover" in sys.argv[1:]
    require_lean = "--require-lean" in sys.argv[1:]
    bin_path = resolve_everystate()
    failures: list[str] = []

    model_count = len({spec for spec, *_ in MODEL_CHECKS})
    print(
        f"Regents Cloak — Everystate TLA+ model checking ({len(MODEL_CHECKS)} configs across {model_count} state machines)"
    )
    for spec, cfg, wanted_exit, wanted_status, wanted_prop in MODEL_CHECKS:
        code, res, dt = run_json(
            [str(bin_path), "-json", "-workers", "1", "-config", f"{cfg}.cfg", f"{spec}.tla"],
            cwd=MODELS,
        )
        broken = res.get("name", "-") if res.get("status") != "ok" else "-"
        if broken == "-" and res.get("status") == "liveness":
            broken = "liveness"
        print(
            f"  {cfg:<42} exit={code:<2} status={res.get('status'):<10} "
            f"broken={broken:<35} distinct={res.get('distinct', '-'):<5} {dt:.3f}s"
        )
        if code != wanted_exit or res.get("status") != wanted_status:
            failures.append(f"{cfg}: expected {wanted_status} ({wanted_exit}), got {res} ({code})")
        if wanted_prop and res.get("name") != wanted_prop:
            failures.append(f"{cfg}: expected invariant {wanted_prop}, got {res.get('name')}")

    fixture_count = len({fname for _, _, fname, *_ in CONFORM_CHECKS})
    print(f"\nRegents Cloak — Everystate trace conformance ({len(CONFORM_CHECKS)} checks across {fixture_count} fixtures)")
    for spec, cfg, fname, wanted_exit, wanted_prop in CONFORM_CHECKS:
        code, res, dt = run_json(
            [
                str(bin_path),
                "conform",
                "-json",
                "-trace",
                str(CONFORMANCE / fname),
                "-config",
                str(MODELS / f"{cfg}.cfg"),
                str(MODELS / f"{spec}.tla"),
            ],
            cwd=HERE,
        )
        print(
            f"  {fname:<36} cfg={cfg:<30} exit={code:<2} status={res.get('status'):<10} "
            f"line={res.get('line', '-')} {dt:.3f}s"
        )
        if code != wanted_exit:
            failures.append(f"{fname} ({cfg}): expected exit {wanted_exit}, got {code}: {res}")
        if wanted_prop and res.get("name") != wanted_prop:
            failures.append(f"{fname} ({cfg}): expected invariant {wanted_prop}, got {res.get('name')}")

    prover_bin = resolve_openshell_prover()
    if prover_bin is None:
        if require_prover:
            failures.append("openshell-prover binary not found (--require-prover set)")
        else:
            print("\nRegents Cloak — OpenShell Z3 policy containment: SKIPPED (openshell-prover not on PATH)")
    else:
        print(
            f"\nRegents Cloak — OpenShell Z3 policy containment ({len(POLICY_CHECKS)} checks via {prover_bin})"
        )
        for boundary_name, cand_name, wanted_exit, wanted_result, wanted_domain, wanted_path in POLICY_CHECKS:
            boundary_path = POLICIES / boundary_name
            code, res, dt = run_json(
                [
                    str(prover_bin),
                    "check",
                    str(POLICIES / cand_name),
                    "--boundary",
                    str(boundary_path),
                    "-o",
                    "json",
                ],
                cwd=HERE,
            )
            ce = res.get("counterexample") or {}
            domain = ce.get("domain") or res.get("reason_code") or "-"
            ce_path = ce.get("path")
            detail = f"{domain}:{ce_path}" if ce_path else domain
            print(
                f"  {cand_name:<45} exit={code:<2} result={res.get('result'):<17} "
                f"detail={detail:<32} {dt:.3f}s"
            )
            if code != wanted_exit or res.get("result") != wanted_result:
                failures.append(
                    f"{cand_name}: expected {wanted_result} ({wanted_exit}), got {res.get('result')} ({code})"
                )
            if wanted_domain and ce.get("domain") != wanted_domain:
                failures.append(
                    f"{cand_name}: expected counterexample domain {wanted_domain}, got {ce.get('domain')}"
                )
            if wanted_path and ce_path != wanted_path:
                failures.append(
                    f"{cand_name}: expected counterexample path {wanted_path}, got {ce_path}"
                )

    check_lean_theorems(require_lean, failures)

    if failures:
        print("\nFAILURES:", file=sys.stderr)
        for item in failures:
            print(f"  - {item}", file=sys.stderr)
        return 1
    print("\nEVERYSTATE_CLOAK_FORMAL_PASSED")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
