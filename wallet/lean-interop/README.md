# `cloak-lean-interop`

> **Experimental research & interoperability crate — unaudited, devnet/testchain only.**
> Designed to live inside Regents Cloak (`wallet/lean-interop/`) with **zero dependencies on proprietary Cloak or RAILGUN/Kohaku internals** so it can be mirrored cleanly as a standalone `MIT OR Apache-2.0` open-source crate (`regents-sh/cloak-lean-interop`).

## What This Crate Implements

1. **Separately Pinned Protocol Profiles (`spec_profile.rs`):**
   - `daisugi-devnet-0` (`ethpandaops/daisugi-devnets @ abc42c65`, chain ID `701563864`, `eth_sendProofWrapper`, schemes `0x10`/`0x11`, Nethermind `af50ed19` — single execution client explicitly documented).
   - `leanpcs-draft-pr15` (`leanEthereum/leanPCS PR #15 @ db77697f`, `leanVM @ 5e77be1c`, `EELS @ 95094cfe`, `HidingMode::NonZkPrototypeGf192`, `leanpcs_verifier`, canonical `get_deps_hash`).
   - `ethrex-eip8288-candidate` (`lambdaclass/ethrex @ efe722b2`, builder-first aggregation profile).
2. **ERC-8499 Hash-Based Key Derivation from BIP-39 (`derivation.rs`):**
   - Byte-exact `HKDF-Extract(salt = "HBKD/v1", IKM = BIP39-Seed)` + `HKDF-Expand(R, purpose || be32(account) || be16(L) || len8(name) || name || tail, L)` with HMAC-SHA512.
   - Strict separation between stateless (`0x01`), stateful (`0x02` with 64-byte `context || instance` tail), and application secrets (`0x03`), plus atomic pre-sign reservation guards for stateful/few-time test schemes (Leafguard/JARDÍN).
3. **Protocol-Canonical Codecs & Clear-Signing Binding (`envelope.rs`, `clear_sign.rs`):**
   - Separates byte-exact `canonical_protocol_signing_hash` from richer `local_clear_signing_digest` (ZKNOX + Ambire review-to-sign mutation guard).
   - Enforces zero raw witness or unsalted `witness_hash` egress onto wire payloads.
4. **Honest Non-ZK Prototype vs. Future ZK-WHIR Separation (`prover.rs`):**
   - `PrototypeKeccakMerkleProver` executes real depth-32 Keccak-256 Merkle membership proving over synthetic test data and **fails closed** if given a real wallet note under `NonZkPrototypeGf192`.
5. **5-Stage EIP-8288 Aggregation Lifecycle & Untrusted Aggregator Client (`aggregator.rs`, `verifier.rs`):**
   - `LocalAuthAndProofVerified` → `SubmittedToAggregator` → `ReturnedAggregateVerified` → `IncludedInBlock` → `FinalizedUnderChainPolicy`.
6. **Reproducible Upstream Benchmark CLI (`cloak-lean-bench`):**
   - Exports both `ethereum/csp-benchmarks` (Ethproofs) and `leanEthereum/leanBench` JSON schemas with cold/warm runs, peak RSS, CPU ISA metadata, and explicit `hiding_mode`.

## License

Dual-licensed under `MIT OR Apache-2.0`. Contains **no** GPL or BUSL code.
