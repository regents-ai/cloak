---- MODULE TaskmarketSupervisionGate ----
(***************************************************************************)
(* Regents Cloak Taskmarket SecurityProfile, Pause Earning, Withdrawal Pin *)
(* Verification & Vault Wallet Non-Overwrite Gate (ISM-6 + ISM-7 + ISM-10).*)
(*                                                                         *)
(* Planted-bug failure modes captured:                                     *)
(*   1. EnforceProfileAllOps = FALSE (Bug 23/30):                          *)
(*      resume_operation or MCP running under localOnly/anonCloud or       *)
(*      without Tor when requireTor=TRUE breaks                            *)
(*      ProfileFailClosedAcrossAllOps.                                     *)
(*   2. EnforcePausedBlocksNewCommitments = FALSE (Bug 28):                *)
(*      Allowing new Claim/Create while paused=TRUE breaks                 *)
(*      PausedBlocksNewCommitmentsOnly.                                    *)
(*   3. EnforceServerVerifiedPin = FALSE (Bug 21):                         *)
(*      Signing Withdraw using local self-comparison instead of a fresh    *)
(*      server GET /wallet/withdrawal-address read breaks                  *)
(*      WithdrawalPinServerVerifiedBeforeSign.                             *)
(*   4. EnforceNonDestructiveWalletCreate = FALSE (Bug 29.5):              *)
(*      create_dedicated_wallet overwriting an existing sealed wallet      *)
(*      breaks NoOverwriteExistingSealedWallet.                            *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  EnforceProfileAllOps,
  EnforcePausedBlocksNewCommitments,
  EnforceServerVerifiedPin,
  EnforceNonDestructiveWalletCreate

Profiles == {"localOnly", "anonCloud", "privateCloud"}

VARIABLES
  profile,
  requireTor,
  torReady,
  paused,
  walletSealed,
  localPinSet,
  serverPinVerified,
  profileLeakBug,
  pausedCommitBug,
  unverifiedWithdrawBug,
  walletOverwriteBug

vars == <<
  profile, requireTor, torReady, paused, walletSealed, localPinSet,
  serverPinVerified, profileLeakBug, pausedCommitBug,
  unverifiedWithdrawBug, walletOverwriteBug
>>

TypeOK ==
  /\ profile \in Profiles
  /\ requireTor \in BOOLEAN
  /\ torReady \in BOOLEAN
  /\ paused \in BOOLEAN
  /\ walletSealed \in BOOLEAN
  /\ localPinSet \in BOOLEAN
  /\ serverPinVerified \in BOOLEAN
  /\ profileLeakBug \in BOOLEAN
  /\ pausedCommitBug \in BOOLEAN
  /\ unverifiedWithdrawBug \in BOOLEAN
  /\ walletOverwriteBug \in BOOLEAN

Init ==
  /\ profile = "localOnly"
  /\ requireTor = FALSE
  /\ torReady = FALSE
  /\ paused = FALSE
  /\ walletSealed = FALSE
  /\ localPinSet = FALSE
  /\ serverPinVerified = FALSE
  /\ profileLeakBug = FALSE
  /\ pausedCommitBug = FALSE
  /\ unverifiedWithdrawBug = FALSE
  /\ walletOverwriteBug = FALSE

GateOpen ==
  /\ profile = "privateCloud"
  /\ (~requireTor \/ torReady)

SetProfile(p) ==
  /\ p \in Profiles
  /\ p /= profile
  /\ profile' = p
  /\ serverPinVerified' = FALSE
  /\ UNCHANGED <<requireTor, torReady, paused, walletSealed, localPinSet, profileLeakBug, pausedCommitBug, unverifiedWithdrawBug, walletOverwriteBug>>

ToggleTorPolicy ==
  /\ requireTor' = ~requireTor
  /\ UNCHANGED <<profile, torReady, paused, walletSealed, localPinSet, serverPinVerified, profileLeakBug, pausedCommitBug, unverifiedWithdrawBug, walletOverwriteBug>>

ToggleTorReady ==
  /\ torReady' = ~torReady
  /\ UNCHANGED <<profile, requireTor, paused, walletSealed, localPinSet, serverPinVerified, profileLeakBug, pausedCommitBug, unverifiedWithdrawBug, walletOverwriteBug>>

TogglePaused ==
  /\ paused' = ~paused
  /\ UNCHANGED <<profile, requireTor, torReady, walletSealed, localPinSet, serverPinVerified, profileLeakBug, pausedCommitBug, unverifiedWithdrawBug, walletOverwriteBug>>

CreateWallet ==
  /\ (EnforceNonDestructiveWalletCreate => ~walletSealed)
  /\ walletOverwriteBug' = (walletOverwriteBug \/ walletSealed)
  /\ walletSealed' = TRUE
  /\ UNCHANGED <<profile, requireTor, torReady, paused, localPinSet, serverPinVerified, profileLeakBug, pausedCommitBug, unverifiedWithdrawBug>>

PinLocalWithdrawal ==
  /\ localPinSet' = TRUE
  /\ serverPinVerified' = FALSE
  /\ UNCHANGED <<profile, requireTor, torReady, paused, walletSealed, profileLeakBug, pausedCommitBug, unverifiedWithdrawBug, walletOverwriteBug>>

VerifyWithdrawalAgainstServer ==
  /\ GateOpen
  /\ localPinSet
  /\ serverPinVerified' = TRUE
  /\ UNCHANGED <<profile, requireTor, torReady, paused, walletSealed, localPinSet, profileLeakBug, pausedCommitBug, unverifiedWithdrawBug, walletOverwriteBug>>

\* New commitment (Claim / CreateTask) must honor GateOpen AND ~paused.
ExecuteNewCommitment ==
  /\ walletSealed
  /\ GateOpen
  /\ (EnforcePausedBlocksNewCommitments => ~paused)
  /\ pausedCommitBug' = (pausedCommitBug \/ paused)
  /\ UNCHANGED <<profile, requireTor, torReady, paused, walletSealed, localPinSet, serverPinVerified, profileLeakBug, unverifiedWithdrawBug, walletOverwriteBug>>

\* Resume / Reconcile / Submit / Settle allowed even when paused=TRUE, but MUST honor GateOpen.
ResumeOrFinishExisting ==
  /\ walletSealed
  /\ (EnforceProfileAllOps => GateOpen)
  /\ profileLeakBug' = (profileLeakBug \/ ~GateOpen)
  /\ UNCHANGED <<profile, requireTor, torReady, paused, walletSealed, localPinSet, serverPinVerified, pausedCommitBug, unverifiedWithdrawBug, walletOverwriteBug>>

\* Withdraw requires GateOpen + localPinSet + fresh server verification.
ExecuteWithdraw ==
  /\ walletSealed
  /\ GateOpen
  /\ localPinSet
  /\ (EnforceServerVerifiedPin => serverPinVerified)
  /\ unverifiedWithdrawBug' = (unverifiedWithdrawBug \/ ~serverPinVerified)
  /\ UNCHANGED <<profile, requireTor, torReady, paused, walletSealed, localPinSet, serverPinVerified, profileLeakBug, pausedCommitBug, walletOverwriteBug>>

Next ==
  \/ \E p \in Profiles : SetProfile(p)
  \/ ToggleTorPolicy
  \/ ToggleTorReady
  \/ TogglePaused
  \/ CreateWallet
  \/ PinLocalWithdrawal
  \/ VerifyWithdrawalAgainstServer
  \/ ExecuteNewCommitment
  \/ ResumeOrFinishExisting
  \/ ExecuteWithdraw

Spec == Init /\ [][Next]_vars

\* --- Safety Invariants ---

ProfileFailClosedAcrossAllOps ==
  ~profileLeakBug

PausedBlocksNewCommitmentsOnly ==
  ~pausedCommitBug

WithdrawalPinServerVerifiedBeforeSign ==
  ~unverifiedWithdrawBug

NoOverwriteExistingSealedWallet ==
  ~walletOverwriteBug
====
