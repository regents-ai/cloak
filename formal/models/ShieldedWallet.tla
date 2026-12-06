---- MODULE ShieldedWallet ----
(***************************************************************************)
(* Regents Cloak Shielded Wallet (RAILGUN / Kohaku-rs) state machine       *)
(* (wallet/engine/src/session.rs, chain.rs, state.rs,                      *)
(*  app/Sources/RegentsCloak/ShieldedWallet.swift,                         *)
(*  app/Sources/RegentsCloak/ShieldedWalletActionSheet.swift).             *)
(*                                                                         *)
(* Models wallet authority (`full` vs `viewOnly`), SecurityProfile online  *)
(* gate (`privateCloud` only), AEAD state health (`healthy` vs `damaged`), *)
(* single-use quote binding, live RAILGUN pool fee re-check, pre-broadcast *)
(* `eth_simulateV1` completeness verification, and Kohaku pending-op       *)
(* discard on submit failure.                                              *)
(*                                                                         *)
(* Real counterexamples captured by this spec:                             *)
(*   1. EnforceSingleUseQuote = FALSE (pre-fix session.rs + ActionSheet):  *)
(*      Double-clicking Confirm or replaying a quote broadcasts TWO real   *)
(*      transactions from one reviewed quote -> breaks                     *)
(*      NoDoubleBroadcastPerQuote.                                         *)
(*   2. RecheckFeeBeforeSend = FALSE:                                      *)
(*      Broadcasting after RAILGUN pool fee drifted post-quote -> breaks   *)
(*      NoBroadcastWhenFeeChanged.                                         *)
(*   3. RequireFullSimulation = FALSE:                                     *)
(*      Broadcasting when eth_simulateV1 failed or returned truncated      *)
(*      results -> breaks NoBroadcastWithoutFullSimulation.                *)
(*   4. BlockViewOnlyAndOffline = FALSE:                                   *)
(*      Allowing quote/send on a view-only wallet or while offline ->      *)
(*      breaks NoBroadcastWhenViewOnlyOrOffline.                           *)
(*   5. DiscardOpsOnFailure = FALSE:                                       *)
(*      Failing to call `railgun.discard(&operations)` after submit error  *)
(*      leaves leaked Kohaku pending ops -> breaks                         *)
(*      NoLeakedPendingOpsOnFailure.                                       *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceSingleUseQuote,
  RecheckFeeBeforeSend,
  RequireFullSimulation,
  BlockViewOnlyAndOffline,
  DiscardOpsOnFailure

WalletModes == {"full", "viewOnly"}
StateHealth == {"healthy", "damaged"}
Stages == {"idle", "quoted", "proving", "simulating", "broadcast", "synced", "refused"}
SimResults == {"none", "full_ok", "truncated_or_failed"}

VARIABLES
  walletMode,               \* WalletModes
  online,                   \* TRUE iff securityProfile == .privateCloud
  stateHealth,              \* StateHealth
  stage,                    \* Stages
  quoteAvailable,           \* TRUE while a single unconsumed quote is active
  poolFeeChanged,           \* TRUE if RAILGUN shield/unshield fee changed post-quote
  simResult,                \* SimResults
  pendingOps,               \* 0..1: Kohaku pending operations allocated by prove()
  broadcastCount,           \* 0..2: broadcasts executed for the reviewed quote
  sentFeeDrifted,           \* ghost: broadcast occurred after fee changed
  sentWithoutFullSim,       \* ghost: broadcast occurred without full_ok simulation
  sentViewOnlyOrOffline,    \* ghost: broadcast occurred while viewOnly or offline
  sentOnDamagedState        \* ghost: broadcast occurred while stateHealth = "damaged"

vars == <<
  walletMode, online, stateHealth, stage, quoteAvailable, poolFeeChanged,
  simResult, pendingOps, broadcastCount, sentFeeDrifted, sentWithoutFullSim,
  sentViewOnlyOrOffline, sentOnDamagedState
>>

TypeOK ==
  /\ walletMode \in WalletModes
  /\ online \in BOOLEAN
  /\ stateHealth \in StateHealth
  /\ stage \in Stages
  /\ quoteAvailable \in BOOLEAN
  /\ poolFeeChanged \in BOOLEAN
  /\ simResult \in SimResults
  /\ pendingOps \in 0..1
  /\ broadcastCount \in 0..2
  /\ sentFeeDrifted \in BOOLEAN
  /\ sentWithoutFullSim \in BOOLEAN
  /\ sentViewOnlyOrOffline \in BOOLEAN
  /\ sentOnDamagedState \in BOOLEAN

Init ==
  /\ walletMode \in WalletModes
  /\ online \in BOOLEAN
  /\ stateHealth \in StateHealth
  /\ stage = "idle"
  /\ quoteAvailable = FALSE
  /\ poolFeeChanged = FALSE
  /\ simResult = "none"
  /\ pendingOps = 0
  /\ broadcastCount = 0
  /\ sentFeeDrifted = FALSE
  /\ sentWithoutFullSim = FALSE
  /\ sentViewOnlyOrOffline = FALSE
  /\ sentOnDamagedState = FALSE

\* User requests a quote (requires healthy state, full wallet, and online profile).
RequestQuote ==
  /\ stage = "idle"
  /\ stateHealth = "healthy"
  /\ (BlockViewOnlyAndOffline => (walletMode = "full" /\ online))
  /\ stage' = "quoted"
  /\ quoteAvailable' = TRUE
  /\ poolFeeChanged' = FALSE
  /\ simResult' = "none"
  /\ broadcastCount' = 0
  /\ UNCHANGED <<
       walletMode, online, stateHealth, pendingOps,
       sentFeeDrifted, sentWithoutFullSim, sentViewOnlyOrOffline, sentOnDamagedState
     >>

\* On-chain RAILGUN pool fee changes while the user is reviewing the quote.
PoolFeeDrifts ==
  /\ stage = "quoted"
  /\ ~poolFeeChanged
  /\ poolFeeChanged' = TRUE
  /\ UNCHANGED <<
       walletMode, online, stateHealth, stage, quoteAvailable, simResult,
       pendingOps, broadcastCount, sentFeeDrifted, sentWithoutFullSim,
       sentViewOnlyOrOffline, sentOnDamagedState
     >>

\* User downgrades security profile (online -> FALSE) before confirming.
GoOfflineWhileQuoted ==
  /\ stage = "quoted"
  /\ online
  /\ online' = FALSE
  /\ quoteAvailable' = FALSE
  /\ stage' = "idle"
  /\ UNCHANGED <<
       walletMode, stateHealth, poolFeeChanged, simResult, pendingOps,
       broadcastCount, sentFeeDrifted, sentWithoutFullSim,
       sentViewOnlyOrOffline, sentOnDamagedState
     >>

\* User presses Confirm to start proving & sending the reviewed quote.
ConfirmSend ==
  /\ stage \in {"quoted", "synced"}
  /\ stateHealth = "healthy"
  /\ (EnforceSingleUseQuote => (stage = "quoted" /\ quoteAvailable))
  /\ (BlockViewOnlyAndOffline => (walletMode = "full" /\ online))
  /\ (RecheckFeeBeforeSend => ~poolFeeChanged)
  /\ broadcastCount < 2
  /\ IF EnforceSingleUseQuote THEN quoteAvailable' = FALSE ELSE UNCHANGED quoteAvailable
  /\ stage' = "proving"
  /\ pendingOps' = 1
  /\ simResult' = "none"
  /\ UNCHANGED <<
       walletMode, online, stateHealth, poolFeeChanged, broadcastCount,
       sentFeeDrifted, sentWithoutFullSim, sentViewOnlyOrOffline, sentOnDamagedState
     >>

\* Fee drift detected at send() entry: refuse cleanly before proving or broadcast.
RefuseStaleFee ==
  /\ stage = "quoted"
  /\ poolFeeChanged
  /\ RecheckFeeBeforeSend
  /\ stage' = "refused"
  /\ quoteAvailable' = FALSE
  /\ UNCHANGED <<
       walletMode, online, stateHealth, poolFeeChanged, simResult, pendingOps,
       broadcastCount, sentFeeDrifted, sentWithoutFullSim,
       sentViewOnlyOrOffline, sentOnDamagedState
     >>

\* Proving finishes; run pre-broadcast eth_simulateV1 check.
RunSimulation(outcome) ==
  /\ stage = "proving"
  /\ outcome \in {"full_ok", "truncated_or_failed"}
  /\ stage' = "simulating"
  /\ simResult' = outcome
  /\ UNCHANGED <<
       walletMode, online, stateHealth, quoteAvailable, poolFeeChanged,
       pendingOps, broadcastCount, sentFeeDrifted, sentWithoutFullSim,
       sentViewOnlyOrOffline, sentOnDamagedState
     >>

\* Broadcast transactions after simulation check.
BroadcastTx ==
  /\ stage = "simulating"
  /\ (RequireFullSimulation => simResult = "full_ok")
  /\ broadcastCount < 2
  /\ stage' = "broadcast"
  /\ broadcastCount' = broadcastCount + 1
  /\ sentFeeDrifted' = (sentFeeDrifted \/ poolFeeChanged)
  /\ sentWithoutFullSim' = (sentWithoutFullSim \/ simResult /= "full_ok")
  /\ sentViewOnlyOrOffline' = (sentViewOnlyOrOffline \/ walletMode /= "full" \/ ~online)
  /\ sentOnDamagedState' = (sentOnDamagedState \/ stateHealth /= "healthy")
  /\ UNCHANGED <<
       walletMode, online, stateHealth, quoteAvailable, poolFeeChanged,
       simResult, pendingOps
     >>

\* Simulation fails/truncates or submit fails: refuse and discard Kohaku pending ops.
FailAndDiscard ==
  /\ stage = "simulating"
  /\ simResult = "truncated_or_failed"
  /\ stage' = "refused"
  /\ pendingOps' = IF DiscardOpsOnFailure THEN 0 ELSE pendingOps
  /\ UNCHANGED <<
       walletMode, online, stateHealth, quoteAvailable, poolFeeChanged,
       simResult, broadcastCount, sentFeeDrifted, sentWithoutFullSim,
       sentViewOnlyOrOffline, sentOnDamagedState
     >>

\* Mined transaction confirms and refreshes wallet snapshot.
ConfirmAndSync ==
  /\ stage = "broadcast"
  /\ stage' = "synced"
  /\ pendingOps' = 0
  /\ UNCHANGED <<
       walletMode, online, stateHealth, quoteAvailable, poolFeeChanged,
       simResult, broadcastCount, sentFeeDrifted, sentWithoutFullSim,
       sentViewOnlyOrOffline, sentOnDamagedState
     >>

\* Close action sheet back to idle (only allowed once not actively proving/simulating/broadcasting).
DismissSheet ==
  /\ stage \in {"refused", "synced"}
  /\ stage' = "idle"
  /\ quoteAvailable' = FALSE
  /\ simResult' = "none"
  /\ UNCHANGED <<
       walletMode, online, stateHealth, poolFeeChanged, pendingOps,
       broadcastCount, sentFeeDrifted, sentWithoutFullSim,
       sentViewOnlyOrOffline, sentOnDamagedState
     >>

\* Idle stutter in settled states.
Idle ==
  /\ stage \in {"idle", "quoted", "refused", "synced"}
  /\ UNCHANGED vars

Next ==
  \/ RequestQuote
  \/ PoolFeeDrifts
  \/ GoOfflineWhileQuoted
  \/ ConfirmSend
  \/ RefuseStaleFee
  \/ \E o \in {"full_ok", "truncated_or_failed"} : RunSimulation(o)
  \/ BroadcastTx
  \/ FailAndDiscard
  \/ ConfirmAndSync
  \/ DismissSheet
  \/ Idle

ProgressStep ==
  \/ (\E o \in {"full_ok", "truncated_or_failed"} : RunSimulation(o))
  \/ BroadcastTx
  \/ FailAndDiscard
  \/ ConfirmAndSync

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(ProgressStep)

\* --- Safety Invariants ---

NoDoubleBroadcastPerQuote ==
  broadcastCount <= 1

NoBroadcastWhenFeeChanged ==
  ~sentFeeDrifted

NoBroadcastWithoutFullSimulation ==
  ~sentWithoutFullSim

NoBroadcastWhenViewOnlyOrOffline ==
  ~sentViewOnlyOrOffline

NoBroadcastOnDamagedState ==
  ~sentOnDamagedState

NoLeakedPendingOpsOnFailure ==
  (stage \in {"idle", "refused", "synced"} => pendingOps = 0)

\* --- Liveness Property ---

ActiveActionEventuallyCompletes ==
  [](stage \in {"proving", "simulating", "broadcast"} => <>(stage \in {"synced", "refused", "idle"}))
====
