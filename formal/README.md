# Regents Cloak Formal State-Machine & Policy Checks (`Everystate` + `OpenShell Z3`)

Bounded TLA+ specifications (safety invariants and temporal liveness properties) and
JSONL trace-conformance fixtures for Regents Cloak’s money, key, privacy, isolation,
and filesystem state machines, checked with
[Everystate](https://github.com/mattzcarey/everystate) (`everystate@0.4.4`, MIT, native Rust, zero JVM),
paired with OpenShell Z3 SMT policy containment checks (`openshell-prover`).

> **Scope honesty (`spec A19`):** Bounded TLA+ model checking and Z3 SMT policy checks
> verify the stated safety invariants and temporal liveness properties inside each
> specification’s stated bounds and check recorded traces against those models. They are
> verified in `formal/` during development/CI, not executed inside the desktop apps at
> runtime, and do **not** prove the entire Swift/Rust/Linux implementation bug-free or
> replace an independent security audit.

## State-Machine Models (`Everystate TLA+` — 57 configs across 13 models)

| Model | Code mapped | Invariants & liveness checked | Planted-bug configs |
| --- | --- | --- | --- |
| `ModeIsolation.tla` | `Conversation.swift`, `LocalContext.swift` | `ModeLockedAfterFirstTurn`, `NoLocalAccessToCloud` | `ModeIsolationUnsafeLeak`, `ModeIsolationUnsafeSwitch` |
| `CloakDoorFailClosed.tla` | `CloakDoor/Door.swift`, `PrivacyShield.swift` | `NoSecretLeakOrSpend`, `NoRawFallbackOnRewriterError`, `NeuralPiiFailClosed`, `NoAliasRestoreInToolArgs` | `CloakDoorUnsafeFallback`, `CloakDoorUnsafeNeuralPii`, `CloakDoorUnsafeToolAlias` |
| `ZkApiExpiryGuard.tla` | `CloakChat/ExpiryGuard.swift`, `Payer.swift` | `NoGasShortfallFreeze`, `NoWithdrawWhileTurnActive`, `NoActiveEscrowWhenWithdrawn` | `ZkApiExpiryGuardUnsafeGas`, `ZkApiExpiryGuardUnsafeBusy` |
| `TempoChannel.tla` | `guest/sender`, `mpp 0.20.0` | `WithinDeposit`, `SingleSettlement`, `GracePeriodRespected`, `NoSpendAfterClose` | `TempoChannelUnsafeGrace`, `TempoChannelUnsafeSpend` |
| `SessionHistoryIsolation.tla` | `guest/runner`, `cloak-session-guard.ts` | `NoRawSecretInSessionStore`, `NoEncodedRedactionBypass` | `SessionHistoryUnsafeDiskWrite`, `SessionHistoryUnsafeToolRead` |
| `GuestFilesystemIsolation.tla` | `reference/wrapper/sandbox`, `guest/image/init`, `guest/runner/main.go` | `WrapperReadOnlyPreserved`, `PayDiskIsolatedFromSandbox`, `NoSymlinkEscapeToProtectedPath` | `GuestFilesystemUnsafeWrapper`, `GuestFilesystemUnsafePaydisk`, `GuestFilesystemUnsafeSymlink` |
| `SpendLedger.tla` | `CloakChat/SpendGuard.swift`, `CloakDoor/Door.swift` | `NoSpendPastDailyCap`, `NoSpendWhileCorrupt`, `NoPostDispatchReleaseBypass`, `NoDoubleChargeOnIdempotencyReplay`; liveness `EveryReservationTerminates`, `CorruptLedgerRecoverable` | `SpendLedgerUnsafeClockRollback`, `SpendLedgerUnsafeCorruptReset`, `SpendLedgerUnsafePostDispatchRelease`, `SpendLedgerUnsafeLivenessStuck` (`exit=13`) |
| `ArcBridgeJournal.tla` | `CloakChat/ArcWallet.swift`, `CrossRailBridge.swift`, `RegentsCloak/ArcMode.swift` | `NoDoubleClaim`, `NoLostPendingBurnOnCorruptJournal`, `NoLostPendingBurnOnOverflow`, `NoMintWithoutReadyAttestation`; liveness `PersistedBurnEventuallyClaimed` | `ArcBridgeUnsafeCorruptDrop`, `ArcBridgeUnsafeOverflowEvict`, `ArcBridgeUnsafeUnreadyMint`, `ArcBridgeUnsafeDoubleClaim`, `ArcBridgeUnsafeLivenessStuck` (`exit=13`) |
| `SecurityProfileGate.tla` | `CloakChat/SecurityProfile.swift`, `CloakSupervisor/Supervisor.swift`, `DirectSender.swift`, `AppDelegate+Launch.swift` | `NoNewCloudStartUnderLocalOnly`, `NoDirectCloudOutsidePrivateCloud`; liveness `LocalOnlyEventuallyStopsCloud`, `NonPrivateEventuallyStopsDirectSender` | `SecurityProfileUnsafeVerifyBypass`, `SecurityProfileUnsafeDirectBypass`, `SecurityProfileUnsafePreparedRace`, `SecurityProfileUnsafeDowngradeStuck` (`exit=13`) |
| `ShieldedWallet.tla` | `wallet/engine/src/{session,chain,state}.rs`, `ShieldedWallet.swift`, `ShieldedWalletActionSheet.swift` | `NoDoubleBroadcastPerQuote`, `NoBroadcastWhenFeeChanged`, `NoBroadcastWithoutFullSimulation`, `NoBroadcastWhenViewOnlyOrOffline`, `NoBroadcastOnDamagedState`, `NoLeakedPendingOpsOnFailure`; liveness `ActiveActionEventuallyCompletes` | `ShieldedWalletUnsafeDoubleSend`, `ShieldedWalletUnsafeFeeDrift`, `ShieldedWalletUnsafeTruncatedSim`, `ShieldedWalletUnsafeViewOnlyOrOffline`, `ShieldedWalletUnsafeLeakedOps` |
| `KeychainKeySafety.tla` | `CloakControl/KeychainStore.swift`, `ConversationStore.swift`, `ShieldedWalletVault.swift` | `NoOverwriteOfExistingKey`, `NoKeyMintOverSealedData`, `NoLegacyKeychainTouchInIsolatedDev`; liveness `KeyLookupEventuallyResolves` | `KeychainKeyUnsafeOverwrite`, `KeychainKeyUnsafeMintOverSealed`, `KeychainKeyUnsafeDevLegacyTouch` |
| `ShieldedWalletBroadcast.tla` | `wallet/engine/src/{broadcast,artifacts,session}.rs`, `CloakChat/ShieldedWalletPhase1Core.swift` | `NoDoublePaymentOnBroadcasterRetry`, `BroadcasterFeeCapRespected`, `NoClearnetLeakUnderTorPolicy`, `NoUnverifiedArtifactInProver`; liveness `BroadcastAttemptEventuallyResolves` | `ShieldedWalletBroadcastUnsafeDoublePay`, `ShieldedWalletBroadcastUnsafeFeeCap`, `ShieldedWalletBroadcastUnsafeClearnetLeak`, `ShieldedWalletBroadcastUnsafeArtifact` |
| `ShieldedWalletPhase3SwapAndAIFund.tla` | `wallet/engine/src/{phase3_swap_ai,keys,state,session}.rs`, `CloakChat/{ShieldedWalletMultiChain,ShieldedWalletPrivateAIFund}.swift` | `NoReplayOrTamperedQuoteExecution`, `NoEphemeralReuseOrEOALinkage`, `NoExecutionOnStaleOracleOrExcessSlippage`, `NoClearnetSwapOrAIFundUnderAnon`, `NoEphemeralSweepToMainEOA`; liveness `Phase3QuoteEventuallyResolves` | `ShieldedWalletPhase3UnsafeReplay`, `ShieldedWalletPhase3UnsafeEphemeral`, `ShieldedWalletPhase3UnsafeStaleOracle`, `ShieldedWalletPhase3UnsafeAnonClearnet`, `ShieldedWalletPhase3UnsafeSweepToMainEOA` |
| `ShieldedWalletLeanPcs.tla` | `wallet/lean-interop/src/{spec_profile,derivation,clear_sign,prover,verifier,aggregator}.rs`, `wallet/engine/src/lean_pcs.rs` | `NoUnboundOrMutatedReviewApproval`, `NoUnverifiedAggregateTrustedAsFinal`, `NoSpecOrHidingModeViolation`, `NoWitnessOrClearnetLeakAcrossInventory`, `NoStatefulKeyReuseOrIncompleteRecoverySpend`; liveness `LeanPcsSubmissionEventuallyResolves` | `ShieldedWalletLeanPcsUnsafeUnboundReview`, `ShieldedWalletLeanPcsUnsafeTrustAck`, `ShieldedWalletLeanPcsUnsafeNonZkRealWitness`, `ShieldedWalletLeanPcsUnsafeClearnetMidFlight`, `ShieldedWalletLeanPcsUnsafeStatefulKeyReuse` |

See [`formal/STATUS.md`](STATUS.md), [`formal/TRUST.md`](TRUST.md), and [`formal/CLAIMS.json`](CLAIMS.json) for the `Plonky3-lean`-style evidence boundary manifest separating bounded TLA+ wallet lifecycle models from upstream cryptographic proofs and binary verification.

## Containment Policies (`OpenShell Z3`)

Checked with `openshell-prover` across two complementary boundary policies (mapping design boundaries from `guest/image/init`, `guest/runner/main.go`, and `reference/wrapper/sandbox`):

- **Pi guest boundary (`cloak-guest-boundary.yaml`):**
  - Verified (`exit=0`, `within_boundary`): `cloak-guest-candidate-valid.yaml`
  - Verified rejections (`exit=1`, `exceeds_boundary`): `cloak-guest-candidate-unsafe-egress.yaml` (`network`), `cloak-guest-candidate-unsafe-l4-exfil.yaml` (`network`), `cloak-guest-candidate-unsafe-root.yaml` (`process`)
- **Read-only wrapper/helper boundary (`cloak-guest-readonly-boundary.yaml`, `read_write: []`, `landlock: hard_requirement`):**
  - Verified rejections (`exit=1`, `exceeds_boundary`, `filesystem`): `cloak-guest-candidate-unsafe-fs-wrapper.yaml` (`/opt/cloak/wrapper`), `cloak-guest-candidate-unsafe-fs-paydisk.yaml` (`/var/lib/cloak-pay`)
  - *Why a separate read-only boundary:* `openshell-prover` conservatively rejects unmapped write comparisons whenever a boundary grants non-empty `read_write` paths (`unresolved_filesystem_path`) because it does not model image-specific symlink layouts. `cloak-guest-readonly-boundary.yaml` proves filesystem write denial in Z3 without symlink ambiguity, while `GuestFilesystemIsolation.tla` models writable `/workspace` + `/tmp` with symlink canonicalization.

## Run

```sh
./formal/check.sh --require-prover
```
