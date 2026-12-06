---- MODULE ArcBridgeJournal ----
(***************************************************************************)
(* Regents Cloak Arc CCTP V2 & Cross-Rail Bridge Journal state machine     *)
(* (app/Sources/CloakChat/ArcWallet.swift, CrossRailBridge.swift,          *)
(*  app/Sources/RegentsCloak/ArcMode.swift).                               *)
(*                                                                         *)
(* Models a real USDC burn on Arc (domain 26) awaiting Circle IRIS v2      *)
(* attestation and Base (domain 6) MessageTransmitterV2.receiveMessage.    *)
(*                                                                         *)
(* Real counterexamples captured by this spec:                             *)
(*   1. QuarantineCorruptJournal = FALSE (pre-fix ArcWallet/CrossRail):    *)
(*      Corrupt/truncated JSON falls back to `.empty` and the next save    *)
(*      permanently destroys unminted burn hashes -> breaks                *)
(*      NoLostPendingBurnOnCorruptJournal.                                 *)
(*   2. KeepAllPendingBurns = FALSE (pre-fix ArcMode & ArcWallet .prefix): *)
(*      Truncating pendingCCTPBurns at a fixed cap evicts active unminted  *)
(*      burns -> breaks NoLostPendingBurnOnOverflow.                       *)
(*   3. RequireReadyAttestation = FALSE (pre-fix ArcMode.swift:422):       *)
(*      Submitting cctpMint without checking `attestation.isReady` allows  *)
(*      premature/malformed mint submission -> breaks                      *)
(*      NoMintWithoutReadyAttestation.                                     *)
(*   4. TrackClaimedBurns = FALSE (pre-fix ArcMode.swift):                 *)
(*      Calling `recoverCCTPBurn(txHash:)` after mint re-queues and        *)
(*      double-claims an already-minted burn -> breaks NoDoubleClaim.      *)
(*   5. AllowAttestationCompletion = FALSE:                                *)
(*      Attestation stays pending forever with no progress -> breaks       *)
(*      liveness PersistedBurnEventuallyClaimed.                           *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  QuarantineCorruptJournal,
  KeepAllPendingBurns,
  RequireReadyAttestation,
  TrackClaimedBurns,
  AllowAttestationCompletion

JournalStates == {"healthy", "corrupt_quarantined"}
BurnStates == {"none", "pending", "attesting", "ready", "claimed", "lost"}

VARIABLES
  journalState,          \* JournalStates
  burnA,                 \* BurnStates for tracked burn tx A
  otherBurns,            \* 0..2: concurrent newer burns stressing queue capacity
  mintCountA,            \* 0..2: count of Base receiveMessage calls for burn A
  claimedSetHasA,        \* persisted claimedCCTPBurnHashes contains burn A
  corruptHappened,       \* bounds fault injection to <= 1 disk corruption event
  lostOnCorrupt,         \* ghost: burn A destroyed by corrupt-journal overwrite
  lostOnOverflow,        \* ghost: burn A evicted by queue truncation
  unreadyMintAttempted   \* ghost: cctpMint submitted before attestation.isReady

vars == <<
  journalState, burnA, otherBurns, mintCountA, claimedSetHasA,
  corruptHappened, lostOnCorrupt, lostOnOverflow, unreadyMintAttempted
>>

TypeOK ==
  /\ journalState \in JournalStates
  /\ burnA \in BurnStates
  /\ otherBurns \in 0..2
  /\ mintCountA \in 0..2
  /\ claimedSetHasA \in BOOLEAN
  /\ corruptHappened \in BOOLEAN
  /\ lostOnCorrupt \in BOOLEAN
  /\ lostOnOverflow \in BOOLEAN
  /\ unreadyMintAttempted \in BOOLEAN

Init ==
  /\ journalState = "healthy"
  /\ burnA = "none"
  /\ otherBurns = 0
  /\ mintCountA = 0
  /\ claimedSetHasA = FALSE
  /\ corruptHappened = FALSE
  /\ lostOnCorrupt = FALSE
  /\ lostOnOverflow = FALSE
  /\ unreadyMintAttempted = FALSE

\* User burns USDC on Arc; burn A is persisted to the journal.
BurnOnArc ==
  /\ journalState = "healthy"
  /\ burnA = "none"
  /\ burnA' = "pending"
  /\ UNCHANGED <<
       journalState, otherBurns, mintCountA, claimedSetHasA,
       corruptHappened, lostOnCorrupt, lostOnOverflow, unreadyMintAttempted
     >>

\* Additional CCTP burns arrive while burn A is still pending (tests overflow eviction).
AddNewerBurn ==
  /\ journalState = "healthy"
  /\ burnA \in {"pending", "attesting", "ready"}
  /\ otherBurns < 2
  /\ otherBurns' = otherBurns + 1
  /\ IF ~KeepAllPendingBurns /\ otherBurns = 1 THEN
       /\ burnA' = "lost"
       /\ lostOnOverflow' = TRUE
     ELSE
       /\ UNCHANGED <<burnA, lostOnOverflow>>
  /\ UNCHANGED <<
       journalState, mintCountA, claimedSetHasA,
       corruptHappened, lostOnCorrupt, unreadyMintAttempted
     >>

\* Poll Circle IRIS v2: returns in-progress attestation ("pending_confirmations").
PollAttestationPending ==
  /\ journalState = "healthy"
  /\ burnA = "pending"
  /\ burnA' = "attesting"
  /\ UNCHANGED <<
       journalState, otherBurns, mintCountA, claimedSetHasA,
       corruptHappened, lostOnCorrupt, lostOnOverflow, unreadyMintAttempted
     >>

\* Poll Circle IRIS v2: returns complete, non-empty hex attestation (`isReady == TRUE`).
PollAttestationReady ==
  /\ journalState = "healthy"
  /\ burnA \in {"pending", "attesting"}
  /\ AllowAttestationCompletion
  /\ burnA' = "ready"
  /\ UNCHANGED <<
       journalState, otherBurns, mintCountA, claimedSetHasA,
       corruptHappened, lostOnCorrupt, lostOnOverflow, unreadyMintAttempted
     >>

\* Submit Base MessageTransmitterV2.receiveMessage for burn A.
CompleteMint ==
  /\ journalState = "healthy"
  /\ burnA \in {"pending", "attesting", "ready"}
  /\ (RequireReadyAttestation => burnA = "ready")
  /\ (TrackClaimedBurns => ~claimedSetHasA)
  /\ mintCountA < 2
  /\ mintCountA' = mintCountA + 1
  /\ unreadyMintAttempted' = (unreadyMintAttempted \/ burnA /= "ready")
  /\ burnA' = "claimed"
  /\ claimedSetHasA' = IF TrackClaimedBurns THEN TRUE ELSE claimedSetHasA
  /\ UNCHANGED <<journalState, otherBurns, corruptHappened, lostOnCorrupt, lostOnOverflow>>

\* User runs manual `recoverCCTPBurn(txHash:)` for burn A after a previous claim.
RecoverBurnHash ==
  /\ journalState = "healthy"
  /\ burnA = "claimed"
  /\ (TrackClaimedBurns => ~claimedSetHasA)
  /\ burnA' = "pending"
  /\ UNCHANGED <<
       journalState, otherBurns, mintCountA, claimedSetHasA,
       corruptHappened, lostOnCorrupt, lostOnOverflow, unreadyMintAttempted
     >>

\* On-disk journal file becomes corrupt/truncated (e.g. abrupt power loss).
CorruptJournalOnDisk ==
  /\ journalState = "healthy"
  /\ ~corruptHappened
  /\ burnA \in {"pending", "attesting", "ready"}
  /\ corruptHappened' = TRUE
  /\ IF QuarantineCorruptJournal THEN
       /\ journalState' = "corrupt_quarantined"
       /\ UNCHANGED <<burnA, lostOnCorrupt>>
     ELSE
       \* Silent `.empty` fallback followed by save destroys burn A!
       /\ burnA' = "lost"
       /\ lostOnCorrupt' = TRUE
       /\ UNCHANGED journalState
  /\ UNCHANGED <<otherBurns, mintCountA, claimedSetHasA, lostOnOverflow, unreadyMintAttempted>>

\* Operator/user restores quarantined journal so burn A resumes without data loss.
RestoreQuarantinedJournal ==
  /\ journalState = "corrupt_quarantined"
  /\ journalState' = "healthy"
  /\ UNCHANGED <<
       burnA, otherBurns, mintCountA, claimedSetHasA,
       corruptHappened, lostOnCorrupt, lostOnOverflow, unreadyMintAttempted
     >>

\* Idle / terminal states (no artificial deadlock).
Idle ==
  /\ journalState = "healthy"
  /\ burnA \in {"none", "claimed", "lost"}
  /\ UNCHANGED vars

\* Planted liveness failure: attestation stuck pending forever.
StuckAttesting ==
  /\ journalState = "healthy"
  /\ burnA \in {"pending", "attesting"}
  /\ ~AllowAttestationCompletion
  /\ UNCHANGED vars

Next ==
  \/ BurnOnArc
  \/ AddNewerBurn
  \/ PollAttestationPending
  \/ PollAttestationReady
  \/ CompleteMint
  \/ RecoverBurnHash
  \/ CorruptJournalOnDisk
  \/ RestoreQuarantinedJournal
  \/ Idle
  \/ StuckAttesting

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(RestoreQuarantinedJournal)
  /\ WF_vars(PollAttestationReady)
  /\ WF_vars(CompleteMint)

\* --- Safety Invariants ---

NoDoubleClaim ==
  mintCountA <= 1

NoLostPendingBurnOnCorruptJournal ==
  ~lostOnCorrupt

NoLostPendingBurnOnOverflow ==
  ~lostOnOverflow

NoMintWithoutReadyAttestation ==
  ~unreadyMintAttempted

\* --- Liveness Properties ---

PersistedBurnEventuallyClaimed ==
  [](burnA \in {"pending", "attesting", "ready"} => <>(burnA = "claimed"))
====
