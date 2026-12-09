# Machine-Checked Properties & Code-Correspondence Manifest

- **Toolchain:** `leanprover/lean4:v4.36.0` (zero external dependencies; zero `Mathlib` download required)
- **Package Location:** [`formal/lean/`](../../formal/lean/)
- **Pinned PPv2 Target:** `0xbow-io/privacy-pools-v2-monorepo@61fac03acd1fc306164ddc234f7fac4147d04493`
- **Reproduction Command:**
  ```bash
  cd formal/lean && lake build && lake env lean CloakPPv2/AxiomsCheck.lean
  ```
  *(Also checked automatically by `./formal/check.sh --require-prover --require-lean`.)*

---

## 1. Axiom Audit (`#print axioms`)

Every theorem in `CloakPPv2` has **zero `sorryAx`**, **zero custom axioms**, and **does not even require `Classical.choice`**. Verified output of `lake env lean CloakPPv2/AxiomsCheck.lean`:

| Theorem | Axioms Used |
| --- | --- |
| `CloakPPv2.ValueConservation.three_bound_lt_bn254` | `[]` (none) |
| `CloakPPv2.ValueConservation.integer_value_conservation` | `[propext, Quot.sound]` |
| `CloakPPv2.ValueConservation.output_label_inheritance` | `[propext]` |
| `CloakPPv2.ValueConservation.zero_value_output_cannot_forge_label` | `[propext]` |
| `CloakPPv2.ValueConservation.per_label_out_le_in` | `[propext, Quot.sound]` |
| `CloakPPv2.ValueConservation.binary_field_xor_breaks_integer_addition` | `[propext, Quot.sound]` |
| `CloakPPv2.ValueConservation.arithmetic_relation_correspondence` | `[propext, Quot.sound]` |
| `CloakPPv2.SpentNullifierMonotonicity.step_spent_monotone` | `[]` (none) |
| `CloakPPv2.SpentNullifierMonotonicity.spent_set_monotone` | `[]` (none) |
| `CloakPPv2.SpentNullifierMonotonicity.cannot_accept_spent_note` | `[propext]` |
| `CloakPPv2.SpentNullifierMonotonicity.verifier_upgrade_cannot_revive_spent_note` | `[propext]` |
| `CloakPPv2.SpentNullifierMonotonicity.spend_then_upgrade_rejects_replay` | `[propext]` |
| `CloakPPv2.SpentNullifierMonotonicity.domain_changing_nullifier_allows_double_spend` | `[propext]` |

---

## 2. Result 1 — Minimal `1x2` Spend Cannot Create Integer Value (`ValueConservation.lean`)

### Statement & Definitions
- **Intended Upstream Code:** `packages/circuits/circuits/templates/helpers/ValueConservation.circom` (`61fac03`, specialized to `nInputs = 1`, `mOutputs = 2`).
- **Contract Convention:** `amountOut` (\(u\)) is the **total** public outflow inclusive of any relayer fee paid through that leg; fees are not deducted a second time.
- **Definitions:**
  - `BN254_FR = 21888242871839275222246405745257275088548364400416034343698204186575808495617`
  - `AMOUNT_BOUND = 2^128`
  - `ValueConservation1x2Satisfied tx` encodes the 4 `Num2Bits(128)` range checks, global field equation `inVal % BN254_FR = (outVal0 + outVal1 + amountOut) % BN254_FR`, per-label `LessEqThan(128)` constraints, and AW-L-01 output-label inheritance (`IsZero(matches).out === 0`).
- **Proved Properties:**
  1. `integer_value_conservation`: `ValueConservation1x2Satisfied tx → tx.inVal = tx.outVal0 + tx.outVal1 + tx.amountOut` over `Nat`.
  2. `output_label_inheritance`: `tx.outLabel0 = tx.inLabel ∧ tx.outLabel1 = tx.inLabel`.
  3. `zero_value_output_cannot_forge_label`: `tx.outVal1 = 0 → tx.outLabel1 ≠ tx.inLabel → ¬ ValueConservation1x2Satisfied tx` (AW-L-01 negative case).
  4. `binary_field_xor_breaks_integer_addition`: constructive witness `a = b = 1 : BitVec 128` with `(a ^^^ b).toNat ≠ a.toNat + b.toNat`, proving binary-field `leanPCS` cannot reuse native XOR addition for PPv2 amounts.
  5. `arithmetic_relation_correspondence`: within the 128-bit domain, `ValueConservation1x2Satisfied tx ↔ BitEncodedConservation1x2 (encodeSpend1x2 tx)` (concrete instance of \(R_{\mathrm{PPv2}}(x,w) \iff R_{\mathrm{new}}(E_x(x), E_w(w))\) for the 1×2 accounting sub-relation).

