---- MODULE ShieldedGrantLedger ----
\* Host-owned atomic Connected Apps shielded payment ledger:
\* file-locked reservation, non-eviction of active holds, crash recovery to OutcomeUnknown,
\* and host-owned privacy guardrail enforcement.
EXTENDS Naturals

CONSTANTS EnforceFileLock, EnforceNonEvictActive, EnforceCrashRecovery, EnforceHostGuardrails

States == {"none", "pending", "reserved", "unknown", "settled", "released"}

VARIABLES budget, r1, r2, r1Risky, corrupt, overspendViol, evictActiveViol, crashDropViol, guardBypassViol
vars == <<budget, r1, r2, r1Risky, corrupt, overspendViol, evictActiveViol, crashDropViol, guardBypassViol>>

ActiveHold(s) == IF s \in {"reserved", "unknown"} THEN 1 ELSE 0

TypeOK ==
  /\ budget \in 0..2 /\ r1 \in States /\ r2 \in States /\ r1Risky \in BOOLEAN /\ corrupt \in BOOLEAN
  /\ overspendViol \in BOOLEAN /\ evictActiveViol \in BOOLEAN /\ crashDropViol \in BOOLEAN /\ guardBypassViol \in BOOLEAN

Init ==
  /\ budget = 1 /\ r1 = "none" /\ r2 = "none" /\ r1Risky = FALSE /\ corrupt = FALSE
  /\ overspendViol = FALSE /\ evictActiveViol = FALSE /\ crashDropViol = FALSE /\ guardBypassViol = FALSE

ProposeR1Clean ==
  /\ ~corrupt /\ r1 = "none"
  /\ r1' = "pending" /\ r1Risky' = FALSE
  /\ UNCHANGED <<budget, r2, corrupt, overspendViol, evictActiveViol, crashDropViol, guardBypassViol>>

ProposeR1Risky ==
  /\ ~corrupt /\ r1 = "none"
  /\ IF EnforceHostGuardrails THEN UNCHANGED vars
     ELSE /\ r1' = "pending" /\ r1Risky' = TRUE /\ guardBypassViol' = TRUE
          /\ UNCHANGED <<budget, r2, corrupt, overspendViol, evictActiveViol, crashDropViol>>

ProposeR2Clean ==
  /\ ~corrupt /\ r2 = "none"
  /\ r2' = "pending"
  /\ UNCHANGED <<budget, r1, r1Risky, corrupt, overspendViol, evictActiveViol, crashDropViol, guardBypassViol>>

ApproveR1 ==
  /\ ~corrupt /\ r1 = "pending" /\ budget >= 1
  /\ r1' = "reserved" /\ budget' = budget - 1
  /\ UNCHANGED <<r2, r1Risky, corrupt, overspendViol, evictActiveViol, crashDropViol, guardBypassViol>>

ConcurrentApproveR2 ==
  /\ ~corrupt /\ r2 = "pending"
  /\ IF budget >= 1 THEN
       /\ r2' = "reserved" /\ budget' = budget - 1
       /\ UNCHANGED <<r1, r1Risky, corrupt, overspendViol, evictActiveViol, crashDropViol, guardBypassViol>>
     ELSE IF ~EnforceFileLock /\ r1 = "reserved" THEN
       \* Unlocked read-modify-write reads stale budget=1 before R1 persisted.
       /\ r2' = "reserved" /\ overspendViol' = TRUE
       /\ UNCHANGED <<budget, r1, r1Risky, corrupt, evictActiveViol, crashDropViol, guardBypassViol>>
     ELSE UNCHANGED vars

PendingFloodPrune ==
  /\ ~corrupt /\ r1 \in {"reserved", "unknown"}
  /\ IF EnforceNonEvictActive THEN UNCHANGED vars
     ELSE /\ r1' = "none" /\ evictActiveViol' = TRUE
          /\ UNCHANGED <<budget, r2, r1Risky, corrupt, overspendViol, crashDropViol, guardBypassViol>>

CrashAndRecover ==
  /\ ~corrupt /\ r1 = "reserved"
  /\ IF EnforceCrashRecovery THEN
       /\ r1' = "unknown"
       /\ UNCHANGED <<budget, r2, r1Risky, corrupt, overspendViol, evictActiveViol, crashDropViol, guardBypassViol>>
     ELSE
       \* Unsafe: drops reservation or prematurely releases hold while chain outcome is unknown.
       /\ r1' = "released" /\ budget' = budget + 1 /\ crashDropViol' = TRUE
       /\ UNCHANGED <<r2, r1Risky, corrupt, overspendViol, evictActiveViol, guardBypassViol>>

SettleR1 ==
  /\ ~corrupt /\ r1 \in {"reserved", "unknown"}
  /\ r1' = "settled"
  /\ UNCHANGED <<budget, r2, r1Risky, corrupt, overspendViol, evictActiveViol, crashDropViol, guardBypassViol>>

ReleaseR1 ==
  /\ ~corrupt /\ r1 \in {"pending", "reserved", "unknown"}
  /\ r1' = "released"
  /\ budget' = IF r1 \in {"reserved", "unknown"} THEN budget + 1 ELSE budget
  /\ UNCHANGED <<r2, r1Risky, corrupt, overspendViol, evictActiveViol, crashDropViol, guardBypassViol>>

CorruptDisk ==
  /\ ~corrupt /\ corrupt' = TRUE
  /\ UNCHANGED <<budget, r1, r2, r1Risky, overspendViol, evictActiveViol, crashDropViol, guardBypassViol>>

StayTerminal ==
  /\ (corrupt \/ (r1 \in {"settled", "released"} /\ r2 \in {"none", "settled", "released"}))
  /\ UNCHANGED vars

Next ==
  \/ ProposeR1Clean \/ ProposeR1Risky \/ ProposeR2Clean
  \/ ApproveR1 \/ ConcurrentApproveR2 \/ PendingFloodPrune
  \/ CrashAndRecover \/ SettleR1 \/ ReleaseR1 \/ CorruptDisk \/ StayTerminal

Spec == Init /\ [][Next]_vars

NoBudgetOverspend == ~overspendViol /\ (budget + ActiveHold(r1) + ActiveHold(r2) <= 1)
NoActiveReservationEvicted == ~evictActiveViol
CrashPreservesHoldAsOutcomeUnknown == ~crashDropViol
HostGuardrailEnforcedBeforeReserve == ~guardBypassViol /\ ~r1Risky
====
