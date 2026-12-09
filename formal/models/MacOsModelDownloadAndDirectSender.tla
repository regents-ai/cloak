---- MODULE MacOsModelDownloadAndDirectSender ----
\* macOS ModelDownload non-wedge under FFI/cancel errors, tokenized DirectSender single-flight
\* spawn, and coalesced Door.open() listener ownership.
EXTENDS Naturals

CONSTANTS EnforceDownloadDeferExit, EnforceDirectSenderToken, EnforceCoalescedDoorOpen

DlStates == {"idle", "downloading", "stopped", "installed"}

VARIABLES dlState, dlTaskAlive, senderProcs, senderStarting, doorOpening, doorListeners, dlWedgeViol, dupSenderViol, dupDoorViol

vars == <<dlState, dlTaskAlive, senderProcs, senderStarting, doorOpening, doorListeners, dlWedgeViol, dupSenderViol, dupDoorViol>>

TypeOK ==
  /\ dlState \in DlStates /\ dlTaskAlive \in BOOLEAN
  /\ senderProcs \in 0..2 /\ senderStarting \in BOOLEAN
  /\ doorOpening \in BOOLEAN /\ doorListeners \in 0..2
  /\ dlWedgeViol \in BOOLEAN /\ dupSenderViol \in BOOLEAN /\ dupDoorViol \in BOOLEAN

Init ==
  /\ dlState = "idle" /\ dlTaskAlive = FALSE
  /\ senderProcs = 0 /\ senderStarting = FALSE
  /\ doorOpening = FALSE /\ doorListeners = 0
  /\ dlWedgeViol = FALSE /\ dupSenderViol = FALSE /\ dupDoorViol = FALSE

StartModelDownload ==
  /\ dlState \in {"idle", "stopped"} /\ ~dlTaskAlive
  /\ dlState' = "downloading" /\ dlTaskAlive' = TRUE
  /\ UNCHANGED <<senderProcs, senderStarting, doorOpening, doorListeners, dlWedgeViol, dupSenderViol, dupDoorViol>>

DownloadFfiOrCancelError ==
  /\ dlState = "downloading" /\ dlTaskAlive
  /\ dlTaskAlive' = FALSE
  /\ IF EnforceDownloadDeferExit THEN /\ dlState' = "stopped" /\ UNCHANGED dlWedgeViol
     ELSE /\ dlState' = "downloading" /\ dlWedgeViol' = TRUE
  /\ UNCHANGED <<senderProcs, senderStarting, doorOpening, doorListeners, dupSenderViol, dupDoorViol>>

DownloadComplete ==
  /\ dlState = "downloading" /\ dlTaskAlive
  /\ dlState' = "installed" /\ dlTaskAlive' = FALSE
  /\ UNCHANGED <<senderProcs, senderStarting, doorOpening, doorListeners, dlWedgeViol, dupSenderViol, dupDoorViol>>

BeginDirectSenderLaunch ==
  /\ senderProcs = 0 /\ ~senderStarting
  /\ senderStarting' = TRUE
  /\ UNCHANGED <<dlState, dlTaskAlive, senderProcs, doorOpening, doorListeners, dlWedgeViol, dupSenderViol, dupDoorViol>>

ConcurrentDirectSenderRequest ==
  /\ senderStarting
  /\ IF EnforceDirectSenderToken THEN UNCHANGED vars
     ELSE /\ senderProcs' = (IF senderProcs < 2 THEN senderProcs + 1 ELSE 2) /\ dupSenderViol' = TRUE
          /\ UNCHANGED <<dlState, dlTaskAlive, senderStarting, doorOpening, doorListeners, dlWedgeViol, dupDoorViol>>

FinishDirectSenderLaunch ==
  /\ senderStarting
  /\ senderStarting' = FALSE /\ senderProcs' = IF senderProcs < 2 THEN senderProcs + 1 ELSE 2
  /\ UNCHANGED <<dlState, dlTaskAlive, doorOpening, doorListeners, dlWedgeViol, dupSenderViol, dupDoorViol>>

StopDirectSender ==
  /\ (senderProcs > 0 \/ senderStarting)
  /\ senderProcs' = 0 /\ senderStarting' = FALSE
  /\ UNCHANGED <<dlState, dlTaskAlive, doorOpening, doorListeners, dlWedgeViol, dupSenderViol, dupDoorViol>>

BeginDoorOpen ==
  /\ ~doorOpening /\ doorListeners = 0
  /\ doorOpening' = TRUE
  /\ UNCHANGED <<dlState, dlTaskAlive, senderProcs, senderStarting, doorListeners, dlWedgeViol, dupSenderViol, dupDoorViol>>

ConcurrentDoorOpen ==
  /\ doorOpening
  /\ IF EnforceCoalescedDoorOpen THEN UNCHANGED vars
     ELSE /\ doorListeners' = (IF doorListeners < 2 THEN doorListeners + 1 ELSE 2) /\ dupDoorViol' = TRUE
          /\ UNCHANGED <<dlState, dlTaskAlive, senderProcs, senderStarting, doorOpening, dlWedgeViol, dupSenderViol>>

FinishDoorOpen ==
  /\ doorOpening
  /\ doorOpening' = FALSE /\ doorListeners' = IF doorListeners < 2 THEN doorListeners + 1 ELSE 2
  /\ UNCHANGED <<dlState, dlTaskAlive, senderProcs, senderStarting, dlWedgeViol, dupSenderViol, dupDoorViol>>

Next ==
  \/ StartModelDownload \/ DownloadFfiOrCancelError \/ DownloadComplete
  \/ BeginDirectSenderLaunch \/ ConcurrentDirectSenderRequest \/ FinishDirectSenderLaunch \/ StopDirectSender
  \/ BeginDoorOpen \/ ConcurrentDoorOpen \/ FinishDoorOpen

Spec == Init /\ [][Next]_vars

NoPermanentDownloadingWedge == ~dlWedgeViol /\ (dlState = "downloading" => dlTaskAlive)
SingleActiveDirectSender == ~dupSenderViol /\ senderProcs <= 1
NoDuplicateDoorListener == ~dupDoorViol /\ doorListeners <= 1
====