---

## 3. Result 2 — Changing the Verifier Cannot Revive a Spent Note (`SpentNullifierMonotonicity.lean`)

### Statement & Definitions
- **Intended Upstream Code:** `packages/contracts/src/contracts/PoolVault.sol` (`61fac03`, `deposit`, `transact`, `ragequit`, `spentNullifiers`).
- **Assumptions (Explicitly Modeled):**
  1. Canonical nullifier function `nf : Note → Nullifier` does **not** depend on `VerifierVersion`.
  2. Both `transact` and `ragequit` check `¬ s.spent (nf n)` and atomically insert `nf n` into the same `s.spent` predicate.
  3. No normal transition (`deposit`, `updateStateRoot`, `updateKeystoreRoot`, `updateAspRoot`, `upgradeVerifier`) removes entries from `s.spent`.
- **Proved Properties:**
  1. `spent_set_monotone`: structural induction over `Reachable` proves `s.spent x → s'.spent x`.
  2. `verifier_upgrade_cannot_revive_spent_note` & `spend_then_upgrade_rejects_replay`: once `nf n` is spent via either `transact` or `ragequit`, **no** subsequent reachable state—even across arbitrary root rotations and `upgradeVerifier` transitions—can accept another `transact` or `ragequit` of `n`.
  3. `domain_changing_nullifier_allows_double_spend`: constructive counterexample proving that switching `nfByVer v1 n ≠ nfByVer v2 n` across a verifier upgrade allows spending the same economic note twice even while preserving `s.spent`.

---

## 4. Explicit Correspondence Matrix (Proved vs. Tested vs. Missing)

| Claim / Layer | Proved (Lean 4 / TLA+) | Differentially Tested | Still Missing (Not Claimed) |
| --- | --- | --- | --- |
| `ValueConservation(1, 2)` mod-`p` → `Nat` conservation + AW-L-01 label inheritance | **Yes** (`ValueConservation.lean`, unbounded over `Nat`) | **Yes** (`ppv2-1x2-eth-vectors.json`, `ppv2_compat_vectors.rs`, `transact_protocol.test.mjs`) | Automated `.circom` R1CS → Lean extraction; Circomspect / Picus run on full `Transact.circom` |
| `PoolVault` spent-nullifier monotonicity across `transact`, `ragequit`, & `upgradeVerifier` | **Yes** (`SpentNullifierMonotonicity.lean`, unbounded histories) | **Yes** (`ppv2_recovery_demo_e2e.rs`, `privacy_pools_phase1.rs`) | Solidity bytecode → Lean refinement; ERC-7201 storage-slot layout proof; Poseidon collision resistance |
| Full `Transact(1, 2)` relation equivalence (`R_PPv2 ↔ R_new`) | **Partial** (1×2 accounting sub-relation only) | **Partial** (real SDK witness generation + positive/negative vectors) | Full Poseidon, LeanIMT Merkle path, keystore auth, and context-binding equivalence in Lean 4 |
| Wallet pre-submit persistence, lost-response reconciliation, & no double-spend | **Bounded** (`PrivacyPoolsV2Lifecycle.tla`, 6 configs + `ppv2-lost-response-recovery-valid.jsonl`) | **Yes** (`ppv2_recovery_demo_e2e.rs`) | Unbounded refinement proof from Rust/Swift/JS source to TLA+ |
| `leanPCS` WHIR PCS opening & `leanSPHINCS` signing | **Upstream WIP** (`leanEthereum/leanPCS` plain-WHIR does NOT satisfy hiding) | **Yes** (`cloak-lean-interop` 15/15 tests + 8-level `VerificationEvidence` ladder) | Audited ZK-WHIR over `GF(2^128)` hiding & soundness proofs |
