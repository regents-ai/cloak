# Upstream Submission Draft — `leanEthereum/leanPCS#10` & `leanEthereum/leanBench`

**Target issues/repos:**
- `leanEthereum/leanPCS#10` (Cross-hardware benchmarks)
- `leanEthereum/leanBench` (Hardware-grouped JSON benchmark dashboard)
- `ethereum/csp-benchmarks` (Ethproofs client-side proving schema)

---

## Hardware & Environment
- **Machine:** macOS (`aarch64`, Apple Silicon, 16 logical CPUs, `neon`)
- **Compiler:** Rust `1.97.1` (`--release`, edition `2024`, resolver `3`)
- **Upstream pins (verified 2026-12-06):**
  - `leanEthereum/leanPCS` PR #15: `db77697f4c3308ff182c6b7ee11f7b525db2f937`
  - `leanEthereum/leanVM`: `5e77be1c5fc2d4dbade2092993260b10bae593ae`
  - `ethpandaops/daisugi-devnets`: `abc42c6527e77abca7b601b770322fea0e7f16cb`
- **Reproducible harness:** `cloak-lean-interop` (`MIT OR Apache-2.0`, `cloak-lean-bench`)

## Measured Results (Apple Silicon 16-core `aarch64`, `--release`)

### 1. Real Upstream `leanPCS` WHIR `pcs_claim` (`db77697f`, `n = 15`, 32,768 `GF(2^64)` words)
> **Hiding mode:** `non_zk_prototype_gf192` (`is_zero_knowledge = false` — synthetic test data only; NOT comparable to future `GF(2^128)` ZK-WHIR v1).

| Metric | Measured Value |
| --- | --- |
| `pcs_claim::commit` (`keep_codeword = true`) | `1.219 ms` |
| `pcs_claim::open` | `3.334 ms` |
| `pcs_claim::verify` (`verifiedByUpstreamWhir = true`) | `1.014 ms` |
| Wire `PCS_claim` length (`82 + 24 * 15`) | `442 bytes` |
| Stream elements / Merkle batches | `75` / `2` |
| Peak RSS (`ru_maxrss`) | `9.93 MB` (`9,928,704 B`) |

### 2. Real Upstream `leanVM` `lean_sphincs` (`5e77be1c`) + ERC-8499 `HBKD/v1`
> **Scheme note:** Stateless wallet `leanSPHINCS` (32 B PK, 7,740 B sig, 515 Keccak permutations) — kept strictly separate from XMSS/`leanSig` validator benchmarks and NIST SLH-DSA baselines.

| Metric | Measured Value |
| --- | --- |
| BIP-39 → ERC-8499 `HKDF-Extract("HBKD/v1")` restore | `0.871 ms` |
| `lean_sphincs::key_gen` | `54.966 ms` |
| `lean_sphincs::sign` (cold) | `100.113 ms` |
| `lean_sphincs::sign` (warm median of 5 runs) | `93.960 ms` (`89.86–102.53 ms`) |
| `lean_sphincs::verify` (median of 5 runs) | `0.091 ms` |
| Signature / Public Key / Persistent Cache | `7,740 B` / `32 B` / `0 B` |
| Peak RSS (`ru_maxrss`) | `10.39 MB` (`10,387,456 B`) |

## Reproduction

```sh
cargo run --manifest-path wallet/lean-interop/Cargo.toml \
  --release --features bench-harness --bin cloak-lean-bench -- \
  --runs 5 --out apple-silicon-bench.json
```

Next planned captures on the same pinned commits: Windows x86_64 AVX2 and Linux x86_64 CI runners.
