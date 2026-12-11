# `cloak-lean-interop`

> **Experimental research & interoperability crate — unaudited, devnet/testchain only.**
> Designed to live inside Regents Cloak (`wallet/lean-interop/`) with **zero dependencies on proprietary Cloak or RAILGUN/Kohaku internals** so it can be mirrored cleanly as a standalone `MIT OR Apache-2.0` open-source crate (`regents-ai/cloak-lean-interop`).

## What This Crate Implements

1. **Separately Pinned Protocol Profiles (`spec_profile.rs`):**
   - `daisugi-devnet-0` (`ethpandaops/daisugi-devnets @ abc42c65`, chain ID `701563864`, `eth_sendProofWrapper`, schemes `0x10`/`0x11`, Nethermind `af50ed19` — single execution client explicitly documented).
   - `leanpcs-draft-pr15` (`leanEthereum/leanPCS PR #15 @ db77697f`, `leanVM @ 5e77be1c`, `EELS @ 95094cfe`, `HidingMode::NonZkPrototypeGf192`, `leanpcs_verifier`, canonical `get_deps_hash`).
   - `ethrex-eip8288-candidate` (`lambdaclass/ethrex @ efe722b2`, builder-first aggregation profile).
   - `eip8182-draft` (`ethereum/EIPs @ da5347cd`, merged 2026-12-10: canonical post-quantum `ShieldedPool` combining EIP-8141 frames, EIP-8250 3× single-use keyed nullifier nonces, EIP-8272 recent pool roots, and EIP-8288 `DEP_VERIFY`; explicitly pinned at `HidingMode::NonZkPrototypeGf192` until `leanPCS` v1 ZK-WHIR + ZK outer PIOP freeze).
2. **ERC-8499 Hash-Based Key Derivation from BIP-39 (`derivation.rs`):**
   - Byte-exact `HKDF-Extract(salt = "HBKD/v1", IKM = BIP39-Seed)` + `HKDF-Expand(R, purpose || be32(account) || be16(L) || len8(name) || name || tail, L)` with HMAC-SHA512.
   - Strict separation between stateless (`0x01`), stateful (`0x02` with 64-byte `context || instance` tail), and application secrets (`0x03`), plus atomic pre-sign reservation guards for stateful/few-time test schemes (Leafguard/JARDÍN).
3. **Protocol-Canonical Codecs & Clear-Signing Binding (`envelope.rs`, `clear_sign.rs`):**
   - Separates byte-exact `canonical_protocol_signing_hash` from richer `local_clear_signing_digest` (ZKNOX + Ambire review-to-sign mutation guard).
   - Enforces zero raw witness or unsalted `witness_hash` egress onto wire payloads.
4. **Honest Non-ZK Prototype vs. Future ZK-WHIR Separation (`prover.rs`):**
   - `PrototypeKeccakMerkleProver` executes real depth-32 Keccak-256 Merkle membership proving over synthetic test data and **fails closed** if given a real wallet note under `NonZkPrototypeGf192`.
5. **Orthogonal, Unforgeable `VerificationEvidence` & Aggregation Lifecycle (`traits.rs`, `aggregator.rs`, `verifier.rs`):**
   - `VerificationEvidence` and `HidingAttestation` have private fields and implement `Serialize` only (never `Deserialize`); untrusted JSON uses separate `VerificationEvidenceReport` / `HidingAttestationReport` DTOs.
   - Verification facts (`SyntheticFixture`, `StructurallyValid`, `SignatureVerified`, `PcsOpeningVerified`, `ApplicationRelationVerified`, `AggregateVerified`, `Included`, `Finalized`) are tracked as an orthogonal `VerifiedProperties` set with no scalar rank ordering (`Included`/`Finalized` or `PcsOpeningVerified` never imply `ApplicationRelationVerified` or `AggregateVerified`).
   - `LWHIR1` metadata-bound WHIR opening tests verify strictly at `EvidenceLevel::PcsOpeningVerified` (`ReturnedMetadataOpeningVerified`), reserving `AggregateVerified` for future real recursive aggregate-proof verifiers.
