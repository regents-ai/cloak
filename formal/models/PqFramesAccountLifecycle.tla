---- MODULE PqFramesAccountLifecycle ----
(***************************************************************************)
(* Regents Cloak Shielded Wallet — Experimental PQ LeanSPHINCS + EIP-8141  *)
(* Frames Account Lifecycle (wallet/engine/src/pq_frames.rs,               *)
(* lean_sphincs.rs, frames_account.rs, ShieldedWalletPqFrames.swift).      *)
(*                                                                         *)
(* Formally verifies the five core Stage C/D safety invariants + liveness: *)
(*   1. EnforceProfileAndVersionPin = TRUE:                                *)
(*      Preparing/signing is refused whenever the chain/FramesProfile is   *)
(*      not activated (Mainnet/Base/Sepolia blocked) or PROTOCOL_VERSION   *)
(*      mismatches pinned leanVM (5). Setting FALSE breaks                 *)
(*      NoSigningWithMismatchedProfileOrVersion.                           *)
(*   2. EnforceFullIntentApproval = TRUE:                                  *)
(*      LeanSPHINCS signing requires explicit owner authentication AND     *)
(*      an exact intent SHA-256 covering all subsequent sender frames.     *)
(*      Setting FALSE breaks FullIntentApprovalCoversAllFrames.            *)
(*   3. EnforcePerFrameReceiptOutcome = TRUE:                              *)
(*      Per-frame EIP-8141 receipts containing any reverted/skipped frame  *)
(*      MUST reconcile as partialRevert (never allSucceeded).              *)
(*      Setting FALSE breaks NoFalseSuccessOnPartialFrameRevert.           *)
(*   4. EnforceJournalNonceAndIntentPin = TRUE:                            *)
(*      Every submission reserves (routingAddress, nonce) and pins         *)
(*      approved_intent_sha256 in 0o600 CSW2 PqTxJournal before broadcast, *)
(*      blocking duplicate nonce submits and silent intent mutation.       *)
(*      Setting FALSE breaks NoDoubleSubmitOrSilentIntentMutation.         *)
(*   5. EnforceBrokerTorOnly = TRUE:                                       *)
(*      All RPC calls route strictly through PrivacyPoolsBroker over Tor   *)
(*      (fail-closed when tunnel is down, zero clearnet bypass).           *)
(*      Setting FALSE breaks NoClearnetBrokerBypass.                       *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceProfileAndVersionPin,
  EnforceFullIntentApproval,
  EnforcePerFrameReceiptOutcome,
  EnforceJournalNonceAndIntentPin,
  EnforceBrokerTorOnly

Stages == {
  "idle",
  "prepared",
  "submitted",
  "reconciling",
  "allSucceeded",
  "partialRevert",
  "allFailed",
  "aborted"
}

VARIABLES
  profileActivated,               \* TRUE iff (chainId, FramesProfile) activated (Daisugi only)
  protocolVersionMatches,         \* TRUE iff LeanSPHINCS PROTOCOL_VERSION = 5 & profile matches
  torTunnelUp,                    \* TRUE iff Tor HTTPS_PROXY tunnel is up for PrivacyPoolsBroker
  ownerAuthenticated,             \* TRUE iff owner authenticated (Touch ID / device unlock)
  intentMatchesAllFrames,         \* TRUE iff approved_intent_sha256 covers all subsequent frames
  receiptHasRevert,               \* TRUE iff EIP-8141 per-frame receipt has any reverted/skipped frame
  stage,                          \* Stages
  csw2Reserved,                   \* TRUE once (routingAddress, nonce) persisted in CSW2 PqTxJournal
  submissionsForNonce,            \* 0..2 broadcast attempts for this single reserved nonce
  mismatchedSignHappened,         \* ghost: prepared/signed on blocked chain or mismatched version
  unapprovedOrPartialIntentSigned,\* ghost: signed without owner auth or complete-intent match
  falseSuccessOnRevertHappened,   \* ghost: receipt with reverted frame marked allSucceeded
  silentIntentMutationHappened,   \* ghost: duplicate submit or silent intent mutation on active nonce
  clearnetBypassHappened          \* ghost: RPC bypassed broken Tor tunnel to clearnet

vars == <<
  profileActivated, protocolVersionMatches, torTunnelUp, ownerAuthenticated,
  intentMatchesAllFrames, receiptHasRevert, stage, csw2Reserved, submissionsForNonce,
  mismatchedSignHappened, unapprovedOrPartialIntentSigned, falseSuccessOnRevertHappened,
  silentIntentMutationHappened, clearnetBypassHappened
>>

TypeOK ==
  /\ profileActivated \in BOOLEAN
  /\ protocolVersionMatches \in BOOLEAN
  /\ torTunnelUp \in BOOLEAN
  /\ ownerAuthenticated \in BOOLEAN
  /\ intentMatchesAllFrames \in BOOLEAN
  /\ receiptHasRevert \in BOOLEAN
  /\ stage \in Stages
  /\ csw2Reserved \in BOOLEAN
  /\ submissionsForNonce \in 0..2
  /\ mismatchedSignHappened \in BOOLEAN
  /\ unapprovedOrPartialIntentSigned \in BOOLEAN
  /\ falseSuccessOnRevertHappened \in BOOLEAN
  /\ silentIntentMutationHappened \in BOOLEAN
  /\ clearnetBypassHappened \in BOOLEAN

Init ==
  /\ profileActivated \in BOOLEAN
  /\ protocolVersionMatches \in BOOLEAN
  /\ torTunnelUp \in BOOLEAN
  /\ ownerAuthenticated \in BOOLEAN
  /\ intentMatchesAllFrames \in BOOLEAN
  /\ receiptHasRevert \in BOOLEAN
  /\ stage = "idle"
  /\ csw2Reserved = FALSE
  /\ submissionsForNonce = 0
  /\ mismatchedSignHappened = FALSE
  /\ unapprovedOrPartialIntentSigned = FALSE
  /\ falseSuccessOnRevertHappened = FALSE
  /\ silentIntentMutationHappened = FALSE
  /\ clearnetBypassHappened = FALSE

\* Prepare complete-intent plan over PrivacyPoolsBroker (requires activated profile, pinned version, Tor up).
PrepareIntent ==
  /\ stage = "idle"
  /\ (EnforceProfileAndVersionPin => (profileActivated /\ protocolVersionMatches))
  /\ (EnforceBrokerTorOnly => torTunnelUp)
  /\ stage' = "prepared"
  /\ mismatchedSignHappened' = (mismatchedSignHappened \/ ~profileActivated \/ ~protocolVersionMatches)
  /\ clearnetBypassHappened' = (clearnetBypassHappened \/ ~torTunnelUp)
  /\ UNCHANGED <<
       profileActivated, protocolVersionMatches, torTunnelUp, ownerAuthenticated,
       intentMatchesAllFrames, receiptHasRevert, csw2Reserved, submissionsForNonce,
       unapprovedOrPartialIntentSigned, falseSuccessOnRevertHappened, silentIntentMutationHappened
     >>

\* Fail closed on blocked network (Mainnet/Base/Sepolia), mismatched version, or broken Tor tunnel.
RefusePrepare ==
  /\ stage = "idle"
  /\ (~profileActivated \/ ~protocolVersionMatches \/ ~torTunnelUp)
  /\ stage' = "aborted"
  /\ UNCHANGED <<
       profileActivated, protocolVersionMatches, torTunnelUp, ownerAuthenticated,
       intentMatchesAllFrames, receiptHasRevert, csw2Reserved, submissionsForNonce,
       mismatchedSignHappened, unapprovedOrPartialIntentSigned, falseSuccessOnRevertHappened,
       silentIntentMutationHappened, clearnetBypassHappened
     >>

\* Reserve (routingAddress, nonce) in CSW2 PqTxJournal, sign 7,740B LeanSPHINCS, and submit via broker.
AuthorizeAndSubmit ==
  /\ stage = "prepared"
  /\ (EnforceProfileAndVersionPin => (profileActivated /\ protocolVersionMatches))
  /\ (EnforceFullIntentApproval => (ownerAuthenticated /\ intentMatchesAllFrames))
  /\ (EnforceBrokerTorOnly => torTunnelUp)
  /\ stage' = "submitted"
  /\ csw2Reserved' = TRUE
  /\ submissionsForNonce' = 1
  /\ mismatchedSignHappened' = (mismatchedSignHappened \/ ~profileActivated \/ ~protocolVersionMatches)
  /\ unapprovedOrPartialIntentSigned' = (unapprovedOrPartialIntentSigned \/ ~ownerAuthenticated \/ ~intentMatchesAllFrames)
  /\ clearnetBypassHappened' = (clearnetBypassHappened \/ ~torTunnelUp)
  /\ UNCHANGED <<
       profileActivated, protocolVersionMatches, torTunnelUp, ownerAuthenticated,
       intentMatchesAllFrames, receiptHasRevert, falseSuccessOnRevertHappened,
       silentIntentMutationHappened
     >>

\* Fail closed when owner did not authenticate or rebuilt intent differs from reviewed intent SHA-256.
AbortUnapprovedIntent ==
  /\ stage = "prepared"
  /\ (~ownerAuthenticated \/ ~intentMatchesAllFrames)
  /\ stage' = "aborted"
  /\ UNCHANGED <<
       profileActivated, protocolVersionMatches, torTunnelUp, ownerAuthenticated,
       intentMatchesAllFrames, receiptHasRevert, csw2Reserved, submissionsForNonce,
       mismatchedSignHappened, unapprovedOrPartialIntentSigned, falseSuccessOnRevertHappened,
       silentIntentMutationHappened, clearnetBypassHappened
     >>

\* RPC drop or cold restart while submitted: CSW2 PqTxJournal preserves entry for reconciliation.
RpcDropOrColdRestart ==
  /\ stage = "submitted"
  /\ stage' = "reconciling"
  /\ UNCHANGED <<
       profileActivated, protocolVersionMatches, torTunnelUp, ownerAuthenticated,
       intentMatchesAllFrames, receiptHasRevert, csw2Reserved, submissionsForNonce,
       mismatchedSignHappened, unapprovedOrPartialIntentSigned, falseSuccessOnRevertHappened,
       silentIntentMutationHappened, clearnetBypassHappened
     >>

\* Bug path (only enabled when EnforceJournalNonceAndIntentPin = FALSE):
\* submits a second time on the same active nonce or silently mutates the intent before reconciliation.
DuplicateSubmitOrMutateIntent ==
  /\ stage \in {"submitted", "reconciling"}
  /\ ~EnforceJournalNonceAndIntentPin
  /\ submissionsForNonce = 1
  /\ submissionsForNonce' = 2
  /\ silentIntentMutationHappened' = TRUE
  /\ UNCHANGED <<
       profileActivated, protocolVersionMatches, torTunnelUp, ownerAuthenticated,
       intentMatchesAllFrames, receiptHasRevert, stage, csw2Reserved,
       mismatchedSignHappened, unapprovedOrPartialIntentSigned, falseSuccessOnRevertHappened,
       clearnetBypassHappened
     >>

\* Reconcile EIP-8141 per-frame receipt: any reverted/skipped frame MUST produce partialRevert.
ReconcileReceipt ==
  /\ stage \in {"submitted", "reconciling"}
  /\ csw2Reserved
  /\ stage' = IF receiptHasRevert
              THEN (IF EnforcePerFrameReceiptOutcome THEN "partialRevert" ELSE "allSucceeded")
              ELSE "allSucceeded"
  /\ falseSuccessOnRevertHappened' =
       (falseSuccessOnRevertHappened \/ (receiptHasRevert /\ ~EnforcePerFrameReceiptOutcome))
  /\ UNCHANGED <<
       profileActivated, protocolVersionMatches, torTunnelUp, ownerAuthenticated,
       intentMatchesAllFrames, receiptHasRevert, csw2Reserved, submissionsForNonce,
       mismatchedSignHappened, unapprovedOrPartialIntentSigned,
       silentIntentMutationHappened, clearnetBypassHappened
     >>

Idle ==
  /\ stage \in {"idle", "allSucceeded", "partialRevert", "allFailed", "aborted"}
  /\ UNCHANGED vars

Next ==
  \/ PrepareIntent
  \/ RefusePrepare
  \/ AuthorizeAndSubmit
  \/ AbortUnapprovedIntent
  \/ RpcDropOrColdRestart
  \/ DuplicateSubmitOrMutateIntent
  \/ ReconcileReceipt
  \/ Idle

ProgressStep == ReconcileReceipt

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(ProgressStep)

\* Five core Stage C/D safety invariants:
NoSigningWithMismatchedProfileOrVersion == ~mismatchedSignHappened
FullIntentApprovalCoversAllFrames == ~unapprovedOrPartialIntentSigned
NoFalseSuccessOnPartialFrameRevert == ~falseSuccessOnRevertHappened
NoDoubleSubmitOrSilentIntentMutation == (submissionsForNonce <= 1 /\ ~silentIntentMutationHappened)
NoClearnetBrokerBypass == ~clearnetBypassHappened

\* Liveness: every submitted or reconciling PQ Frames operation eventually terminates cleanly.
PendingFramesOpEventuallyReconciles ==
  [](stage \in {"submitted", "reconciling"} => <>(stage \in {"allSucceeded", "partialRevert", "allFailed", "aborted"}))
====
