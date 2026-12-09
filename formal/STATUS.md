# Formal Verification Status (`formal/STATUS.md`)

Modeled on [`Plonky3/Plonky3-lean`](https://github.com/Plonky3/Plonky3-lean): this document separates **what is checked**, **what is assumed**, and **what is NOT proven** so outside reviewers can evaluate Cloak's formal claims without ambiguity.

## Four Distinct Evidence Layers

| Evidence Layer | Status in Cloak | What It Establishes | What It Does NOT Establish |
| --- | --- | --- | --- |
| **1. Bounded TLA+ State-Machine Models & Z3 Containment** (`formal/models/*.tla`, `formal/policies/*.yaml`) | **Active & CI-checked** (19 TLA+ models / 89 configs via `everystate@0.4.4`, plus 6 decisive OpenShell Z3 checks with `0` undecided) | Stated safety invariants & temporal liveness hold exhaustively within declared finite model bounds; planted-bug configs fail with expected invariant/liveness exit codes (`12`/`13`) and unsafe Z3 candidates fail with `exit=1`. | Does not prove unbounded states, cryptographic soundness, or bug-free Swift/Rust/TypeScript/Linux code; not executed inside the installed desktop apps at runtime. |
| **2. Implementation Trace Conformance** (`formal/conformance/*.jsonl` + Rust/Swift chaos suites) | **Partial / Targeted** | Recorded valid and adversarial execution traces conform to or violate the modeled TLA+ actions as expected. | Does not constitute a full refinement proof between implementation source and TLA+. |
| **3. Cryptographic Protocol Theorems** (`leanVM`, `leanPCS`, `ZK-WHIR`, `ERC-8499`, `Privacy Pools v2`, `RAILGUN`) | **Upstream WIP / External** | Tracked by pinned commit hashes in `wallet/lean-interop/src/spec_profile.rs`, `wallet/engine/src/pq_frames.rs`, and `wallet/engine/src/privacy_pools.rs`. `leanVM` states implementation correspondence remains WIP, and `leanPCS` PR #15 is a synthetic non-ZK prototype. | Cloak does not claim independent formal proof of upstream Groth16/PCS/STARK/signature cryptography, nor post-quantum pool privacy while Groth16/BN254 and X25519 remain classical. |
| **4. Shipped Binary / Machine-Code Verification** | **Not Proven** | Published macOS `0.9.3-553` releases are Apple Developer ID signed/notarized (`367G3Z7G3J`) + Sparkle Ed25519 signed (FIPS 204 `ML-DSA-65` co-signing in `app/pq-release-sign.swift`, `release.sh`/`publish.sh` enforcement, and 3-stage Sparkle pre-download/pre-install verification in `SparklePQVerifier.swift`/`Updates.swift` activate on the next cut once `app/scripts/setup-pq-release-key.sh` provisions `pq_release_public_key`; Windows/Linux PQ release verification requires a separate Rust `ml-dsa` verifier crate). Production `0.9.0+` ships **Cloak Private Funds** (`cloak-wallet` + `Shielded-Wallet-Notices.txt`, beta ToS gate, on-demand Apple-notarized Pack 3 `anon_funds_ppv2`), while `scripts/verify_prod_exclusion.py` enforces `0` dev-only testchain, Node/Bun/JS-SDK, `.zkey`/`.wasm`, PQ-Frames, LeanPCS, and WHIR binaries/dylibs in Production `Cloak.app`. | No formal compiler or binary-to-source verification (e.g., CompCert/seL4-level). |

## Consolidated Crypto-Rail & Phase 5 Models (`formal/check.sh`)

| Model | Configs | Scope & Honesty Boundary |
| --- | --- | --- |
| `ShieldedWalletHardwareCustody.tla` | 5 | USB HID-only Ledger/Trezor derivation, firmware/app allowlist, verified EIP-191 `ecrecover`, custody disclosure + OS key wrapping. |
| `PrivacyPoolsV2Lifecycle.tla` | 6 | v0.9.0+ **Cloak Private Funds** (renamed from Anon Funds; beta ToS gate; live Base/ETH/Sepolia via `privacy_pools_live.rs` + on-demand Apple-notarized Pack 3 `@0xbow/privacy-pools-v2-sdk@1.1.0`, per-feed Chainlink `1h ETH/USD` & `24h USDC/USD` heartbeats; live funded dry runs & external audit still pending): pinned verifier codehashes, ASP-pending spend block, quote/root freshness, no silent self-relay/ragequit fallback, crash/timeout double-spend prevention. |
| `RegentsAccountLink.tla` | 5 | Optional Privy QR link: zero network calls outside All modes, single-use expiring PKCE challenge, offline local disconnect wipe, strict isolation from Shielded Wallet / `zkAPI` / Library keys. |
| `PqFramesAccountLifecycle.tla` | 6 | Dev-only experimental `LeanSPHINCS` + EIP-8141/8250 account signing (disposable software keys on Daisugi only; no PQ pool privacy or hardware PQ claim): profile/version pin, full multi-frame intent approval, honest partial-revert reconciliation, duplicate nonce block, Tor broker enforcement. |
| `ShieldedWalletLeanPcs.tla` | 6 | Dev-only experimental `leanPCS` PR #15 / WHIR & Daisugi `devnet-0` lifecycle (synthetic non-ZK prototype only — never consumes real wallet witnesses): clear-sign tx binding, 5-stage aggregate verification, `SpecFingerprint` + hiding-mode guard, 11-class Tor inventory fail-closed, stateful key reservation + incomplete-recovery spend guard. |

## Phase 5 (`ShieldedWalletLeanPcs.tla`) Checked Configs

| Config | Expected Result | Property Verified / Violated |
| --- | --- | --- |
| `ShieldedWalletLeanPcs.cfg` | `exit=0` (`ok`) | All 5 safety invariants + `LeanPcsSubmissionEventuallyResolves` liveness |
| `ShieldedWalletLeanPcsUnsafeUnboundReview.cfg` | `exit=12` | Violates `NoUnboundOrMutatedReviewApproval` |
| `ShieldedWalletLeanPcsUnsafeTrustAck.cfg` | `exit=12` | Violates `NoUnverifiedAggregateTrustedAsFinal` |
| `ShieldedWalletLeanPcsUnsafeNonZkRealWitness.cfg` | `exit=12` | Violates `NoSpecOrHidingModeViolation` |
| `ShieldedWalletLeanPcsUnsafeClearnetMidFlight.cfg` | `exit=12` | Violates `NoWitnessOrClearnetLeakAcrossInventory` |
| `ShieldedWalletLeanPcsUnsafeStatefulKeyReuse.cfg` | `exit=12` | Violates `NoStatefulKeyReuseOrIncompleteRecoverySpend` |
