---- MODULE ShieldedWalletPhase3SwapAndAIFund ----
(***************************************************************************)
(* Regents Cloak Shielded Wallet Phase 3 — Verified Private Swaps &        *)
(* 1-Click Private AI Funding                                              *)
(* (wallet/engine/src/{phase3_swap_ai,keys,state,session}.rs,              *)
(*  app/Sources/CloakChat/{ShieldedWalletMultiChain,                       *)
(*                         ShieldedWalletPrivateAIFund}.swift).            *)
(*                                                                         *)
(* Formally verifies the four core Phase 3 safety invariants + liveness:   *)
(*   1. EnforceSingleUseQuoteHash = TRUE:                                  *)
(*      Every private swap / Private AI funding quote is bound to a        *)
(*      canonical exactQuoteSha256 and persisted in encrypted .state2      *)
(*      consumedQuoteHashes before broadcast; replays and tampered digests *)
(*      are rejected fail-closed.                                          *)
(*      Setting FALSE breaks NoReplayOrTamperedQuoteExecution.             *)
(*   2. EnforceFreshDisjointEphemeral = TRUE:                              *)
(*      Every 1-click Private AI funding derives a strictly monotonic      *)
(*      one-time HD ephemeral address (m/44'/60'/1984'/1'/<index>) that is *)
(*      NEVER reused and NEVER equals the user's main public EOA.          *)
(*      Setting FALSE breaks NoEphemeralReuseOrEOALinkage.                 *)
(*   3. EnforceOracleAndSlippage = TRUE:                                   *)
(*      Stale Chainlink oracle rounds or quotes breaching slippage /       *)
(*      oracle-deviation ceilings are rejected before proving/signing.     *)
(*      Setting FALSE breaks NoExecutionOnStaleOracleOrExcessSlippage.     *)
(*   4. EnforceIsolatedTorCircuit = TRUE:                                  *)
(*      Private swaps under Anon only and all 1-click Private AI funding   *)
(*      transfers require a dedicated isolated Tor circuit.                *)
(*      Setting FALSE breaks NoClearnetSwapOrAIFundUnderAnon.              *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceSingleUseQuoteHash,
  EnforceFreshDisjointEphemeral,
  EnforceOracleAndSlippage,
  EnforceIsolatedTorCircuit

Stages == {"idle", "quoted", "executed", "refused"}
Kinds == {"none", "swap", "aiFund"}

VARIABLES
  anonRequired,            \* TRUE under Anon only profile
  torIsolated,             \* TRUE iff a dedicated isolated Tor circuit is bound
  oracleFresh,             \* TRUE iff Chainlink round is fresh and non-skewed
  slippageOk,              \* TRUE iff slippage and oracle deviation stay within ceiling
  tampered,                \* TRUE iff exactQuoteSha256 was altered post-quote
  round,                   \* 0..2 bounded sequential swap / AI fund operations
  stage,                   \* Stages
  activeQuoteId,           \* 0 = none, 1 = Q1, 2 = Q2
  activeKind,              \* Kinds
  activeEphemeral,         \* 0 = none (swap), 1 = mainEOA (forbidden!), 2 = eph0, 3 = eph1
  consumedQuotes,          \* subset of {1, 2} persisted in encrypted .state2
  usedEphemerals,          \* subset of {2, 3} persisted in encrypted .state2
  nextEphemeralIdx,        \* 2 = eph0, 3 = eph1, 4 = exhausted
  quoteReplayed,           \* ghost: executed an already-consumed quote
  tamperedExecuted,        \* ghost: executed a quote with mismatched exactQuoteSha256
  ephemeralReused,         \* ghost: AI fund reused a previously used ephemeral address
  mainEoaLinked,           \* ghost: AI fund sent to user's main public EOA
  staleOrSlippageViolated, \* ghost: executed despite stale Chainlink oracle or bad slippage
  anonClearnetLeaked       \* ghost: executed without isolated Tor circuit when required

vars == <<
  anonRequired, torIsolated, oracleFresh, slippageOk, tampered,
  round, stage, activeQuoteId, activeKind, activeEphemeral,
  consumedQuotes, usedEphemerals, nextEphemeralIdx,
  quoteReplayed, tamperedExecuted, ephemeralReused, mainEoaLinked,
  staleOrSlippageViolated, anonClearnetLeaked
>>

TypeOK ==
  /\ anonRequired \in BOOLEAN
  /\ torIsolated \in BOOLEAN
  /\ oracleFresh \in BOOLEAN
  /\ slippageOk \in BOOLEAN
  /\ tampered \in BOOLEAN
  /\ round \in 0..2
  /\ stage \in Stages
  /\ activeQuoteId \in {0, 1, 2}
  /\ activeKind \in Kinds
  /\ activeEphemeral \in {0, 1, 2, 3}
  /\ consumedQuotes \subseteq {1, 2}
  /\ usedEphemerals \subseteq {2, 3}
  /\ nextEphemeralIdx \in {2, 3, 4}
  /\ quoteReplayed \in BOOLEAN
  /\ tamperedExecuted \in BOOLEAN
  /\ ephemeralReused \in BOOLEAN
  /\ mainEoaLinked \in BOOLEAN
  /\ staleOrSlippageViolated \in BOOLEAN
  /\ anonClearnetLeaked \in BOOLEAN

Init ==
  /\ anonRequired \in BOOLEAN
  /\ torIsolated \in BOOLEAN
  /\ oracleFresh \in BOOLEAN
  /\ slippageOk \in BOOLEAN
  /\ tampered \in BOOLEAN
  /\ round = 0
  /\ stage = "idle"
  /\ activeQuoteId = 0
  /\ activeKind = "none"
  /\ activeEphemeral = 0
  /\ consumedQuotes = {}
  /\ usedEphemerals = {}
  /\ nextEphemeralIdx = 2
  /\ quoteReplayed = FALSE
  /\ tamperedExecuted = FALSE
  /\ ephemeralReused = FALSE
  /\ mainEoaLinked = FALSE
  /\ staleOrSlippageViolated = FALSE
  /\ anonClearnetLeaked = FALSE

\* Helper predicates describing the four safety requirements on the active quote.
QuoteHashSafe ==
  activeQuoteId \notin consumedQuotes /\ ~tampered

EphemeralSafe ==
  activeKind = "aiFund" =>
    (activeEphemeral \in {2, 3} /\ activeEphemeral \notin usedEphemerals /\ activeEphemeral = nextEphemeralIdx)

OracleAndSlippageSafe ==
  oracleFresh /\ slippageOk

TorCircuitSafe ==
  (anonRequired \/ activeKind = "aiFund") => torIsolated

\* Prepare a private swap quote (qid = 1 or 2).
PrepareSwapQuote(qid) ==
  /\ stage \in {"idle", "executed", "refused"}
  /\ round < 2
  /\ qid \in {1, 2}
  /\ stage' = "quoted"
  /\ round' = round + 1
  /\ activeQuoteId' = qid
  /\ activeKind' = "swap"
  /\ activeEphemeral' = 0
  /\ UNCHANGED <<
       anonRequired, torIsolated, oracleFresh, slippageOk, tampered,
       consumedQuotes, usedEphemerals, nextEphemeralIdx,
       quoteReplayed, tamperedExecuted, ephemeralReused, mainEoaLinked,
       staleOrSlippageViolated, anonClearnetLeaked
     >>

\* Prepare a 1-click Private AI funding quote proposing ephemeral address `eph`.
\* `eph = 1` models a buggy/compromised main EOA collision; `eph \in {2, 3}` are HD ephemeral slots.
PrepareAIFundQuote(qid, eph) ==
  /\ stage \in {"idle", "executed", "refused"}
  /\ round < 2
  /\ qid \in {1, 2}
  /\ eph \in {1, 2, 3}
  /\ stage' = "quoted"
  /\ round' = round + 1
  /\ activeQuoteId' = qid
  /\ activeKind' = "aiFund"
  /\ activeEphemeral' = eph
  /\ UNCHANGED <<
       anonRequired, torIsolated, oracleFresh, slippageOk, tampered,
       consumedQuotes, usedEphemerals, nextEphemeralIdx,
       quoteReplayed, tamperedExecuted, ephemeralReused, mainEoaLinked,
       staleOrSlippageViolated, anonClearnetLeaked
     >>

\* Execute the active quote once all enforced guards pass, atomically recording
\* `consumedQuotes` and `usedEphemerals` in encrypted `.state2` before broadcast.
ExecuteQuote ==
  /\ stage = "quoted"
  /\ (EnforceSingleUseQuoteHash => QuoteHashSafe)
  /\ (EnforceFreshDisjointEphemeral => EphemeralSafe)
  /\ (EnforceOracleAndSlippage => OracleAndSlippageSafe)
  /\ (EnforceIsolatedTorCircuit => TorCircuitSafe)
  /\ stage' = "executed"
  /\ consumedQuotes' = consumedQuotes \cup {activeQuoteId}
  /\ usedEphemerals' =
       IF activeKind = "aiFund" /\ activeEphemeral \in {2, 3}
         THEN usedEphemerals \cup {activeEphemeral}
         ELSE usedEphemerals
  /\ nextEphemeralIdx' =
       IF activeKind = "aiFund" /\ activeEphemeral = nextEphemeralIdx /\ nextEphemeralIdx < 4
         THEN nextEphemeralIdx + 1
         ELSE nextEphemeralIdx
  /\ quoteReplayed' = (quoteReplayed \/ (activeQuoteId \in consumedQuotes))
  /\ tamperedExecuted' = (tamperedExecuted \/ tampered)
  /\ ephemeralReused' = (ephemeralReused \/ (activeKind = "aiFund" /\ activeEphemeral \in usedEphemerals))
  /\ mainEoaLinked' = (mainEoaLinked \/ (activeKind = "aiFund" /\ activeEphemeral = 1))
  /\ staleOrSlippageViolated' = (staleOrSlippageViolated \/ ~oracleFresh \/ ~slippageOk)
  /\ anonClearnetLeaked' = (anonClearnetLeaked \/ ((anonRequired \/ activeKind = "aiFund") /\ ~torIsolated))
  /\ UNCHANGED <<
       anonRequired, torIsolated, oracleFresh, slippageOk, tampered,
       round, activeQuoteId, activeKind, activeEphemeral
     >>

\* Fail closed whenever any enforced safety guard fails on the active quote.
RefuseQuote ==
  /\ stage = "quoted"
  /\ ( \/ (EnforceSingleUseQuoteHash /\ ~QuoteHashSafe)
       \/ (EnforceFreshDisjointEphemeral /\ ~EphemeralSafe)
       \/ (EnforceOracleAndSlippage /\ ~OracleAndSlippageSafe)
       \/ (EnforceIsolatedTorCircuit /\ ~TorCircuitSafe) )
  /\ stage' = "refused"
  /\ UNCHANGED <<
       anonRequired, torIsolated, oracleFresh, slippageOk, tampered,
       round, activeQuoteId, activeKind, activeEphemeral,
       consumedQuotes, usedEphemerals, nextEphemeralIdx,
       quoteReplayed, tamperedExecuted, ephemeralReused, mainEoaLinked,
       staleOrSlippageViolated, anonClearnetLeaked
     >>

\* Terminal stutter.
Idle ==
  /\ stage \in {"idle", "executed", "refused"}
  /\ UNCHANGED vars

Next ==
  \/ (\E qid \in {1, 2} : PrepareSwapQuote(qid))
  \/ (\E qid \in {1, 2} : \E eph \in {1, 2, 3} : PrepareAIFundQuote(qid, eph))
  \/ ExecuteQuote
  \/ RefuseQuote
  \/ Idle

ProgressStep ==
  \/ ExecuteQuote
  \/ RefuseQuote

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(ProgressStep)

\* --- Safety Invariants ---

NoReplayOrTamperedQuoteExecution ==
  ~quoteReplayed /\ ~tamperedExecuted

NoEphemeralReuseOrEOALinkage ==
  ~ephemeralReused /\ ~mainEoaLinked

NoExecutionOnStaleOracleOrExcessSlippage ==
  ~staleOrSlippageViolated

NoClearnetSwapOrAIFundUnderAnon ==
  ~anonClearnetLeaked

\* --- Temporal Liveness Property ---

Phase3QuoteEventuallyResolves ==
  [](stage = "quoted" => <>(stage \in {"executed", "refused"}))
====