6. **Reproducible Upstream Benchmark CLI (`cloak-lean-bench`) & Byte-Exact Daisugi RLP (`daisugi_rlp.rs`):**
   - Exports both `ethereum/csp-benchmarks` (Ethproofs) and `leanEthereum/leanBench` JSON schemas with cold/warm runs, peak RSS, CPU ISA metadata, and explicit `hiding_mode`.
   - Implements Nethermind `af50ed19` (`daisugi-devnet-0`) EIP-8141 (`0x06`) FrameTx + EIP-8250 `nonce_keys` + EIP-8288 `MempoolWrapper` RLP encoding, verified live against `https://rpc.daisugi-devnet-0.ethpandaops.io`.
7. **Byte-Exact EIP-8250, EIP-8272 & Draft EIP-8182 Codecs (`eip8182.rs`, `tests/eip8182_conformance.rs`):**
   - Verified byte-for-byte against all 6 official `ethereum/EIPs/assets/eip-8250/transaction-hash-vectors.json` vectors (`rawTransaction`, `sigHash`, `proofDigests`, `witnessHash`, `txHash`, and `mixed.partial.signingPreimage`).
   - Verified byte-for-byte against the official `ethereum/EIPs/EIPS/eip-8272.md` Reference Vector (`source_id`, `entry_hash`, `storage_key`, 72-byte validation calldata, and `1..=8191` slot-window bounds).
   - Implements EIP-8182 §5.2 6-frame (`0..5+`) private spend builder, `envelopeHash`, fail-closed grammar & invariant validator (emitting `EvidenceLevel::StructurallyValid` only), and clear-signing / zero-witness-egress verification.

## Cross-Platform Benchmarks (`--release`, Rust `1.97.1`, 2026-12-06)

Raw `csp-benchmarks` + `leanBench` JSON outputs are committed under [`benchmarks/`](./benchmarks/).

### Real Upstream `leanPCS` WHIR `pcs_claim` (`db77697f`, `n = 15`, `NonZkPrototypeGf192`, synthetic only)

| Hardware / OS | `commit` | `open` | `verify` | `PCS_claim` Wire Bytes *(not full opening proof)* | Peak RSS |
| --- | --- | --- | --- | --- | --- |
| Apple Silicon 16c (`aarch64` `neon`) | `1.219 ms` | `3.334 ms` | `1.014 ms` | `442 B` | `9.93 MB` |
| macOS CI 3c (`aarch64` `neon`) | `6.047 ms` | `20.296 ms` | `3.113 ms` | `442 B` | `9.27 MB` |
| Windows CI 4c (`x86_64` `avx2`) | `31.778 ms` | `96.044 ms` | `2.560 ms` | `442 B` | n/a |
| Linux CI 4c (`x86_64`) | `31.772 ms` | `99.754 ms` | `2.231 ms` | `442 B` | `5.10 MB` |

### Real Upstream `leanVM` `lean_sphincs` (`5e77be1c`, 32 B PK, 7,740 B sig) + ERC-8499 `HBKD/v1`

| Hardware / OS | Restore | `key_gen` | Cold `sign` | Warm `sign` (med) | `verify` (med) |
| --- | --- | --- | --- | --- | --- |
| Apple Silicon 16c (`aarch64` `neon`) | `0.871 ms` | `54.966 ms` | `100.113 ms` | `93.960 ms` | `0.091 ms` |
| Linux CI 4c (`x86_64`) | `1.039 ms` | `103.314 ms` | `192.540 ms` | `198.193 ms` | `0.195 ms` |
| macOS CI 3c (`aarch64` `neon`) | `2.196 ms` | `117.211 ms` | `258.754 ms` | `246.014 ms` | `0.185 ms` |
| Windows CI 4c (`x86_64` `avx2`) | `1.288 ms` | `136.957 ms` | `253.617 ms` | `273.287 ms` | `0.231 ms` |

## Quick Start

```sh
cargo test --release --all-features
cargo run --release --features bench-harness --bin cloak-lean-bench -- --runs 5 --out bench.json
# Live Daisugi devnet-0 RLP & spec pin check:
cargo test --release --test daisugi_live -- --ignored --nocapture
```

## License

Dual-licensed under `MIT OR Apache-2.0`. Contains **no** GPL or BUSL code.
