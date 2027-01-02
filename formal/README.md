# Regents Cloak Formal State-Machine & Policy Checks (`Everystate` + `OpenShell Z3`)

For `0.12.0-beta.10`, these models describe the expected state changes. An installed run still needs to show
that stopping a task keeps its draft and that restarting during a payment does not repeat the request.
The [Quill guide](../docs/quill.md) covers the separate offline forecast walkthrough.
The [desktop runbook](../docs/dev-runbook.md) covers the Mac update, download cancellation and relaunch checks.

**Synchronized 3-OS 0.11.5 (Stable + Beta) line (2026-12-16).** Unified `reference/formal-catalog.json` reports **50 Everystate TLA+ models (233 configs)**, **6 decisive OpenShell Z3 containment checks**, and **13 Lean 4 `CloakPPv2` theorems** (`196` trace checks) across macOS, Windows, and Linux Trust & Proofs surfaces. Formal checks verify modeled invariants in CI and do not substitute for desktop clean-installer verification or an external security audit.

**Mac 0.11.0 Beta · pending.** The model suite is unchanged. Verify the task, network and copy feedback in the app separately.

**Windows and Linux 0.11.0-beta.1 · pending.** Verify draft recovery and the destination shown in Chat on each platform. The formal models do not exercise the desktop interface.

**Mac 0.10.10 (919).** The model suite is unchanged. Check Taskmarket lookup recovery and model reimport separately in the app. A passing suite does not establish that a packaged app has been notarized or offered through the correct update feed.

