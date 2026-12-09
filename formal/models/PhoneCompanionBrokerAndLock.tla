---- MODULE PhoneCompanionBrokerAndLock ----
\* Go handoff/ + macOS PhoneScreenshotHost: non-HOL-blocked emergency lock, unpair preserves
\* meshLocked, mandatory device pubkey signature on co-sign approvals, and non-eviction of pending.
EXTENDS Naturals

CONSTANTS EnforceAsyncChatDispatch, EnforceUnpairKeepsMeshLock, EnforcePubkeySigAndKeepPending

ApprovalStates == {"none", "pending", "approved", "evicted"}

VARIABLES chatInFlight, paired, meshLocked, emergencyProcessed, approvalState, devHasPubkey, sigVerified, holBlockViol, unpairUnlockViol, approvalViol

vars == <<chatInFlight, paired, meshLocked, emergencyProcessed, approvalState, devHasPubkey, sigVerified, holBlockViol, unpairUnlockViol, approvalViol>>

TypeOK ==
  /\ chatInFlight \in BOOLEAN /\ paired \in BOOLEAN /\ meshLocked \in BOOLEAN /\ emergencyProcessed \in BOOLEAN
  /\ approvalState \in ApprovalStates /\ devHasPubkey \in BOOLEAN /\ sigVerified \in BOOLEAN
  /\ holBlockViol \in BOOLEAN /\ unpairUnlockViol \in BOOLEAN /\ approvalViol \in BOOLEAN

Init ==
  /\ chatInFlight = FALSE /\ paired = TRUE /\ meshLocked = FALSE /\ emergencyProcessed = FALSE
  /\ approvalState = "none" /\ devHasPubkey = FALSE /\ sigVerified = FALSE
  /\ holBlockViol = FALSE /\ unpairUnlockViol = FALSE /\ approvalViol = FALSE

StartPhoneChatTurn ==
  /\ paired /\ ~meshLocked /\ ~chatInFlight
  /\ chatInFlight' = TRUE
  /\ UNCHANGED <<paired, meshLocked, emergencyProcessed, approvalState, devHasPubkey, sigVerified, holBlockViol, unpairUnlockViol, approvalViol>>

DeliverEmergencyLock ==
  /\ paired /\ ~meshLocked
  /\ IF chatInFlight /\ ~EnforceAsyncChatDispatch THEN
       /\ holBlockViol' = TRUE /\ emergencyProcessed' = FALSE
       /\ UNCHANGED <<chatInFlight, paired, meshLocked, approvalState, devHasPubkey, sigVerified, unpairUnlockViol, approvalViol>>
     ELSE
       /\ chatInFlight' = FALSE /\ meshLocked' = TRUE /\ emergencyProcessed' = TRUE
       /\ UNCHANGED <<paired, approvalState, devHasPubkey, sigVerified, holBlockViol, unpairUnlockViol, approvalViol>>

UnpairDevice ==
  /\ paired
  /\ paired' = FALSE /\ chatInFlight' = FALSE
  /\ IF meshLocked THEN
       IF EnforceUnpairKeepsMeshLock THEN UNCHANGED <<meshLocked, unpairUnlockViol>>
       ELSE /\ meshLocked' = FALSE /\ unpairUnlockViol' = TRUE
     ELSE UNCHANGED <<meshLocked, unpairUnlockViol>>
  /\ UNCHANGED <<emergencyProcessed, approvalState, devHasPubkey, sigVerified, holBlockViol, approvalViol>>

CreatePendingApproval ==
  /\ paired /\ approvalState = "none"
  /\ approvalState' = "pending" /\ devHasPubkey' = FALSE /\ sigVerified' = FALSE
  /\ UNCHANGED <<chatInFlight, paired, meshLocked, emergencyProcessed, holBlockViol, unpairUnlockViol, approvalViol>>

ApprovalCapacityPressure ==
  /\ approvalState = "pending"
  /\ IF EnforcePubkeySigAndKeepPending THEN UNCHANGED vars
     ELSE /\ approvalState' = "evicted" /\ approvalViol' = TRUE
          /\ UNCHANGED <<chatInFlight, paired, meshLocked, emergencyProcessed, devHasPubkey, sigVerified, holBlockViol, unpairUnlockViol>>

ApproveWithVerifiedSig ==
  /\ paired /\ approvalState = "pending"
  /\ devHasPubkey' = TRUE /\ sigVerified' = TRUE /\ approvalState' = "approved"
  /\ UNCHANGED <<chatInFlight, paired, meshLocked, emergencyProcessed, holBlockViol, unpairUnlockViol, approvalViol>>

ApproveWithoutValidPubkeySig ==
  /\ paired /\ approvalState = "pending"
  /\ IF EnforcePubkeySigAndKeepPending THEN UNCHANGED vars
     ELSE /\ devHasPubkey' = FALSE /\ sigVerified' = FALSE /\ approvalState' = "approved" /\ approvalViol' = TRUE
          /\ UNCHANGED <<chatInFlight, paired, meshLocked, emergencyProcessed, holBlockViol, unpairUnlockViol>>

Idle == ~paired /\ UNCHANGED vars

Next ==
  \/ StartPhoneChatTurn \/ DeliverEmergencyLock \/ UnpairDevice
  \/ CreatePendingApproval \/ ApprovalCapacityPressure \/ ApproveWithVerifiedSig \/ ApproveWithoutValidPubkeySig \/ Idle

Spec == Init /\ [][Next]_vars

EmergencyLockNotBlockedByChat == ~holBlockViol
UnpairPreservesMeshLock == ~unpairUnlockViol
ApprovalRequiresVerifiedPubkeyAndNoPendingEvict == ~approvalViol /\ (approvalState = "approved" => devHasPubkey /\ sigVerified) /\ approvalState /= "evicted"
====
