---- MODULE ShieldedWalletBroadcast ----
(***************************************************************************)
(* Regents Cloak Shielded Wallet Phase 1 — Gasless Broadcast, Tor Tunnel   *)
(* Fail-Closed, Chainlink Fee-Cap Pinning, and SHA-256 Artifact Integrity  *)
(* (wallet/engine/src/broadcast.rs, artifacts.rs, session.rs,              *)
(*  app/Sources/CloakChat/ShieldedWalletPhase1Core.swift).                 *)
(*                                                                         *)
(* Formally verifies the four core Phase 1 security invariants + liveness: *)
(*   1. EnforceSharedNullifierOnRetry = TRUE:                              *)
(*      An alternate-broadcaster retry after a hung primary MUST share at  *)
(*      least one input nullifier with the in-flight primary proof so      *)
(*      RAILGUN's on-chain nullifier set enforces mutual exclusion         *)
(*      (at most ONE payment ever mines even if the hung primary wakes up).*)
(*      Setting FALSE breaks NoDoublePaymentOnBroadcasterRetry.            *)
(*   2. EnforceFeeCapAndOracle = TRUE:                                     *)
(*      Broadcaster fees exceeding the reviewed max_fee_cap or failing     *)
(*      on-chain Chainlink sanity checks are rejected before proving.      *)
(*      Setting FALSE breaks BroadcasterFeeCapRespected.                   *)
(*   3. EnforceTorFailClosed = TRUE:                                       *)
(*      When Tor is required by SecurityProfile, an unavailable Tor proxy  *)
(*      returns 502 fail-closed with zero clearnet fallback.               *)
(*      Setting FALSE breaks NoClearnetLeakUnderTorPolicy.                 *)
(*   4. EnforceArtifactSha256 = TRUE:                                      *)
(*      Every .br circuit artifact is SHA-256 verified against the pinned  *)
(*      manifest before Groth16 proving.                                   *)
(*      Setting FALSE breaks NoUnverifiedArtifactInProver.                 *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceSharedNullifierOnRetry,
  EnforceFeeCapAndOracle,
  EnforceTorFailClosed,
  EnforceArtifactSha256

ArtifactStates == {"verified", "tampered"}
OracleStates == {"valid", "abusive"}
Stages == {"idle", "quoted", "proved", "inFlight", "retrying", "confirmed", "refused"}

VARIABLES
  torRequired,             \* TRUE under Anon only and default All modes
  torUp,                   \* TRUE iff bundled Tor SOCKS5 socket is reachable
  artifactState,           \* "verified" | "tampered"
  oracleState,             \* "valid" | "abusive"
  feeWithinCap,            \* TRUE iff broadcaster fee <= reviewed max_fee_cap
  stage,                   \* Stages
  primaryNullifier,        \* 0 = none, 1 = input note A committed in primary proof
  retryNullifier,          \* 0 = none, 1 = same note A (safe), 2 = disjoint note B (bug)
  confirmedPayments,       \* 0..2 on-chain confirmed broadcasts for this user intent
  feeCapViolated,          \* ghost: proved/submitted with abusive or over-cap fee
  clearnetLeaked,          \* ghost: network submit happened without Tor when torRequired
  unverifiedArtifactUsed   \* ghost: Groth16 prover consumed tampered circuit artifact

vars == <<
  torRequired, torUp, artifactState, oracleState, feeWithinCap, stage,
  primaryNullifier, retryNullifier, confirmedPayments,
  feeCapViolated, clearnetLeaked, unverifiedArtifactUsed
>>

TypeOK ==
  /\ torRequired \in BOOLEAN
  /\ torUp \in BOOLEAN
  /\ artifactState \in ArtifactStates
  /\ oracleState \in OracleStates
  /\ feeWithinCap \in BOOLEAN
  /\ stage \in Stages
  /\ primaryNullifier \in {0, 1}
  /\ retryNullifier \in {0, 1, 2}
  /\ confirmedPayments \in 0..2
  /\ feeCapViolated \in BOOLEAN
  /\ clearnetLeaked \in BOOLEAN
  /\ unverifiedArtifactUsed \in BOOLEAN

Init ==
  /\ torRequired \in BOOLEAN
  /\ torUp \in BOOLEAN
  /\ artifactState \in ArtifactStates
  /\ oracleState \in OracleStates
  /\ feeWithinCap \in BOOLEAN
  /\ stage = "idle"
  /\ primaryNullifier = 0
  /\ retryNullifier = 0
  /\ confirmedPayments = 0
  /\ feeCapViolated = FALSE
  /\ clearnetLeaked = FALSE
  /\ unverifiedArtifactUsed = FALSE

\* Request & review a gasless broadcaster quote (checks max_fee_cap + Chainlink oracle).
QuoteBroadcaster ==
  /\ stage = "idle"
  /\ (EnforceFeeCapAndOracle => (feeWithinCap /\ oracleState = "valid"))
  /\ stage' = "quoted"
  /\ UNCHANGED <<
       torRequired, torUp, artifactState, oracleState, feeWithinCap,
       primaryNullifier, retryNullifier, confirmedPayments,
       feeCapViolated, clearnetLeaked, unverifiedArtifactUsed
     >>

\* Reject abusive or over-cap broadcaster quote before proving.
RefuseAbusiveQuote ==
  /\ stage = "idle"
  /\ (~feeWithinCap \/ oracleState = "abusive")
  /\ EnforceFeeCapAndOracle
  /\ stage' = "refused"
  /\ UNCHANGED <<
       torRequired, torUp, artifactState, oracleState, feeWithinCap,
       primaryNullifier, retryNullifier, confirmedPayments,
       feeCapViolated, clearnetLeaked, unverifiedArtifactUsed
     >>

\* Run local Groth16 prover using SHA-256-pinned circuit artifacts.
ProveWithArtifacts ==
  /\ stage = "quoted"
  /\ (EnforceArtifactSha256 => artifactState = "verified")
  /\ stage' = "proved"
  /\ primaryNullifier' = 1
  /\ feeCapViolated' = (feeCapViolated \/ ~feeWithinCap \/ oracleState /= "valid")
  /\ unverifiedArtifactUsed' = (unverifiedArtifactUsed \/ artifactState /= "verified")
  /\ UNCHANGED <<
       torRequired, torUp, artifactState, oracleState, feeWithinCap,
       retryNullifier, confirmedPayments, clearnetLeaked
     >>

\* Refuse proving when a cached .br artifact fails SHA-256 verification.
RefuseTamperedArtifact ==
  /\ stage = "quoted"
  /\ artifactState = "tampered"
  /\ EnforceArtifactSha256
  /\ stage' = "refused"
  /\ UNCHANGED <<
       torRequired, torUp, artifactState, oracleState, feeWithinCap,
       primaryNullifier, retryNullifier, confirmedPayments,
       feeCapViolated, clearnetLeaked, unverifiedArtifactUsed
     >>

\* Submit proved tx to pinned primary broadcaster (Tor required => must not fall back to clearnet).
SubmitToPrimary ==
  /\ stage = "proved"
  /\ (EnforceTorFailClosed => (~torRequired \/ torUp))
  /\ stage' = "inFlight"
  /\ clearnetLeaked' = (clearnetLeaked \/ (torRequired /\ ~torUp))
  /\ UNCHANGED <<
       torRequired, torUp, artifactState, oracleState, feeWithinCap,
       primaryNullifier, retryNullifier, confirmedPayments,
       feeCapViolated, unverifiedArtifactUsed
     >>

\* Fail closed with 502 Bad Gateway when Tor is required and unreachable.
RefuseTorDown ==
  /\ stage = "proved"
  /\ torRequired /\ ~torUp
  /\ EnforceTorFailClosed
  /\ stage' = "refused"
  /\ UNCHANGED <<
       torRequired, torUp, artifactState, oracleState, feeWithinCap,
       primaryNullifier, retryNullifier, confirmedPayments,
       feeCapViolated, clearnetLeaked, unverifiedArtifactUsed
     >>

\* Primary broadcaster confirms cleanly on-chain.
PrimaryConfirms ==
  /\ stage = "inFlight"
  /\ confirmedPayments = 0
  /\ stage' = "confirmed"
  /\ confirmedPayments' = 1
  /\ UNCHANGED <<
       torRequired, torUp, artifactState, oracleState, feeWithinCap,
       primaryNullifier, retryNullifier,
       feeCapViolated, clearnetLeaked, unverifiedArtifactUsed
     >>

\* Primary broadcaster hangs/times out; encrypted RecoveryRow retains primaryNullifier.
PrimaryHangs ==
  /\ stage = "inFlight"
  /\ stage' = "retrying"
  /\ UNCHANGED <<
       torRequired, torUp, artifactState, oracleState, feeWithinCap,
       primaryNullifier, retryNullifier, confirmedPayments,
       feeCapViolated, clearnetLeaked, unverifiedArtifactUsed
     >>

\* Retry through an alternate broadcaster with input nullifier `nf`.
\* Safe implementation requires nf = primaryNullifier (1); buggy implementation allows disjoint note (2).
SubmitAlternateRetry(nf) ==
  /\ stage = "retrying"
  /\ retryNullifier = 0
  /\ nf \in {1, 2}
  /\ (EnforceSharedNullifierOnRetry => nf = primaryNullifier)
  /\ (EnforceTorFailClosed => (~torRequired \/ torUp))
  /\ retryNullifier' = nf
  /\ clearnetLeaked' = (clearnetLeaked \/ (torRequired /\ ~torUp))
  /\ UNCHANGED <<
       torRequired, torUp, artifactState, oracleState, feeWithinCap,
       stage, primaryNullifier, confirmedPayments,
       feeCapViolated, unverifiedArtifactUsed
     >>

\* Alternate broadcaster confirms on-chain.
AlternateConfirms ==
  /\ stage = "retrying"
  /\ retryNullifier /= 0
  /\ confirmedPayments < 2
  /\ stage' = "confirmed"
  /\ confirmedPayments' = confirmedPayments + 1
  /\ UNCHANGED <<
       torRequired, torUp, artifactState, oracleState, feeWithinCap,
       primaryNullifier, retryNullifier,
       feeCapViolated, clearnetLeaked, unverifiedArtifactUsed
     >>

\* Delayed primary broadcaster wakes up after alternate confirmed.
\* When retryNullifier = primaryNullifier (shared input note), RAILGUN's on-chain
\* nullifier set rejects the duplicate; only disjoint nullifiers can double-pay!
DelayedPrimaryConfirms ==
  /\ stage = "confirmed"
  /\ retryNullifier /= 0
  /\ retryNullifier /= primaryNullifier
  /\ confirmedPayments = 1
  /\ confirmedPayments' = 2
  /\ UNCHANGED <<
       torRequired, torUp, artifactState, oracleState, feeWithinCap,
       stage, primaryNullifier, retryNullifier,
       feeCapViolated, clearnetLeaked, unverifiedArtifactUsed
     >>

\* Abort retry cleanly when Tor went down or user abandons after hang.
AbortRetry ==
  /\ stage = "retrying"
  /\ retryNullifier = 0
  /\ torRequired /\ ~torUp /\ EnforceTorFailClosed
  /\ stage' = "refused"
  /\ UNCHANGED <<
       torRequired, torUp, artifactState, oracleState, feeWithinCap,
       primaryNullifier, retryNullifier, confirmedPayments,
       feeCapViolated, clearnetLeaked, unverifiedArtifactUsed
     >>

\* Terminal stutter.
Idle ==
  /\ stage \in {"idle", "quoted", "confirmed", "refused"}
  /\ UNCHANGED vars

Next ==
  \/ QuoteBroadcaster
  \/ RefuseAbusiveQuote
  \/ ProveWithArtifacts
  \/ RefuseTamperedArtifact
  \/ SubmitToPrimary
  \/ RefuseTorDown
  \/ PrimaryConfirms
  \/ PrimaryHangs
  \/ (\E nf \in {1, 2} : SubmitAlternateRetry(nf))
  \/ AlternateConfirms
  \/ DelayedPrimaryConfirms
  \/ AbortRetry
  \/ Idle

ProgressStep ==
  \/ SubmitToPrimary
  \/ RefuseTorDown
  \/ PrimaryConfirms
  \/ (\E nf \in {1, 2} : SubmitAlternateRetry(nf))
  \/ AlternateConfirms
  \/ AbortRetry

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(ProgressStep)

\* --- Safety Invariants ---

NoDoublePaymentOnBroadcasterRetry ==
  confirmedPayments <= 1

BroadcasterFeeCapRespected ==
  ~feeCapViolated

NoClearnetLeakUnderTorPolicy ==
  ~clearnetLeaked

NoUnverifiedArtifactInProver ==
  ~unverifiedArtifactUsed

\* --- Temporal Liveness Property ---

BroadcastAttemptEventuallyResolves ==
  [](stage \in {"proved", "inFlight", "retrying"} => <>(stage \in {"confirmed", "refused"}))
====
