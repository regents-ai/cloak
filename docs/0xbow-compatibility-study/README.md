# Regents Cloak × 0xbow Privacy Pools v2 Compatibility Study

This package contains reproducible engineering artifacts, scoped Lean 4.36 models, SDK-generated `1x2` native ETH reference vectors, a local-emulator lost-response recovery integration test, and component CPU benchmark harnesses prepared for technical collaboration with **0xbow**.

> **Scope & Honesty Note:** No production deployment or full-transaction `leanPCS` proving claim is made here. `0xbow-io/privacy-pools-website-v2@b04611f` already includes native Rust BN254 Poseidon (`modules/native-poseidon`), receipt-persistence-before-submit tests, pending-relay reconciliation tests, and a vendored `@privacy-pools-v2/sdk@1.2.0` artifact. Our goal is to align on the exact baseline 0xbow wants integrators to target, contribute missing conformance/benchmark pieces, and test whether existing PPv2 notes survive a proof-backend transition.

---

## Package Contents

| Artifact | Location | What It Establishes (and Explicit Limits) |
| --- | --- | --- |
| **A. Compatibility RFC** | [`RFC-ppv2-1x2-compatibility.md`](./RFC-ppv2-1x2-compatibility.md) | Frozen `1x2` native ETH scope (`61fac03`), baseline-alignment questions (`1.1.0` vs. `1.2.0`), preserved objects, Poseidon vs. Keccak-256 tracks, `PoolVault` entry-point inventory, state vs. observable-privacy separation, Outcomes A–E, and Milestone 1 proposal. |
| **B. Reference Vectors** | [`vectors/ppv2-1x2-eth-vectors.json`](./vectors/ppv2-1x2-eth-vectors.json) · [`scripts/generate_ppv2_compat_vectors.mjs`](../../scripts/generate_ppv2_compat_vectors.mjs) | SDK-generated reference fixtures (`@0xbow/privacy-pools-v2-sdk@1.1.0`) and Rust-to-worker consistency tests (`ppv2_compat_vectors.rs`): 2 positive cases, 9 executed adapter rejection cases (`adapter_witness_validation`), and 4 linked lifecycle scenarios. Does **not** execute Groth16 proving or independent Rust cryptography. |
| **C. Scoped Lean 4.36 Models** | [`PROOFS-correspondence.md`](./PROOFS-correspondence.md) · [`formal/lean/`](../../formal/lean/) · [`.github/workflows/formal-lean.yml`](../../.github/workflows/formal-lean.yml) | Zero-dependency Lean 4.36 models (`0` `sorry`, axioms `⊆ {propext, Quot.sound}`) for bounded `1x2` integer accounting + AW-L-01 label inheritance + widened 130-bit `BitVec` specification correspondence, and replay prevention in a hand-written transition model under explicitly stated upgrade invariants. Not a binary-field carry gate circuit or Solidity refinement proof. |
| **D. Component Benchmark Harness** | [`benchmarks/ppv2_compat_benchmark.ipynb`](./benchmarks/ppv2_compat_benchmark.ipynb) · [`scripts/bench_ppv2_compat.py`](../../scripts/bench_ppv2_compat.py) · [`benchmarks/macos-apple-silicon-ppv2-compat.json`](./benchmarks/macos-apple-silicon-ppv2-compat.json) | Reproducible component baselines (SDK witness/note-encryption without Groth16, synthetic `leanPCS` WHIR `n=15` opening with `442 B` claim wire bytes, and upstream `leanSPHINCS` signing) plus a profiling-first Colab GPU gate. Does **not** yet benchmark full PPv2 proving under Track A vs. Track B. |
| **E. Privacy-Boundary & Follow-On Policy** | [`PRIVACY-BOUNDARY.md`](./PRIVACY-BOUNDARY.md) · [`core/crates/cloak-core/src/task_grant.rs`](../../core/crates/cloak-core/src/task_grant.rs) | Observer visibility matrix, 11-class Tor isolation inventory, Cloak's stateless `ReceiptVisibilityPolicy` / `ShieldedAuthorityScope` policy definitions, and companion open PR `regents-ai/regents#23` (default-deny public-stream boundary for Regents' public feed). |
| **F. Lost-Response Recovery Integration Test** | [`wallet/engine/tests/ppv2_recovery_demo_e2e.rs`](../../wallet/engine/tests/ppv2_recovery_demo_e2e.rs) · [`formal/conformance/ppv2-lost-response-recovery-valid.jsonl`](../../formal/conformance/ppv2-lost-response-recovery-valid.jsonl) | Local relay/chain-emulator integration test over one 1×2 ETH payment: deposit → ASP approve → build SDK `noteData` → persist `0o600` `CSW2` → submit & drop HTTP response → drop/recreate backend from disk → block duplicate spend → reconcile emulator `spentNullifiers` → restore that same payment's recipient `noteData` → assert runtime Everystate JSONL trace. |
| **G. Orthogonal Verification Evidence** | [`wallet/lean-interop/`](../../wallet/lean-interop/) (`regents-ai/cloak-lean-interop`) | Unforgeable `VerificationEvidence` & `HidingAttestation` (private fields, `Serialize`-only; separate untrusted `*Report` DTOs) with orthogonal `VerifiedProperties` (no scalar rank), fail-closed PQ auth, and metadata-bound WHIR opening test (`LWHIR1` → `PcsOpeningVerified`, never `ApplicationRelationVerified` or `AggregateVerified`). |

