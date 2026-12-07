---- MODULE PrivacyPoolsV2Lifecycle ----
(***************************************************************************)
(* Regents Cloak Shielded Wallet — Privacy Pools v2 Phase 1 Lifecycle      *)
(* (wallet/engine/src/privacy_pools.rs, privacy_pools_lifecycle.rs,        *)
(*  wallet/privacy-pools-worker/src/adapter.mjs).                          *)
(*                                                                         *)
(* Formally verifies the five core Phase 1 safety invariants + liveness:   *)
(*   1. EnforceVerifierCodehashPin = TRUE:                                 *)
(*      Proving/sync is refused whenever the on-chain verifier codehash    *)
(*      mismatches the chain's pinned ceremony (e.g., Sepolia 1.0.0 vs     *)
(*      Production 1.1.0). Setting FALSE breaks                            *)
(*      NoProvingWithMismatchedVerifier.                                   *)
(*   2. EnforceAspApprovalBeforeSpend = TRUE:                              *)
(*      A deposited note starts in AspScreeningPending and can NEVER be    *)
(*      spent in a private transfer or relayed withdrawal until bulk ASP   *)
(*      sync verifies it against ASPRegistry.latestASPRoot().              *)
(*      Setting FALSE breaks NoSpendOfPendingAspNote.                      *)
(*   3. EnforceQuoteAndAspFreshness = TRUE:                                *)
(*      Submission is refused when the short-lived relayer quote expired   *)
(*      during proving or the on-chain ASP root drifted mid-preparation.   *)
(*      Setting FALSE breaks NoSubmitWithExpiredQuoteOrStaleAspRoot.       *)
(*   4. EnforceNoSilentFallback = TRUE:                                    *)
(*      Relayer/ASP outages NEVER silently fall back to self-relay (EOA    *)
(*      leak) or public Ragequit (deposit linkage); Ragequit requires      *)
(*      explicit user initiation.                                          *)
(*      Setting FALSE breaks NoSilentSelfRelayOrRagequitFallback.          *)
(*   5. EnforceNullifierReconcileOnTimeout = TRUE:                         *)
(*      Every submission persists an encrypted CSW2 recovery row BEFORE    *)
(*      broadcast; after relayer timeout or worker crash, reconcile()      *)
(*      checks PoolVault.spentNullifiers(nf) and retries MUST share the    *)
(*      same nullifier (nf = 1, never disjoint nf = 2).                    *)
(*      Setting FALSE breaks NoDoubleSpendAfterTimeoutOrCrash.             *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceVerifierCodehashPin,
  EnforceAspApprovalBeforeSpend,
  EnforceQuoteAndAspFreshness,
  EnforceNoSilentFallback,
  EnforceNullifierReconcileOnTimeout

NoteStates == {"aspPending", "aspApproved", "spent", "ragequit"}
Stages == {"idle", "prepared", "inFlight", "reconciling", "confirmed", "ragequit", "aborted"}

VARIABLES
  verifierMatches,          \* TRUE iff on-chain verifier bytecode keccak256 matches pinned ceremony
  relayerUp,                \* TRUE iff relayer /v1/quote + /v1/relay reachable over Tor
  quoteLive,                \* TRUE iff short-lived relayer quote has not expired during proving
  aspRootFresh,             \* TRUE iff on-chain ASPRegistry.latestASPRoot() unchanged since prepare
  noteState,                \* NoteStates
  stage,                    \* Stages
  csw2RowPersisted,         \* TRUE once encrypted CSW2 recovery row is flushed before broadcast
  onChainNullifierSpent,    \* TRUE iff PoolVault.spentNullifiers(primaryNf) == true
  primaryNf,                \* 0 = none, 1 = note nullifier committed in primary submission
  retryNf,                  \* 0 = none, 1 = shared nullifier (safe), 2 = disjoint nullifier (bug)
  confirmedSpends,          \* 0..2 on-chain confirmed spends for this single user intent
  mismatchedVerifierUsed,   \* ghost: proved/prepared while verifierMatches = FALSE
  pendingNoteSpent,         \* ghost: private transfer/withdraw prepared/submitted while aspPending
  staleSubmitHappened,      \* ghost: submitted while ~quoteLive or ~aspRootFresh
  silentFallbackHappened    \* ghost: self-relayed or auto-ragequit on outage without explicit user ask

vars == <<
  verifierMatches, relayerUp, quoteLive, aspRootFresh, noteState, stage,
  csw2RowPersisted, onChainNullifierSpent, primaryNf, retryNf, confirmedSpends,
  mismatchedVerifierUsed, pendingNoteSpent, staleSubmitHappened, silentFallbackHappened
>>

TypeOK ==
  /\ verifierMatches \in BOOLEAN
  /\ relayerUp \in BOOLEAN
  /\ quoteLive \in BOOLEAN
  /\ aspRootFresh \in BOOLEAN
  /\ noteState \in NoteStates
  /\ stage \in Stages
  /\ csw2RowPersisted \in BOOLEAN
  /\ onChainNullifierSpent \in BOOLEAN
  /\ primaryNf \in {0, 1}
  /\ retryNf \in {0, 1, 2}
  /\ confirmedSpends \in 0..2
  /\ mismatchedVerifierUsed \in BOOLEAN
  /\ pendingNoteSpent \in BOOLEAN
  /\ staleSubmitHappened \in BOOLEAN
  /\ silentFallbackHappened \in BOOLEAN

Init ==
  /\ verifierMatches \in BOOLEAN
  /\ relayerUp \in BOOLEAN
  /\ quoteLive \in BOOLEAN
  /\ aspRootFresh \in BOOLEAN
  /\ noteState = "aspPending"
  /\ stage = "idle"
  /\ csw2RowPersisted = FALSE
  /\ onChainNullifierSpent = FALSE
  /\ primaryNf = 0
  /\ retryNf = 0
  /\ confirmedSpends = 0
  /\ mismatchedVerifierUsed = FALSE
  /\ pendingNoteSpent = FALSE
  /\ staleSubmitHappened = FALSE
  /\ silentFallbackHappened = FALSE

\* Bulk ASP sync verifies Poseidon LeanIMT against ASPRegistry.latestASPRoot() and approves note.
AspBulkApprove ==
  /\ stage = "idle"
  /\ noteState = "aspPending"
  /\ noteState' = "aspApproved"
  /\ UNCHANGED <<
       verifierMatches, relayerUp, quoteLive, aspRootFresh, stage,
       csw2RowPersisted, onChainNullifierSpent, primaryNf, retryNf, confirmedSpends,
       mismatchedVerifierUsed, pendingNoteSpent, staleSubmitHappened, silentFallbackHappened
     >>

\* Prepare a private transfer or relayed withdrawal (requires verifier match, ASP approval, relayer up).
PrepareRelayedSpend ==
  /\ stage = "idle"
  /\ noteState \in {"aspPending", "aspApproved"}
  /\ (EnforceVerifierCodehashPin => verifierMatches)
  /\ (EnforceAspApprovalBeforeSpend => noteState = "aspApproved")
  /\ (EnforceNoSilentFallback => relayerUp)
  /\ stage' = "prepared"
  /\ mismatchedVerifierUsed' = (mismatchedVerifierUsed \/ ~verifierMatches)
  /\ pendingNoteSpent' = (pendingNoteSpent \/ noteState = "aspPending")
  /\ silentFallbackHappened' = (silentFallbackHappened \/ ~relayerUp)
  /\ UNCHANGED <<
       verifierMatches, relayerUp, quoteLive, aspRootFresh, noteState,
       csw2RowPersisted, onChainNullifierSpent, primaryNf, retryNf, confirmedSpends,
       staleSubmitHappened
     >>

\* Fail closed cleanly when verifier mismatches, note is still ASP pending, or relayer is down.
RefusePrepare ==
  /\ stage = "idle"
  /\ (~verifierMatches \/ noteState = "aspPending" \/ ~relayerUp)
  /\ stage' = "aborted"
  /\ UNCHANGED <<
       verifierMatches, relayerUp, quoteLive, aspRootFresh, noteState,
       csw2RowPersisted, onChainNullifierSpent, primaryNf, retryNf, confirmedSpends,
       mismatchedVerifierUsed, pendingNoteSpent, staleSubmitHappened, silentFallbackHappened
     >>

\* Explicit user-initiated public Ragequit exit (permitted even while ASP pending, never silent!).
ExplicitUserRagequit ==
  /\ stage = "idle"
  /\ noteState \in {"aspPending", "aspApproved"}
  /\ (EnforceVerifierCodehashPin => verifierMatches)
  /\ noteState' = "ragequit"
  /\ stage' = "ragequit"
  /\ csw2RowPersisted' = TRUE
  /\ onChainNullifierSpent' = TRUE
  /\ primaryNf' = 1
  /\ confirmedSpends' = 1
  /\ mismatchedVerifierUsed' = (mismatchedVerifierUsed \/ ~verifierMatches)
  /\ UNCHANGED <<
       verifierMatches, relayerUp, quoteLive, aspRootFresh, retryNf,
       pendingNoteSpent, staleSubmitHappened, silentFallbackHappened
     >>

\* Silent fallback bug path (only enabled when EnforceNoSilentFallback = FALSE):
\* relayer outage silently falls back to self-relay EOA or public Ragequit.
SilentFallbackOnOutage ==
  /\ stage = "idle"
  /\ ~relayerUp
  /\ ~EnforceNoSilentFallback
  /\ stage' = "ragequit"
  /\ noteState' = "ragequit"
  /\ silentFallbackHappened' = TRUE
  /\ UNCHANGED <<
       verifierMatches, relayerUp, quoteLive, aspRootFresh,
       csw2RowPersisted, onChainNullifierSpent, primaryNf, retryNf, confirmedSpends,
       mismatchedVerifierUsed, pendingNoteSpent, staleSubmitHappened
     >>

\* Persist encrypted CSW2 row before broadcast, verify quote/ASP freshness, and submit to relayer.
ProveAndSubmitRelayed ==
  /\ stage = "prepared"
  /\ (EnforceQuoteAndAspFreshness => (quoteLive /\ aspRootFresh))
  /\ stage' = "inFlight"
  /\ csw2RowPersisted' = TRUE
  /\ primaryNf' = 1
  /\ staleSubmitHappened' = (staleSubmitHappened \/ ~quoteLive \/ ~aspRootFresh)
  /\ UNCHANGED <<
       verifierMatches, relayerUp, quoteLive, aspRootFresh, noteState,
       onChainNullifierSpent, retryNf, confirmedSpends,
       mismatchedVerifierUsed, pendingNoteSpent, silentFallbackHappened
     >>

\* Abort safely if quote expired during proving or on-chain ASP root drifted mid-preparation.
AbortStaleQuoteOrAsp ==
  /\ stage = "prepared"
  /\ (~quoteLive \/ ~aspRootFresh)
  /\ EnforceQuoteAndAspFreshness
  /\ stage' = "aborted"
  /\ UNCHANGED <<
       verifierMatches, relayerUp, quoteLive, aspRootFresh, noteState,
       csw2RowPersisted, onChainNullifierSpent, primaryNf, retryNf, confirmedSpends,
       mismatchedVerifierUsed, pendingNoteSpent, staleSubmitHappened, silentFallbackHappened
     >>

\* Primary relayer submission confirms cleanly on-chain.
RelayerConfirms ==
  /\ stage = "inFlight"
  /\ confirmedSpends = 0
  /\ stage' = "confirmed"
  /\ noteState' = "spent"
  /\ onChainNullifierSpent' = TRUE
  /\ confirmedSpends' = 1
  /\ UNCHANGED <<
       verifierMatches, relayerUp, quoteLive, aspRootFresh,
       csw2RowPersisted, primaryNf, retryNf,
       mismatchedVerifierUsed, pendingNoteSpent, staleSubmitHappened, silentFallbackHappened
     >>

\* Relayer times out or worker crashes while inFlight; on-chain nullifier may or may not have landed.
TimeoutOrWorkerCrash(landedOnChain) ==
  /\ stage = "inFlight"
  /\ landedOnChain \in BOOLEAN
  /\ stage' = "reconciling"
  /\ onChainNullifierSpent' = landedOnChain
  /\ confirmedSpends' = IF landedOnChain THEN 1 ELSE 0
  /\ UNCHANGED <<
       verifierMatches, relayerUp, quoteLive, aspRootFresh, noteState,
       csw2RowPersisted, primaryNf, retryNf,
       mismatchedVerifierUsed, pendingNoteSpent, staleSubmitHappened, silentFallbackHappened
     >>

\* Reconcile persisted CSW2 recovery row against PoolVault.spentNullifiers(nf):
\* If already spent on-chain, close as confirmed without retrying!
ReconcileConfirmedOnChain ==
  /\ stage = "reconciling"
  /\ csw2RowPersisted
  /\ onChainNullifierSpent
  /\ stage' = "confirmed"
  /\ noteState' = "spent"
  /\ UNCHANGED <<
       verifierMatches, relayerUp, quoteLive, aspRootFresh,
       csw2RowPersisted, onChainNullifierSpent, primaryNf, retryNf, confirmedSpends,
       mismatchedVerifierUsed, pendingNoteSpent, staleSubmitHappened, silentFallbackHappened
     >>

\* Retry after timeout/crash with nullifier `nf`:
\* Safe implementation checks ~onChainNullifierSpent AND requires shared nullifier (nf = primaryNf = 1).
\* Buggy implementation (~EnforceNullifierReconcileOnTimeout) retries blindly or with disjoint nf = 2!
RetryAfterReconcile(nf) ==
  /\ stage = "reconciling"
  /\ retryNf = 0
  /\ nf \in {1, 2}
  /\ (EnforceNullifierReconcileOnTimeout => (~onChainNullifierSpent /\ nf = primaryNf))
  /\ retryNf' = nf
  /\ stage' = "confirmed"
  /\ noteState' = "spent"
  /\ onChainNullifierSpent' = TRUE
  /\ confirmedSpends' = IF (onChainNullifierSpent /\ nf /= primaryNf) \/ (onChainNullifierSpent /\ ~EnforceNullifierReconcileOnTimeout)
                        THEN 2
                        ELSE 1
  /\ UNCHANGED <<
       verifierMatches, relayerUp, quoteLive, aspRootFresh,
       csw2RowPersisted, primaryNf,
       mismatchedVerifierUsed, pendingNoteSpent, staleSubmitHappened, silentFallbackHappened
     >>

\* Delayed primary wakes up after a disjoint-nullifier retry confirmed -> double spend!
DelayedPrimaryDoubleSpends ==
  /\ stage = "confirmed"
  /\ retryNf /= 0
  /\ retryNf /= primaryNf
  /\ confirmedSpends = 1
  /\ confirmedSpends' = 2
  /\ UNCHANGED <<
       verifierMatches, relayerUp, quoteLive, aspRootFresh, noteState, stage,
       csw2RowPersisted, onChainNullifierSpent, primaryNf, retryNf,
       mismatchedVerifierUsed, pendingNoteSpent, staleSubmitHappened, silentFallbackHappened
     >>

Idle ==
  /\ stage \in {"idle", "confirmed", "ragequit", "aborted"}
  /\ UNCHANGED vars

Next ==
  \/ AspBulkApprove
  \/ PrepareRelayedSpend
  \/ RefusePrepare
  \/ ExplicitUserRagequit
  \/ SilentFallbackOnOutage
  \/ ProveAndSubmitRelayed
  \/ AbortStaleQuoteOrAsp
  \/ RelayerConfirms
  \/ (\E b \in BOOLEAN : TimeoutOrWorkerCrash(b))
  \/ ReconcileConfirmedOnChain
  \/ (\E nf \in {1, 2} : RetryAfterReconcile(nf))
  \/ DelayedPrimaryDoubleSpends
  \/ Idle

ProgressStep ==
  \/ RelayerConfirms
  \/ ReconcileConfirmedOnChain
  \/ (\E nf \in {1, 2} : RetryAfterReconcile(nf))

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(ProgressStep)

\* Five core Phase 1 safety invariants:
NoProvingWithMismatchedVerifier == ~mismatchedVerifierUsed
NoSpendOfPendingAspNote == ~pendingNoteSpent
NoSubmitWithExpiredQuoteOrStaleAspRoot == ~staleSubmitHappened
NoSilentSelfRelayOrRagequitFallback == ~silentFallbackHappened
NoDoubleSpendAfterTimeoutOrCrash == confirmedSpends <= 1

\* Liveness: every in-flight or reconciling operation eventually terminates cleanly.
InFlightOpEventuallyReconciles ==
  [](stage \in {"inFlight", "reconciling"} => <>(stage \in {"confirmed", "aborted", "ragequit"}))
====
