---- MODULE ChatTurnAndDraftLifecycle ----
\* macOS Chat & Windows ChatView/chatHistory draft durability, delete-vs-save non-resurrection,
\* per-chat review/cloak scoping, and single-submission QuickBar.
EXTENDS Naturals

CONSTANTS EnforceDeleteFence, EnforcePerChatReviewScope, EnforceQuickBarSingleSubmit

Chats == {"c1", "c2"}
OptChats == {"none", "c1", "c2"}

VARIABLES activeChat, c1OnDisk, c1Deleted, pendingDraftWrite, reviewOwner, reviewVisibleFor, qbCheckingCloud, qbSubmissions, resurrectViol, crossChatViol, doubleSubmitViol

vars == <<activeChat, c1OnDisk, c1Deleted, pendingDraftWrite, reviewOwner, reviewVisibleFor, qbCheckingCloud, qbSubmissions, resurrectViol, crossChatViol, doubleSubmitViol>>

TypeOK ==
  /\ activeChat \in Chats /\ c1OnDisk \in BOOLEAN /\ c1Deleted \in BOOLEAN /\ pendingDraftWrite \in BOOLEAN
  /\ reviewOwner \in OptChats /\ reviewVisibleFor \in OptChats
  /\ qbCheckingCloud \in BOOLEAN /\ qbSubmissions \in 0..2
  /\ resurrectViol \in BOOLEAN /\ crossChatViol \in BOOLEAN /\ doubleSubmitViol \in BOOLEAN

Init ==
  /\ activeChat = "c1" /\ c1OnDisk = TRUE /\ c1Deleted = FALSE /\ pendingDraftWrite = FALSE
  /\ reviewOwner = "none" /\ reviewVisibleFor = "none"
  /\ qbCheckingCloud = FALSE /\ qbSubmissions = 0
  /\ resurrectViol = FALSE /\ crossChatViol = FALSE /\ doubleSubmitViol = FALSE

QueueDraftSaveC1 ==
  /\ ~c1Deleted /\ ~pendingDraftWrite
  /\ pendingDraftWrite' = TRUE
  /\ UNCHANGED <<activeChat, c1OnDisk, c1Deleted, reviewOwner, reviewVisibleFor, qbCheckingCloud, qbSubmissions, resurrectViol, crossChatViol, doubleSubmitViol>>

DeleteChatC1 ==
  /\ ~c1Deleted
  /\ c1Deleted' = TRUE /\ c1OnDisk' = FALSE
  /\ reviewOwner' = IF reviewOwner = "c1" THEN "none" ELSE reviewOwner
  /\ reviewVisibleFor' = IF reviewVisibleFor = "c1" THEN "none" ELSE reviewVisibleFor
  /\ UNCHANGED <<activeChat, pendingDraftWrite, qbCheckingCloud, qbSubmissions, resurrectViol, crossChatViol, doubleSubmitViol>>

FlushAsyncDraftWriteC1 ==
  /\ pendingDraftWrite
  /\ pendingDraftWrite' = FALSE
  /\ IF c1Deleted THEN
       IF EnforceDeleteFence THEN UNCHANGED <<c1OnDisk, resurrectViol>>
       ELSE /\ c1OnDisk' = TRUE /\ resurrectViol' = TRUE
     ELSE /\ c1OnDisk' = TRUE /\ UNCHANGED resurrectViol
  /\ UNCHANGED <<activeChat, c1Deleted, reviewOwner, reviewVisibleFor, qbCheckingCloud, qbSubmissions, crossChatViol, doubleSubmitViol>>

OpenReviewForActive ==
  /\ reviewOwner = "none" /\ (activeChat = "c2" \/ ~c1Deleted)
  /\ reviewOwner' = activeChat /\ reviewVisibleFor' = activeChat
  /\ UNCHANGED <<activeChat, c1OnDisk, c1Deleted, pendingDraftWrite, qbCheckingCloud, qbSubmissions, resurrectViol, crossChatViol, doubleSubmitViol>>

SwitchActiveChat ==
  /\ activeChat' = IF activeChat = "c1" THEN "c2" ELSE "c1"
  /\ IF reviewOwner /= "none" THEN
       IF EnforcePerChatReviewScope THEN
         /\ reviewVisibleFor' = IF reviewOwner = activeChat' THEN activeChat' ELSE "none"
         /\ UNCHANGED crossChatViol
       ELSE /\ reviewVisibleFor' = activeChat' /\ crossChatViol' = (reviewOwner /= activeChat')
     ELSE UNCHANGED <<reviewVisibleFor, crossChatViol>>
  /\ UNCHANGED <<c1OnDisk, c1Deleted, pendingDraftWrite, reviewOwner, qbCheckingCloud, qbSubmissions, resurrectViol, doubleSubmitViol>>

QuickBarStartSubmit ==
  /\ ~qbCheckingCloud /\ qbSubmissions = 0
  /\ qbCheckingCloud' = TRUE /\ qbSubmissions' = 1
  /\ UNCHANGED <<activeChat, c1OnDisk, c1Deleted, pendingDraftWrite, reviewOwner, reviewVisibleFor, resurrectViol, crossChatViol, doubleSubmitViol>>

QuickBarSecondPress ==
  /\ qbCheckingCloud
  /\ IF EnforceQuickBarSingleSubmit THEN UNCHANGED vars
     ELSE /\ qbSubmissions' = 2 /\ doubleSubmitViol' = TRUE
          /\ UNCHANGED <<activeChat, c1OnDisk, c1Deleted, pendingDraftWrite, reviewOwner, reviewVisibleFor, qbCheckingCloud, resurrectViol, crossChatViol>>

QuickBarFinishSubmit ==
  /\ qbCheckingCloud
  /\ qbCheckingCloud' = FALSE /\ qbSubmissions' = 0
  /\ UNCHANGED <<activeChat, c1OnDisk, c1Deleted, pendingDraftWrite, reviewOwner, reviewVisibleFor, resurrectViol, crossChatViol, doubleSubmitViol>>

Next ==
  \/ QueueDraftSaveC1 \/ DeleteChatC1 \/ FlushAsyncDraftWriteC1
  \/ OpenReviewForActive \/ SwitchActiveChat
  \/ QuickBarStartSubmit \/ QuickBarSecondPress \/ QuickBarFinishSubmit

Spec == Init /\ [][Next]_vars

DeletedChatNeverResurrects == ~resurrectViol /\ (c1Deleted => ~c1OnDisk)
SwitchNeverCrossesChatReview == ~crossChatViol /\ (reviewVisibleFor /= "none" => reviewVisibleFor = reviewOwner /\ reviewVisibleFor = activeChat)
NoDoubleSubmitWhileCheckingCloud == ~doubleSubmitViol /\ qbSubmissions <= 1
====
