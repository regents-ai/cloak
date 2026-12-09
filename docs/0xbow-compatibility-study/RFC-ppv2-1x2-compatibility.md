# RFC: Privacy Pools v2 (`1x2` Native ETH) Proof-Backend Compatibility Study

- **Status:** Draft research specification & reproducible compatibility study (no production deployment claim)
- **Date:** 2026-12-09
- **Pinned PPv2 Public Monorepo Snapshot:** [`0xbow-io/privacy-pools-v2-monorepo@61fac03acd1fc306164ddc234f7fac4147d04493`](https://github.com/0xbow-io/privacy-pools-v2-monorepo/tree/61fac03acd1fc306164ddc234f7fac4147d04493)
- **Cloak Current npm SDK Dependency:** `@0xbow/privacy-pools-v2-sdk@1.1.0` (`b0b9917d1484dc77ae31f2b51dc12407cd64696f`)
- **Observed 0xbow Public App Baseline:** [`0xbow-io/privacy-pools-website-v2@b04611f6`](https://github.com/0xbow-io/privacy-pools-website-v2/tree/b04611f6388424a2bf82442952dc0ff3ec4a6c9f) (vendors `@privacy-pools-v2/sdk@1.2.0`, native Rust BN254 Poseidon in `modules/native-poseidon`, Groth16 worker adapter, receipt-persistence and pending-relay tests)
- **Pinned `leanPCS` / `leanVM` Reference:** `leanEthereum/leanPCS@db77697f` (PR #15 draft), `leanEthereum/leanVM@5e77be1c`
- **Cloak Surface:** macOS Regents Cloak (`wallet/engine`, `wallet/privacy-pools-worker`, `wallet/lean-interop`, `formal/lean`)

---

## 1. Purpose, Baseline Alignment & Bounded Scope

Privacy Pools v2 explicitly identifies avoiding another anonymity-set reset as an architectural objective, emphasizing preservation of note commitments across upgrades (`docs/tech-design/overview.md @ 61fac03`). Meanwhile, the Ethereum Foundation's December 8, 2026 PQAI-2 update states a Q1 2027 target for Hegotá and points to active PQ devnets—a stated schedule aspiration, not a finalized protocol commitment or completed `leanPCS` privacy stack. Upstream `leanPCS` PR #15 remains open, and its plain-WHIR `GF(2^192)` prototype does **not** satisfy the hiding assumption required for zero-knowledge.

Rather than proposing a premature production migration—or duplicating native Rust Poseidon and pending-relay work that 0xbow already maintains publicly in `privacy-pools-website-v2@b04611f6`—this study focuses on two concrete engineering goals:

1. **Baseline Alignment First (Question 1 for 0xbow):** Do not treat `privacy-pools-v2-monorepo@61fac03`, npm `@0xbow/privacy-pools-v2-sdk@1.1.0`, and `privacy-pools-website-v2`'s vendored `@privacy-pools-v2/sdk@1.2.0` as interchangeable. Confirm the exact SDK artifact, circuit artifacts + expected SHA-256 hashes, contract revision, and Rust interfaces 0xbow wants external integrators and conformance harnesses to target.
2. **Bounded Proof-Backend Decision Question:** Can PPv2's existing `1x2` note, nullifier, provenance, and accounting semantics survive a proof-backend change without reviving spent notes or breaking value conservation, and what does preserving them cost once full-relation proving is benchmarked?

### Frozen Study Scope

| Dimension | Pinned Study Definition |
| --- | --- |
| **Asset** | Native ETH (`tokenId = 0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE`) |
| **Topology** | `1x2`: 1 input note, 2 output notes (change + recipient), 1 provenance label |
| **Public Outflow (`u`)** | `amountOut` follows exact `PoolVault` / `Transact.circom` convention—**total** public outflow inclusive of any fee paid through that leg (never double-counted) |
| **Witnesses** | Strictly synthetic test fixtures (`WitnessClassification::SyntheticTestFixture`); real user notes are hard-blocked under non-ZK `leanPCS` prototypes |
| **Evidence Separation** | `cloak-lean-interop` tracks verification facts as orthogonal `VerifiedProperties` (not a scalar ladder); `LWHIR1` metadata-bound WHIR openings verify at `PcsOpeningVerified` only, never `ApplicationRelationVerified` or `AggregateVerified` |
| **Production Claim** | **None.** Packaging hygiene for production `Cloak.app` (`scripts/verify_prod_exclusion.py`) strips dev-only `leanPCS`/WHIR artifacts separately from this research branch |

---

## 2. Proposed Joint Milestone 1 (Valuable Before `leanPCS` Is Ready)

Before investing in a full alternative proof backend, we propose one concrete shared acceptance target:

> **Milestone 1:** One real local-devnet `1x2` native ETH transaction using the agreed PPv2 circuit artifacts and deployed contracts, with a deliberately dropped relay response, an actual OS wallet-process termination/restart, unresolved-input reservation until chain-evidence reconciliation, independent recovery of the recipient's output from that same transaction's on-chain `noteData`, and a runtime-emitted trace consumed by the lifecycle checker.

Today, Cloak splits these pieces across:
- `wallet/engine/tests/ppv2_recovery_demo_e2e.rs` (local relay/chain emulator, in-process backend recreation from `0o600` `CSW2` disk state, unified 1×2 ETH lost-response recovery + recipient `noteData` restore + runtime Everystate trace match, no Groth16 proving), and
- `wallet/engine/tests/privacy_pools_v2_e2e_fork.rs` (real Anvil Base fork execution against deployed `PoolVault` contracts with real Groth16 proving on `main`).

Combining both into one shared, reproducible Milestone 1 harness gives both teams an artifact connecting application rules, circuit proving, contract execution, encrypted storage, transport failure, OS process crash, and recipient recovery.

---

## 3. Preserved Cryptographic & State Objects (Track A)

Under **Track A (Compatibility: preserve existing PPv2 notes and spent-state identity while replacing the proof backend)**, every object below remains bit-identical to the agreed PPv2 revision (currently pinned to `61fac03`):

| Object | Exact PPv2 Construction (`61fac03`) | Source File |
| --- | --- | --- |
| **Note Address Hash** | `Poseidon2(ownerAddress, noteSecret)` | `Transact.circom`, `Ragequit.circom` |
| **Precommitment** | `Poseidon4(noteAddressHash, tokenId, value, metadata)` (`metadata = 0`) | `helpers/NoteCommitment.circom` |
| **Note Commitment** | `Poseidon2(precommitment, label)` | `helpers/NoteCommitment.circom` |
| **State Tree Leaf** | `Poseidon3(COMMITMENT_LEAF_TAG, commitment, timestamp)` | `Transact.circom`, `PoolVault.sol` |
| **Nullifier (`NF(n)`)** | `Poseidon2(privateNullifyingKey, commitment)` — **must remain invariant across verifier versions** | `Transact.circom`, `Ragequit.circom` |
| **Keystore Leaf** | `Poseidon3(ownerAddress, Poseidon1(privateNullifyingKey), Poseidon2(0, privateRevocableKey))` | `helpers/KeystoreLeaf.circom` |
| **ASP Leaf** | `Poseidon1(label)` verified against `ASPRegistry.latestASPRoot()` | `Transact.circom`, `PoolVault.sol` |
| **Transaction Context** | `EvmContextHashService.computeTransactContext(transactParams, noteData)` (`context * context` binding) | `Transact.circom`, `PoolVault.sol` |
| **Spent State** | Shared ERC-7201 `PoolVaultStorage.spentNullifiers[nf] != 0` across **both** `transact` and `ragequit` | `PoolVault.sol` |

---

## 4. Explicit Two-Track Cryptography Decision (Poseidon vs. Keccak-256)

A weakness in BN254 pairing-based Groth16 verification does not automatically break Poseidon hashes over the BN254 scalar field (`Fr`). However, the Ethereum Foundation's November 24, 2026 PQAI-1 recommendation explicitly favors **Keccak-256** for long-term hash-based post-quantum cryptography while noting that full-round Poseidon/Poseidon2 are not broken.

This study separates two distinct tracks rather than conflating them:

1. **Track A — Compatibility Track (Preserve Poseidon over `Fr`):** Retain PPv2's exact note commitments, Merkle trees, and canonical nullifiers while replacing the Groth16 verifier with a candidate transparent proof system.
   - *Binary-field engineering constraint:* In characteristic-2 fields (`GF(2^k)`), native addition is bitwise XOR (`1 ⊕ 1 = 0 ≠ 2`, illustrated in `CloakPPv2.ValueConservation.binary_field_xor_breaks_integer_addition`), so amounts require an explicitly constrained integer bit/carry gadget, and Poseidon over `BN254_FR` requires non-native prime arithmetic whose real cost must be measured rather than guessed.
2. **Track B — Long-Term Cryptography Track (New Note Profile):** Evaluate a new note profile using a conservative hash (e.g., Keccak-256), post-quantum key derivation/authorization (draft `ERC-8499` hash-based BIP-39 key derivation + `leanSPHINCS`), and PQ note encryption (e.g., hybrid X25519 + ML-KEM-768).
   - Answering Track A does **not** complete Track B.

> **Important Non-Remediation Warning:** Wrapping an existing Groth16 proof inside an outer STARK/WHIR proof (`Verify(Groth16Proof)`) does **not** remediate a broken BN254 pairing assumption—an outer proof can faithfully attest that a forged inner proof passed an unsafe verifier. Any replacement backend must prove the **underlying PPv2 application relation** directly.

---

## 5. `PoolVault` Entry-Point Inventory, Provenance & Root Freshness

Any upgrade strategy must preserve policy and spent-state invariants across **every** value-authorizing entry point in `PoolVault.sol @ 61fac03`:

| Entry Point | ASP Check? | Root Checks | Spent-Nullifier Enforcement |
| --- | --- | --- | --- |
| `deposit(_proof, _noteData)` | Post-deposit screening | None (inserts leaf) | Rejects duplicate `commitments[c] != 0` |
| `transact(_proof, _transactParams, _noteData)` | **Required:** `associationSetRoot == aspRegistry.latestASPRoot()` | `isKnownRoot(stateRoot)`, `keystore.isKnownRoot(keyRegistryRoot)`, exact `latestASPRoot()` | Checks `!spentNullifiers[nf]`, atomically writes `spentNullifiers[nf] = block.timestamp` |
| `ragequit(_proof)` | **Intentionally bypassed** (public exit to `ownerAddress`) | `commitmentExists`, `keystore.isKnownRoot(keystoreRoot)` | Checks `!spentNullifiers[nf]`, atomically writes `spentNullifiers[nf] = block.timestamp` |

**Operational Root-Freshness Constraint:** Because `transact` checks `associationSetRoot == aspRegistry.latestASPRoot()` (exact latest root, whereas `stateRoot` and `keystoreRoot` accept historical roots via `isKnownRoot`), aggregation latency under EIP-8288 / `leanPCS` can cause a valid payment to require reproving if the ASP updates mid-flight. Cloak models and enforces mid-preparation ASP root drift as a fail-closed rejection (`neg-08`).

---

## 6. State Compatibility vs. Observable Privacy Changes

State continuity does **not** prove anonymity-set continuity. This RFC explicitly separates the two claims:

1. **State Compatibility Claim (checkable by formal invariants & conformance tests):**
   - Which historical note commitments, Merkle roots, and canonical nullifiers remain valid across a verifier upgrade?
   - Are spent nullifiers from legacy `transact` and `ragequit` rejected after upgrade?
2. **Observable Privacy Partitioning Claim (empirical / adversarial analysis, NOT settled by accounting theorems):**
   - Even inside one `PoolVault` contract, chain observers, builders, ASPs, or merchants can partition users by proof/verifier version, transaction envelope shape (EIP-1559 vs. EIP-8141 frame tx), `NoteData` ciphertext byte length, submission route (relayer vs. EIP-8288 builder vs. public `ragequit`), proving-latency/fee patterns, and migration behavior.

---

## 7. Five Plausible Collaboration Outcomes

| Outcome | What Both Teams Accomplish | Primary Value | Main Unresolved Question |
| --- | --- | --- | --- |
| **A. Shared native conformance work** *(immediate target)* | Agreed baseline, Milestone 1 local-devnet recovery harness, shared layer-tagged 1×2 vectors, Rust interface reuse | Immediately useful independent of `leanPCS` timeline | Which SDK/circuit baseline and existing Rust components to share |
| **B. Existing notes, new proof backend** *(bounded experiment)* | Direct replacement proof of the PPv2 `1x2` relation preserving commitments and nullifiers | Preserves note/spent-state continuity without an anonymity reset | Whether non-native Poseidon proving cost and inherited assumptions are acceptable |
| **C. Shared deployment with versioned notes** | Controlled transition to new note/hash/encryption formats inside a shared product | Enables Track B conservative cryptography | Legacy retirement safety and observable version partitioning |
| **D. New jointly authorized deployment** | Clean next-generation Privacy Pools deployment under shared policy framework | Avoids forcing unsafe or slow compatibility emulations | Migration UX, historical-state and recovery assumptions |
| **E. Documented incompatibility result** | Reproducible full-relation evidence showing why preserving Poseidon under backend X is too slow/memory-heavy/unsafe | Prevents costly commitment to the wrong architecture | Which alternative preserves the most useful guarantees |

---

## 8. Staged External Review & Audit Plan

| Stage | Appropriate External Review Scope |
| --- | --- |
| **1. Pre-prototype (Now)** | Baseline alignment, RFC scope, privacy-boundary matrix (`PRIVACY-BOUNDARY.md`), and scoped Lean 4 model statements (`PROOFS-correspondence.md`). |
| **2. Working synthetic prototype** | Implemented binary-field integer-addition/carry gadget (both completeness and soundness over arbitrary/malformed witnesses), replacement constraint completeness, transcript binding, and orthogonal `VerificationEvidence` checks. |
| **3. Pre-upgrade selection** | Complete `PoolVault` entry-point inventory (including `ragequit` and legacy verifier removal), historical-state assumptions, ERC-7201 storage continuity, and rollback behavior. |
| **4. Pre-real-value deployment** | Full independent cryptographic, smart-contract, wallet-custody, recovery, and operational security audits (plus audited upstream hiding ZK-WHIR over `GF(2^128)`). |

---

## 9. Inherited Assumptions & Open Upstream Dependencies

- **Inherited historical state:** Upgrading a verifier does not retrospectively prove every historical commitment was legitimately created under an unbroken setup; conversely, adding a new verifier route does not protect shared vault custody if an unsafe legacy verifier route remains enabled.
- **Open upstream drafts (as of December 9, 2026):** `leanPCS` PR #15 PCS-v1 (`GF(2^128)` ZK-WHIR), verifier address, `MULFIELD` gas pricing, `EIP-8288` aggregation, `EIP-8512` (`eth/74` dependency-proof exchange), and `ERC-8499` (hash-based BIP-39 key derivation) remain drafts.
- **Preliminary component benchmarks (not full-relation proving):** [`benchmarks/macos-apple-silicon-ppv2-compat.json`](./benchmarks/macos-apple-silicon-ppv2-compat.json) currently records component baselines only (SDK witness/note-encryption without Groth16, synthetic `n=15` WHIR opening with `442 B` claim wire bytes, and upstream `leanSPHINCS` signing). Full Track A vs. Track B proving benchmarks require a real replacement constraint implementation first.
