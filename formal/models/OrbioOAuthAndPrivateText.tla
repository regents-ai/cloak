---- MODULE OrbioOAuthAndPrivateText ----
(***************************************************************************)
(* Regents Cloak — Full Orbio Suite OAuth 2.1 + Incognito Private Text     *)
(* (core/crates/cloak-core/src/orbio/{oauth,broker,policy,service}.rs,     *)
(*  workers/orbio-incognito/src/worker.mjs).                               *)
(*                                                                         *)
(* Formally verifies the six core safety invariants + liveness:            *)
(*   1. EnforceSingleRefreshAuthority = TRUE:                              *)
(*      Rotating OAuth refresh tokens are serialized through a single      *)
(*      authority and persisted atomically before release; lost responses  *)
(*      enter refreshUncertain rather than replaying an old token.         *)
(*   2. EnforceBrokerAuthPartition = TRUE:                                 *)
(*      OAuth Bearer headers are injected strictly on https://api.orbio.so *)
(*      and NEVER sent to DCAP/GPU/enclave collateral hosts.               *)
(*   3. EnforceStrictIncognitoBoundary = TRUE:                             *)
(*      Incognito failures or unsupported capabilities fail closed and     *)
(*      NEVER silently downgrade to standard orbio_gateway.                *)
(*   4. EnforceNoPostDispatchRetry = TRUE:                                 *)
(*      Once a paid request reaches the enclave, timeout/disconnect/stop   *)
(*      moves to outcomeUnknown (Charge status pending) and NEVER retries. *)
(*   5. EnforceProfileGate = TRUE:                                         *)
(*      Zero Orbio network calls occur under localOnly or anonCloud.       *)
(*   6. EnforceVerifiedRelease = TRUE:                                     *)
(*      Plaintext answers are NEVER released before receipt verification.  *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceSingleRefreshAuthority,
  EnforceBrokerAuthPartition,
  EnforceStrictIncognitoBoundary,
  EnforceNoPostDispatchRetry,
  EnforceProfileGate,
  EnforceVerifiedRelease

Profiles == {"localOnly", "anonCloud", "privateCloud"}
Sessions == {"disconnected", "connected", "refreshing", "refreshUncertain"}
OpStates == {
  "idle", "evidence", "sealing", "enclave", "verifying",
  "verified", "outcomeUnknown", "failedPreDispatch"
}
Gens == {0, 1, 2}

VARIABLES
  profile,
  session,
  refreshGen,
  persistedGen,
  opState,
  answerReleased,
  refreshReplayViolation,
  bearerLeakViolation,
  silentDowngradeViolation,
  postDispatchRetryViolation,
  profileLeakViolation,
  unverifiedReleaseViolation

vars == <<
  profile, session, refreshGen, persistedGen, opState, answerReleased,
  refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
  postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
>>

TypeOK ==
  /\ profile \in Profiles
  /\ session \in Sessions
  /\ refreshGen \in Gens
  /\ persistedGen \in Gens
  /\ opState \in OpStates
  /\ answerReleased \in BOOLEAN
  /\ refreshReplayViolation \in BOOLEAN
  /\ bearerLeakViolation \in BOOLEAN
  /\ silentDowngradeViolation \in BOOLEAN
  /\ postDispatchRetryViolation \in BOOLEAN
  /\ profileLeakViolation \in BOOLEAN
  /\ unverifiedReleaseViolation \in BOOLEAN

Init ==
  /\ profile \in Profiles
  /\ session = "disconnected"
  /\ refreshGen = 0
  /\ persistedGen = 0
  /\ opState = "idle"
  /\ answerReleased = FALSE
  /\ refreshReplayViolation = FALSE
  /\ bearerLeakViolation = FALSE
  /\ silentDowngradeViolation = FALSE
  /\ postDispatchRetryViolation = FALSE
  /\ profileLeakViolation = FALSE
  /\ unverifiedReleaseViolation = FALSE

SwitchProfile(nextProfile) ==
  /\ nextProfile \in Profiles
  /\ nextProfile /= profile
  /\ profile' = nextProfile
  /\ UNCHANGED <<
       session, refreshGen, persistedGen, opState, answerReleased,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
     >>

ConnectOAuth ==
  /\ session = "disconnected"
  /\ IF profile = "privateCloud"
       THEN /\ session' = "connected"
            /\ refreshGen' = 1
            /\ persistedGen' = 1
            /\ profileLeakViolation' = profileLeakViolation
       ELSE /\ ~EnforceProfileGate
            /\ session' = "connected"
            /\ refreshGen' = 1
            /\ persistedGen' = 1
            /\ profileLeakViolation' = TRUE
  /\ UNCHANGED <<
       profile, opState, answerReleased,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, unverifiedReleaseViolation
     >>

BeginRefresh ==
  /\ session = "connected"
  /\ refreshGen < 2
  /\ profile = "privateCloud"
  /\ session' = "refreshing"
  /\ UNCHANGED <<
       profile, refreshGen, persistedGen, opState, answerReleased,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
     >>

CompleteRefreshAtomic ==
  /\ session = "refreshing"
  /\ refreshGen < 2
  /\ session' = "connected"
  /\ refreshGen' = refreshGen + 1
  /\ persistedGen' = refreshGen + 1
  /\ UNCHANGED <<
       profile, opState, answerReleased,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
     >>

LoseRefreshResponse ==
  /\ session = "refreshing"
  /\ session' = "refreshUncertain"
  /\ UNCHANGED <<
       profile, refreshGen, persistedGen, opState, answerReleased,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
     >>

ConcurrentOrUncertainReplay ==
  /\ ~EnforceSingleRefreshAuthority
  /\ session \in {"refreshing", "refreshUncertain"}
  /\ session' = "disconnected"
  /\ refreshGen' = 0
  /\ persistedGen' = 0
  /\ refreshReplayViolation' = TRUE
  /\ UNCHANGED <<
       profile, opState, answerReleased,
       bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
     >>

RecoverUncertainByReconnect ==
  /\ session = "refreshUncertain"
  /\ profile = "privateCloud"
  /\ session' = "connected"
  /\ refreshGen' = 1
  /\ persistedGen' = 1
  /\ UNCHANGED <<
       profile, opState, answerReleased,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
     >>

StartPrivateText ==
  /\ session = "connected"
  /\ opState \in {"idle", "verified", "outcomeUnknown", "failedPreDispatch"}
  /\ IF profile = "privateCloud"
       THEN /\ opState' = "evidence"
            /\ answerReleased' = FALSE
            /\ profileLeakViolation' = profileLeakViolation
       ELSE /\ ~EnforceProfileGate
            /\ opState' = "evidence"
            /\ answerReleased' = FALSE
            /\ profileLeakViolation' = TRUE
  /\ UNCHANGED <<
       profile, session, refreshGen, persistedGen,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, unverifiedReleaseViolation
     >>

FetchCollateralAndSealSafe ==
  /\ opState = "evidence"
  /\ opState' = "sealing"
  /\ UNCHANGED <<
       profile, session, refreshGen, persistedGen, answerReleased,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
     >>

FetchCollateralWithBearerLeak ==
  /\ ~EnforceBrokerAuthPartition
  /\ opState = "evidence"
  /\ opState' = "sealing"
  /\ bearerLeakViolation' = TRUE
  /\ UNCHANGED <<
       profile, session, refreshGen, persistedGen, answerReleased,
       refreshReplayViolation, silentDowngradeViolation,
       postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
     >>

FailClosedPreDispatch ==
  /\ opState \in {"evidence", "sealing"}
  /\ opState' = "failedPreDispatch"
  /\ answerReleased' = FALSE
  /\ UNCHANGED <<
       profile, session, refreshGen, persistedGen,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
     >>

SilentDowngradeToGateway ==
  /\ ~EnforceStrictIncognitoBoundary
  /\ opState \in {"evidence", "sealing"}
  /\ opState' = "verified"
  /\ answerReleased' = TRUE
  /\ silentDowngradeViolation' = TRUE
  /\ UNCHANGED <<
       profile, session, refreshGen, persistedGen,
       refreshReplayViolation, bearerLeakViolation,
       postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
     >>

DispatchToEnclave ==
  /\ opState = "sealing"
  /\ opState' = "enclave"
  /\ UNCHANGED <<
       profile, session, refreshGen, persistedGen, answerReleased,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
     >>

ReceiveCiphertextForVerify ==
  /\ opState = "enclave"
  /\ opState' = "verifying"
  /\ UNCHANGED <<
       profile, session, refreshGen, persistedGen, answerReleased,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
     >>

EnclaveTimeoutToUnknown ==
  /\ opState \in {"enclave", "verifying"}
  /\ opState' = "outcomeUnknown"
  /\ answerReleased' = FALSE
  /\ UNCHANGED <<
       profile, session, refreshGen, persistedGen,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
     >>

AutoRetryAfterDispatch ==
  /\ ~EnforceNoPostDispatchRetry
  /\ opState \in {"enclave", "verifying", "outcomeUnknown"}
  /\ opState' = "enclave"
  /\ postDispatchRetryViolation' = TRUE
  /\ UNCHANGED <<
       profile, session, refreshGen, persistedGen, answerReleased,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       profileLeakViolation, unverifiedReleaseViolation
     >>

VerifyAndReleaseAnswer ==
  /\ opState = "verifying"
  /\ opState' = "verified"
  /\ answerReleased' = TRUE
  /\ UNCHANGED <<
       profile, session, refreshGen, persistedGen,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
     >>

ReleaseWithoutVerifiedReceipt ==
  /\ ~EnforceVerifiedRelease
  /\ opState = "verifying"
  /\ opState' = "outcomeUnknown"
  /\ answerReleased' = TRUE
  /\ unverifiedReleaseViolation' = TRUE
  /\ UNCHANGED <<
       profile, session, refreshGen, persistedGen,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, profileLeakViolation
     >>

DisconnectOrRevoke ==
  /\ session /= "disconnected"
  /\ opState \in {"idle", "verified", "outcomeUnknown", "failedPreDispatch"}
  /\ session' = "disconnected"
  /\ refreshGen' = 0
  /\ persistedGen' = 0
  /\ UNCHANGED <<
       profile, opState, answerReleased,
       refreshReplayViolation, bearerLeakViolation, silentDowngradeViolation,
       postDispatchRetryViolation, profileLeakViolation, unverifiedReleaseViolation
     >>

Idle == UNCHANGED vars

Next ==
  \/ (\E p \in Profiles : SwitchProfile(p))
  \/ ConnectOAuth
  \/ BeginRefresh
  \/ CompleteRefreshAtomic
  \/ LoseRefreshResponse
  \/ ConcurrentOrUncertainReplay
  \/ RecoverUncertainByReconnect
  \/ StartPrivateText
  \/ FetchCollateralAndSealSafe
  \/ FetchCollateralWithBearerLeak
  \/ FailClosedPreDispatch
  \/ SilentDowngradeToGateway
  \/ DispatchToEnclave
  \/ ReceiveCiphertextForVerify
  \/ EnclaveTimeoutToUnknown
  \/ AutoRetryAfterDispatch
  \/ VerifyAndReleaseAnswer
  \/ ReleaseWithoutVerifiedReceipt
  \/ DisconnectOrRevoke
  \/ Idle

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(ReceiveCiphertextForVerify)
  /\ WF_vars(VerifyAndReleaseAnswer)

NoRefreshTokenReplay ==
  /\ ~refreshReplayViolation
  /\ persistedGen = refreshGen

NoBearerLeakToCollateralHosts == ~bearerLeakViolation
NoSilentDowngradeToGateway == ~silentDowngradeViolation
NoAutoRetryAfterAmbiguousDispatch == ~postDispatchRetryViolation
ZeroNetworkUnderRestrictedProfile == ~profileLeakViolation
ReceiptVerifiedBeforeRelease ==
  /\ ~unverifiedReleaseViolation
  /\ (answerReleased => opState = "verified")

PendingOpEventuallyResolves ==
  [](opState = "enclave" => <>(opState \in {"verified", "outcomeUnknown"}))
====
