---- MODULE MultiWindowHudAndHibernation ----
\* Windows/Linux WindowReadyState handshake across 30s hibernation, live vs preview HUD isolation,
\* and ID-deduplicated useHudPrompt resolution.
EXTENDS Naturals

CONSTANTS EnforceWindowReadyQueue, EnforcePreviewIsolation, EnforceResolvedIdDedup

WinStates == {"hibernated", "booting", "ready"}
Prompts == {"none", "live1", "preview"}

VARIABLES winState, queuedEvent, deliveredEvent, activePrompt, resolvedLive1, lostEventViol, clobberViol, resurrectViol

vars == <<winState, queuedEvent, deliveredEvent, activePrompt, resolvedLive1, lostEventViol, clobberViol, resurrectViol>>

TypeOK ==
  /\ winState \in WinStates /\ queuedEvent \in BOOLEAN /\ deliveredEvent \in BOOLEAN
  /\ activePrompt \in Prompts /\ resolvedLive1 \in BOOLEAN
  /\ lostEventViol \in BOOLEAN /\ clobberViol \in BOOLEAN /\ resurrectViol \in BOOLEAN

Init ==
  /\ winState = "hibernated" /\ queuedEvent = FALSE /\ deliveredEvent = FALSE
  /\ activePrompt = "none" /\ resolvedLive1 = FALSE
  /\ lostEventViol = FALSE /\ clobberViol = FALSE /\ resurrectViol = FALSE

WakeAndEmitLivePrompt ==
  /\ winState = "hibernated" /\ ~resolvedLive1 /\ ~queuedEvent
  /\ winState' = "booting"
  /\ IF EnforceWindowReadyQueue THEN /\ queuedEvent' = TRUE /\ UNCHANGED lostEventViol
     ELSE /\ queuedEvent' = FALSE /\ lostEventViol' = TRUE
  /\ UNCHANGED <<deliveredEvent, activePrompt, resolvedLive1, clobberViol, resurrectViol>>

WindowReadyHandshake ==
  /\ winState = "booting"
  /\ winState' = "ready"
  /\ IF queuedEvent THEN /\ queuedEvent' = FALSE /\ deliveredEvent' = TRUE /\ activePrompt' = "live1"
     ELSE UNCHANGED <<queuedEvent, deliveredEvent, activePrompt>>
  /\ UNCHANGED <<resolvedLive1, lostEventViol, clobberViol, resurrectViol>>

OpenPreviewHud ==
  /\ winState = "ready"
  /\ IF activePrompt = "live1" THEN
       IF EnforcePreviewIsolation THEN UNCHANGED vars
       ELSE /\ activePrompt' = "preview" /\ clobberViol' = TRUE
            /\ UNCHANGED <<winState, queuedEvent, deliveredEvent, resolvedLive1, lostEventViol, resurrectViol>>
     ELSE /\ activePrompt = "none" /\ activePrompt' = "preview"
          /\ UNCHANGED <<winState, queuedEvent, deliveredEvent, resolvedLive1, lostEventViol, clobberViol, resurrectViol>>

ResolveActivePrompt ==
  /\ activePrompt \in {"live1", "preview"}
  /\ resolvedLive1' = (resolvedLive1 \/ activePrompt = "live1")
  /\ activePrompt' = "none"
  /\ UNCHANGED <<winState, queuedEvent, deliveredEvent, lostEventViol, clobberViol, resurrectViol>>

DuplicateReplayLive1 ==
  /\ winState = "ready" /\ resolvedLive1 /\ activePrompt = "none"
  /\ IF EnforceResolvedIdDedup THEN UNCHANGED vars
     ELSE /\ activePrompt' = "live1" /\ resurrectViol' = TRUE
          /\ UNCHANGED <<winState, queuedEvent, deliveredEvent, resolvedLive1, lostEventViol, clobberViol>>

HibernateWindow ==
  /\ winState = "ready" /\ activePrompt = "none" /\ ~queuedEvent
  /\ winState' = "hibernated"
  /\ UNCHANGED <<queuedEvent, deliveredEvent, activePrompt, resolvedLive1, lostEventViol, clobberViol, resurrectViol>>

Idle == winState = "hibernated" /\ resolvedLive1 /\ UNCHANGED vars

Next ==
  \/ WakeAndEmitLivePrompt \/ WindowReadyHandshake \/ OpenPreviewHud
  \/ ResolveActivePrompt \/ DuplicateReplayLive1 \/ HibernateWindow \/ Idle

Spec == Init /\ [][Next]_vars

NoLostEventOnColdBoot == ~lostEventViol
PreviewNeverClobbersLivePrompt == ~clobberViol
ResolvedPromptNeverResurrects == ~resurrectViol /\ (resolvedLive1 => activePrompt /= "live1")
====
