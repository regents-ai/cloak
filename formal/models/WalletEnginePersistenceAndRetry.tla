---- MODULE WalletEnginePersistenceAndRetry ----
(***************************************************************************)
(* Regents Cloak Rust Wallet Engine CSW2 persistence, recovery gate, and   *)
(* EIP-7702 retry state machine (wallet/engine/src/session.rs).            *)
(*                                                                         *)
(* Formally verifies four engine-level safety invariants + liveness:       *)
(*   1. EnforceRecoveryGateOnAllSpends = TRUE:                             *)
(*      Spending, private swaps, and Private AI funding are refused while  *)
(*      `meta.recovery_complete = FALSE`.                                  *)
(*   2. EnforceInitialSnapshotPersist = TRUE:                              *)
(*      `persist_metadata_if_saved()` creates an initial CSW2 snapshot on  *)
(*      unsynced wallets so pre-broadcast recovery rows and consumed quote *)
(*      hashes are never silently dropped before broadcast.                *)
(*   3. Enforce7702SharedNullifier = TRUE:                                 *)
(*      EIP-7702 retries MUST share the primary submission's nullifier     *)
(*      (nf = 1), never submitting disjoint nullifiers (nf = 2).           *)
(*   4. EnforcePersistBeforeRefresh = TRUE:                                *)
(*      Post-broadcast status transitions (`activated` / `swept`) persist  *)
(*      to CSW2 BEFORE `refresh()`, surviving RPC refresh failures.        *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceRecoveryGateOnAllSpends,
  EnforceInitialSnapshotPersist,
  Enforce7702SharedNullifier,
  EnforcePersistBeforeRefresh

MetaStates == {"none", "preBroadcast", "activated"}
Stages == {"idle", "uncertain", "confirmed"}

VARIABLES
  recoveryComplete,
  hasSyncedSnapshot,
  persistedMeta,
  memoryMeta,
  broadcast7702Stage,
  primaryNf,
  retryNf,
  confirmedSpends,
  incompleteRecoverySpendViolation,
  droppedMetadataViolation,
  lostTransitionViolation

vars == <<
  recoveryComplete, hasSyncedSnapshot, persistedMeta, memoryMeta,
  broadcast7702Stage, primaryNf, retryNf, confirmedSpends,
  incompleteRecoverySpendViolation, droppedMetadataViolation, lostTransitionViolation
>>

TypeOK ==
  /\ recoveryComplete \in BOOLEAN
  /\ hasSyncedSnapshot \in BOOLEAN
  /\ persistedMeta \in MetaStates
  /\ memoryMeta \in MetaStates
  /\ broadcast7702Stage \in Stages
  /\ primaryNf \in {0, 1}
  /\ retryNf \in {0, 1, 2}
  /\ confirmedSpends \in 0..2
  /\ incompleteRecoverySpendViolation \in BOOLEAN
  /\ droppedMetadataViolation \in BOOLEAN
  /\ lostTransitionViolation \in BOOLEAN

Init ==
  /\ recoveryComplete \in BOOLEAN
  /\ hasSyncedSnapshot = FALSE
  /\ persistedMeta = "none"
  /\ memoryMeta = "none"
  /\ broadcast7702Stage = "idle"
  /\ primaryNf = 0
  /\ retryNf = 0
  /\ confirmedSpends = 0
  /\ incompleteRecoverySpendViolation = FALSE
  /\ droppedMetadataViolation = FALSE
  /\ lostTransitionViolation = FALSE

CompleteRecovery ==
  /\ ~recoveryComplete
  /\ broadcast7702Stage = "idle"
  /\ recoveryComplete' = TRUE
  /\ UNCHANGED <<
       hasSyncedSnapshot, persistedMeta, memoryMeta, broadcast7702Stage,
       primaryNf, retryNf, confirmedSpends,
       incompleteRecoverySpendViolation, droppedMetadataViolation, lostTransitionViolation
     >>

Submit7702Primary ==
  /\ broadcast7702Stage = "idle"
  /\ (EnforceRecoveryGateOnAllSpends => recoveryComplete)
  /\ memoryMeta' = "preBroadcast"
  /\ broadcast7702Stage' = "uncertain"
  /\ primaryNf' = 1
  /\ incompleteRecoverySpendViolation' = (incompleteRecoverySpendViolation \/ ~recoveryComplete)
  /\ IF EnforceInitialSnapshotPersist \/ hasSyncedSnapshot THEN
       /\ hasSyncedSnapshot' = TRUE
       /\ persistedMeta' = "preBroadcast"
       /\ UNCHANGED droppedMetadataViolation
     ELSE
       /\ UNCHANGED hasSyncedSnapshot
       /\ UNCHANGED persistedMeta
       /\ droppedMetadataViolation' = TRUE
  /\ UNCHANGED <<recoveryComplete, retryNf, confirmedSpends, lostTransitionViolation>>

Confirm7702Primary ==
  /\ broadcast7702Stage = "uncertain"
  /\ broadcast7702Stage' = "confirmed"
  /\ confirmedSpends' = 1
  /\ UNCHANGED <<
       recoveryComplete, hasSyncedSnapshot, persistedMeta, memoryMeta,
       primaryNf, retryNf,
       incompleteRecoverySpendViolation, droppedMetadataViolation, lostTransitionViolation
     >>

Retry7702(nf) ==
  /\ broadcast7702Stage = "uncertain"
  /\ retryNf = 0
  /\ nf \in {1, 2}
  /\ (Enforce7702SharedNullifier => nf = primaryNf)
  /\ retryNf' = nf
  /\ broadcast7702Stage' = "confirmed"
  /\ confirmedSpends' = IF nf = primaryNf THEN 1 ELSE 2
  /\ UNCHANGED <<
       recoveryComplete, hasSyncedSnapshot, persistedMeta, memoryMeta,
       primaryNf,
       incompleteRecoverySpendViolation, droppedMetadataViolation, lostTransitionViolation
     >>

ActivateAndRefresh(refreshFails) ==
  /\ broadcast7702Stage = "confirmed"
  /\ memoryMeta = "preBroadcast"
  /\ refreshFails \in BOOLEAN
  /\ memoryMeta' = "activated"
  /\ IF EnforcePersistBeforeRefresh \/ ~refreshFails THEN
       /\ persistedMeta' = "activated"
       /\ UNCHANGED lostTransitionViolation
     ELSE
       /\ UNCHANGED persistedMeta
       /\ lostTransitionViolation' = TRUE
  /\ UNCHANGED <<
       recoveryComplete, hasSyncedSnapshot, broadcast7702Stage,
       primaryNf, retryNf, confirmedSpends,
       incompleteRecoverySpendViolation, droppedMetadataViolation
     >>

Idle ==
  /\ broadcast7702Stage \in {"idle", "confirmed"}
  /\ UNCHANGED vars

Next ==
  \/ CompleteRecovery
  \/ Submit7702Primary
  \/ Confirm7702Primary
  \/ (\E nf \in {1, 2} : Retry7702(nf))
  \/ (\E f \in BOOLEAN : ActivateAndRefresh(f))
  \/ Idle

Resolve7702 ==
  Confirm7702Primary \/ (\E nf \in {1, 2} : Retry7702(nf))

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(Resolve7702)

NoSpendWhileRecoveryIncomplete == ~incompleteRecoverySpendViolation
NoDroppedPreBroadcastMetadata == ~droppedMetadataViolation
No7702DoubleSpendOnRetry == confirmedSpends <= 1
NoLostTransitionOnRefreshFailure == ~lostTransitionViolation

Uncertain7702EventuallyResolves ==
  [](broadcast7702Stage = "uncertain" => <>(broadcast7702Stage = "confirmed"))
====
