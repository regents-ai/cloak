# Upstream Submission Draft — `leanEthereum/leanPCS` PR #15 & `ethereum/execution-specs` Hostile Wallet Fixtures

**Targets:**
- `leanEthereum/leanPCS` PR #15 (`db77697f4c3308ff182c6b7ee11f7b525db2f937`)
- `ethereum/execution-specs` EIP-8288 branch (`95094cfed21c2397c2da6b5f51f64cfaf19e7d37`)
- `lambdaclass/pq-hegota-comparison` (M3a `leanPCS` wallet-to-builder lifecycle stage)

---

## Summary

We built an experimental, standalone `MIT OR Apache-2.0` wallet interoperability crate (`cloak-lean-interop`) implementing the PR #15 `LEANPCS_VERIFIER` prechecks (`keccak256(piop || piop_key) == verifier_key`), unified 31-zero-byte `get_deps_hash`, and real upstream `leanVM` `lean_sphincs` + `leanPCS` WHIR `pcs_claim` bindings, paired with a **21-vector hostile-input wallet fixture suite** and a bounded Everystate TLA+ lifecycle model (`ShieldedWalletLeanPcs.tla`).

## Hostile Wallet Fixture Matrix (All Verified Fail-Closed)

1. `mutated_chain_id` — single-bit chain ID drift rejected before signing/broadcast
2. `mutated_nonce_seq` — EIP-8250 nonce sequence tamper rejected
3. `mutated_eip8250_nonce_key` — EIP-8250 24-byte keyed nonce tamper rejected
4. `mutated_recipient` — recipient address tamper rejected
5. `mutated_value_wei` — amount tamper rejected
6. `mutated_calldata` — execution calldata bit-flip rejected
7. `mutated_max_fee_per_gas` — fee cap tamper rejected
8. `reordered_eip8141_frames` — swapped frame order rejected
9. `mutated_verifier_id_spec_drift` — `SpecFingerprint` verifier drift fails closed (`SpecMismatch`)
10. `truncated_pcs_commitment_malleability` — `< 32`-byte commitment rejected (`CommitmentMalleability`)
11. `perturbed_pcs_eval_point` — single-bit evaluation coordinate change invalidates statement hash
12. `perturbed_pcs_claimed_value` — single-bit claimed value change invalidates statement hash
13. `mismatched_vk_hash` — dependency triple `vk_hash` mismatch rejected
14. `duplicate_dependency_triple` — duplicate EIP-8288 dependency rejected
15. `statement_limit_overflow_gt_4` — `> MAX_PCS_STATEMENTS_PER_TX` (`4` in mode `0`) rejected
16. `unsalted_witness_hash_wire_egress` — raw witness or unsalted `Keccak256`/`Sha256(witness)` blocked on wire
17. `post_review_clear_signing_mutation` — post-review intent mutation forces renewed approval (ZKNOX/Ambire)
18. `daisugi_unknown_scheme_0x12` — Daisugi `devnet-0` rejects unknown scheme bytes outside `0x10`/`0x11`
19. `corrupt_aggregator_proof` — untrusted builder returning bad aggregate fails closed (`LocalVerifier`)
20. `stateful_stale_backup_rollback` — atomic pre-sign reservation blocks stale-backup reuse (Leafguard/JARDÍN)
21. `non_zk_prototype_real_wallet_note` — `NonZkPrototypeGf192` hard-blocks real user notes

## Reproduction

```sh
./scripts/export_cloak_lean_interop.sh /tmp/cloak-lean-interop --verify
```
