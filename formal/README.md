# Regents Cloak Formal State-Machine Checks (`Everystate`)

Bounded TLA+ specifications and JSONL trace-conformance fixtures for Regents Cloak’s
core privacy, isolation, and payment state machines, checked with
[Everystate](https://github.com/mattzcarey/everystate) (`everystate@0.4.4`, MIT, native Rust, zero JVM).

> **Scope honesty (`spec A19`):** Bounded TLA+ model checking verifies the stated
> safety invariants inside each specification’s stated bounds and checks recorded
> traces against those models. It does **not** prove the entire Swift/Rust/Linux
> implementation bug-free or replace an independent security audit.

## Models

| Model | Code mapped | Invariants checked | Planted-bug configs |
| --- | --- | --- | --- |
| `ModeIsolation.tla` | `Conversation.swift`, `LocalContext.swift` | `ModeLockedAfterFirstTurn`, `NoLocalAccessToCloud` | `ModeIsolationUnsafeLeak`, `ModeIsolationUnsafeSwitch` |
| `CloakDoorFailClosed.tla` | `CloakDoor/Door.swift`, `PrivacyShield.swift` | `NoSecretLeakOrSpend`, `NoRawFallbackOnRewriterError`, `NeuralPiiFailClosed`, `NoAliasRestoreInToolArgs` | `CloakDoorUnsafeFallback`, `CloakDoorUnsafeNeuralPii`, `CloakDoorUnsafeToolAlias` |
| `ZkApiExpiryGuard.tla` | `CloakChat/ExpiryGuard.swift`, `Payer.swift` | `NoGasShortfallFreeze`, `NoWithdrawWhileTurnActive`, `NoActiveEscrowWhenWithdrawn` | `ZkApiExpiryGuardUnsafeGas`, `ZkApiExpiryGuardUnsafeBusy` |
| `TempoChannel.tla` | `guest/sender`, `mpp 0.20.0` | `WithinDeposit`, `SingleSettlement`, `GracePeriodRespected`, `NoSpendAfterClose` | `TempoChannelUnsafeGrace`, `TempoChannelUnsafeSpend` |
| `SessionHistoryIsolation.tla` | `guest/runner`, `cloak-session-guard.ts` | `NoRawSecretInSessionStore`, `NoEncodedRedactionBypass` | `SessionHistoryUnsafeDiskWrite`, `SessionHistoryUnsafeToolRead` |

## Containment Policies (`OpenShell Z3`)

Checked with `openshell-prover` against `formal/policies/cloak-guest-boundary.yaml` (mapping design boundaries from `guest/image/init`, `guest/runner/main.go`, and `reference/wrapper/sandbox`):

- Verified (`exit=0`, `within_boundary`): `cloak-guest-candidate-valid.yaml`
- Verified rejections (`exit=1`, `exceeds_boundary`): `cloak-guest-candidate-unsafe-egress.yaml` (network), `cloak-guest-candidate-unsafe-l4-exfil.yaml` (network), `cloak-guest-candidate-unsafe-root.yaml` (process)
- Unsupported by `openshell-prover` (`exit=3`, `unresolved_filesystem_path`): `cloak-guest-candidate-unsafe-fs-wrapper.yaml`, `cloak-guest-candidate-unsafe-fs-paydisk.yaml`

## Run

```sh
./formal/check.sh --require-prover
```
