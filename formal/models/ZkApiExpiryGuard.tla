---- MODULE ZkApiExpiryGuard ----
(***************************************************************************)
(* Regents Cloak zkAPI 30-day deposit & ExpiryGuard auto-withdraw protocol *)
(* (app/Sources/CloakChat/ExpiryGuard.swift, Payer.swift, Decision R6b).   *)
(*                                                                         *)
(* Models a single active zkAPI ETH deposit, sequential turn escrow leases,*)
(* live Ethereum gas reserve check, and 3-day-pre-expiry auto-withdraw.    *)
(*                                                                         *)
(* Critical real-world invariant documented in ExpiryGuard.swift:          *)
(*   `quoteWithdrawal()` irreversibly freezes chat spending; therefore     *)
(*   auto-withdraw MUST ONLY run when:                                     *)
(*     1. no chat/agent turn escrow is currently active (`~turnBusy`), and *)
(*     2. live Ethereum gas covers the conservative withdrawal reserve     *)
(*        (`gasCoversReserve`), so quoting never freezes funds unspendably.*)
(*                                                                         *)
(* Toggle guard constants to reproduce planted bugs:                       *)
(*   RequireGasCheck  = FALSE -> breaks NoGasShortfallFreeze               *)
(*   RequireIdleTurn  = FALSE -> breaks NoWithdrawWhileTurnActive          *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  RequireGasCheck,
  RequireIdleTurn

VaultStates == {"empty", "active", "withdrawal_quoted", "withdrawn"}

VARIABLES
  vault,            \* VaultStates
  balance,          \* remaining deposit units (0..2)
  escrow,           \* currently escrowed units for active turn (0..1)
  turnBusy,         \* TRUE while a one-time key turn is in-flight
  nearExpiry,       \* TRUE inside the 3-day pre-expiry auto-withdraw window
  gasOk,            \* TRUE when local ETH wallet covers withdrawal gas reserve
  gasChecked,       \* TRUE once ExpiryGuard checked live gas for this cycle
  frozeWithoutGas,  \* ghost bit: TRUE if withdrawal quoted with gasOk = FALSE
  withdrewWhileBusy \* ghost bit: TRUE if withdrawal quoted/confirmed while turnBusy

vars == <<
  vault, balance, escrow, turnBusy, nearExpiry, gasOk,
  gasChecked, frozeWithoutGas, withdrewWhileBusy
>>

TypeOK ==
  /\ vault \in VaultStates
  /\ balance \in 0..2
  /\ escrow \in 0..1
  /\ turnBusy \in BOOLEAN
  /\ nearExpiry \in BOOLEAN
  /\ gasOk \in BOOLEAN
  /\ gasChecked \in BOOLEAN
  /\ frozeWithoutGas \in BOOLEAN
  /\ withdrewWhileBusy \in BOOLEAN

Init ==
  /\ vault = "active"
  /\ balance = 2
  /\ escrow = 0
  /\ turnBusy = FALSE
  /\ nearExpiry = FALSE
  /\ gasOk \in BOOLEAN
  /\ gasChecked = FALSE
  /\ frozeWithoutGas = FALSE
  /\ withdrewWhileBusy = FALSE

\* Start a zkAPI one-time key turn: lock 1 escrow unit while vault is active.
StartTurn ==
  /\ vault = "active"
  /\ ~turnBusy
  /\ balance >= 1
  /\ turnBusy' = TRUE
  /\ balance' = balance - 1
  /\ escrow' = 1
  /\ UNCHANGED <<vault, nearExpiry, gasOk, gasChecked, frozeWithoutGas, withdrewWhileBusy>>

\* Settle completed turn: escrow consumed, turn no longer busy.
SettleTurn ==
  /\ turnBusy
  /\ escrow = 1
  /\ turnBusy' = FALSE
  /\ escrow' = 0
  /\ UNCHANGED <<vault, balance, nearExpiry, gasOk, gasChecked, frozeWithoutGas, withdrewWhileBusy>>

\* Day 27 arrives: deposit enters 3-day pre-expiry window.
EnterExpiryWindow ==
  /\ vault = "active"
  /\ ~nearExpiry
  /\ nearExpiry' = TRUE
  /\ UNCHANGED <<vault, balance, escrow, turnBusy, gasOk, gasChecked, frozeWithoutGas, withdrewWhileBusy>>

\* ExpiryGuard checks live Ethereum gas reserve before calling quoteWithdrawal().
CheckGas ==
  /\ vault = "active"
  /\ nearExpiry
  /\ ~gasChecked
  /\ gasChecked' = TRUE
  /\ UNCHANGED <<vault, balance, escrow, turnBusy, nearExpiry, gasOk, frozeWithoutGas, withdrewWhileBusy>>

\* ExpiryGuard invokes quoteWithdrawal() (irreversibly freezes chat spending).
QuoteAutoWithdraw ==
  /\ vault = "active"
  /\ nearExpiry
  /\ (RequireIdleTurn => ~turnBusy)
  /\ (RequireGasCheck => (gasChecked /\ gasOk))
  /\ vault' = "withdrawal_quoted"
  /\ frozeWithoutGas' = (frozeWithoutGas \/ ~gasOk)
  /\ withdrewWhileBusy' = (withdrewWhileBusy \/ turnBusy)
  /\ UNCHANGED <<balance, escrow, turnBusy, nearExpiry, gasOk, gasChecked>>

\* Confirm quoted withdrawal once gas is sufficient and escrow is clear.
ConfirmWithdraw ==
  /\ vault = "withdrawal_quoted"
  /\ gasOk
  /\ ~turnBusy
  /\ vault' = "withdrawn"
  /\ balance' = 0
  /\ UNCHANGED <<escrow, turnBusy, nearExpiry, gasOk, gasChecked, frozeWithoutGas, withdrewWhileBusy>>

\* Terminal idle states: withdrawn, or expired window cleanly deferred due to gas shortfall.
Done ==
  /\ ~turnBusy
  /\ escrow = 0
  /\ (vault = "withdrawn" \/ (vault = "active" /\ nearExpiry /\ gasChecked /\ ~gasOk))
  /\ UNCHANGED vars

Next ==
  \/ StartTurn
  \/ SettleTurn
  \/ EnterExpiryWindow
  \/ CheckGas
  \/ QuoteAutoWithdraw
  \/ ConfirmWithdraw
  \/ Done

Spec == Init /\ [][Next]_vars

\* --- Safety Invariants ---

NoGasShortfallFreeze ==
  ~frozeWithoutGas

NoWithdrawWhileTurnActive ==
  ~withdrewWhileBusy

NoActiveEscrowWhenWithdrawn ==
  vault = "withdrawn" => (escrow = 0 /\ ~turnBusy)
====
