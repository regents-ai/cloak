---- MODULE ShieldedWalletLeanPcs ----
(***************************************************************************)
(* Regents Cloak Phase 5 — Experimental leanPCS, Daisugi devnet-0,         *)
(* ERC-8499 PQ Derivation, 5-Stage EIP-8288 Aggregation Lifecycle,         *)
(* Clear-Signing Review Binding, and Complete Tor Request Inventory        *)
(* (wallet/lean-interop/src/{spec_profile,derivation,clear_sign,prover,    *)
(*  verifier,aggregator}.rs + wallet/engine/src/lean_pcs.rs).              *)
(*                                                                         *)
(* Formally verifies 5 safety invariants + temporal liveness within        *)
(* explicit model bounds (see formal/STATUS.md & formal/TRUST.md):         *)
(*   1. EnforceClearSignAndTxBinding = TRUE:                               *)
(*      Signed canonical protocol hash matches reviewed user intent;       *)
(*      post-review mutation fails closed (Ambire + ZKNOX).                *)
(*   2. EnforceFiveStageEvidence = TRUE:                                   *)
(*      An aggregator ack never stands in for cryptographic verification   *)
(*      or chain inclusion; returned aggregates require LocalVerifier.     *)
(*   3. EnforceSpecAndHidingGuard = TRUE:                                  *)
(*      SpecFingerprint drift fails closed; NonZkPrototypeGf192 never      *)
(*      consumes a real wallet note witness.                               *)
(*   4. EnforceLocalWitnessAndTorInventory = TRUE:                         *)
(*      Neither raw witnesses nor unsalted witness hashes cross the wire;  *)
(*      all outbound request classes fail closed under Tor policy.         *)
(*   5. EnforceReservationAndRecovery = TRUE:                              *)
(*      Incomplete recovery blocks spending (Privacy Pools); stateful      *)
(*      schemes persist atomic pre-sign reservation (Leafguard/JARDIN).    *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceClearSignAndTxBinding,
  EnforceFiveStageEvidence,
  EnforceSpecAndHidingGuard,
  EnforceLocalWitnessAndTorInventory,
  EnforceReservationAndRecovery

HidingModes == {"nonZkProto", "zkWhirV1"}
WitnessKinds == {"synthetic", "realNote"}
Stages == {
  "idle",
  "localVerified",
  "submittedAck",
  "aggregateVerified",
  "included",
  "finalized",
  "refused"
}

VARIABLES
  specMatches,           \* TRUE iff peer/aggregator matches pinned SpecFingerprint
  hidingMode,            \* "nonZkProto" | "zkWhirV1"
  witnessKind,           \* "synthetic" | "realNote"
  reviewMutated,         \* TRUE iff tx drifted after user clear-signing review
  torRequired,           \* TRUE under Anon only and default All modes
  torUp,                 \* TRUE iff dedicated Tor SOCKS5 socket is reachable
  recoveryComplete,      \* FALSE iff wallet recovery was interrupted
  statefulScheme,        \* TRUE iff few-time/stateful test scheme (JARDIN/Leafguard)
  reservationPersisted,  \* TRUE iff atomic pre-sign reservation durably saved
  returnedAggValid,      \* TRUE iff optional builder aggregate passes LocalVerifier
  stage,                 \* Stages
  unboundReviewSigned,   \* ghost: signed/submitted despite post-review mutation
  ackTrustedAsFinal,     \* ghost: transitioned to finalized/verified without evidence
  nonZkRealWitnessUsed,  \* ghost: NonZkPrototypeGf192 consumed a real wallet note
  witnessOrClearnetLeak, \* ghost: raw/unsalted witness egress or clearnet under Tor
  unsafeRecoveryOrReuse  \* ghost: spent during incomplete recovery or unreserved stateful sign

vars == <<
  specMatches, hidingMode, witnessKind, reviewMutated, torRequired, torUp,
  recoveryComplete, statefulScheme, reservationPersisted, returnedAggValid,
  stage, unboundReviewSigned, ackTrustedAsFinal, nonZkRealWitnessUsed,
  witnessOrClearnetLeak, unsafeRecoveryOrReuse
>>

TypeOK ==
  /\ specMatches \in BOOLEAN
  /\ hidingMode \in HidingModes
  /\ witnessKind \in WitnessKinds
  /\ reviewMutated \in BOOLEAN
  /\ torRequired \in BOOLEAN
  /\ torUp \in BOOLEAN
  /\ recoveryComplete \in BOOLEAN
  /\ statefulScheme \in BOOLEAN
  /\ reservationPersisted \in BOOLEAN
  /\ returnedAggValid \in BOOLEAN
  /\ stage \in Stages
  /\ unboundReviewSigned \in BOOLEAN
  /\ ackTrustedAsFinal \in BOOLEAN
  /\ nonZkRealWitnessUsed \in BOOLEAN
  /\ witnessOrClearnetLeak \in BOOLEAN
  /\ unsafeRecoveryOrReuse \in BOOLEAN

Init ==
  /\ specMatches \in BOOLEAN
  /\ hidingMode \in HidingModes
  /\ witnessKind \in WitnessKinds
  /\ reviewMutated \in BOOLEAN
  /\ torRequired \in BOOLEAN
  /\ torUp \in BOOLEAN
  /\ recoveryComplete \in BOOLEAN
  /\ statefulScheme \in BOOLEAN
  /\ reservationPersisted = FALSE
  /\ returnedAggValid \in BOOLEAN
  /\ stage = "idle"
  /\ unboundReviewSigned = FALSE
  /\ ackTrustedAsFinal = FALSE
  /\ nonZkRealWitnessUsed = FALSE
  /\ witnessOrClearnetLeak = FALSE
  /\ unsafeRecoveryOrReuse = FALSE

\* Step 0 (for stateful/few-time schemes): durably persist atomic pre-sign reservation.
PersistStatefulReservation ==
  /\ stage = "idle"
  /\ statefulScheme
  /\ ~reservationPersisted
  /\ recoveryComplete
  /\ reservationPersisted' = TRUE
  /\ UNCHANGED <<
       specMatches, hidingMode, witnessKind, reviewMutated, torRequired, torUp,
       recoveryComplete, statefulScheme, returnedAggValid, stage,
       unboundReviewSigned, ackTrustedAsFinal, nonZkRealWitnessUsed,
       witnessOrClearnetLeak, unsafeRecoveryOrReuse
     >>

\* Step 1: Local proving + clear-signing check + LocalVerifier preflight.
LocalProveAndVerify ==
  /\ stage = "idle"
  /\ (EnforceSpecAndHidingGuard =>
        (specMatches /\ ~(hidingMode = "nonZkProto" /\ witnessKind = "realNote")))
  /\ (EnforceClearSignAndTxBinding => ~reviewMutated)
  /\ (EnforceReservationAndRecovery =>
        (recoveryComplete /\ (~statefulScheme \/ reservationPersisted)))
  /\ stage' = "localVerified"
  /\ unboundReviewSigned' = (unboundReviewSigned \/ reviewMutated)
  /\ nonZkRealWitnessUsed' =
       (nonZkRealWitnessUsed \/ (hidingMode = "nonZkProto" /\ witnessKind = "realNote"))
  /\ unsafeRecoveryOrReuse' =
       (unsafeRecoveryOrReuse \/ ~recoveryComplete \/ (statefulScheme /\ ~reservationPersisted))
  /\ UNCHANGED <<
       specMatches, hidingMode, witnessKind, reviewMutated, torRequired, torUp,
       recoveryComplete, statefulScheme, reservationPersisted, returnedAggValid,
       ackTrustedAsFinal, witnessOrClearnetLeak
     >>

\* Fail closed before local verification when any precondition is violated.
RefuseAtPreflight ==
  /\ stage = "idle"
  /\ (   ~specMatches
      \/ (hidingMode = "nonZkProto" /\ witnessKind = "realNote")
      \/ reviewMutated
      \/ ~recoveryComplete
      \/ (statefulScheme /\ ~reservationPersisted))
  /\ stage' = "refused"
  /\ UNCHANGED <<
       specMatches, hidingMode, witnessKind, reviewMutated, torRequired, torUp,
       recoveryComplete, statefulScheme, reservationPersisted, returnedAggValid,
       unboundReviewSigned, ackTrustedAsFinal, nonZkRealWitnessUsed,
       witnessOrClearnetLeak, unsafeRecoveryOrReuse
     >>

\* Step 2: Submit to untrusted builder/Daisugi aggregator (ack-only, no aggregate returned yet).
SubmitAckOnly ==
  /\ stage = "localVerified"
  /\ (EnforceLocalWitnessAndTorInventory => (~torRequired \/ torUp))
  /\ stage' = "submittedAck"
  /\ witnessOrClearnetLeak' = (witnessOrClearnetLeak \/ (torRequired /\ ~torUp))
  /\ UNCHANGED <<
       specMatches, hidingMode, witnessKind, reviewMutated, torRequired, torUp,
       recoveryComplete, statefulScheme, reservationPersisted, returnedAggValid,
       unboundReviewSigned, ackTrustedAsFinal, nonZkRealWitnessUsed,
       unsafeRecoveryOrReuse
     >>

\* Fail closed on Tor outage during submission (no clearnet fallback).
RefuseOnTorOutage ==
  /\ stage = "localVerified"
  /\ torRequired /\ ~torUp
  /\ EnforceLocalWitnessAndTorInventory
  /\ stage' = "refused"
  /\ UNCHANGED <<
       specMatches, hidingMode, witnessKind, reviewMutated, torRequired, torUp,
       recoveryComplete, statefulScheme, reservationPersisted, returnedAggValid,
       unboundReviewSigned, ackTrustedAsFinal, nonZkRealWitnessUsed,
       witnessOrClearnetLeak, unsafeRecoveryOrReuse
     >>

\* Step 3 (optional): Builder returns an aggregate proof -> must pass LocalVerifier.
VerifyReturnedAggregate ==
  /\ stage = "submittedAck"
  /\ (EnforceFiveStageEvidence => returnedAggValid)
  /\ stage' = "aggregateVerified"
  /\ ackTrustedAsFinal' = (ackTrustedAsFinal \/ ~returnedAggValid)
  /\ UNCHANGED <<
       specMatches, hidingMode, witnessKind, reviewMutated, torRequired, torUp,
       recoveryComplete, statefulScheme, reservationPersisted, returnedAggValid,
       unboundReviewSigned, nonZkRealWitnessUsed, witnessOrClearnetLeak,
       unsafeRecoveryOrReuse
     >>

\* Reject corrupt returned aggregate fail-closed.
RefuseCorruptAggregate ==
  /\ stage = "submittedAck"
  /\ ~returnedAggValid
  /\ EnforceFiveStageEvidence
  /\ stage' = "refused"
  /\ UNCHANGED <<
       specMatches, hidingMode, witnessKind, reviewMutated, torRequired, torUp,
       recoveryComplete, statefulScheme, reservationPersisted, returnedAggValid,
       unboundReviewSigned, ackTrustedAsFinal, nonZkRealWitnessUsed,
       witnessOrClearnetLeak, unsafeRecoveryOrReuse
     >>

\* Step 4: Observe on-chain block inclusion (valid from submittedAck OR aggregateVerified).
ObserveBlockInclusion ==
  /\ stage \in {"submittedAck", "aggregateVerified"}
  /\ stage' = "included"
  /\ UNCHANGED <<
       specMatches, hidingMode, witnessKind, reviewMutated, torRequired, torUp,
       recoveryComplete, statefulScheme, reservationPersisted, returnedAggValid,
       unboundReviewSigned, ackTrustedAsFinal, nonZkRealWitnessUsed,
       witnessOrClearnetLeak, unsafeRecoveryOrReuse
     >>

\* Buggy shortcut (only enabled when EnforceFiveStageEvidence = FALSE):
\* Treat aggregator ack directly as finalized without inclusion evidence.
BuggyFinalizeFromAck ==
  /\ stage = "submittedAck"
  /\ ~EnforceFiveStageEvidence
  /\ stage' = "finalized"
  /\ ackTrustedAsFinal' = TRUE
  /\ UNCHANGED <<
       specMatches, hidingMode, witnessKind, reviewMutated, torRequired, torUp,
       recoveryComplete, statefulScheme, reservationPersisted, returnedAggValid,
       unboundReviewSigned, nonZkRealWitnessUsed, witnessOrClearnetLeak,
       unsafeRecoveryOrReuse
     >>

\* Step 5: Finalize under chain confirmation policy.
FinalizeUnderPolicy ==
  /\ stage = "included"
  /\ stage' = "finalized"
  /\ UNCHANGED <<
       specMatches, hidingMode, witnessKind, reviewMutated, torRequired, torUp,
       recoveryComplete, statefulScheme, reservationPersisted, returnedAggValid,
       unboundReviewSigned, ackTrustedAsFinal, nonZkRealWitnessUsed,
       witnessOrClearnetLeak, unsafeRecoveryOrReuse
     >>

TerminalStutter ==
  /\ stage \in {"finalized", "refused"}
  /\ UNCHANGED vars

Next ==
  \/ PersistStatefulReservation
  \/ LocalProveAndVerify
  \/ RefuseAtPreflight
  \/ SubmitAckOnly
  \/ RefuseOnTorOutage
  \/ VerifyReturnedAggregate
  \/ RefuseCorruptAggregate
  \/ ObserveBlockInclusion
  \/ BuggyFinalizeFromAck
  \/ FinalizeUnderPolicy
  \/ TerminalStutter

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(
       PersistStatefulReservation
       \/ LocalProveAndVerify
       \/ RefuseAtPreflight
       \/ SubmitAckOnly
       \/ RefuseOnTorOutage
       \/ VerifyReturnedAggregate
       \/ RefuseCorruptAggregate
       \/ ObserveBlockInclusion
       \/ FinalizeUnderPolicy
     )

NoUnboundOrMutatedReviewApproval == ~unboundReviewSigned
NoUnverifiedAggregateTrustedAsFinal == ~ackTrustedAsFinal
NoSpecOrHidingModeViolation == ~nonZkRealWitnessUsed
NoWitnessOrClearnetLeakAcrossInventory == ~witnessOrClearnetLeak
NoStatefulKeyReuseOrIncompleteRecoverySpend == ~unsafeRecoveryOrReuse

LeanPcsSubmissionEventuallyResolves ==
  <>(stage \in {"finalized", "refused"})
====
