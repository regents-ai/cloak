---- MODULE WalletSessionCoordinator ----
(***************************************************************************)
(* Regents Cloak Private Funds session coordinator state machine           *)
(* (app/Sources/RegentsCloak/ShieldedWallet.swift,                         *)
(*  windows/src-tauri/src/shielded_wallet.rs, ShieldedWalletView.tsx).     *)
(*                                                                         *)
(* Formally verifies session-generation, auth, forget, and Tor posture:    *)
(*   1. EnforceGenAfterAuth = TRUE:                                        *)
(*      Re-checks `showing /\ sessionGeneration == gen` after owner auth   *)
(*      (Touch ID / Windows Hello / Polkit) before dispatching any spend.  *)
(*   2. EnforceGenOnReadApply = TRUE:                                      *)
(*      Stale async reads/syncs from a prior network/generation NEVER      *)
(*      overwrite the active network's cached snapshot.                    *)
(*   3. EnforceVaultDeleteFirst = TRUE:                                    *)
(*      `forget()` deletes Keychain/vault secrets BEFORE wiping `.state2`  *)
(*      so Keychain errors never destroy local sync state with key kept.   *)
(*   4. EnforceTorPostureReset = TRUE:                                     *)
(*      `stopTor()` / `close()` always clears `.connected` Tor posture.    *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceGenAfterAuth,
  EnforceGenOnReadApply,
  EnforceVaultDeleteFirst,
  EnforceTorPostureReset

Networks == {"eth", "base"}
OptNetworks == {"none", "eth", "base"}
TorPostures == {"offline", "connected"}

VARIABLES
  showing,
  network,
  gen,
  torRunning,
  torPosture,
  vaultPresent,
  localStatePresent,
  snapshotNet,
  authGen,
  authNet,
  readGen,
  readNet,
  crossChainSpendViolation,
  staleReadOverwriteViolation,
  stateWipedVaultKeptViolation

vars == <<
  showing, network, gen, torRunning, torPosture, vaultPresent, localStatePresent,
  snapshotNet, authGen, authNet, readGen, readNet,
  crossChainSpendViolation, staleReadOverwriteViolation, stateWipedVaultKeptViolation
>>

TypeOK ==
  /\ showing \in BOOLEAN
  /\ network \in Networks
  /\ gen \in {1, 2}
  /\ torRunning \in BOOLEAN
  /\ torPosture \in TorPostures
  /\ vaultPresent \in BOOLEAN
  /\ localStatePresent \in BOOLEAN
  /\ snapshotNet \in OptNetworks
  /\ authGen \in {0, 1, 2}
  /\ authNet \in OptNetworks
  /\ readGen \in {0, 1, 2}
  /\ readNet \in OptNetworks
  /\ crossChainSpendViolation \in BOOLEAN
  /\ staleReadOverwriteViolation \in BOOLEAN
  /\ stateWipedVaultKeptViolation \in BOOLEAN

Init ==
  /\ showing = TRUE
  /\ network = "eth"
  /\ gen = 1
  /\ torRunning = TRUE
  /\ torPosture = "connected"
  /\ vaultPresent = TRUE
  /\ localStatePresent = TRUE
  /\ snapshotNet = "eth"
  /\ authGen = 0
  /\ authNet = "none"
  /\ readGen = 0
  /\ readNet = "none"
  /\ crossChainSpendViolation = FALSE
  /\ staleReadOverwriteViolation = FALSE
  /\ stateWipedVaultKeptViolation = FALSE

BeginAuthForSpend ==
  /\ showing
  /\ vaultPresent
  /\ authGen = 0
  /\ authGen' = gen
  /\ authNet' = network
  /\ UNCHANGED <<
       showing, network, gen, torRunning, torPosture, vaultPresent, localStatePresent,
       snapshotNet, readGen, readNet,
       crossChainSpendViolation, staleReadOverwriteViolation, stateWipedVaultKeptViolation
     >>

BeginAsyncRead ==
  /\ showing
  /\ vaultPresent
  /\ readGen = 0
  /\ readGen' = gen
  /\ readNet' = network
  /\ UNCHANGED <<
       showing, network, gen, torRunning, torPosture, vaultPresent, localStatePresent,
       snapshotNet, authGen, authNet,
       crossChainSpendViolation, staleReadOverwriteViolation, stateWipedVaultKeptViolation
     >>

SwitchNetworkToBase ==
  /\ showing
  /\ network = "eth"
  /\ gen = 1
  /\ network' = "base"
  /\ gen' = 2
  /\ snapshotNet' = "none"
  /\ UNCHANGED <<
       showing, torRunning, torPosture, vaultPresent, localStatePresent,
       authGen, authNet, readGen, readNet,
       crossChainSpendViolation, staleReadOverwriteViolation, stateWipedVaultKeptViolation
     >>

CompleteAuthAndDispatchSpend ==
  /\ authGen /= 0
  /\ (EnforceGenAfterAuth => (showing /\ authGen = gen))
  /\ authGen' = 0
  /\ authNet' = "none"
  /\ crossChainSpendViolation' = (crossChainSpendViolation \/ ~showing \/ authNet /= network)
  /\ UNCHANGED <<
       showing, network, gen, torRunning, torPosture, vaultPresent, localStatePresent,
       snapshotNet, readGen, readNet,
       staleReadOverwriteViolation, stateWipedVaultKeptViolation
     >>

CancelStaleAuth ==
  /\ authGen /= 0
  /\ (~showing \/ authGen /= gen)
  /\ EnforceGenAfterAuth
  /\ authGen' = 0
  /\ authNet' = "none"
  /\ UNCHANGED <<
       showing, network, gen, torRunning, torPosture, vaultPresent, localStatePresent,
       snapshotNet, readGen, readNet,
       crossChainSpendViolation, staleReadOverwriteViolation, stateWipedVaultKeptViolation
     >>

CompleteAsyncReadApply ==
  /\ readGen /= 0
  /\ (EnforceGenOnReadApply => (showing /\ readGen = gen))
  /\ readGen' = 0
  /\ readNet' = "none"
  /\ snapshotNet' = readNet
  /\ staleReadOverwriteViolation' = (staleReadOverwriteViolation \/ ~showing \/ readNet /= network)
  /\ UNCHANGED <<
       showing, network, gen, torRunning, torPosture, vaultPresent, localStatePresent,
       authGen, authNet, crossChainSpendViolation, stateWipedVaultKeptViolation
     >>

DropStaleAsyncRead ==
  /\ readGen /= 0
  /\ (~showing \/ readGen /= gen)
  /\ EnforceGenOnReadApply
  /\ readGen' = 0
  /\ readNet' = "none"
  /\ UNCHANGED <<
       showing, network, gen, torRunning, torPosture, vaultPresent, localStatePresent,
       snapshotNet, authGen, authNet,
       crossChainSpendViolation, staleReadOverwriteViolation, stateWipedVaultKeptViolation
     >>

ForgetSuccess ==
  /\ vaultPresent
  /\ localStatePresent
  /\ authGen = 0
  /\ readGen = 0
  /\ vaultPresent' = FALSE
  /\ localStatePresent' = FALSE
  /\ snapshotNet' = "none"
  /\ UNCHANGED <<
       showing, network, gen, torRunning, torPosture, authGen, authNet, readGen, readNet,
       crossChainSpendViolation, staleReadOverwriteViolation, stateWipedVaultKeptViolation
     >>

ForgetKeychainFailure ==
  /\ vaultPresent
  /\ localStatePresent
  /\ authGen = 0
  /\ readGen = 0
  /\ IF EnforceVaultDeleteFirst THEN
       UNCHANGED <<localStatePresent, stateWipedVaultKeptViolation>>
     ELSE
       /\ localStatePresent' = FALSE
       /\ stateWipedVaultKeptViolation' = TRUE
  /\ UNCHANGED <<
       showing, network, gen, torRunning, torPosture, vaultPresent, snapshotNet,
       authGen, authNet, readGen, readNet,
       crossChainSpendViolation, staleReadOverwriteViolation
     >>

StopTor ==
  /\ torRunning
  /\ torRunning' = FALSE
  /\ torPosture' = IF EnforceTorPostureReset THEN "offline" ELSE "connected"
  /\ UNCHANGED <<
       showing, network, gen, vaultPresent, localStatePresent, snapshotNet,
       authGen, authNet, readGen, readNet,
       crossChainSpendViolation, staleReadOverwriteViolation, stateWipedVaultKeptViolation
     >>

CloseWindow ==
  /\ showing
  /\ showing' = FALSE
  /\ torRunning' = FALSE
  /\ torPosture' = IF EnforceTorPostureReset THEN "offline" ELSE torPosture
  /\ snapshotNet' = "none"
  /\ UNCHANGED <<
       network, gen, vaultPresent, localStatePresent, authGen, authNet, readGen, readNet,
       crossChainSpendViolation, staleReadOverwriteViolation, stateWipedVaultKeptViolation
     >>

Idle ==
  /\ authGen = 0
  /\ readGen = 0
  /\ UNCHANGED vars

Next ==
  \/ BeginAuthForSpend
  \/ BeginAsyncRead
  \/ SwitchNetworkToBase
  \/ CompleteAuthAndDispatchSpend
  \/ CancelStaleAuth
  \/ CompleteAsyncReadApply
  \/ DropStaleAsyncRead
  \/ ForgetSuccess
  \/ ForgetKeychainFailure
  \/ StopTor
  \/ CloseWindow
  \/ Idle

Spec ==
  /\ Init
  /\ [][Next]_vars
  /\ WF_vars(CompleteAuthAndDispatchSpend \/ CancelStaleAuth)
  /\ WF_vars(CompleteAsyncReadApply \/ DropStaleAsyncRead)

NoCrossChainSpendAfterAuth == ~crossChainSpendViolation
NoStaleReadOverwrite == ~staleReadOverwriteViolation
NoStateWipeWithoutVaultDelete ==
  ~stateWipedVaultKeptViolation /\ (~localStatePresent => ~vaultPresent)
NoConnectedTorPostureWhenStopped ==
  (~torRunning => torPosture /= "connected")

InFlightAuthSettles == [](authGen /= 0 => <>(authGen = 0))
InFlightReadSettles == [](readGen /= 0 => <>(readGen = 0))
====
