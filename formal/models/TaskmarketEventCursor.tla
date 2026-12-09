---- MODULE TaskmarketEventCursor ----
(***************************************************************************)
(* Regents Cloak Taskmarket Event Cursor, Multi-Chain Scoping & Bounded    *)
(* Notification Queue State Machine (ISM-4 + ISM-5 in taskmarket.rs).      *)
(*                                                                         *)
(* Planted-bug failure modes captured:                                     *)
(*   1. EnforceScopedCursor = FALSE (Bug 14):                              *)
(*      Switching chain/wallet reuses another chain's cursor -> breaks     *)
(*      ChainWalletScopedCursor.                                           *)
(*   2. EnforcePersistBeforeAdvance = FALSE:                               *)
(*      Advancing remote cursor before persisting events drops events on   *)
(*      crash -> breaks NoLostEventsOnCrash.                               *)
(*   3. EnforceBoundedQueues = FALSE (Bug 14):                             *)
(*      Unbounded growth of events / queued_notification_ids -> breaks     *)
(*      BoundedEventAndNotificationState.                                  *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceScopedCursor,
  EnforcePersistBeforeAdvance,
  EnforceBoundedQueues

Scopes == {"base", "tempo"}
MaxQueue == 2

VARIABLES
  activeScope,
  cursorScope,
  cursorAnchored,
  persistedEvents,
  queuedNotifications,
  crossChainViolation,
  lostEventsViolation

vars == <<
  activeScope, cursorScope, cursorAnchored, persistedEvents,
  queuedNotifications, crossChainViolation, lostEventsViolation
>>

TypeOK ==
  /\ activeScope \in Scopes
  /\ cursorScope \in Scopes
  /\ cursorAnchored \in BOOLEAN
  /\ persistedEvents \in 0..4
  /\ queuedNotifications \in 0..4
  /\ crossChainViolation \in BOOLEAN
  /\ lostEventsViolation \in BOOLEAN

Init ==
  /\ activeScope = "base"
  /\ cursorScope = "base"
  /\ cursorAnchored = FALSE
  /\ persistedEvents = 0
  /\ queuedNotifications = 0
  /\ crossChainViolation = FALSE
  /\ lostEventsViolation = FALSE

SwitchScope(s) ==
  /\ s \in Scopes
  /\ s /= activeScope
  /\ activeScope' = s
  /\ IF EnforceScopedCursor THEN
       /\ cursorScope' = s
       /\ cursorAnchored' = FALSE
     ELSE
       /\ UNCHANGED <<cursorScope, cursorAnchored>>
  /\ UNCHANGED <<persistedEvents, queuedNotifications, crossChainViolation, lostEventsViolation>>

AnchorCursor ==
  /\ ~cursorAnchored
  /\ cursorAnchored' = TRUE
  /\ cursorScope' = activeScope
  /\ UNCHANGED <<activeScope, persistedEvents, queuedNotifications, crossChainViolation, lostEventsViolation>>

PollPagePersistAtomic ==
  /\ cursorAnchored
  /\ persistedEvents < 4
  /\ queuedNotifications < 4
  /\ (EnforceScopedCursor => cursorScope = activeScope)
  /\ crossChainViolation' = (crossChainViolation \/ cursorScope /= activeScope)
  /\ IF EnforceBoundedQueues THEN
       /\ persistedEvents' = IF persistedEvents < MaxQueue THEN persistedEvents + 1 ELSE MaxQueue
       /\ queuedNotifications' = IF queuedNotifications < MaxQueue THEN queuedNotifications + 1 ELSE MaxQueue
     ELSE
       /\ persistedEvents' = persistedEvents + 1
       /\ queuedNotifications' = queuedNotifications + 1
  /\ UNCHANGED <<activeScope, cursorScope, cursorAnchored, lostEventsViolation>>

\* Unsafe: advance cursor without persisting events, then crash.
AdvanceWithoutPersistCrash ==
  /\ cursorAnchored
  /\ ~EnforcePersistBeforeAdvance
  /\ lostEventsViolation' = TRUE
  /\ UNCHANGED <<activeScope, cursorScope, cursorAnchored, persistedEvents, queuedNotifications, crossChainViolation>>

AckNotifications ==
  /\ queuedNotifications > 0
  /\ queuedNotifications' = 0
  /\ UNCHANGED <<activeScope, cursorScope, cursorAnchored, persistedEvents, crossChainViolation, lostEventsViolation>>

Idle ==
  /\ UNCHANGED vars

Next ==
  \/ \E s \in Scopes : SwitchScope(s)
  \/ AnchorCursor
  \/ PollPagePersistAtomic
  \/ AdvanceWithoutPersistCrash
  \/ AckNotifications
  \/ Idle

Spec == Init /\ [][Next]_vars

\* --- Safety Invariants ---

ChainWalletScopedCursor ==
  ~crossChainViolation

NoLostEventsOnCrash ==
  ~lostEventsViolation

BoundedEventAndNotificationState ==
  /\ persistedEvents <= MaxQueue
  /\ queuedNotifications <= MaxQueue
====
