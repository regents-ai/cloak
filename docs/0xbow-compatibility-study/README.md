# Regents Cloak × 0xbow Privacy Pools v2 Compatibility Study

This package contains the reproducible engineering artifacts, machine-checked Lean 4 properties, runtime-generated `1x2` native ETH vectors, native-wallet failure/recovery demonstration, and CPU/Colab benchmark suite prepared for technical collaboration with **0xbow**.

---

## Package Contents

| Artifact | Location | What It Establishes |
| --- | --- | --- |
| **A. Compatibility RFC** | [`RFC-ppv2-1x2-compatibility.md`](./RFC-ppv2-1x2-compatibility.md) | Frozen `1x2` ETH scope (`61fac03`), preserved objects, two-track Poseidon vs. Keccak-256 decision, `PoolVault` entry-point inventory, state vs. observable-privacy separation, Outcomes A–E, and 4-stage audit plan. |
| **B. Shared Reference Vectors** | [`vectors/ppv2-1x2-eth-vectors.json`](./vectors/ppv2-1x2-eth-vectors.json) · [`scripts/generate_ppv2_compat_vectors.mjs`](../../scripts/generate_ppv2_compat_vectors.mjs) | Deterministic, runtime-generated vectors from `@0xbow/privacy-pools-v2-sdk@1.1.0` covering 2 positive `1x2` ETH cases + all 10 adversarial rejection categories, cross-checked by `wallet/engine/tests/ppv2_compat_vectors.rs`. |
| **C. Two Machine-Checked Lean 4 Theorems** | [`PROOFS-correspondence.md`](./PROOFS-correspondence.md) · [`formal/lean/`](../../formal/lean/) | Zero-dependency Lean 4.36 proofs (`0` `sorry`, axioms `⊆ {propext, Quot.sound}`) of (1) `1x2` integer value conservation + AW-L-01 label inheritance + `GF(2^128)` XOR counterexample + carry-explicit correspondence, and (2) spent-nullifier monotonicity across `transact`/`ragequit`/`upgradeVerifier` + domain-change double-spend counterexample. |
| **D. Reproducible Benchmark Suite** | [`benchmarks/ppv2_compat_benchmark.ipynb`](./benchmarks/ppv2_compat_benchmark.ipynb) · [`scripts/bench_ppv2_compat.py`](../../scripts/bench_ppv2_compat.py) · [`benchmarks/macos-apple-silicon-ppv2-compat.json`](./benchmarks/macos-apple-silicon-ppv2-compat.json) | 3-track reproducible benchmark: PPv2 `1x2` CPU baseline, candidate `leanPCS` WHIR + `leanSPHINCS` CPU cost breakdown (Track A Poseidon vs. Track B Keccak), and profiling-first Colab GPU pilot gate. |
| **E. Privacy-Boundary & Private-Receipt Spec** | [`PRIVACY-BOUNDARY.md`](./PRIVACY-BOUNDARY.md) · [`core/crates/cloak-core/src/task_grant.rs`](../../core/crates/cloak-core/src/task_grant.rs) | Observer matrix, `Regents.PaymentStream` private-receipt exclusion (backed by companion PR in `regents-ai/regents`), `TaskGrant` → `ShieldedAuthorityScope` contract, and 11-class Tor inventory. |
| **F. Native-Wallet Failure & Recovery Demo** | [`wallet/engine/tests/ppv2_recovery_demo_e2e.rs`](../../wallet/engine/tests/ppv2_recovery_demo_e2e.rs) · [`formal/conformance/ppv2-lost-response-recovery-valid.jsonl`](../../formal/conformance/ppv2-lost-response-recovery-valid.jsonl) | End-to-end 8-step lost-response recovery demo (prepare → persist `0o600` `CSW2` → submit → drop HTTP response → restart wallet → block double-spend → reconcile `PoolVault.spentNullifiers` → independent recipient restoration). |
| **G. Typed Verification Evidence Ladder** | [`wallet/lean-interop/`](../../wallet/lean-interop/) (`regents-ai/cloak-lean-interop`) | Mechanically separated 8-level `EvidenceLevel` (`SyntheticFixture` → `StructurallyValid` → `SignatureVerified` → `PcsOpeningVerified` → `ApplicationRelationVerified` → `AggregateVerified` → `Included` → `Finalized`), compile-time `HidingAttestation`, fail-closed PQ auth, and real WHIR `LWHIR1` aggregate verification. |

---

## One-Command Reproduction Checklist

```bash
# 1. Machine-check all 13 Lean 4.36 theorems + zero custom axioms (< 2s)
cd formal/lean && lake build && lake env lean CloakPPv2/AxiomsCheck.lean

# 2. Verify all 31 Everystate TLA+ models (144 configs), 6 Z3 policies, and Lean 4 gate
./formal/check.sh --require-prover --require-lean

# 3. Verify runtime-generated 1x2 native ETH vector corpus deterministically
cd wallet/privacy-pools-worker && node --test test/transact_protocol.test.mjs
cd ../.. && node scripts/generate_ppv2_compat_vectors.mjs --verify

# 4. Run Rust differential vector conformance, 8-step recovery E2E, and lean-interop evidence tests
cd wallet
cargo test -p cloak-lean-interop --no-default-features
cargo test -p cloak-lean-interop --release --all-features
cargo test -p cloak-wallet --release --features lean-pcs-experimental \
  --test ppv2_compat_vectors --test ppv2_recovery_demo_e2e --test lean_pcs_engine -- --test-threads=1

# 5. Verify cloak-core TaskGrant private-receipt boundary
cd ../core && cargo test -p cloak-core task_grant

# 6. Run reproducible CPU compatibility benchmark
cd .. && python3 scripts/bench_ppv2_compat.py --out docs/0xbow-compatibility-study/benchmarks/macos-apple-silicon-ppv2-compat.json
```

---

## Outreach Summary (0xbow Engineering)

> We’ve narrowed the proposal to a compatibility study that should be useful to your team even before a production upgrade is decided.
>
> We’d like to align with your Rust SDK work, freeze one PPv2 `1x2` native ETH transaction relation, and contribute shared runtime-generated vectors for note commitments, nullifiers, accounting, authorization, and recovery (`ppv2-1x2-eth-vectors.json`).
>
> We also formalized two small machine-checked Lean 4 properties (`0` `sorry`, zero custom axioms): that the `1x2` amount constraints imply exact integer conservation and AW-L-01 label inheritance, and that a verifier upgrade preserves rejection of already-spent nullifiers across `transact` and `ragequit`. Alongside that, we’ve included a reproducible CPU/Colab benchmark suite and an 8-step native-wallet lost-response failure/recovery E2E trace (`ppv2_recovery_demo_e2e.rs`).
>
> The open question is whether those results support an existing-state upgrade or point toward a new authorized deployment. Which part would be most useful for us to own, and who should review the initial statement of compatibility?