---

## Independent Reproduction Commands (Run from Repo Root)

Every command below uses an independent subshell so commands can be run in any order from the repository root:

```bash
# 1. Machine-check all 13 Lean 4.36 theorems + zero custom axioms (< 2s)
(cd formal/lean && lake build && lake env lean CloakPPv2/AxiomsCheck.lean)

# 2. Verify all 32 Everystate TLA+ models (151 configs), 6 Z3 policies, and fail-closed Lean 4 gate
./formal/check.sh --require-prover --require-lean

# 3. Verify SDK-generated 1x2 native ETH reference fixtures deterministically
(cd wallet/privacy-pools-worker && node --test test/transact_protocol.test.mjs)
node scripts/generate_ppv2_compat_vectors.mjs --verify

# 4. Run lean-interop orthogonal evidence tests, Rust-to-worker vector checks, and local-emulator recovery test
(cd wallet && cargo test -p cloak-lean-interop --no-default-features)
(cd wallet && cargo test -p cloak-lean-interop --release --all-features)
(cd wallet && cargo test -p cloak-wallet --release --features lean-pcs-experimental \
  --test ppv2_compat_vectors --test ppv2_recovery_demo_e2e --test lean_pcs_engine -- --test-threads=1)

# 5. Verify cloak-core stateless receipt-visibility & shielded-scope policy tests
(cd core && cargo test -p cloak-core task_grant)

# 6. Re-run preliminary component CPU benchmarks
python3 scripts/bench_ppv2_compat.py --runs 5 \
  --out docs/0xbow-compatibility-study/benchmarks/macos-apple-silicon-ppv2-compat.json
```

---

## Revised Outreach Note (0xbow Engineering)

> Hi 0xbow team,
>
> We’re integrating Privacy Pools v2 into Cloak (our native desktop wallet) and want to propose a narrow engineering collaboration around compatibility and native client testing—not a speculative production migration.
>
> We noticed your public app already includes native Rust BN254 Poseidon work (`modules/native-poseidon`), pre-submit receipt persistence, pending-relay reconciliation tests, and a vendored `@privacy-pools-v2/sdk@1.2.0` package. We haven’t found a published whole-transaction compatibility harness or benchmark for preserving existing PPv2 notes under an alternative transparent proof backend, so we put together a small initial package we’d like to compare against your current work and contribute whichever part is missing:
>
> 1. **Baseline alignment first:** Which SDK artifact (`@0xbow/privacy-pools-v2-sdk@1.1.0` vs. `@privacy-pools-v2/sdk@1.2.0`), circuit artifacts + expected hashes, and contract revision (`61fac03` or newer) should an external conformance suite target?
> 2. **Joint Milestone 1 (useful regardless of `leanPCS` timing):** One real local-devnet `1x2` native ETH transaction executing actual Groth16 proving against deployed PPv2 contracts, with a deliberately dropped relay response, an OS wallet-process restart, duplicate-spend blocking until chain reconciliation, and independent recipient recovery from that transaction’s on-chain `noteData`.
> 3. **Scoped compatibility study:** Explicit layer-tagged `1x2` ETH reference vectors (`ppv2-1x2-eth-vectors.json`), Lean 4.36 models for bounded `1x2` integer accounting and upgrade-invariant replay prevention (`formal/lean/`), and a candidate-backend harness (`regents-ai/cloak-lean-interop`) ready to benchmark Track A (preserve Poseidon notes) vs. Track B (new conservative hash profile) once we agree on the exact target circuit and artifact hashes.
>
> Which piece would be most useful for us to align with or own alongside your Rust effort, and who on your team should review the baseline and Milestone 1 spec?
