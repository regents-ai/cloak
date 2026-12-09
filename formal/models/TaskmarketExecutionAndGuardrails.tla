---- MODULE TaskmarketExecutionAndGuardrails ----
\* Regents Cloak Taskmarket guardrail, reservation, and resume state machine
\* (core/crates/cloak-core/src/taskmarket.rs).
EXTENDS Naturals

CONSTANTS EnforcePostDispatchAmbiguity, EnforcePausedAndPins, AllowResumeResolve

OpPhases == {"idle", "prepared", "approved", "dispatched", "reconciling", "settled", "failed"}
ResStates == {"none", "reserved", "ambiguous", "committed", "released"}

VARIABLES paused, destPinned, opPhase, resState, postDispatchReleaseViol, guardrailBypassViol

vars == <<paused, destPinned, opPhase, resState, postDispatchReleaseViol, guardrailBypassViol>>

TypeOK ==
  /\ paused \in BOOLEAN
  /\ destPinned \in BOOLEAN
  /\ opPhase \in OpPhases
  /\ resState \in ResStates
  /\ postDispatchReleaseViol \in BOOLEAN
  /\ guardrailBypassViol \in BOOLEAN

Init ==
  /\ paused \in BOOLEAN
  /\ destPinned \in BOOLEAN
  /\ opPhase = "idle"
  /\ resState = "none"
  /\ postDispatchReleaseViol = FALSE
  /\ guardrailBypassViol = FALSE

PrepareOp ==
  /\ opPhase = "idle"
  /\ IF paused \/ ~destPinned THEN
       /\ ~EnforcePausedAndPins
       /\ opPhase' = "prepared"
       /\ resState' = "reserved"
       /\ guardrailBypassViol' = TRUE
     ELSE
       /\ opPhase' = "prepared"
       /\ resState' = "reserved"
       /\ UNCHANGED guardrailBypassViol
  /\ UNCHANGED <<paused, destPinned, postDispatchReleaseViol>>

ApproveOp ==
  /\ opPhase = "prepared"
  /\ resState = "reserved"
  /\ opPhase' = "approved"
  /\ UNCHANGED <<paused, destPinned, resState, postDispatchReleaseViol, guardrailBypassViol>>

DispatchOp ==
  /\ opPhase = "approved"
  /\ resState = "reserved"
  /\ opPhase' = "dispatched"
  /\ UNCHANGED <<paused, destPinned, resState, postDispatchReleaseViol, guardrailBypassViol>>

DispatchSucceeds ==
  /\ opPhase = "dispatched"
  /\ opPhase' = "settled"
  /\ resState' = "committed"
  /\ UNCHANGED <<paused, destPinned, postDispatchReleaseViol, guardrailBypassViol>>

DispatchNetworkError ==
  /\ opPhase = "dispatched"
  /\ IF EnforcePostDispatchAmbiguity THEN
       /\ opPhase' = "reconciling"
       /\ resState' = "ambiguous"
       /\ UNCHANGED postDispatchReleaseViol
     ELSE
       /\ opPhase' = "failed"
       /\ resState' = "released"
       /\ postDispatchReleaseViol' = TRUE
  /\ UNCHANGED <<paused, destPinned, guardrailBypassViol>>

ResumeResolve ==
  /\ opPhase = "reconciling"
  /\ AllowResumeResolve
  /\ opPhase' \in {"settled", "failed"}
  /\ resState' = IF opPhase' = "settled" THEN "committed" ELSE "released"
  /\ UNCHANGED <<paused, destPinned, postDispatchReleaseViol, guardrailBypassViol>>

Idle ==
  /\ (opPhase \in {"settled", "failed"} \/ (opPhase = "idle" /\ EnforcePausedAndPins /\ (paused \/ ~destPinned)) \/ (opPhase = "reconciling" /\ ~AllowResumeResolve))
  /\ UNCHANGED vars

Next ==
  PrepareOp \/ ApproveOp \/ DispatchOp \/ DispatchSucceeds \/ DispatchNetworkError \/ ResumeResolve \/ Idle

Spec == Init /\ [][Next]_vars /\ WF_vars(ResumeResolve)

NoPostDispatchReleaseBypass == ~postDispatchReleaseViol /\ (opPhase = "reconciling" => resState = "ambiguous")
PausedAndPinEnforced == ~guardrailBypassViol
ReconcilingEventuallyResolves == [](opPhase = "reconciling" => <>(opPhase \in {"settled", "failed"}))
====
