---- MODULE SpendLedger ----
(***************************************************************************)
(* Regents Cloak SpendGuard & Connected Apps SpendLedger state machine     *)
(* (app/Sources/CloakChat/SpendGuard.swift, app/Sources/CloakDoor/Door.swift).*)
(*                                                                         *)
(* Models daily spend reservations, pre-dispatch vs post-dispatch failure  *)
(* handling, crash recovery (.reserved -> .ambiguous), corrupt-ledger      *)
(* fail-closed quarantine & explicit user reset, idempotency replay, and   *)
(* monotonic clock high-water mark protection against system clock rollback.*)
(*                                                                         *)
(* Real counterexamples captured by this spec:                             *)
(*   1. RequireMonotonicClock = FALSE (pre-fix SpendGuard.swift):          *)
(*      Rolling the Mac system clock backward resets dayKey(for: now) and  *)
(*      bypasses the daily cap -> breaks NoSpendPastDailyCap.              *)
(*   2. FailClosedOnCorrupt = FALSE:                                       *)
(*      Allowing spend while the ledger file is corrupt/unreadable breaks  *)
(*      NoSpendWhileCorrupt.                                               *)
(*   3. PostDispatchStopAmbiguous = FALSE (pre-fix Door.swift:2162):       *)
(*      Treating post-dispatch `"stopped"` as a definite pre-charge error  *)
(*      releases the reservation after upstream payment submission,        *)
(*      enabling cap bypass -> breaks NoPostDispatchReleaseBypass.         *)
(*   4. AllowResolution = FALSE:                                           *)
(*      Stuck in-flight reservation that never settles, becomes ambiguous, *)
(*      or releases -> breaks liveness EveryReservationTerminates.         *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  RequireMonotonicClock,
  FailClosedOnCorrupt,
  PostDispatchStopAmbiguous,
  AllowResolution

DailyCap == 1

LedgerStates == {"healthy", "corrupt"}
ReservationStates == {"none", "reserved", "dispatched", "settled", "ambiguous", "released"}

VARIABLES
  ledgerState,            \* LedgerStates
  clockDay,               \* current wall-clock day (1..2)
  highWaterDay,           \* persisted monotonic high-water day (1..2)
  effectiveDay,           \* accounting day used for daily cap lookup (1..2)
  daySpent,               \* ledger-recorded spend for effectiveDay (0..2)
  realDaySpent,           \* ghost: true chronological spend on day 2 (0..2)
  resStatus,              \* ReservationStates
  idempotencyUsed,        \* TRUE once request key has settled
  corruptSpendViolation,  \* ghost: reservation granted while corrupt
  postDispatchReleaseBug, \* ghost: post-dispatch "stopped" released budget
  doubleChargeViolation   \* ghost: idempotent replay charged twice

vars == <<
  ledgerState, clockDay, highWaterDay, effectiveDay, daySpent, realDaySpent,
  resStatus, idempotencyUsed, corruptSpendViolation, postDispatchReleaseBug,
  doubleChargeViolation
>>

TypeOK ==
  /\ ledgerState \in LedgerStates
  /\ clockDay \in 1..2
  /\ highWaterDay \in 1..2
  /\ effectiveDay \in 1..2
  /\ daySpent \in 0..2
  /\ realDaySpent \in 0..2
  /\ resStatus \in ReservationStates
  /\ idempotencyUsed \in BOOLEAN
  /\ corruptSpendViolation \in BOOLEAN
  /\ postDispatchReleaseBug \in BOOLEAN
  /\ doubleChargeViolation \in BOOLEAN

Init ==
  /\ ledgerState = "healthy"
  /\ clockDay = 2
  /\ highWaterDay = 2
  /\ effectiveDay = 2
  /\ daySpent = 0
  /\ realDaySpent = 0
  /\ resStatus = "none"
  /\ idempotencyUsed = FALSE
  /\ corruptSpendViolation = FALSE
  /\ postDispatchReleaseBug = FALSE
  /\ doubleChargeViolation = FALSE

\* Reserve worst-case spend before sending a paid request.
Reserve ==
  /\ resStatus = "none"
  /\ (FailClosedOnCorrupt => ledgerState = "healthy")
  /\ daySpent + 1 <= DailyCap
  /\ resStatus' = "reserved"
  /\ corruptSpendViolation' = (corruptSpendViolation \/ ledgerState = "corrupt")
  /\ UNCHANGED <<
       ledgerState, clockDay, highWaterDay, effectiveDay, daySpent,
       realDaySpent, idempotencyUsed, postDispatchReleaseBug, doubleChargeViolation
     >>

\* Pre-dispatch failure or cancellation (dispatchedPaidRequest == FALSE): cleanly release.
PreDispatchCancel ==
  /\ resStatus = "reserved"
  /\ resStatus' = "released"
  /\ UNCHANGED <<
       ledgerState, clockDay, highWaterDay, effectiveDay, daySpent, realDaySpent,
       idempotencyUsed, corruptSpendViolation, postDispatchReleaseBug, doubleChargeViolation
     >>

\* Hand request off to upstream paid rail (dispatchedPaidRequest := TRUE).
DispatchPaidRequest ==
  /\ resStatus = "reserved"
  /\ resStatus' = "dispatched"
  /\ UNCHANGED <<
       ledgerState, clockDay, highWaterDay, effectiveDay, daySpent, realDaySpent,
       idempotencyUsed, corruptSpendViolation, postDispatchReleaseBug, doubleChargeViolation
     >>

\* Provider succeeds: settle reservation and record idempotency key.
Settle ==
  /\ resStatus = "dispatched"
  /\ AllowResolution
  /\ realDaySpent < 2
  /\ daySpent < 2
  /\ resStatus' = "settled"
  /\ daySpent' = daySpent + 1
  /\ realDaySpent' = realDaySpent + 1
  /\ idempotencyUsed' = TRUE
  /\ UNCHANGED <<
       ledgerState, clockDay, highWaterDay, effectiveDay,
       corruptSpendViolation, postDispatchReleaseBug, doubleChargeViolation
     >>

\* Cloak stops or pauses AFTER paid request was already dispatched upstream.
PostDispatchStop ==
  /\ resStatus = "dispatched"
  /\ AllowResolution
  /\ realDaySpent < 2
  /\ IF PostDispatchStopAmbiguous THEN
       /\ daySpent < 2
       /\ resStatus' = "ambiguous"
       /\ daySpent' = daySpent + 1
       /\ realDaySpent' = realDaySpent + 1
       /\ UNCHANGED postDispatchReleaseBug
     ELSE
       /\ resStatus' = "released"
       /\ realDaySpent' = realDaySpent + 1
       /\ postDispatchReleaseBug' = TRUE
       /\ UNCHANGED daySpent
  /\ UNCHANGED <<
       ledgerState, clockDay, highWaterDay, effectiveDay,
       idempotencyUsed, corruptSpendViolation, doubleChargeViolation
     >>

\* Crash recovery on relaunch promotes any in-flight reservation to .ambiguous.
CrashRecover ==
  /\ resStatus \in {"reserved", "dispatched"}
  /\ AllowResolution
  /\ realDaySpent < 2
  /\ daySpent < 2
  /\ resStatus' = "ambiguous"
  /\ daySpent' = daySpent + 1
  /\ realDaySpent' = realDaySpent + 1
  /\ UNCHANGED <<
       ledgerState, clockDay, highWaterDay, effectiveDay,
       idempotencyUsed, corruptSpendViolation, postDispatchReleaseBug, doubleChargeViolation
     >>

\* Complete turn bookkeeping so another request can run.
FinishTurn ==
  /\ resStatus \in {"settled", "ambiguous", "released"}
  /\ resStatus' = "none"
  /\ UNCHANGED <<
       ledgerState, clockDay, highWaterDay, effectiveDay, daySpent, realDaySpent,
       idempotencyUsed, corruptSpendViolation, postDispatchReleaseBug, doubleChargeViolation
     >>

\* Replaying a settled idempotency key returns cached receipt with zero extra charge.
IdempotentReplay ==
  /\ resStatus = "none"
  /\ ledgerState = "healthy"
  /\ idempotencyUsed
  /\ UNCHANGED vars

\* System clock rolls backward by 1 day (e.g. manual clock rollback or NTP skew).
ClockRollback ==
  /\ resStatus = "none"
  /\ clockDay = 2
  /\ clockDay' = 1
  /\ IF RequireMonotonicClock THEN
       /\ effectiveDay' = highWaterDay
       /\ UNCHANGED daySpent
     ELSE
       /\ effectiveDay' = 1
       /\ daySpent' = 0
  /\ UNCHANGED <<
       ledgerState, highWaterDay, realDaySpent, resStatus, idempotencyUsed,
       corruptSpendViolation, postDispatchReleaseBug, doubleChargeViolation
     >>

\* Disk corruption / truncated JSON detected on ledger load.
CorruptLedger ==
  /\ resStatus = "none"
  /\ ledgerState = "healthy"
  /\ ledgerState' = "corrupt"
  /\ UNCHANGED <<
       clockDay, highWaterDay, effectiveDay, daySpent, realDaySpent, resStatus,
       idempotencyUsed, corruptSpendViolation, postDispatchReleaseBug, doubleChargeViolation
     >>

\* Explicit user acknowledgement quarantines corrupt ledger and restores healthy state.
AcknowledgeCorruptReset ==
  /\ resStatus = "none"
  /\ ledgerState = "corrupt"
  /\ ledgerState' = "healthy"
  /\ UNCHANGED <<
       clockDay, highWaterDay, effectiveDay, daySpent, realDaySpent, resStatus,
       idempotencyUsed, corruptSpendViolation, postDispatchReleaseBug, doubleChargeViolation
     >>

\* Stutter when idle (prevents artificial deadlock in terminal/idle states).
Idle ==
  /\ resStatus = "none"
  /\ ledgerState = "healthy"
  /\ UNCHANGED vars

\* Planted liveness failure: dispatched reservation hangs without resolution.
StuckDispatched ==
  /\ resStatus = "dispatched"
  /\ ~AllowResolution
  /\ UNCHANGED vars

Next ==
  \/ Reserve
  \/ PreDispatchCancel
  \/ DispatchPaidRequest
  \/ Settle
  \/ PostDispatchStop
  \/ CrashRecover
  \/ FinishTurn
  \/ IdempotentReplay
  \/ ClockRollback
  \/ CorruptLedger
  \/ AcknowledgeCorruptReset
  \/ Idle
  \/ StuckDispatched

ResolveAction ==
  PreDispatchCancel \/ DispatchPaidRequest \/ Settle \/ PostDispatchStop \/ CrashRecover

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(ResolveAction)
  /\ WF_vars(FinishTurn)
  /\ WF_vars(AcknowledgeCorruptReset)

\* --- Safety Invariants ---

NoSpendPastDailyCap ==
  realDaySpent <= DailyCap

NoSpendWhileCorrupt ==
  ~corruptSpendViolation

NoPostDispatchReleaseBypass ==
  ~postDispatchReleaseBug

NoDoubleChargeOnIdempotencyReplay ==
  ~doubleChargeViolation

\* --- Liveness Properties ---

EveryReservationTerminates ==
  [](resStatus \in {"reserved", "dispatched"} => <>(resStatus \in {"settled", "ambiguous", "released"}))

CorruptLedgerRecoverable ==
  [](ledgerState = "corrupt" => <>(ledgerState = "healthy"))
====
