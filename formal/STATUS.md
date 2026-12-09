# Formal Verification Status (`formal/STATUS.md`)

Modeled on [`Plonky3/Plonky3-lean`](https://github.com/Plonky3/Plonky3-lean): this document separates **what is checked**, **what is assumed**, and **what is NOT proven** so outside reviewers can evaluate Cloak's formal claims without ambiguity.

## Four Distinct Evidence Layers

| Evidence Layer | Status in Cloak | What It Establishes | What It Does NOT Establish |
| --- | --- | --- | --- |
| **1. Bounded TLA+ State-Machine Models & Z3 Containment** (`formal/models/*.tla`, `formal/policies/*.yaml`) | **Active & CI-checked** (32 TLA+ models / 151 configs via `everystate@0.4.4`, plus 6 decisive OpenShell Z3 checks with `0` undecided) | Stated safety invariants & temporal liveness hold exhaustively within declared finite model bounds; planted-bug configs fail with expected invariant/liveness exit codes (`12`/`13`) and unsafe Z3 candidates fail with `exit=1`. | Does not prove unbounded states, cryptographic soundness, or bug-free Swift/Rust/TypeScript/Linux code; not executed inside the installed desktop apps at runtime. |
| **2. Implementation Trace Conformance** (`formal/conformance/*.jsonl` + Rust/Swift chaos suites) | **Partial / Targeted** | Recorded valid and adversarial execution traces conform to or violate the modeled TLA+ actions as expected. | Does not constitute a full refinement proof between implementation source and TLA+. |
| **2.5. Scoped Lean 4 Machine-Checked Protocol Models** (`formal/lean/CloakPPv2/*.lean`) | **Active & CI-workflowed** (`leanprover/lean4:v4.36.0`, 13 theorems, `0` `sorryAx`, axioms `⊆ {propext, Quot.sound}`, dedicated `.github/workflows/formal-lean.yml`) | Unbounded mathematical models for abstract PPv2 `1x2` `ValueConservation` integer accounting (`x = y + z + u`), AW-L-01 output-label inheritance (including zero-value output rejection), `GF(2^128)` XOR counterexample, widened 130-bit `BitVec` specification correspondence, and a hand-written transition model of spent-nullifier replay prevention across `transact`/`ragequit`/`upgradeVerifier` (plus domain-change double-spend counterexample). | Does not implement or verify a binary-field carry-witness gate circuit, extract Lean from `.circom` or `.sol`, prove deployed `PoolVault` Solidity contracts preserve upgrade invariants, prove Poseidon collision resistance, prove Groth16/WHIR soundness, or verify ERC-7201 storage layout. |
| **3. Cryptographic Protocol Theorems** (`leanVM`, `leanPCS`, `ZK-WHIR`, `ERC-8499`, `Privacy Pools v2`, `RAILGUN`) | **Upstream WIP / External** | Tracked by pinned commit hashes in `wallet/lean-interop/src/spec_profile.rs`, `wallet/engine/src/pq_frames.rs`, and `wallet/engine/src/privacy_pools.rs`. `leanVM` states implementation correspondence remains WIP, and `leanPCS` PR #15 is a synthetic non-ZK prototype. | Cloak does not claim independent formal proof of upstream Groth16/PCS/STARK/signature cryptography, nor post-quantum pool privacy while Groth16/BN254 and X25519 remain classical. |
| **4. Shipped Binary / Machine-Code Verification** | **Not Proven** | Published macOS `0.9.3-553` releases are Apple Developer ID signed/notarized (`367G3Z7G3J`) + Sparkle Ed25519 signed (FIPS 204 `ML-DSA-65` co-signing is implemented in `app/pq-release-sign.swift` and activates once `pq_release_public_key` is provisioned). Production `0.9.0+` ships **Cloak Private Funds** (`cloak-wallet` + `Shielded-Wallet-Notices.txt`, beta ToS gate, on-demand Apple-notarized Pack 3 `anon_funds_ppv2`), while `scripts/verify_prod_exclusion.py` enforces `0` dev-only testchain, Node/Bun/JS-SDK, `.zkey`/`.wasm`, PQ-Frames, LeanPCS, and WHIR binaries/dylibs in Production `Cloak.app`. | No formal compiler or binary-to-source verification (e.g., CompCert/seL4-level). |

## Consolidated Crypto-Rail & Phase 5 Models (`formal/check.sh`)

| Model | Configs | Scope & Honesty Boundary |
| --- | --- | --- |
| `ShieldedWalletHardwareCustody.tla` | 5 | USB HID-only Ledger/Trezor derivation, firmware/app allowlist, verified EIP-191 `ecrecover`, custody disclosure + OS key wrapping. |
| `PrivacyPoolsV2Lifecycle.tla` | 6 | v0.9.0+ **Cloak Private Funds** (renamed from Anon Funds; beta ToS gate; live Base/ETH/Sepolia via `privacy_pools_live.rs` + on-demand Apple-notarized Pack 3 `@0xbow/privacy-pools-v2-sdk@1.1.0`, per-feed Chainlink `1h ETH/USD` & `24h USDC/USD` heartbeats; live funded dry runs & external audit still pending): pinned verifier codehashes, ASP-pending spend block, quote/root freshness, no silent self-relay/ragequit fallback, crash/timeout double-spend prevention. |
| `RegentsAccountLink.tla` | 5 | Optional Privy QR link: zero network calls outside All modes, single-use expiring PKCE challenge, offline local disconnect wipe, strict isolation from Shielded Wallet / `zkAPI` / Library keys. |
| `PqFramesAccountLifecycle.tla` | 6 | Dev-only experimental `LeanSPHINCS` + EIP-8141/8250 account signing (disposable software keys on Daisugi only; no PQ pool privacy or hardware PQ claim): profile/version pin, full multi-frame intent approval, honest partial-revert reconciliation, duplicate nonce block, Tor broker enforcement. |
| `ShieldedWalletLeanPcs.tla` | 6 | Dev-only experimental `leanPCS` PR #15 / WHIR & Daisugi `devnet-0` lifecycle (synthetic non-ZK prototype only — never consumes real wallet witnesses): clear-sign tx binding, 5-stage aggregate verification, `SpecFingerprint` + hiding-mode guard, 11-class Tor inventory fail-closed, stateful key reservation + incomplete-recovery spend guard. |
| `TaskmarketOpPaymentIntent.tla` | 5 | Taskmarket paid-write journal + `SpendLedger` + remote intent reconciliation: strict `OpPhase` transitions (no terminal re-entry), `409 intent_in_flight` / `503 facilitator_unavailable` hold preservation, `HTTP 202 recording_pending` honest indexing, and `GET /api/intents` reconciliation liveness. |
| `TaskmarketArtifactUpload.tla` | 5 | Taskmarket artifact staging, upload & submission: approved SHA-256 freshness, non-empty `artifacts[]` body across multi-op reuse, honest non-UTF-8 binary leak scan, and 24h R2 expiry re-upload. |
| `TaskmarketEventCursor.tla` | 4 | Taskmarket HTTP event polling: `(baseUrl, chainId, wallet)` cursor scoping, atomic persist-before-advance, and bounded event/notification queues. |
| `TaskmarketSupervisionGate.tla` | 5 | Taskmarket supervision & custody gate: fail-closed `SecurityProfile`/Tor across `resume_operation`/MCP, `paused` blocks new commitments only, server-verified withdrawal pin before signing, and non-destructive wallet creation. |
| `OrbioOAuthAndPrivateText.tla` | 7 | Full Orbio Suite OAuth 2.1 + Incognito Private Text: serialized rotating refresh authority (`RefreshUncertain` recovery), broker OAuth Bearer partition (zero Bearer to DCAP/GPU/enclave collateral hosts), strict no-silent-downgrade to gateway, no post-dispatch retry, `PrivateCloud`-only profile gate, and verified receipt before plaintext release. |

## Phase 5 (`ShieldedWalletLeanPcs.tla`) Checked Configs

| Config | Expected Result | Property Verified / Violated |
| --- | --- | --- |
| `ShieldedWalletLeanPcs.cfg` | `exit=0` (`ok`) | All 5 safety invariants + `LeanPcsSubmissionEventuallyResolves` liveness |
| `ShieldedWalletLeanPcsUnsafeUnboundReview.cfg` | `exit=12` | Violates `NoUnboundOrMutatedReviewApproval` |
| `ShieldedWalletLeanPcsUnsafeTrustAck.cfg` | `exit=12` | Violates `NoUnverifiedAggregateTrustedAsFinal` |
| `ShieldedWalletLeanPcsUnsafeNonZkRealWitness.cfg` | `exit=12` | Violates `NoSpecOrHidingModeViolation` |
| `ShieldedWalletLeanPcsUnsafeClearnetMidFlight.cfg` | `exit=12` | Violates `NoWitnessOrClearnetLeakAcrossInventory` |
| `ShieldedWalletLeanPcsUnsafeStatefulKeyReuse.cfg` | `exit=12` | Violates `NoStatefulKeyReuseOrIncompleteRecoverySpend` |
