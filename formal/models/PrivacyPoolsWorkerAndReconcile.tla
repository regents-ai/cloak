---- MODULE PrivacyPoolsWorkerAndReconcile ----
(***************************************************************************)
(* Regents Cloak Privacy Pools v2 worker lifecycle & deposit/ragequit      *)
(* reconciliation state machine                                            *)
(* (wallet/engine/src/privacy_pools_live.rs, privacy_pools_lifecycle.rs,   *)
(*  wallet/privacy-pools-worker/src/adapter.mjs).                          *)
(*                                                                         *)
(* Formally verifies four post-Phase-1 operational invariants + liveness:  *)
(*   1. EnforceUnlockBeforeProve = TRUE:                                   *)
(*      After idle eviction or worker crash/respawn, volatile account keys *)
(*      MUST be re-derived/unlocked before any deposit or spend proof.     *)
(*   2. EnforceSyncedTreesOnPrepare = TRUE:                                *)
(*      After restart (CSW2 notes intact, in-memory Merkle leaves empty),  *)
(*      prepare() fails closed until bulk tree sync repopulates leaves.    *)
(*   3. EnforceDepositReconcilePurge = TRUE:                               *)
(*      Reverted or unbroadcast deposits purge both the phantom InFlight   *)
(*      note AND its orphaned `note_secrets` entry in CSW2.                *)
(*   4. EnforceSafeRagequitRestore = TRUE:                                 *)
(*      When a Ragequit tx does not spend the nullifier, reconciliation    *)
(*      restores the pre-flight status (`aspPending`) and NEVER promotes   *)
(*      an unscreened note to `aspApproved`.                               *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceUnlockBeforeProve,
  EnforceSyncedTreesOnPrepare,
  EnforceDepositReconcilePurge,
  EnforceSafeRagequitRestore

WorkerStates == {"stopped", "locked", "unlocked"}
OpKinds == {"none", "deposit", "ragequit"}
NoteStatuses == {"none", "inFlight", "aspPending", "aspApproved", "ragequitExited"}
RowStatuses == {"none", "inFlight", "confirmed", "reverted"}
PreStatuses == {"none", "aspPending", "aspApproved"}

VARIABLES
  workerState,
  treesSynced,
  opKind,
  noteStatus,
  noteSecretStored,
  rowStatus,
  preFlightStatus,
  lockedProveViolation,
  splitBrainViolation,
  phantomDepositViolation,
  ragequitPromotionViolation

vars == <<
  workerState, treesSynced, opKind, noteStatus, noteSecretStored, rowStatus,
  preFlightStatus, lockedProveViolation, splitBrainViolation,
  phantomDepositViolation, ragequitPromotionViolation
>>

TypeOK ==
  /\ workerState \in WorkerStates
  /\ treesSynced \in BOOLEAN
  /\ opKind \in OpKinds
  /\ noteStatus \in NoteStatuses
  /\ noteSecretStored \in BOOLEAN
  /\ rowStatus \in RowStatuses
  /\ preFlightStatus \in PreStatuses
  /\ lockedProveViolation \in BOOLEAN
  /\ splitBrainViolation \in BOOLEAN
  /\ phantomDepositViolation \in BOOLEAN
  /\ ragequitPromotionViolation \in BOOLEAN

Init ==
  /\ workerState = "unlocked"
  /\ treesSynced = TRUE
  /\ opKind = "none"
  /\ noteStatus = "none"
  /\ noteSecretStored = FALSE
  /\ rowStatus = "none"
  /\ preFlightStatus = "none"
  /\ lockedProveViolation = FALSE
  /\ splitBrainViolation = FALSE
  /\ phantomDepositViolation = FALSE
  /\ ragequitPromotionViolation = FALSE

IdleEvictOrCrashWorker ==
  /\ workerState \in {"locked", "unlocked"}
  /\ rowStatus /= "inFlight"
  /\ workerState' = "stopped"
  /\ UNCHANGED <<
       treesSynced, opKind, noteStatus, noteSecretStored, rowStatus, preFlightStatus,
       lockedProveViolation, splitBrainViolation, phantomDepositViolation, ragequitPromotionViolation
     >>

RespawnWorker ==
  /\ workerState = "stopped"
  /\ workerState' = "locked"
  /\ UNCHANGED <<
       treesSynced, opKind, noteStatus, noteSecretStored, rowStatus, preFlightStatus,
       lockedProveViolation, splitBrainViolation, phantomDepositViolation, ragequitPromotionViolation
     >>

UnlockWorker ==
  /\ workerState = "locked"
  /\ workerState' = "unlocked"
  /\ UNCHANGED <<
       treesSynced, opKind, noteStatus, noteSecretStored, rowStatus, preFlightStatus,
       lockedProveViolation, splitBrainViolation, phantomDepositViolation, ragequitPromotionViolation
     >>

\* Restart wipes volatile worker + in-memory tree leaf caches while keeping CSW2 note state.
RestartEngine ==
  /\ rowStatus /= "inFlight"
  /\ workerState' = "stopped"
  /\ treesSynced' = FALSE
  /\ UNCHANGED <<
       opKind, noteStatus, noteSecretStored, rowStatus, preFlightStatus,
       lockedProveViolation, splitBrainViolation, phantomDepositViolation, ragequitPromotionViolation
     >>

SyncTrees ==
  /\ workerState = "unlocked"
  /\ ~treesSynced
  /\ rowStatus /= "inFlight"
  /\ treesSynced' = TRUE
  /\ UNCHANGED <<
       workerState, opKind, noteStatus, noteSecretStored, rowStatus, preFlightStatus,
       lockedProveViolation, splitBrainViolation, phantomDepositViolation, ragequitPromotionViolation
     >>

DepositProveAndSubmit ==
  /\ opKind = "none"
  /\ noteStatus = "none"
  /\ rowStatus /= "inFlight"
  /\ workerState \in {"locked", "unlocked"}
  /\ (EnforceUnlockBeforeProve => workerState = "unlocked")
  /\ opKind' = "deposit"
  /\ noteStatus' = "inFlight"
  /\ noteSecretStored' = TRUE
  /\ rowStatus' = "inFlight"
  /\ lockedProveViolation' = (lockedProveViolation \/ workerState /= "unlocked")
  /\ UNCHANGED <<
       workerState, treesSynced, preFlightStatus,
       splitBrainViolation, phantomDepositViolation, ragequitPromotionViolation
     >>

DepositReconcileConfirm ==
  /\ opKind = "deposit"
  /\ rowStatus = "inFlight"
  /\ opKind' = "none"
  /\ noteStatus' = "aspPending"
  /\ rowStatus' = "confirmed"
  /\ UNCHANGED <<
       workerState, treesSynced, noteSecretStored, preFlightStatus,
       lockedProveViolation, splitBrainViolation, phantomDepositViolation, ragequitPromotionViolation
     >>

DepositReconcileRevertOrStale ==
  /\ opKind = "deposit"
  /\ rowStatus = "inFlight"
  /\ opKind' = "none"
  /\ rowStatus' = "reverted"
  /\ IF EnforceDepositReconcilePurge THEN
       /\ noteStatus' = "none"
       /\ noteSecretStored' = FALSE
       /\ UNCHANGED phantomDepositViolation
     ELSE
       /\ noteStatus' = "aspPending"
       /\ noteSecretStored' = TRUE
       /\ phantomDepositViolation' = TRUE
  /\ UNCHANGED <<
       workerState, treesSynced, preFlightStatus,
       lockedProveViolation, splitBrainViolation, ragequitPromotionViolation
     >>

RagequitPrepareAndSubmit ==
  /\ opKind = "none"
  /\ noteStatus = "aspPending"
  /\ rowStatus /= "inFlight"
  /\ workerState = "unlocked"
  /\ (EnforceSyncedTreesOnPrepare => treesSynced)
  /\ opKind' = "ragequit"
  /\ preFlightStatus' = "aspPending"
  /\ noteStatus' = "inFlight"
  /\ rowStatus' = "inFlight"
  /\ splitBrainViolation' = (splitBrainViolation \/ ~treesSynced)
  /\ UNCHANGED <<
       workerState, treesSynced, noteSecretStored,
       lockedProveViolation, phantomDepositViolation, ragequitPromotionViolation
     >>

RagequitReconcileSpent ==
  /\ opKind = "ragequit"
  /\ rowStatus = "inFlight"
  /\ opKind' = "none"
  /\ noteStatus' = "ragequitExited"
  /\ rowStatus' = "confirmed"
  /\ UNCHANGED <<
       workerState, treesSynced, noteSecretStored, preFlightStatus,
       lockedProveViolation, splitBrainViolation, phantomDepositViolation, ragequitPromotionViolation
     >>

RagequitReconcileNotSpent ==
  /\ opKind = "ragequit"
  /\ rowStatus = "inFlight"
  /\ opKind' = "none"
  /\ rowStatus' = "reverted"
  /\ IF EnforceSafeRagequitRestore THEN
       /\ noteStatus' = preFlightStatus
       /\ UNCHANGED ragequitPromotionViolation
     ELSE
       /\ noteStatus' = "aspApproved"
       /\ ragequitPromotionViolation' = TRUE
  /\ UNCHANGED <<
       workerState, treesSynced, noteSecretStored, preFlightStatus,
       lockedProveViolation, splitBrainViolation, phantomDepositViolation
     >>

Idle ==
  /\ rowStatus /= "inFlight"
  /\ UNCHANGED vars

Next ==
  \/ IdleEvictOrCrashWorker
  \/ RespawnWorker
  \/ UnlockWorker
  \/ RestartEngine
  \/ SyncTrees
  \/ DepositProveAndSubmit
  \/ DepositReconcileConfirm
  \/ DepositReconcileRevertOrStale
  \/ RagequitPrepareAndSubmit
  \/ RagequitReconcileSpent
  \/ RagequitReconcileNotSpent
  \/ Idle

ReconcileStep ==
  \/ DepositReconcileConfirm
  \/ DepositReconcileRevertOrStale
  \/ RagequitReconcileSpent
  \/ RagequitReconcileNotSpent

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(ReconcileStep)

NoProvingWithLockedWorker == ~lockedProveViolation
NoPrepareWithoutSyncedTrees == ~splitBrainViolation
NoPhantomNoteOrSecretAfterDepositRevert ==
  ~phantomDepositViolation /\ ((rowStatus = "reverted" /\ noteStatus = "none") => ~noteSecretStored)
NoRagequitRevertPromotionToApproved == ~ragequitPromotionViolation

InFlightDepositOrRagequitReconciles ==
  [](rowStatus = "inFlight" => <>(rowStatus \in {"confirmed", "reverted"}))
====
