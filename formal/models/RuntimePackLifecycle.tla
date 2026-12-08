---- MODULE RuntimePackLifecycle ----
(***************************************************************************)
(* Regents Cloak macOS RuntimePackManager state machine                    *)
(* (app/Sources/CloakSupervisor/RuntimePackManager.swift).                 *)
(*                                                                         *)
(* Formally verifies download/extract/cancel/stale-pin safety & liveness:  *)
(*   1. EnforceTaskToken = TRUE:                                           *)
(*      Each install task owns a unique UUID token (`inflightTokens`).     *)
(*      A cancelled task finishing its defer/catch after a newer task      *)
(*      started MUST NOT clear `inflight` or overwrite `states[id]`.       *)
(*   2. EnforceNoProgressRegression = TRUE:                                *)
(*      Late progress callbacks queued on MainActor NEVER regress          *)
(*      `.extracting` back to `.downloading`.                              *)
(*   3. EnforceStalePinPreservedOnCancel = TRUE:                           *)
(*      Cancelling an update for a `.stalePin` pack restores `.stalePin`   *)
(*      and NEVER silently marks unverified files `.installed`.            *)
(*   4. AllowCompletion = TRUE:                                            *)
(*      Every busy download/extraction eventually terminates cleanly.      *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceTaskToken,
  EnforceNoProgressRegression,
  EnforceStalePinPreservedOnCancel,
  AllowCompletion

DiskStates == {"none", "stale", "verified"}
UiStates == {"notInstalled", "stalePin", "downloading", "extracting", "installed", "failed"}

VARIABLES
  diskState,
  uiState,
  activeToken,
  t1Alive,
  t2Alive,
  staleClobberViolation,
  progressRegressionViolation,
  unverifiedInstalledViolation

vars == <<
  diskState, uiState, activeToken, t1Alive, t2Alive,
  staleClobberViolation, progressRegressionViolation, unverifiedInstalledViolation
>>

TypeOK ==
  /\ diskState \in DiskStates
  /\ uiState \in UiStates
  /\ activeToken \in {0, 1, 2}
  /\ t1Alive \in BOOLEAN
  /\ t2Alive \in BOOLEAN
  /\ staleClobberViolation \in BOOLEAN
  /\ progressRegressionViolation \in BOOLEAN
  /\ unverifiedInstalledViolation \in BOOLEAN

Init ==
  /\ diskState \in {"none", "stale"}
  /\ uiState = IF diskState = "stale" THEN "stalePin" ELSE "notInstalled"
  /\ activeToken = 0
  /\ t1Alive = FALSE
  /\ t2Alive = FALSE
  /\ staleClobberViolation = FALSE
  /\ progressRegressionViolation = FALSE
  /\ unverifiedInstalledViolation = FALSE

StartTask1 ==
  /\ activeToken = 0
  /\ ~t1Alive
  /\ ~t2Alive
  /\ uiState \in {"notInstalled", "stalePin", "failed"}
  /\ activeToken' = 1
  /\ t1Alive' = TRUE
  /\ uiState' = "downloading"
  /\ UNCHANGED <<
       diskState, t2Alive, staleClobberViolation,
       progressRegressionViolation, unverifiedInstalledViolation
     >>

CancelTask1 ==
  /\ activeToken = 1
  /\ t1Alive
  /\ activeToken' = 0
  /\ uiState' = IF diskState = "stale"
                THEN (IF EnforceStalePinPreservedOnCancel THEN "stalePin" ELSE "installed")
                ELSE "notInstalled"
  /\ unverifiedInstalledViolation' =
       (unverifiedInstalledViolation \/ (diskState = "stale" /\ ~EnforceStalePinPreservedOnCancel))
  /\ UNCHANGED <<diskState, t1Alive, t2Alive, staleClobberViolation, progressRegressionViolation>>

StartTask2 ==
  /\ activeToken = 0
  /\ t1Alive
  /\ ~t2Alive
  /\ uiState \in {"notInstalled", "stalePin", "failed"}
  /\ activeToken' = 2
  /\ t2Alive' = TRUE
  /\ uiState' = "downloading"
  /\ UNCHANGED <<
       diskState, t1Alive, staleClobberViolation,
       progressRegressionViolation, unverifiedInstalledViolation
     >>

\* Cancelled task 1 reaches its catch/defer after cancel or after task 2 started.
Task1LateCleanup ==
  /\ t1Alive
  /\ activeToken /= 1
  /\ t1Alive' = FALSE
  /\ IF EnforceTaskToken \/ activeToken = 0 THEN
       UNCHANGED <<activeToken, uiState, staleClobberViolation>>
     ELSE
       /\ activeToken' = 0
       /\ uiState' = IF diskState = "stale" THEN "stalePin" ELSE "notInstalled"
       /\ staleClobberViolation' = TRUE
  /\ UNCHANGED <<diskState, t2Alive, progressRegressionViolation, unverifiedInstalledViolation>>

BeginExtracting ==
  /\ activeToken \in {1, 2}
  /\ uiState = "downloading"
  /\ uiState' = "extracting"
  /\ UNCHANGED <<
       diskState, activeToken, t1Alive, t2Alive,
       staleClobberViolation, progressRegressionViolation, unverifiedInstalledViolation
     >>

\* Late progress callback arriving after transition to `.extracting` (blocked when safe).
LateProgressDuringExtract ==
  /\ activeToken \in {1, 2}
  /\ uiState = "extracting"
  /\ ~EnforceNoProgressRegression
  /\ uiState' = "downloading"
  /\ progressRegressionViolation' = TRUE
  /\ UNCHANGED <<
       diskState, activeToken, t1Alive, t2Alive,
       staleClobberViolation, unverifiedInstalledViolation
     >>

FinishExtracting ==
  /\ activeToken \in {1, 2}
  /\ uiState = "extracting"
  /\ AllowCompletion
  /\ diskState' = "verified"
  /\ uiState' = "installed"
  /\ t1Alive' = IF activeToken = 1 THEN FALSE ELSE t1Alive
  /\ t2Alive' = IF activeToken = 2 THEN FALSE ELSE t2Alive
  /\ activeToken' = 0
  /\ UNCHANGED <<staleClobberViolation, progressRegressionViolation, unverifiedInstalledViolation>>

FailInstall ==
  /\ activeToken \in {1, 2}
  /\ uiState \in {"downloading", "extracting"}
  /\ AllowCompletion
  /\ uiState' = "failed"
  /\ t1Alive' = IF activeToken = 1 THEN FALSE ELSE t1Alive
  /\ t2Alive' = IF activeToken = 2 THEN FALSE ELSE t2Alive
  /\ activeToken' = 0
  /\ UNCHANGED <<diskState, staleClobberViolation, progressRegressionViolation, unverifiedInstalledViolation>>

Idle ==
  /\ ((activeToken = 0 /\ ~t1Alive /\ ~t2Alive) \/ (~AllowCompletion /\ activeToken \in {1, 2}))
  /\ UNCHANGED vars

Next ==
  \/ StartTask1
  \/ CancelTask1
  \/ StartTask2
  \/ Task1LateCleanup
  \/ BeginExtracting
  \/ LateProgressDuringExtract
  \/ FinishExtracting
  \/ FailInstall
  \/ Idle

ProgressStep ==
  BeginExtracting \/ FinishExtracting \/ FailInstall

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(ProgressStep)
  /\ WF_vars(Task1LateCleanup)

NoStaleTaskClobber == ~staleClobberViolation
NoExtractingRegressedToDownloading == ~progressRegressionViolation
NoUnverifiedStalePinMarkedInstalled ==
  ~unverifiedInstalledViolation /\ (uiState = "installed" => diskState = "verified")

BusyInstallEventuallyTerminates ==
  [](uiState \in {"downloading", "extracting"} => <>(uiState \in {"installed", "failed", "notInstalled", "stalePin"}))
====