Bounded TLA+ specifications (safety invariants and temporal liveness properties) and
JSONL trace-conformance fixtures for Regents Cloak’s money, key, privacy, isolation,
and filesystem state machines, checked with
[Everystate](https://github.com/mattzcarey/everystate) (`everystate@0.4.4`, MIT, native Rust, zero JVM),
paired with OpenShell Z3 SMT policy containment checks (`openshell-prover`).

> **Scope (`spec A19`, 2026-12-11)** — The release snapshot covered Mac 0.10.8 and Windows and Linux 0.10.7. See [current desktop releases](../README.md#install).
> Bounded TLA+ model checking, Lean 4 protocol models, and Z3 SMT policy checks
> verify the stated safety invariants and temporal liveness properties inside each
> specification’s stated bounds and check recorded traces against those models. They are
> verified in `formal/` during development/CI (alongside `scripts/check_budgets.py`,
> `scripts/bench_memory.py --smoke`, and `scripts/verify_prod_exclusion.py`), not executed
> inside the desktop apps at runtime, and do **not** prove the entire Swift/Rust/Linux
> implementation bug-free or replace an independent third-party security audit.
> Cloak Private Funds (Privacy Pools v2 delivered via on-demand Apple-notarized Pack 3
> `anon_funds_ppv2`) still awaits live funded Sepolia/Base dry runs, physical USB
> Ledger/Trezor verification, and external audit; full RAILGUN flows and
> PQ-Frames/LeanPCS prototypes remain dev-gated (`-DCLOAK_SHIELDED_WALLET_DEV`, `0` symbols
> in production `Cloak.app`).

## State-Machine Models (`Everystate TLA+` — 233 configs across 50 models + 13 Lean 4 theorems)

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
| `SurplusPaymentAndPrivacy.tla` | `CloakChat/{Surplus,SurplusWallet}.swift`, `core/crates/cloak-core/src/surplus.rs`, `guest/sender/src/lib.rs` | `NoSurplusOutsidePrivateCloud`, `NoZdrSilentDowngrade`, `NoDoubleSignWhileUncertain`, `NeverExceedsTurnSpendCap`, `Permit2UptoRequiresAllowance` | `SurplusUnsafeZdrDowngrade`, `SurplusUnsafeDoubleNonce`, `SurplusUnsafeSpendCap` |
| `ShieldedWalletHardwareCustody.tla` | `wallet/engine/src/hardware.rs`, `CloakChat/ShieldedWalletHardwareCustody.swift`, `windows/src-tauri/src/shielded_hw.rs` | `NoBluetoothOrWirelessDerivation`, `NoUnsafeFirmwareOrAppDerivation`, `NoUnverifiedSignatureDerivation`, `NoUndisclosedOrUnwrappedKeyPersistence`; liveness `HardwareDerivationEventuallyResolves` | `ShieldedWalletHardwareUnsafeBluetooth`, `ShieldedWalletHardwareUnsafeVersion`, `ShieldedWalletHardwareUnsafeSignature`, `ShieldedWalletHardwareUnsafeDisclosure` |
| `PrivacyPoolsV2Lifecycle.tla` | `wallet/engine/src/{privacy_pools,privacy_pools_lifecycle,privacy_pools_live,privacy_pools_tx}.rs`, `wallet/privacy-pools-worker` | `NoProvingWithMismatchedVerifier`, `NoSpendOfPendingAspNote`, `NoSubmitWithExpiredQuoteOrStaleAspRoot`, `NoSilentSelfRelayOrRagequitFallback`, `NoDoubleSpendAfterTimeoutOrCrash`; liveness `InFlightOpEventuallyReconciles` | `PrivacyPoolsV2UnsafeVerifier`, `PrivacyPoolsV2UnsafeAspPending`, `PrivacyPoolsV2UnsafeStaleQuoteAsp`, `PrivacyPoolsV2UnsafeSilentFallback`, `PrivacyPoolsV2UnsafeDoubleSpend` |
| `RegentsAccountLink.tla` | `core/crates/cloak-core/src/regents_account.rs`, `CloakChat/RegentsAccount.swift`, `windows/src-tauri/src/regents_account.rs` | `NoNetworkInRestrictedProfiles`, `NoReplayOrExpiredApproval`, `DisconnectClearsLocalToken`, `StrictCustodyIsolation`; liveness `PendingChallengeEventuallyResolves` | `RegentsAccountUnsafeProfileLeak`, `RegentsAccountUnsafeReplay`, `RegentsAccountUnsafeDisconnect`, `RegentsAccountUnsafeCustodyLeak` |
| `PqFramesAccountLifecycle.tla` | `wallet/engine/src/{pq_frames,lean_sphincs,frames_account}.rs`, `CloakChat/ShieldedWalletPqFrames.swift` | `NoSigningWithMismatchedProfileOrVersion`, `FullIntentApprovalCoversAllFrames`, `NoFalseSuccessOnPartialFrameRevert`, `NoDoubleSubmitOrSilentIntentMutation`, `NoClearnetBrokerBypass`; liveness `PendingFramesOpEventuallyReconciles` | `PqFramesUnsafeProfileVersion`, `PqFramesUnsafeIntentApproval`, `PqFramesUnsafePartialRevert`, `PqFramesUnsafeDoubleSubmit`, `PqFramesUnsafeClearnetBypass` |
| `ShieldedWalletLeanPcs.tla` | `wallet/lean-interop/src/{spec_profile,derivation,clear_sign,prover,verifier,aggregator,daisugi_rlp}.rs`, `wallet/engine/src/{lean_pcs,privacy_rail}.rs` | `NoUnboundOrMutatedReviewApproval`, `NoUnverifiedAggregateTrustedAsFinal`, `NoSpecOrHidingModeViolation`, `NoWitnessOrClearnetLeakAcrossInventory`, `NoStatefulKeyReuseOrIncompleteRecoverySpend`; liveness `LeanPcsSubmissionEventuallyResolves` | `ShieldedWalletLeanPcsUnsafeUnboundReview`, `ShieldedWalletLeanPcsUnsafeTrustAck`, `ShieldedWalletLeanPcsUnsafeNonZkRealWitness`, `ShieldedWalletLeanPcsUnsafeClearnetMidFlight`, `ShieldedWalletLeanPcsUnsafeStatefulKeyReuse` |
| `TaskmarketOpPaymentIntent.tla` | `core/crates/cloak-core/src/{taskmarket,spend_guard}.rs` | `NoDoubleCharge`, `NoPrematureSpendRelease`, `NoTerminalReentry`, `NoFalseIndexedOn202`; liveness `EveryPendingOpReconciles` | `TaskmarketOpUnsafeReentry`, `TaskmarketOpUnsafe409Release`, `TaskmarketOpUnsafe202Indexed`, `TaskmarketOpUnsafeReconcileTrap` (`exit=13`) |
| `TaskmarketArtifactUpload.tla` | `core/crates/cloak-core/src/taskmarket.rs` | `ApprovedBytesMatchSubmitted`, `NonEmptySubmitBodyAcrossOps`, `NoSilentBinaryClean`, `NoExpiredR2Submit` | `TaskmarketArtifactUnsafeEmptyBody`, `TaskmarketArtifactUnsafeBinaryClean`, `TaskmarketArtifactUnsafeExpiredR2`, `TaskmarketArtifactUnsafeHashDrift` |
| `TaskmarketEventCursor.tla` | `core/crates/cloak-core/src/taskmarket.rs` | `ChainWalletScopedCursor`, `NoLostEventsOnCrash`, `BoundedEventAndNotificationState` | `TaskmarketEventUnsafeCrossChain`, `TaskmarketEventUnsafeEarlyAdvance`, `TaskmarketEventUnsafeUnbounded` |
| `TaskmarketSupervisionGate.tla` | `core/crates/cloak-core/src/taskmarket.rs`, `cloak-ffi/src/dispatch.rs`, `windows/src-tauri/src/lib.rs`, `LocalWorkWorkspaceView.swift`, `LocalWorkView.tsx` | `ProfileFailClosedAcrossAllOps`, `PausedBlocksNewCommitmentsOnly`, `WithdrawalPinServerVerifiedBeforeSign`, `NoOverwriteExistingSealedWallet` | `TaskmarketGateUnsafeResumeBypass`, `TaskmarketGateUnsafePausedBypass`, `TaskmarketGateUnsafeSelfVerifyPin`, `TaskmarketGateUnsafeWalletOverwrite` |
| `TaskmarketExecutionAndGuardrails.tla` | `core/crates/cloak-core/src/taskmarket.rs` | Post-dispatch ambiguity lock, paused/pin/fee & Margin Guard invariants, HTTP 402 resume liveness | See `formal/check.py` |
| `ZcashWalletLifecycle.tla` | `CloakChat/ZcashWalletEngine.swift`, `RegentsCloak/ZcashWallet.swift`, `windows/src-tauri/src/zcash_wallet.rs` | `SingleSqlcipherWorker`, `BroadcastErrorPreservesOutcomeUnknown`, `LockedNeverRevertsToReady` | `ZcashWalletUnsafeDualWorker`, `ZcashWalletUnsafeOutcomeDrop`, `ZcashWalletUnsafeLockRevert`, `EmergencyLockdownUnsafeZcashLeak` |
| `ShieldedGrantLedger.tla` | `core/crates/cloak-core/src/spend_guard.rs`, `CloakDoor` | `NoBudgetOverspend`, `NoActiveReservationEvicted`, `CrashPreservesHoldAsOutcomeUnknown`, `HostGuardrailEnforcedBeforeReserve` | `ShieldedGrantUnsafeRaceOverspend`, `ShieldedGrantUnsafeEvictActive`, `ShieldedGrantUnsafeCrashDrop`, `ShieldedGrantUnsafeGuardBypass` |
| `EphemeralAllocationAndAck.tla` | `wallet/engine/src/session.rs`, `PrivateWalletDepositBridge.swift` | `NoPhantomFundedVault`, `NoSubmitWithStaleRiskAck`, `CeremonyFailClosedAndGenMatch` | `EphemeralUnsafePhantomFunded`, `EphemeralUnsafeStaleRiskAck`, `EphemeralUnsafeFailOpenCeremony` |
| `AgentHomeAuthority.tla` | `core/crates/cloak-core/src/agent_home.rs`, `PermissionCenter.swift`, `LocalContextAPI.swift` | `NoHardBlockedScopeGranted`, `NoAgentSelfEscalation`, `ChildGrantNeverWidensParent`, `NoClearnetUnderLocalOrAnon` | `AgentHomeUnsafeHardBlockGrant`, `AgentHomeUnsafeSelfEscalation`, `AgentHomeUnsafeChildWidening`, `AgentHomeUnsafeClearnetBypass` |
| `AgentHomeProposalAndHandoff.tla` | `core/crates/cloak-core/src/agent_home.rs`, `PersonalAgentHome.swift` | `NoCommitOnStalePolicyEpoch`, `NoDeliveryOfTamperedHandoff`, `NoFalseStoppedWithoutConfirm` | `AgentHomeUnsafeEpochDrift`, `AgentHomeUnsafeTamperedHandoff`, `AgentHomeUnsafeLieStopped` |
| `PoidhReadAndIsolation.tla` | `CloakChat/{PoidhStore,Conversation}.swift`, `PoidhWorkspaceView.swift` | `NoLocalContextLeakToIsolatedDraft`, `NoStaleReadOverwrite`, `NoUnavailableDetailDraftingResurrection`, `NoClearnetOpenWithoutConfirm` | `PoidhUnsafeContextLeak`, `PoidhUnsafeStaleRead`, `PoidhUnsafeDraftResurrect`, `PoidhUnsafeDirectLink` |
| `PoidhTxIntentAndSupervision.tla` | `core/crates/cloak-core/src/poidh/{tx,mcp}.rs`, `CloakChat/PoidhStore.swift` | `NoSignWithoutHumanAndIntentMatch`, `NoDoubleDispatchOrReSign`, `NoTerminalStateRegression`, `NoMcpAutoSigning`; liveness `DispatchedOpEventuallyTerminates` | `PoidhTxUnsafeUnboundSign`, `PoidhTxUnsafeDoubleDispatch`, `PoidhTxUnsafeTerminalRegression`, `PoidhTxUnsafeMcpAutoSign` |
| `PoidhVoteAndAcceptance.tla` | `core/crates/cloak-core/src/poidh/{rpc,tx}.rs`, `PoidhWorkspaceView.swift` | `NoDirectAcceptWithExternalContributor`, `NoResolveBeforeDeadline`, `NoDoubleVoteSameRound`, `NoPayoutWithoutExplicitWithdraw`; liveness `ActiveVoteEventuallyResolves`, `PendingWithdrawalEventuallyWithdrawable` | `PoidhVoteUnsafeDirectAccept`, `PoidhVoteUnsafeEarlyResolve`, `PoidhVoteUnsafeDoubleVote`, `PoidhVoteUnsafeSilentPushPayout` |
| Additional 17 runtime/provider/audit models | `RuntimePackLifecycle`, `WalletSessionCoordinator`, `PrivacyPoolsWorkerAndReconcile`, `WalletEnginePersistenceAndRetry`, `DarkbloomAndSglQoS`, `MemoryGovernorAndKvCache`, `ParallelDownloadLifecycle`, `OrbioOAuthAndPrivateText`, `OpenGradientOhttpAndX402`, `EmergencyLockdownPropagation`, `McpFirewallAndBudgetGrants`, `CircleGatewayAndTempoPersistence`, `MultiWindowHudAndHibernation`, `MacOsModelDownloadAndDirectSender`, `PhoneCompanionBrokerAndLock`, `ChatTurnAndDraftLifecycle`, `YukonPublishFSM` | Full safety invariants, temporal liveness, and planted-bug checks (see `formal/STATUS.md` & `formal/check.py` for the complete 50-model / 233-config inventory) | Checked on every `./formal/check.sh` run |

See [`formal/STATUS.md`](STATUS.md), [`formal/TRUST.md`](TRUST.md), and [`formal/CLAIMS.json`](CLAIMS.json) for the four-layer evidence breakdown, Trusted Computing Base assumptions, and machine-readable claim manifest.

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
