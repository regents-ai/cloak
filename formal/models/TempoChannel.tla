---- MODULE TempoChannel ----
(***************************************************************************)
(* Regents Cloak Boundless / Tempo USDC.e session payment channel          *)
(* (guest/sender, mpp 0.20.0, cooperative Close vs 15-min unilateral       *)
(* Withdraw escape hatch).                                                 *)
(*                                                                         *)
(* Models:                                                                 *)
(*   - voucher spending against channel deposit                            *)
(*   - cooperative instant Close                                           *)
(*   - unilateral Withdraw request + mandatory 15-minute grace period      *)
(*                                                                         *)
(* Toggle guard constants to reproduce planted failure modes:              *)
(*   EnforceGracePeriod    = FALSE -> breaks GracePeriodRespected          *)
(*   BlockSpendAfterClose  = FALSE -> breaks NoSpendAfterClose             *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceGracePeriod,
  BlockSpendAfterClose

ChannelStates == {"open", "withdraw_requested", "closed"}

VARIABLES
  chanState,         \* ChannelStates
  deposit,           \* total deposited units (2)
  spent,             \* cumulative voucher spend (0..2)
  graceElapsed,      \* TRUE once 15-minute unilateral withdrawal grace elapsed
  settledCount,      \* count of final on-chain settlements (<= 1)
  spentAfterClosing, \* ghost bit: TRUE if voucher issued after close/withdraw initiated
  withdrewEarly      \* ghost bit: TRUE if unilateral withdraw finalized before grace period

vars == <<chanState, deposit, spent, graceElapsed, settledCount, spentAfterClosing, withdrewEarly>>

TypeOK ==
  /\ chanState \in ChannelStates
  /\ deposit = 2
  /\ spent \in 0..2
  /\ graceElapsed \in BOOLEAN
  /\ settledCount \in 0..2
  /\ spentAfterClosing \in BOOLEAN
  /\ withdrewEarly \in BOOLEAN

Init ==
  /\ chanState = "open"
  /\ deposit = 2
  /\ spent = 0
  /\ graceElapsed = FALSE
  /\ settledCount = 0
  /\ spentAfterClosing = FALSE
  /\ withdrewEarly = FALSE

SpendVoucher ==
  /\ spent < deposit
  /\ (BlockSpendAfterClose => chanState = "open")
  /\ chanState /= "closed"
  /\ spent' = spent + 1
  /\ spentAfterClosing' = (spentAfterClosing \/ (chanState /= "open"))
  /\ UNCHANGED <<chanState, deposit, graceElapsed, settledCount, withdrewEarly>>

CooperativeClose ==
  /\ chanState = "open"
  /\ settledCount = 0
  /\ chanState' = "closed"
  /\ settledCount' = settledCount + 1
  /\ UNCHANGED <<deposit, spent, graceElapsed, spentAfterClosing, withdrewEarly>>

RequestUnilateralWithdraw ==
  /\ chanState = "open"
  /\ chanState' = "withdraw_requested"
  /\ graceElapsed' = FALSE
  /\ UNCHANGED <<deposit, spent, settledCount, spentAfterClosing, withdrewEarly>>

AdvanceGracePeriod ==
  /\ chanState = "withdraw_requested"
  /\ ~graceElapsed
  /\ graceElapsed' = TRUE
  /\ UNCHANGED <<chanState, deposit, spent, settledCount, spentAfterClosing, withdrewEarly>>

FinalizeUnilateralWithdraw ==
  /\ chanState = "withdraw_requested"
  /\ settledCount = 0
  /\ (EnforceGracePeriod => graceElapsed)
  /\ chanState' = "closed"
  /\ settledCount' = settledCount + 1
  /\ withdrewEarly' = (withdrewEarly \/ ~graceElapsed)
  /\ UNCHANGED <<deposit, spent, graceElapsed, spentAfterClosing>>

Done ==
  /\ chanState = "closed"
  /\ UNCHANGED vars

Next ==
  \/ SpendVoucher
  \/ CooperativeClose
  \/ RequestUnilateralWithdraw
  \/ AdvanceGracePeriod
  \/ FinalizeUnilateralWithdraw
  \/ Done

Spec == Init /\ [][Next]_vars

\* --- Safety Invariants ---

WithinDeposit ==
  spent <= deposit

SingleSettlement ==
  settledCount <= 1

GracePeriodRespected ==
  ~withdrewEarly

NoSpendAfterClose ==
  ~spentAfterClosing
====
