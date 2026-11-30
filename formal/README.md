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

## Run

```sh
./formal/check.sh
```
