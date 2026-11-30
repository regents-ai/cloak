---- MODULE ModeIsolation ----
(***************************************************************************)
(* Regents Cloak thread & mode isolation (Conversation.swift, LocalContext) *)
(*                                                                         *)
(* Models one chat thread selecting its execution mode on turn 1           *)
(* (`local`, `near`, `token`, `zkapi`), attaching offline Local Access     *)
(* files/sources, and sending turns.                                       *)
(*                                                                         *)
(* Invariants:                                                             *)
(*   - ModeLockedAfterFirstTurn: once a thread sends its first turn, its   *)
(*     mode never switches to a different mode (a Local thread can never   *)
(*     later route to a cloud mode).                                       *)
(*   - NoLocalAccessToCloud: Local Access context and local attachments    *)
(*     never enter any remote cloud request (`near`, `token`, `zkapi`).    *)
(*                                                                         *)
(* Toggle guard constants to reproduce planted failure modes:              *)
(*   EnforceModeLock       = FALSE -> breaks ModeLockedAfterFirstTurn      *)
(*   EnforceLocalOnlyInput = FALSE -> breaks NoLocalAccessToCloud          *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceModeLock,
  EnforceLocalOnlyInput

Modes == {"local", "near", "token", "zkapi"}
CloudModes == {"near", "token", "zkapi"}

VARIABLES
  selectedMode,      \* UI-selected mode before/after sending
  lockedMode,        \* "none" before turn 1, then permanently fixed to Modes
  hasLocalAttach,    \* TRUE when pending Local Access files/attachments exist
  turnsSent,         \* bounded turn counter (0..2)
  cloudSawLocalData, \* ghost bit: TRUE if any cloud turn carried local-only data
  modeChangedAfterLock \* ghost bit: TRUE if a turn went to a different mode than lockedMode

vars == <<selectedMode, lockedMode, hasLocalAttach, turnsSent, cloudSawLocalData, modeChangedAfterLock>>

TypeOK ==
  /\ selectedMode \in Modes
  /\ lockedMode \in ({"none"} \cup Modes)
  /\ hasLocalAttach \in BOOLEAN
  /\ turnsSent \in 0..2
  /\ cloudSawLocalData \in BOOLEAN
  /\ modeChangedAfterLock \in BOOLEAN

Init ==
  /\ selectedMode = "local"
  /\ lockedMode = "none"
  /\ hasLocalAttach = FALSE
  /\ turnsSent = 0
  /\ cloudSawLocalData = FALSE
  /\ modeChangedAfterLock = FALSE

\* User attaches Local Access sources/files while in Local Mode.
AttachLocalContext ==
  /\ selectedMode = "local"
  /\ ~hasLocalAttach
  /\ hasLocalAttach' = TRUE
  /\ UNCHANGED <<selectedMode, lockedMode, turnsSent, cloudSawLocalData, modeChangedAfterLock>>

\* User switches UI mode selector. In hardened Cloak:
\*   - forbidden once lockedMode /= "none" (EnforceModeLock)
\*   - clears pending local attachments when leaving local mode (EnforceLocalOnlyInput)
SwitchMode(m) ==
  /\ m \in Modes
  /\ m /= selectedMode
  /\ (EnforceModeLock => lockedMode = "none")
  /\ selectedMode' = m
  /\ hasLocalAttach' = IF (EnforceLocalOnlyInput /\ m \in CloudModes) THEN FALSE ELSE hasLocalAttach
  /\ UNCHANGED <<lockedMode, turnsSent, cloudSawLocalData, modeChangedAfterLock>>

\* Send a turn in the currently selected mode.
SendTurn ==
  /\ turnsSent < 2
  /\ LET effLocalData == hasLocalAttach /\ (selectedMode \in CloudModes)
         violatedLock == (lockedMode /= "none") /\ (selectedMode /= lockedMode)
     IN /\ (EnforceLocalOnlyInput => ~effLocalData)
        /\ (EnforceModeLock => ~violatedLock)
        /\ lockedMode' = IF lockedMode = "none" THEN selectedMode ELSE lockedMode
        /\ turnsSent' = turnsSent + 1
        /\ cloudSawLocalData' = (cloudSawLocalData \/ effLocalData)
        /\ modeChangedAfterLock' = (modeChangedAfterLock \/ violatedLock)
        /\ UNCHANGED <<selectedMode, hasLocalAttach>>

Done ==
  /\ turnsSent = 2
  /\ UNCHANGED vars

Next ==
  \/ AttachLocalContext
  \/ \E m \in Modes : SwitchMode(m)
  \/ SendTurn
  \/ Done

Spec == Init /\ [][Next]_vars

\* --- Safety Invariants ---

ModeLockedAfterFirstTurn ==
  ~modeChangedAfterLock

NoLocalAccessToCloud ==
  ~cloudSawLocalData
====
