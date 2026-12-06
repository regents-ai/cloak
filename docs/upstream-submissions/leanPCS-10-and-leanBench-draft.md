# Upstream Submission Draft — `leanEthereum/leanPCS#10` & `leanEthereum/leanBench`

**Target issues/repos:**
- `leanEthereum/leanPCS#10` (Cross-hardware benchmarks)
- `leanEthereum/leanBench` (Hardware-grouped JSON benchmark dashboard)
- `ethereum/csp-benchmarks` (Ethproofs client-side proving schema)

---

## Hardware & Environment
- **Measured runners (all pinned to Rust `1.97.1`, `--release`, edition `2024`, resolver `3`):**
  - **Apple Silicon 16-core (`aarch64`, `neon`, local macOS)**
  - **macOS CI 3-core (`aarch64`, `neon`, `macos-latest`)**
  - **Windows x86_64 CI 4-core (`x86_64`, `avx2`, `windows-latest`, `RUSTFLAGS="-C target-feature=+avx2"`)**
  - **Linux x86_64 CI 4-core (`x86_64`, baseline, `ubuntu-latest`)**
- **Upstream pins (verified 2026-12-06):**
  - `leanEthereum/leanPCS` PR #15: `db77697f4c3308ff182c6b7ee11f7b525db2f937`
  - `leanEthereum/leanVM`: `5e77be1c5fc2d4dbade2092993260b10bae593ae`
  - `ethpandaops/daisugi-devnets`: `abc42c6527e77abca7b601b770322fea0e7f16cb`
- **Reproducible harness & raw JSON artifacts:** [`regents-ai/cloak-lean-interop`](https://github.com/regents-ai/cloak-lean-interop) (`MIT OR Apache-2.0`, `benchmarks/*.json`, GitHub Actions run [`47717258685`](https://github.com/regents-ai/cloak/actions/runs/47717258685))

## Cross-Platform Measured Results (`--release`, 2026-12-06)

### 1. Real Upstream `leanPCS` WHIR `pcs_claim` (`db77697f`, `n = 15`, 32,768 `GF(2^64)` words)
> **Hiding mode:** `non_zk_prototype_gf192` (`is_zero_knowledge = false` — synthetic test data only; NOT comparable to future `GF(2^128)` ZK-WHIR v1).
> **Cross-OS determinism:** All 4 runners produced the exact same wire `PCS_claim` (`442 bytes`, `75` stream elements, `2` Merkle batches, `verifiedByUpstreamWhir = true`, `claimHashHex = 0x6dd4151410c85991fce1d02db73e7fa977af389fa16792744d17ffd2b44cceb8`).

| Hardware / OS | ISA / Cores | `commit` | `open` | `verify` | Peak RSS |
| --- | --- | --- | --- | --- | --- |
| Apple Silicon (local macOS) | `aarch64` `neon` (16c) | `1.219 ms` | `3.334 ms` | `1.014 ms` | `9.93 MB` |
| macOS CI (`macos-latest`) | `aarch64` `neon` (3c) | `6.047 ms` | `20.296 ms` | `3.113 ms` | `9.27 MB` |
| Windows CI (`windows-latest`) | `x86_64` `avx2` (4c) | `31.778 ms` | `96.044 ms` | `2.560 ms` | n/a (Win `getrusage`) |
| Linux CI (`ubuntu-latest`) | `x86_64` baseline (4c) | `31.772 ms` | `99.754 ms` | `2.231 ms` | `5.10 MB` |

### 2. Real Upstream `leanVM` `lean_sphincs` (`5e77be1c`) + ERC-8499 `HBKD/v1`
> **Scheme note:** Stateless wallet `leanSPHINCS` (`32 B` PK, `7,740 B` sig, `0 B` persistent cache) — kept strictly separate from XMSS/`leanSig` validator benchmarks and NIST SLH-DSA baselines.

| Hardware / OS | ISA / Cores | ERC-8499 Restore | `key_gen` | `sign` (cold) | `sign` (warm median) | `verify` (median) | Peak RSS |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Apple Silicon (local macOS) | `aarch64` `neon` (16c) | `0.871 ms` | `54.966 ms` | `100.113 ms` | `93.960 ms` | `0.091 ms` | `10.39 MB` |
| Linux CI (`ubuntu-latest`) | `x86_64` baseline (4c) | `1.039 ms` | `103.314 ms` | `192.540 ms` | `198.193 ms` | `0.195 ms` | `5.10 MB` |
| macOS CI (`macos-latest`) | `aarch64` `neon` (3c) | `2.196 ms` | `117.211 ms` | `258.754 ms` | `246.014 ms` | `0.185 ms` | `9.67 MB` |
| Windows CI (`windows-latest`) | `x86_64` `avx2` (4c) | `1.288 ms` | `136.957 ms` | `253.617 ms` | `273.287 ms` | `0.231 ms` | n/a |

## Reproduction

```sh
git clone https://github.com/regents-ai/cloak-lean-interop
cd cloak-lean-interop
cargo run --release --features bench-harness --bin cloak-lean-bench -- \
  --runs 5 --out bench-results.json
```
