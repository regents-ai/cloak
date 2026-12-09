---- MODULE TaskmarketOpPaymentIntent ----
(***************************************************************************)
(* Regents Cloak Taskmarket Operation, Payment Intent & SpendLedger State  *)
(* Machine (ISM-1 + ISM-2 + ISM-8 in core/crates/cloak-core/src/taskmarket *)
(* .rs and spend_guard.rs).                                                *)
(*                                                                         *)
(* Models the coupled lifecycle across:                                    *)
(*   - Local journal OpPhase (prepared -> approved -> challengeRequested   *)
(*     -> paymentSigned -> dispatched -> reconciling -> completed/failed/  *)
(*     cancelled)                                                          *)
(*   - Local SpendLedger status (none/reserved/ambiguous/settled/released/ *)
(*     failed)                                                             *)
(*   - Remote Taskmarket payment intent (none/reserved/broadcast/          *)
(*     recordingPending/completed/failedRefunded)                          *)
(*                                                                         *)
(* Planted-bug failure modes captured:                                     *)
(*   1. EnforceStrictPhase = FALSE (Bug 19):                               *)
(*      Re-invoking execute_op on a completed/cancelled op breaks          *)
(*      NoTerminalReentry.                                                 *)
(*   2. EnforceSafe409And503Hold = FALSE (Bug 22):                         *)
(*      Releasing SpendLedger on 409 intent_in_flight / 503 facilitator    *)
(*      while remote payment is reserved/broadcast breaks                  *)
(*      NoPrematureSpendRelease (double-spend cap bypass).                 *)
(*   3. Enforce202RecordingPending = FALSE (Bug 18):                       *)
(*      Marking HTTP 202 recording_pending as indexingOutcome="confirmed"  *)
(*      breaks NoFalseIndexedOn202.                                        *)
(*   4. EnforceIntentPolling = FALSE (Bug 23):                             *)
(*      resume_operation skipping GET /api/intents traps Reconciling ops   *)
(*      forever -> breaks liveness EveryPendingOpReconciles.               *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceStrictPhase,
  EnforceSafe409And503Hold,
  Enforce202RecordingPending,
  EnforceIntentPolling

OpPhases == {
  "prepared", "approved", "challengeRequested", "paymentSigned",
  "dispatched", "reconciling", "completed", "failed", "cancelled"
}
LedgerStates == {"none", "reserved", "ambiguous", "settled", "released", "failed"}
RemoteIntents == {"none", "reserved", "broadcast", "recordingPending", "completed", "failedRefunded"}
IndexStates == {"notStarted", "pending", "confirmed"}

VARIABLES
  opPhase,
  ledgerState,
  remoteIntent,
  indexingOutcome,
  fundedCount,
  reentryViolation,
  prematureReleaseBug,
  falseIndexedBug

vars == <<
  opPhase, ledgerState, remoteIntent, indexingOutcome,
  fundedCount, reentryViolation, prematureReleaseBug, falseIndexedBug
>>

TypeOK ==
  /\ opPhase \in OpPhases
  /\ ledgerState \in LedgerStates
  /\ remoteIntent \in RemoteIntents
  /\ indexingOutcome \in IndexStates
  /\ fundedCount \in 0..2
  /\ reentryViolation \in BOOLEAN
  /\ prematureReleaseBug \in BOOLEAN
  /\ falseIndexedBug \in BOOLEAN

Init ==
  /\ opPhase = "prepared"
  /\ ledgerState = "none"
  /\ remoteIntent = "none"
  /\ indexingOutcome = "notStarted"
  /\ fundedCount = 0
  /\ reentryViolation = FALSE
  /\ prematureReleaseBug = FALSE
  /\ falseIndexedBug = FALSE

ApproveOp ==
  /\ opPhase = "prepared"
  /\ opPhase' = "approved"
  /\ UNCHANGED <<ledgerState, remoteIntent, indexingOutcome, fundedCount, reentryViolation, prematureReleaseBug, falseIndexedBug>>

CancelOp ==
  /\ opPhase \in {"prepared", "approved", "challengeRequested"}
  /\ ledgerState \in {"none", "released", "failed"}
  /\ remoteIntent = "none"
  /\ opPhase' = "cancelled"
  /\ UNCHANGED <<ledgerState, remoteIntent, indexingOutcome, fundedCount, reentryViolation, prematureReleaseBug, falseIndexedBug>>

RequestChallenge ==
  /\ opPhase = "approved"
  /\ opPhase' = "challengeRequested"
  /\ UNCHANGED <<ledgerState, remoteIntent, indexingOutcome, fundedCount, reentryViolation, prematureReleaseBug, falseIndexedBug>>

\* Crash during ChallengeRequested recovers to reconciling/cancelable rather than trapping.
RecoverChallengeCrash ==
  /\ opPhase = "challengeRequested"
  /\ ledgerState = "none"
  /\ opPhase' = "failed"
  /\ UNCHANGED <<ledgerState, remoteIntent, indexingOutcome, fundedCount, reentryViolation, prematureReleaseBug, falseIndexedBug>>

ReserveAndSign ==
  /\ opPhase = "challengeRequested"
  /\ ledgerState = "none"
  /\ opPhase' = "paymentSigned"
  /\ ledgerState' = "reserved"
  /\ UNCHANGED <<remoteIntent, indexingOutcome, fundedCount, reentryViolation, prematureReleaseBug, falseIndexedBug>>

DispatchPaid ==
  /\ opPhase = "paymentSigned"
  /\ ledgerState = "reserved"
  /\ fundedCount < 2
  /\ opPhase' = "dispatched"
  /\ remoteIntent' = "broadcast"
  /\ fundedCount' = fundedCount + 1
  /\ UNCHANGED <<ledgerState, indexingOutcome, reentryViolation, prematureReleaseBug, falseIndexedBug>>

\* Crash or socket drop before/after dispatch promotes to Reconciling + Ambiguous.
CrashOrDropAfterSign ==
  /\ opPhase \in {"paymentSigned", "dispatched"}
  /\ ledgerState = "reserved"
  /\ opPhase' = "reconciling"
  /\ ledgerState' = "ambiguous"
  /\ UNCHANGED <<remoteIntent, indexingOutcome, fundedCount, reentryViolation, prematureReleaseBug, falseIndexedBug>>

\* HTTP 200 completed on-chain and recorded in DB.
Respond200Completed ==
  /\ opPhase = "dispatched"
  /\ ledgerState = "reserved"
  /\ remoteIntent = "broadcast"
  /\ opPhase' = "completed"
  /\ ledgerState' = "settled"
  /\ remoteIntent' = "completed"
  /\ indexingOutcome' = "confirmed"
  /\ UNCHANGED <<fundedCount, reentryViolation, prematureReleaseBug, falseIndexedBug>>

\* HTTP 202 recording_pending: chain tx confirmed, DB recording still pending.
Respond202RecordingPending ==
  /\ opPhase = "dispatched"
  /\ ledgerState = "reserved"
  /\ remoteIntent = "broadcast"
  /\ remoteIntent' = "recordingPending"
  /\ ledgerState' = "settled"
  /\ IF Enforce202RecordingPending THEN
       /\ opPhase' = "reconciling"
       /\ indexingOutcome' = "pending"
       /\ UNCHANGED falseIndexedBug
     ELSE
       /\ opPhase' = "completed"
       /\ indexingOutcome' = "confirmed"
       /\ falseIndexedBug' = TRUE
  /\ UNCHANGED <<fundedCount, reentryViolation, prematureReleaseBug>>

\* HTTP 409 intent_in_flight or 503 facilitator_unavailable while payment is live.
Respond409Or503InFlight ==
  /\ opPhase = "dispatched"
  /\ ledgerState = "reserved"
  /\ remoteIntent = "broadcast"
  /\ IF EnforceSafe409And503Hold THEN
       /\ opPhase' = "reconciling"
       /\ ledgerState' = "ambiguous"
       /\ UNCHANGED prematureReleaseBug
     ELSE
       /\ opPhase' = "failed"
       /\ ledgerState' = "failed"
       /\ prematureReleaseBug' = TRUE
  /\ UNCHANGED <<remoteIntent, indexingOutcome, fundedCount, reentryViolation, falseIndexedBug>>

\* Remote intent progresses to either completed or failed+refunded.
RemoteIntentFinalizeComplete ==
  /\ remoteIntent \in {"broadcast", "recordingPending"}
  /\ remoteIntent' = "completed"
  /\ UNCHANGED <<opPhase, ledgerState, indexingOutcome, fundedCount, reentryViolation, prematureReleaseBug, falseIndexedBug>>

RemoteIntentFinalizeRefunded ==
  /\ remoteIntent = "broadcast"
  /\ remoteIntent' = "failedRefunded"
  /\ UNCHANGED <<opPhase, ledgerState, indexingOutcome, fundedCount, reentryViolation, prematureReleaseBug, falseIndexedBug>>

\* Reconciling queries GET /api/intents?idempotencyKey=... and converges.
ResumeViaIntentsApi ==
  /\ opPhase = "reconciling"
  /\ EnforceIntentPolling
  /\ \/ /\ remoteIntent = "completed"
        /\ opPhase' = "completed"
        /\ ledgerState' = "settled"
        /\ indexingOutcome' = "confirmed"
     \/ /\ remoteIntent = "failedRefunded"
        /\ opPhase' = "failed"
        /\ ledgerState' = "failed"
        /\ UNCHANGED indexingOutcome
     \/ /\ remoteIntent = "none"
        /\ opPhase' = "failed"
        /\ ledgerState' = "failed"
        /\ UNCHANGED indexingOutcome
  /\ UNCHANGED <<remoteIntent, fundedCount, reentryViolation, prematureReleaseBug, falseIndexedBug>>

\* Bug 23 planted liveness failure: resume sends unpaid POST -> 402 -> stays Reconciling forever.
ResumeStuck402 ==
  /\ opPhase = "reconciling"
  /\ ~EnforceIntentPolling
  /\ UNCHANGED vars

\* Bug 19 planted violation: unguarded execute_op re-entry on completed or cancelled op.
UnsafeTerminalReentry ==
  /\ opPhase \in {"completed", "cancelled"}
  /\ ~EnforceStrictPhase
  /\ opPhase' = "challengeRequested"
  /\ reentryViolation' = TRUE
  /\ UNCHANGED <<ledgerState, remoteIntent, indexingOutcome, fundedCount, prematureReleaseBug, falseIndexedBug>>

TerminalIdle ==
  /\ opPhase \in {"completed", "failed", "cancelled"}
  /\ UNCHANGED vars

Next ==
  \/ ApproveOp
  \/ CancelOp
  \/ RequestChallenge
  \/ RecoverChallengeCrash
  \/ ReserveAndSign
  \/ DispatchPaid
  \/ CrashOrDropAfterSign
  \/ Respond200Completed
  \/ Respond202RecordingPending
  \/ Respond409Or503InFlight
  \/ RemoteIntentFinalizeComplete
  \/ RemoteIntentFinalizeRefunded
  \/ ResumeViaIntentsApi
  \/ ResumeStuck402
  \/ UnsafeTerminalReentry
  \/ TerminalIdle

ProgressAction ==
  RecoverChallengeCrash \/ ReserveAndSign \/ DispatchPaid \/ CrashOrDropAfterSign \/
  Respond200Completed \/ Respond202RecordingPending \/ Respond409Or503InFlight \/
  RemoteIntentFinalizeComplete \/ RemoteIntentFinalizeRefunded \/ ResumeViaIntentsApi

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(ProgressAction)

\* --- Safety Invariants ---

NoDoubleCharge ==
  fundedCount <= 1

NoPrematureSpendRelease ==
  ~prematureReleaseBug

NoTerminalReentry ==
  ~reentryViolation

NoFalseIndexedOn202 ==
  ~falseIndexedBug

\* --- Liveness Property ---

EveryPendingOpReconciles ==
  [](opPhase \in {"challengeRequested", "paymentSigned", "dispatched", "reconciling"}
     => <>(opPhase \in {"completed", "failed", "cancelled"}))
====
