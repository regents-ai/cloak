---- MODULE RegentsAccountLink ----
(***************************************************************************)
(* Regents Cloak — Optional Regents Account Connection via Privy           *)
(* (docs/regents-account-privy-spec.md,                                    *)
(*  core/crates/cloak-core/src/regents_account.rs,                         *)
(*  app/Sources/CloakChat/RegentsAccount.swift).                           *)
(*                                                                         *)
(* Formally verifies the four core safety invariants + liveness:           *)
(*   1. EnforceProfileGate = TRUE:                                         *)
(*      Zero Regents/Privy network calls occur under LocalOnly or          *)
(*      AnonCloud. Setting FALSE breaks NoNetworkInRestrictedProfiles.     *)
(*   2. EnforceSingleUseExpiry = TRUE:                                     *)
(*      A QR/PKCE challenge can transition to connected at most once and   *)
(*      never after expiring. Setting FALSE breaks                         *)
(*      NoReplayOrExpiredApproval.                                         *)
(*   3. EnforceOfflineLocalWipe = TRUE:                                    *)
(*      Disconnecting ALWAYS clears the OS-sealed local token immediately  *)
(*      even while offline or under restricted profiles. Setting FALSE     *)
(*      breaks DisconnectClearsLocalToken.                                 *)
(*   4. EnforceCustodyIsolation = TRUE:                                    *)
(*      Linked Privy state is read-only in v1 and NEVER accesses Shielded  *)
(*      Wallet (CSW2), zkAPI VM disk, or .cloaklibrary keys.               *)
(*      Setting FALSE breaks StrictCustodyIsolation.                       *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceProfileGate,
  EnforceSingleUseExpiry,
  EnforceOfflineLocalWipe,
  EnforceCustodyIsolation

Profiles == {"localOnly", "anonCloud", "privateCloud"}
Challenges == {"none", "pending", "approved", "consumed", "expired"}
Sessions == {"disconnected", "connected", "suspended"}

VARIABLES
  profile,
  challenge,
  session,
  localTokenStored,
  networkOnline,
  profileLeakHappened,
  replayOrExpiredAccept,
  staleTokenAfterDisconnect,
  custodyBoundaryBreached

vars == <<
  profile, challenge, session, localTokenStored, networkOnline,
  profileLeakHappened, replayOrExpiredAccept,
  staleTokenAfterDisconnect, custodyBoundaryBreached
>>

TypeOK ==
  /\ profile \in Profiles
  /\ challenge \in Challenges
  /\ session \in Sessions
  /\ localTokenStored \in BOOLEAN
  /\ networkOnline \in BOOLEAN
  /\ profileLeakHappened \in BOOLEAN
  /\ replayOrExpiredAccept \in BOOLEAN
  /\ staleTokenAfterDisconnect \in BOOLEAN
  /\ custodyBoundaryBreached \in BOOLEAN

Init ==
  /\ profile \in Profiles
  /\ challenge = "none"
  /\ session = "disconnected"
  /\ localTokenStored = FALSE
  /\ networkOnline \in BOOLEAN
  /\ profileLeakHappened = FALSE
  /\ replayOrExpiredAccept = FALSE
  /\ staleTokenAfterDisconnect = FALSE
  /\ custodyBoundaryBreached = FALSE

SwitchProfile(nextProfile) ==
  /\ nextProfile \in Profiles
  /\ nextProfile /= profile
  /\ profile' = nextProfile
  /\ session' =
       IF session = "connected" /\ nextProfile /= "privateCloud" THEN "suspended"
       ELSE IF session = "suspended" /\ nextProfile = "privateCloud" THEN "connected"
       ELSE session
  /\ UNCHANGED <<
       challenge, localTokenStored, networkOnline,
       profileLeakHappened, replayOrExpiredAccept,
       staleTokenAfterDisconnect, custodyBoundaryBreached
     >>

StartDeviceLink ==
  /\ session = "disconnected"
  /\ challenge \in {"none", "consumed", "expired"}
  /\ networkOnline
  /\ IF profile = "privateCloud"
       THEN /\ challenge' = "pending"
            /\ profileLeakHappened' = profileLeakHappened
       ELSE /\ ~EnforceProfileGate
            /\ challenge' = "pending"
            /\ profileLeakHappened' = TRUE
  /\ UNCHANGED <<
       profile, session, localTokenStored, networkOnline,
       replayOrExpiredAccept, staleTokenAfterDisconnect, custodyBoundaryBreached
     >>

ApproveOnMobileOrWeb ==
  /\ challenge = "pending"
  /\ challenge' = "approved"
  /\ UNCHANGED <<
       profile, session, localTokenStored, networkOnline,
       profileLeakHappened, replayOrExpiredAccept,
       staleTokenAfterDisconnect, custodyBoundaryBreached
     >>

ExpireChallenge ==
  /\ challenge \in {"pending", "approved"}
  /\ challenge' = "expired"
  /\ UNCHANGED <<
       profile, session, localTokenStored, networkOnline,
       profileLeakHappened, replayOrExpiredAccept,
       staleTokenAfterDisconnect, custodyBoundaryBreached
     >>

CompletePollApproved ==
  /\ challenge = "approved"
  /\ networkOnline
  /\ IF profile = "privateCloud"
       THEN /\ challenge' = "consumed"
            /\ session' = "connected"
            /\ localTokenStored' = TRUE
            /\ profileLeakHappened' = profileLeakHappened
       ELSE /\ ~EnforceProfileGate
            /\ challenge' = "consumed"
            /\ session' = "connected"
            /\ localTokenStored' = TRUE
            /\ profileLeakHappened' = TRUE
  /\ UNCHANGED <<
       profile, networkOnline, replayOrExpiredAccept,
       staleTokenAfterDisconnect, custodyBoundaryBreached
     >>

ReplayOrExpiredPoll ==
  /\ ~EnforceSingleUseExpiry
  /\ challenge \in {"consumed", "expired"}
  /\ profile = "privateCloud"
  /\ networkOnline
  /\ session' = "connected"
  /\ localTokenStored' = TRUE
  /\ replayOrExpiredAccept' = TRUE
  /\ UNCHANGED <<
       profile, challenge, networkOnline, profileLeakHappened,
       staleTokenAfterDisconnect, custodyBoundaryBreached
     >>

RefreshAccountSummary ==
  /\ session \in {"connected", "suspended"}
  /\ localTokenStored
  /\ networkOnline
  /\ IF profile = "privateCloud"
       THEN profileLeakHappened' = profileLeakHappened
       ELSE /\ ~EnforceProfileGate
            /\ profileLeakHappened' = TRUE
  /\ UNCHANGED <<
       profile, challenge, session, localTokenStored, networkOnline,
       replayOrExpiredAccept, staleTokenAfterDisconnect, custodyBoundaryBreached
     >>

TouchProtectedVaultFromPrivy ==
  /\ ~EnforceCustodyIsolation
  /\ session = "connected"
  /\ custodyBoundaryBreached' = TRUE
  /\ UNCHANGED <<
       profile, challenge, session, localTokenStored, networkOnline,
       profileLeakHappened, replayOrExpiredAccept, staleTokenAfterDisconnect
     >>

DisconnectAccount ==
  /\ session \in {"connected", "suspended"}
  /\ session' = "disconnected"
  /\ IF EnforceOfflineLocalWipe \/ networkOnline
       THEN /\ localTokenStored' = FALSE
            /\ staleTokenAfterDisconnect' = staleTokenAfterDisconnect
       ELSE /\ localTokenStored' = TRUE
            /\ staleTokenAfterDisconnect' = TRUE
  /\ UNCHANGED <<
       profile, challenge, networkOnline, profileLeakHappened,
       replayOrExpiredAccept, custodyBoundaryBreached
     >>

ToggleNetwork ==
  /\ networkOnline' = ~networkOnline
  /\ UNCHANGED <<
       profile, challenge, session, localTokenStored,
       profileLeakHappened, replayOrExpiredAccept,
       staleTokenAfterDisconnect, custodyBoundaryBreached
     >>

Idle == UNCHANGED vars

Next ==
  \/ (\E p \in Profiles : SwitchProfile(p))
  \/ ToggleNetwork
  \/ StartDeviceLink
  \/ ApproveOnMobileOrWeb
  \/ ExpireChallenge
  \/ CompletePollApproved
  \/ ReplayOrExpiredPoll
  \/ RefreshAccountSummary
  \/ TouchProtectedVaultFromPrivy
  \/ DisconnectAccount
  \/ Idle

ChallengeProgress ==
  \/ ExpireChallenge
  \/ CompletePollApproved

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(ChallengeProgress)

NoNetworkInRestrictedProfiles == ~profileLeakHappened
NoReplayOrExpiredApproval == ~replayOrExpiredAccept
DisconnectClearsLocalToken == ~staleTokenAfterDisconnect
StrictCustodyIsolation == ~custodyBoundaryBreached

PendingChallengeEventuallyResolves ==
  [](challenge = "pending" => <>(challenge \in {"consumed", "expired"}))
====
