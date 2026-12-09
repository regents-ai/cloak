# RFC: Privacy Pools v2 (`1x2` Native ETH) Proof-Backend Compatibility Study

- **Status:** Draft research specification & reproducible compatibility study (no production deployment claim)
- **Date:** 2026-12-09
- **Pinned PPv2 Upstream Reference:** [`0xbow-io/privacy-pools-v2-monorepo@61fac03acd1fc306164ddc234f7fac4147d04493`](https://github.com/0xbow-io/privacy-pools-v2-monorepo/tree/61fac03acd1fc306164ddc234f7fac4147d04493)
- **Pinned SDK Reference:** `@0xbow/privacy-pools-v2-sdk@1.1.0` (`b0b9917d1484dc77ae31f2b51dc12407cd64696f`)
- **Pinned `leanPCS` / `leanVM` Reference:** `leanEthereum/leanPCS@db77697f` (PR #15 draft), `leanEthereum/leanVM@5e77be1c`
- **Cloak Surface:** macOS Regents Cloak (`wallet/engine`, `wallet/privacy-pools-worker`, `wallet/lean-interop`, `formal/lean`)

---

## 1. Purpose & Bounded Scope

Privacy Pools v2 explicitly identifies avoiding another anonymity-set reset as an architectural objective, emphasizing preservation of note commitments across upgrades (`docs/tech-design/overview.md @ 61fac03`). Rather than prematurely proposing a full production migration to `leanPCS`—whose upstream PR #15 remains open and whose implemented plain-WHIR prototype (`GF(2^192)`) does **not** yet satisfy the hiding assumption required for zero-knowledge—this study establishes a narrow, falsifiable engineering question:

> **Decision Question:** Can PPv2's existing `1x2` note, nullifier, provenance, and accounting semantics survive a proof-backend change without reviving spent notes or breaking value conservation, what does preserving them cost on CPU, and where should Cloak align with 0xbow's native Rust SDK and failure/recovery conformance suite?

### Frozen Study Scope

| Dimension | Pinned Study Definition |
| --- | --- |
| **Asset** | Native ETH (`tokenId = 0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE`) |
| **Topology** | `1x2`: 1 input note, 2 output notes (change + recipient), 1 provenance label |
| **Public Outflow (`u`)** | `amountOut` follows exact `PoolVault` / `Transact.circom` convention—**total** public outflow inclusive of any fee paid through that leg (never double-counted) |
| **Witnesses** | Strictly synthetic test fixtures (`WitnessClassification::SyntheticTestFixture`); real user notes are hard-blocked under non-ZK `leanPCS` prototypes |
| **Production Claim** | **None.** This study produces shared vectors, two machine-checked Lean 4 properties, reproducible CPU benchmarks, and an 8-step native-wallet failure/recovery trace |

---

## 2. Preserved Cryptographic & State Objects (Compatibility Track)

Under **Track A (Compatibility: preserve existing PPv2 notes and spent-state identity while replacing the proof backend)**, every object below remains bit-identical to `61fac03`:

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

## 3. Explicit Two-Track Cryptography Decision (Poseidon vs. Keccak-256)

A weakness in BN254 pairing-based Groth16 verification does not automatically break Poseidon hashes over the BN254 scalar field (`Fr`). However, the Ethereum Foundation's November 24, 2026 PQAI-1 recommendation explicitly favors **Keccak-256** for long-term hash-based post-quantum cryptography while noting that full-round Poseidon/Poseidon2 are not broken.

This study therefore separates two distinct tracks rather than conflating them:

1. **Track A — Compatibility Track (Preserve Poseidon over `Fr`):** Retain PPv2's exact note commitments, Merkle trees, and canonical nullifiers while replacing the Groth16 verifier with a candidate PQ-safe proof system.
   - *Key engineering hazard proven in Lean 4:* Moving to binary-field `leanPCS` (`GF(2^128)`) does **not** preserve integer addition (`1 ⊕ 1 = 0 ≠ 2` in `CloakPPv2.ValueConservation.binary_field_xor_breaks_integer_addition`) and incurs non-native `BN254_FR` emulation cost for every Poseidon permutation.
2. **Track B — Long-Term Cryptography Track (New Note Profile):** Evaluate a new note profile using a conservative hash (e.g., Keccak-256), post-quantum account authorization (`ERC-8499` + `leanSPHINCS`), and PQ note encryption (e.g., hybrid X25519 + ML-KEM-768).
   - Completing Track A answers whether existing state can be migrated; it does **not** claim to complete Track B.

> **Important Non-Remediation Warning:** Wrapping an existing Groth16 proof inside an outer STARK/WHIR proof (`Verify(Groth16Proof)`) does **not** remediate a broken BN254 pairing assumption—an outer proof can faithfully attest that a forged inner proof passed an unsafe verifier. Any replacement backend must prove the **underlying PPv2 application relation** directly.

---

## 4. `PoolVault` Entry-Point Inventory, Provenance & Root Freshness

Any upgrade strategy must preserve policy and spent-state invariants across **every** value-authorizing entry point in `PoolVault.sol @ 61fac03`:

| Entry Point | ASP Check? | Root Checks | Spent-Nullifier Enforcement |
| --- | --- | --- | --- |
| `deposit(_proof, _noteData)` | Post-deposit screening | None (inserts leaf) | Rejects duplicate `commitments[c] != 0` |
| `transact(_proof, _transactParams, _noteData)` | **Required:** `associationSetRoot == aspRegistry.latestASPRoot()` | `isKnownRoot(stateRoot)`, `keystore.isKnownRoot(keyRegistryRoot)`, exact `latestASPRoot()` | Checks `!spentNullifiers[nf]`, atomically writes `spentNullifiers[nf] = block.timestamp` |
| `ragequit(_proof)` | **Intentionally bypassed** (public exit to `ownerAddress`) | `commitmentExists`, `keystore.isKnownRoot(keystoreRoot)` | Checks `!spentNullifiers[nf]`, atomically writes `spentNullifiers[nf] = block.timestamp` |

**Operational Root-Freshness Constraint:** Because `transact` requires `associationSetRoot == aspRegistry.latestASPRoot()` (exact latest root, whereas `stateRoot` and `keystoreRoot` accept historical roots via `isKnownRoot`), any proof-aggregation latency window under EIP-8288 / `leanPCS` can cause an otherwise valid payment to expire and require reproving if the ASP updates mid-flight. Cloak's `PrivacyPoolsV2Lifecycle.tla` and `ppv2_compat_vectors.rs` treat mid-preparation ASP root drift as a mandatory fail-closed rejection (`neg-08`).

---

## 5. State Compatibility vs. Observable Privacy Changes

State continuity does **not** prove anonymity-set continuity. This RFC explicitly separates the two claims:

1. **State Compatibility Claim (checkable by formal invariants & conformance tests):**
   - Which historical note commitments, Merkle roots, and canonical nullifiers remain valid across a verifier upgrade?
   - Are spent nullifiers from legacy `transact` and `ragequit` provably rejected after upgrade?
2. **Observable Privacy Partitioning Claim (empirical / adversarial analysis, NOT settled by accounting theorems):**
   - Even inside the same `PoolVault` contract, chain observers, builders, ASPs, or merchants can partition users by:
     - proof/verifier version identifier,
     - transaction envelope shape (EIP-1559 vs. EIP-8141 frame tx),
     - `NoteData` ciphertext byte length (classical X25519 vs. hybrid PQ envelope),
     - submission route (0xbow relayer vs. EIP-8288 builder/aggregator vs. public `ragequit`),
     - proving-latency / timing and fee structure,
     - migration transactions themselves.

---

## 6. Five Plausible Collaboration Outcomes

| Outcome | What Both Teams Accomplish | Primary Value | Main Unresolved Question |
| --- | --- | --- | --- |
| **A. Shared native conformance work** *(immediate target)* | Shared 1×2 vectors, Rust SDK interface alignment, crash/lost-response recovery harness | Immediately valuable independent of `leanPCS` timeline | Which interfaces and Rust crate boundaries 0xbow wants shared |
| **B. Existing notes, new proof backend** *(bounded experiment)* | Direct replacement proof of the PPv2 `1x2` relation preserving commitments and nullifiers | Preserves note/spent-state continuity without an anonymity reset | Whether non-native Poseidon proving cost and inherited assumptions are acceptable |
| **C. Shared deployment with versioned notes** | Controlled transition to new note/hash/encryption formats inside a shared product | Enables Track B conservative cryptography | Legacy retirement safety and observable version partitioning |
| **D. New jointly authorized deployment** | Clean next-generation Privacy Pools deployment under shared policy framework | Avoids forcing unsafe or slow compatibility emulations | Migration UX, historical-state and recovery assumptions |
| **E. Documented incompatibility result** | Reproducible evidence proving why preserving Poseidon under candidate backend X is too slow/memory-heavy/unsafe | Prevents costly commitment to the wrong architecture | Which alternative preserves the most useful guarantees |

---

## 7. Staged External Review & Audit Plan

| Stage | Appropriate External Review Scope |
| --- | --- |
| **1. Pre-prototype (Now)** | Review this RFC, the privacy-boundary matrix (`PRIVACY-BOUNDARY.md`), and the two Lean 4 theorem statements (`PROOFS-correspondence.md`). |
| **2. Working synthetic prototype** | Review replacement constraint completeness, bit/limb carry encoding, transcript binding, and `VerificationEvidence` verification paths. |
| **3. Pre-upgrade selection** | Review complete `PoolVault` entry-point inventory (including `ragequit` and legacy verifier removal), historical-state assumptions, ERC-7201 storage continuity, and rollback behavior. |
| **4. Pre-real-value deployment** | Full independent cryptographic, smart-contract, wallet-custody, recovery, and operational security audits (plus audited upstream hiding ZK-WHIR over `GF(2^128)`). |

---

## 8. Inherited Assumptions & Open Questions

- **Inherited historical state:** Upgrading a verifier does not retrospectively prove every historical commitment was legitimately created under an unbroken setup; conversely, adding a new verifier route does not protect shared vault custody if an unsafe legacy verifier route remains enabled.
- **Open upstream dependencies:** `leanPCS` PR #15 PCS-v1 (`GF(2^128)` ZK-WHIR), verifier address, gas schedule (`MULFIELD`), and `EIP-8288` / `EIP-8512` finalization remain unresolved as of December 9, 2026.
- **Open alignment question for 0xbow:** Which interfaces of 0xbow's Q4 Rust SDK effort should our shared vector & recovery harness target first, and who should review the initial Lean 4 theorem statements and `1x2` compatibility corpus?
