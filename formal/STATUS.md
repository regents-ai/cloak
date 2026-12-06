# Formal Verification Status (`formal/STATUS.md`)

Modeled on [`Plonky3/Plonky3-lean`](https://github.com/Plonky3/Plonky3-lean): this document separates **what is checked**, **what is assumed**, and **what is NOT proven** so outside reviewers can evaluate Cloak's formal claims without ambiguity.

## Four Distinct Evidence Layers

| Evidence Layer | Status in Cloak | What It Establishes | What It Does NOT Establish |
| --- | --- | --- | --- |
| **1. Bounded TLA+ Wallet Lifecycle Models** (`formal/models/*.tla`) | **Active & CI-checked** (16 models, including `ShieldedWalletLeanPcs.tla`, via `everystate@0.4.4`) | Stated safety invariants & temporal liveness hold exhaustively within declared finite model bounds; planted-bug configs fail with expected invariant/liveness exit codes (`12`/`13`). | Does not prove unbounded states, cryptographic soundness, or bug-free Rust/Swift/TS code. |
| **2. Implementation Trace Conformance** (`formal/conformance/*.jsonl` + Rust unit/chaos suites) | **Partial / Targeted** | Recorded valid and adversarial execution traces conform to or violate the modeled TLA+ actions as expected. | Does not constitute a full refinement proof between Rust/Swift source and TLA+. |
| **3. Cryptographic Protocol Theorems** (`leanVM`, `leanPCS`, `ZK-WHIR`, `ERC-8499`) | **Upstream WIP (External)** | Tracked by pinned commit hashes in `wallet/lean-interop/src/spec_profile.rs`. `leanVM` states implementation correspondence remains WIP. | Cloak does not claim independent formal proof of upstream PCS/STARK/signature cryptography. |
| **4. Shipped Binary / Machine-Code Verification** | **Not Proven** | Release artifacts are signed (`ML-DSA-65` + Apple notarization / Windows Authenticode) and prod builds strip `CLOAK_SHIELDED_WALLET_DEV`. | No formal compiler or binary-to-source verification (e.g., CompCert/seL4-level). |

## Phase 5 (`ShieldedWalletLeanPcs.tla`) Checked Claims

| Config | Expected Result | Property Verified / Violated |
| --- | --- | --- |
| `ShieldedWalletLeanPcs.cfg` | `exit=0` (`ok`) | All 5 safety invariants + `LeanPcsSubmissionEventuallyResolves` liveness |
| `ShieldedWalletLeanPcsUnsafeUnboundReview.cfg` | `exit=12` | Violates `NoUnboundOrMutatedReviewApproval` |
| `ShieldedWalletLeanPcsUnsafeTrustAck.cfg` | `exit=12` | Violates `NoUnverifiedAggregateTrustedAsFinal` |
| `ShieldedWalletLeanPcsUnsafeNonZkRealWitness.cfg` | `exit=12` | Violates `NoSpecOrHidingModeViolation` |
| `ShieldedWalletLeanPcsUnsafeClearnetMidFlight.cfg` | `exit=12` | Violates `NoWitnessOrClearnetLeakAcrossInventory` |
| `ShieldedWalletLeanPcsUnsafeStatefulKeyReuse.cfg` | `exit=12` | Violates `NoStatefulKeyReuseOrIncompleteRecoverySpend` |
