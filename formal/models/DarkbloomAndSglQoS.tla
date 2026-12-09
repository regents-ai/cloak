---- MODULE DarkbloomAndSglQoS ----
\* Regents Cloak Darkbloom & SGL serving, SecurityProfile, QoS, and Burst state machine
\* (app/Sources/CloakDarkbloom/DarkbloomMode.swift, SGLNode.swift).
EXTENDS Naturals

CONSTANTS EnforceProfileGate, EnforceBurstPreservation, AllowInstallClose

Profiles == {"privateCloud", "localOnly"}
Phases == {"offline", "installing", "ready", "serving"}

VARIABLES profile, phase, alsoServe, pausedByQoS, burstYielded, profileBypassViol, burstWipeViol

vars == <<profile, phase, alsoServe, pausedByQoS, burstYielded, profileBypassViol, burstWipeViol>>

TypeOK ==
  /\ profile \in Profiles
  /\ phase \in Phases
  /\ alsoServe \in BOOLEAN
  /\ pausedByQoS \in BOOLEAN
  /\ burstYielded \in BOOLEAN
  /\ profileBypassViol \in BOOLEAN
  /\ burstWipeViol \in BOOLEAN

Init ==
  /\ profile = "privateCloud"
  /\ phase = "offline"
  /\ alsoServe = FALSE
  /\ pausedByQoS = FALSE
  /\ burstYielded = FALSE
  /\ profileBypassViol = FALSE
  /\ burstWipeViol = FALSE

StartInstall ==
  /\ phase = "offline"
  /\ phase' = "installing"
  /\ UNCHANGED <<profile, alsoServe, pausedByQoS, burstYielded, profileBypassViol, burstWipeViol>>

FinishOrCancelInstall ==
  /\ phase = "installing"
  /\ AllowInstallClose
  /\ phase' \in {"ready", "offline"}
  /\ UNCHANGED <<profile, alsoServe, pausedByQoS, burstYielded, profileBypassViol, burstWipeViol>>

EnableServing ==
  /\ phase = "ready"
  /\ profile = "privateCloud"
  /\ phase' = "serving"
  /\ alsoServe' = TRUE
  /\ UNCHANGED <<profile, pausedByQoS, burstYielded, profileBypassViol, burstWipeViol>>

BeginLocalBurst ==
  /\ phase = "serving"
  /\ alsoServe
  /\ ~burstYielded
  /\ phase' = "ready"
  /\ burstYielded' = TRUE
  /\ UNCHANGED <<profile, alsoServe, pausedByQoS, profileBypassViol, burstWipeViol>>

PollSnapshotDuringBurst ==
  /\ phase = "ready"
  /\ burstYielded
  /\ alsoServe
  /\ IF EnforceBurstPreservation THEN UNCHANGED vars
     ELSE /\ alsoServe' = FALSE
          /\ burstWipeViol' = TRUE
          /\ UNCHANGED <<profile, phase, pausedByQoS, burstYielded, profileBypassViol>>

EndLocalBurst ==
  /\ phase = "ready"
  /\ burstYielded
  /\ burstYielded' = FALSE
  /\ phase' = IF alsoServe /\ ~pausedByQoS /\ profile = "privateCloud" THEN "serving" ELSE "ready"
  /\ UNCHANGED <<profile, alsoServe, pausedByQoS, profileBypassViol, burstWipeViol>>

DowngradeProfile ==
  /\ profile = "privateCloud"
  /\ (phase = "serving" \/ alsoServe)
  /\ profile' = "localOnly"
  /\ IF EnforceProfileGate THEN
       /\ phase' = IF phase = "serving" THEN "ready" ELSE phase
       /\ alsoServe' = FALSE
       /\ pausedByQoS' = FALSE
       /\ burstYielded' = FALSE
       /\ UNCHANGED profileBypassViol
     ELSE
       /\ profileBypassViol' = TRUE
       /\ UNCHANGED <<phase, alsoServe, pausedByQoS, burstYielded>>
  /\ UNCHANGED burstWipeViol

Idle ==
  /\ (phase = "offline" \/ (phase = "installing" /\ ~AllowInstallClose) \/ profile = "localOnly")
  /\ UNCHANGED vars

Next ==
  StartInstall \/ FinishOrCancelInstall \/ EnableServing \/ BeginLocalBurst \/ PollSnapshotDuringBurst \/ EndLocalBurst \/ DowngradeProfile \/ Idle

Spec == Init /\ [][Next]_vars /\ WF_vars(FinishOrCancelInstall)

NoEarnOutsidePrivateCloud == ~profileBypassViol /\ (profile /= "privateCloud" => phase /= "serving" /\ ~alsoServe)
BurstYieldPreservesEarnIntent == ~burstWipeViol
InstallEventuallyResolves == [](phase = "installing" => <>(phase \in {"offline", "ready"}))
====
