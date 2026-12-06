---- MODULE SecurityProfileGate ----
(***************************************************************************)
(* Regents Cloak SecurityProfile / Supervisor / DirectSender boundary      *)
(* (app/Sources/CloakChat/SecurityProfile.swift,                           *)
(*  app/Sources/CloakSupervisor/Supervisor.swift, DirectSender.swift,      *)
(*  app/Sources/RegentsCloak/App/AppDelegate+Launch.swift).                *)
(*                                                                         *)
(* Models the interaction between SecurityProfile (`localOnly`,            *)
(* `anonCloud`, `privateCloud`), Supervisor's VM/Tor lifecycle (`Phase`),  *)
(* and the host direct-HTTPS `cloak-sender` (`exchangeDirect`/`veniceDirect`).*)
(*                                                                         *)
(* Real counterexamples discovered & fixed by this spec:                   *)
(*   1. GateVerifyOnAllowStart = FALSE (pre-fix Supervisor.swift:303):     *)
(*      `send(.verify)` omitted `allowStart()`, booting Tor & Linux VM     *)
(*      under `localOnly` -> breaks NoNewCloudStartUnderLocalOnly.         *)
(*   2. GateDirectCloudOnProfile = FALSE (pre-fix Supervisor.swift:659,679):*)
(*      `exchangeDirect`/`veniceDirect` had zero SecurityProfile check,    *)
(*      leaking direct HTTPS under `localOnly` and `anonCloud` -> breaks   *)
(*      NoDirectCloudOutsidePrivateCloud.                                  *)
(*   3. GatePreparedAndRestart = FALSE (pre-fix Supervisor.swift:315 +     *)
(*      AppDelegate+Launch.swift:193):                                     *)
(*      Switching to `localOnly` while `preparing_run` or `stopping_restart`*)
(*      still allowed `.prepared -> running` or `.stopped -> preparing_run`*)
(*      -> breaks NoNewCloudStartUnderLocalOnly.                           *)
(*   4. StopCloudOnDowngrade = FALSE (pre-fix AppDelegate+Launch.swift:204):*)
(*      Downgrading off `privateCloud` never stopped `directSender` ->     *)
(*      breaks liveness LocalOnlyEventuallyStopsCloud.                     *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  GateVerifyOnAllowStart,
  GateDirectCloudOnProfile,
  GatePreparedAndRestart,
  StopCloudOnDowngrade

Profiles == {"localOnly", "anonCloud", "privateCloud"}
Phases == {"paused", "preparing_run", "preparing_verify", "running", "stopping_paused", "stopping_restart"}

VARIABLES
  profile,                  \* Profiles
  phase,                    \* Phases
  directSenderRunning,      \* TRUE while host cloak-sender child process is live
  cloudStartViolation,      \* ghost: entered preparing/running while localOnly
  directCloudViolation      \* ghost: direct HTTPS request ran outside privateCloud

vars == <<
  profile, phase, directSenderRunning, cloudStartViolation, directCloudViolation
>>

TypeOK ==
  /\ profile \in Profiles
  /\ phase \in Phases
  /\ directSenderRunning \in BOOLEAN
  /\ cloudStartViolation \in BOOLEAN
  /\ directCloudViolation \in BOOLEAN

Init ==
  /\ profile \in Profiles
  /\ phase = "paused"
  /\ directSenderRunning = FALSE
  /\ cloudStartViolation = FALSE
  /\ directCloudViolation = FALSE

AllowsAnyCloud == profile /= "localOnly"
AllowsDirectCloud == profile = "privateCloud"

\* User changes Security Profile in Settings.
SwitchProfile(nextProfile) ==
  /\ nextProfile \in Profiles
  /\ nextProfile /= profile
  /\ profile' = nextProfile
  /\ UNCHANGED <<phase, directSenderRunning, cloudStartViolation, directCloudViolation>>

\* User/CLI asks Supervisor to start or resume Tor+VM.
SendStart ==
  /\ phase = "paused"
  /\ AllowsAnyCloud
  /\ phase' = "preparing_run"
  /\ UNCHANGED <<profile, directSenderRunning, cloudStartViolation, directCloudViolation>>

\* User/CLI asks Supervisor to run `cloak verify` (boots Tor+VM).
SendVerify ==
  /\ phase = "paused"
  /\ (GateVerifyOnAllowStart => AllowsAnyCloud)
  /\ phase' = "preparing_verify"
  /\ cloudStartViolation' = (cloudStartViolation \/ ~AllowsAnyCloud)
  /\ UNCHANGED <<profile, directSenderRunning, directCloudViolation>>

\* Running VM restarts (e.g. cover/config restart).
SendRestart ==
  /\ phase = "running"
  /\ AllowsAnyCloud
  /\ phase' = "stopping_restart"
  /\ UNCHANGED <<profile, directSenderRunning, cloudStartViolation, directCloudViolation>>

\* Async `prepare()` finishes and delivers `.prepared` to Supervisor.
CompletePrepare ==
  /\ phase \in {"preparing_run", "preparing_verify"}
  /\ IF phase = "preparing_verify" THEN
       /\ phase' = "stopping_paused"
       /\ UNCHANGED cloudStartViolation
     ELSE IF GatePreparedAndRestart /\ ~AllowsAnyCloud THEN
       \* Fixed: fail closed into stopping_paused instead of entering running.
       /\ phase' = "stopping_paused"
       /\ UNCHANGED cloudStartViolation
     ELSE
       /\ phase' = "running"
       /\ cloudStartViolation' = (cloudStartViolation \/ ~AllowsAnyCloud)
  /\ UNCHANGED <<profile, directSenderRunning, directCloudViolation>>

\* AppDelegate Observations reacts to `localOnly` by pausing running/preparing/restarting VM.
ObserveLocalOnlyPause ==
  /\ ~AllowsAnyCloud
  /\ StopCloudOnDowngrade
  /\ (phase \in {"preparing_run", "preparing_verify", "running"}
      \/ (GatePreparedAndRestart /\ phase = "stopping_restart"))
  /\ phase' = "stopping_paused"
  /\ UNCHANGED <<profile, directSenderRunning, cloudStartViolation, directCloudViolation>>

\* Shutdown finishes and delivers `.stopped` to Supervisor.
FinishShutdown ==
  /\ phase \in {"stopping_paused", "stopping_restart"}
  /\ IF phase = "stopping_paused" THEN
       /\ phase' = "paused"
       /\ UNCHANGED cloudStartViolation
     ELSE IF GatePreparedAndRestart /\ ~AllowsAnyCloud THEN
       \* Fixed: settle in paused instead of starting preparing_run under localOnly.
       /\ phase' = "paused"
       /\ UNCHANGED cloudStartViolation
     ELSE
       /\ phase' = "preparing_run"
       /\ cloudStartViolation' = (cloudStartViolation \/ ~AllowsAnyCloud)
  /\ directSenderRunning' =
       IF StopCloudOnDowngrade /\ ~AllowsDirectCloud THEN FALSE ELSE directSenderRunning
  /\ UNCHANGED <<profile, directCloudViolation>>

\* Caller invokes `supervisor.exchangeDirect` or `supervisor.veniceDirect`.
SendDirectCloud ==
  /\ (GateDirectCloudOnProfile => AllowsDirectCloud)
  /\ directSenderRunning' = TRUE
  /\ directCloudViolation' = (directCloudViolation \/ ~AllowsDirectCloud)
  /\ UNCHANGED <<profile, phase, cloudStartViolation>>

\* AppDelegate Observations stops `directSender` whenever profile /= privateCloud.
StopDirectSenderOnDowngrade ==
  /\ ~AllowsDirectCloud
  /\ directSenderRunning
  /\ StopCloudOnDowngrade
  /\ directSenderRunning' = FALSE
  /\ UNCHANGED <<profile, phase, cloudStartViolation, directCloudViolation>>

\* Stutter in settled states so model is deadlock-free.
Idle ==
  /\ UNCHANGED vars

Next ==
  \/ \E p \in Profiles : SwitchProfile(p)
  \/ SendStart
  \/ SendVerify
  \/ SendRestart
  \/ CompletePrepare
  \/ ObserveLocalOnlyPause
  \/ FinishShutdown
  \/ SendDirectCloud
  \/ StopDirectSenderOnDowngrade
  \/ Idle

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(ObserveLocalOnlyPause)
  /\ WF_vars(CompletePrepare)
  /\ WF_vars(FinishShutdown)
  /\ WF_vars(StopDirectSenderOnDowngrade)

\* --- Safety Invariants ---

NoNewCloudStartUnderLocalOnly ==
  ~cloudStartViolation

NoDirectCloudOutsidePrivateCloud ==
  ~directCloudViolation

\* --- Liveness Properties ---

\* If the user keeps the profile on `localOnly`, both VM/Tor and directSender eventually stop.
LocalOnlyEventuallyStopsCloud ==
  [](profile = "localOnly" => <>(profile /= "localOnly" \/ (phase = "paused" /\ ~directSenderRunning)))

\* If the user keeps the profile outside `privateCloud`, directSender eventually stops.
NonPrivateEventuallyStopsDirectSender ==
  [](profile /= "privateCloud" => <>(profile = "privateCloud" \/ ~directSenderRunning))
====
