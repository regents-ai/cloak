---- MODULE EmergencyLockdownPropagation ----
\* Cross-platform LocalOnly emergency lockdown across Control, ShieldedWallet, ZcashWallet & Handoff.
EXTENDS Naturals

CONSTANTS EnforceZcashStop, EnforceNoHandoffRespawn, EnforcePreserveLockedShielded

Profiles == {"privateCloud", "localOnly"}
ControlPhases == {"running", "draining", "paused"}
ShieldedPhases == {"closed", "ready", "locked"}

VARIABLES profile, controlPhase, zcashOnline, handoffRunning, meshLocked, shieldedPhase, zcashLeakViol, handoffRespawnViol, silentUnlockViol

vars == <<profile, controlPhase, zcashOnline, handoffRunning, meshLocked, shieldedPhase, zcashLeakViol, handoffRespawnViol, silentUnlockViol>>

TypeOK ==
  /\ profile \in Profiles
  /\ controlPhase \in ControlPhases
  /\ zcashOnline \in BOOLEAN
  /\ handoffRunning \in BOOLEAN
  /\ meshLocked \in BOOLEAN
  /\ shieldedPhase \in ShieldedPhases
  /\ zcashLeakViol \in BOOLEAN
  /\ handoffRespawnViol \in BOOLEAN
  /\ silentUnlockViol \in BOOLEAN

Init ==
  /\ profile = "privateCloud" /\ controlPhase = "running"
  /\ zcashOnline = FALSE /\ handoffRunning = FALSE /\ meshLocked = FALSE
  /\ shieldedPhase = "closed"
  /\ zcashLeakViol = FALSE /\ handoffRespawnViol = FALSE /\ silentUnlockViol = FALSE

StartNetworkedRails ==
  /\ profile = "privateCloud" /\ controlPhase = "running" /\ ~zcashOnline
  /\ zcashOnline' = TRUE /\ handoffRunning' = TRUE
  /\ shieldedPhase' = IF shieldedPhase = "closed" THEN "ready" ELSE shieldedPhase
  /\ UNCHANGED <<profile, controlPhase, meshLocked, zcashLeakViol, handoffRespawnViol, silentUnlockViol>>

LockShieldedBiometric ==
  /\ shieldedPhase = "ready"
  /\ shieldedPhase' = "locked"
  /\ UNCHANGED <<profile, controlPhase, zcashOnline, handoffRunning, meshLocked, zcashLeakViol, handoffRespawnViol, silentUnlockViol>>

UnlockShieldedWithBiometric ==
  /\ profile = "privateCloud" /\ shieldedPhase = "locked"
  /\ shieldedPhase' = "closed"
  /\ UNCHANGED <<profile, controlPhase, zcashOnline, handoffRunning, meshLocked, zcashLeakViol, handoffRespawnViol, silentUnlockViol>>

TriggerEmergencyLocalOnly ==
  /\ profile = "privateCloud"
  /\ profile' = "localOnly" /\ controlPhase' = "draining"
  /\ meshLocked' = TRUE /\ handoffRunning' = FALSE
  /\ UNCHANGED <<zcashOnline, shieldedPhase, zcashLeakViol, handoffRespawnViol, silentUnlockViol>>

DrainLockdownRails ==
  /\ profile = "localOnly" /\ controlPhase = "draining"
  /\ controlPhase' = "paused"
  /\ IF EnforceZcashStop THEN /\ zcashOnline' = FALSE /\ UNCHANGED zcashLeakViol
     ELSE /\ zcashOnline' = zcashOnline /\ zcashLeakViol' = zcashOnline
  /\ IF shieldedPhase = "locked" THEN
       IF EnforcePreserveLockedShielded THEN /\ UNCHANGED <<shieldedPhase, silentUnlockViol>>
       ELSE /\ shieldedPhase' = "closed" /\ silentUnlockViol' = TRUE
     ELSE /\ shieldedPhase' = "closed" /\ UNCHANGED silentUnlockViol
  /\ UNCHANGED <<profile, handoffRunning, meshLocked, handoffRespawnViol>>

LateCompanionCallback ==
  /\ profile = "localOnly" /\ ~handoffRunning
  /\ IF EnforceNoHandoffRespawn THEN UNCHANGED vars
     ELSE /\ handoffRunning' = TRUE /\ handoffRespawnViol' = TRUE
          /\ UNCHANGED <<profile, controlPhase, zcashOnline, meshLocked, shieldedPhase, zcashLeakViol, silentUnlockViol>>

Idle == profile = "localOnly" /\ controlPhase = "paused" /\ UNCHANGED vars

Next ==
  \/ StartNetworkedRails \/ LockShieldedBiometric \/ UnlockShieldedWithBiometric
  \/ TriggerEmergencyLocalOnly \/ DrainLockdownRails \/ LateCompanionCallback \/ Idle

Spec == Init /\ [][Next]_vars /\ WF_vars(DrainLockdownRails)

NoZcashOnlineUnderLocalOnly == ~zcashLeakViol /\ (profile = "localOnly" /\ controlPhase = "paused" => ~zcashOnline)
NoHandoffRespawnAfterLockdown == ~handoffRespawnViol /\ (profile = "localOnly" => ~handoffRunning /\ meshLocked)
NoSilentUnlockOfLockedShieldedWallet == ~silentUnlockViol
LocalOnlyEventuallyStopsAllNetworkedRails == [](profile = "localOnly" => <>(controlPhase = "paused" /\ ~zcashOnline /\ ~handoffRunning /\ meshLocked))
====
