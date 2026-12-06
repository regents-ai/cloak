# Upstream Collaboration Draft — Daisugi `devnet-0` / Project Eleven (`NiceTry`) & `ZKNOX` Shared Vectors

**Targets:**
- Project Eleven (`NiceTry`) & EthPandaOps (`ethpandaops/daisugi-devnets`)
- `ZKNOX` (`ZKNOX-HW-PRIVACY` clear-signing approval chain)
- `ethereum/kohaku` / `kohaku-rs` (ERC-8499 PQ key derivation & authorization vectors)

---

## Live `daisugi-devnet-0` Verification Snapshot (2026-12-06)

Executed via `cargo test -p cloak-lean-interop --release --test daisugi_live -- --ignored --nocapture` against `https://rpc.daisugi-devnet-0.ethpandaops.io`:

- **Verified head block:** `131,935` (`0x2035f`)
- **Chain ID:** `701563864` (`0x29d103d8`) — exact match to `daisugi-devnet-0-spec.md @ abc42c65`
- **EL genesis block 0 hash:** `0x3c3a46744395b7beae03e0f994ec80c46d1b8d7646aced7e7b0501dcded7765d` — exact match
- **EIP-8141 expiry predeploy (`0x81413f0cF12e9b6a49B1D0439E081c577D57FfFf`):** `0x60083614600a575f5ffd5b5f3560c01c4211601657005b5f5ffd` — exact match
- **EIP-8250 `NONCE_MANAGER` (`0x8250968C12e01A19d6F667b9B2F3b3A4d0e51cB7`):** `0x60006000fd` — exact match
- **`eth_sendProofWrapper` probe:** confirmed live Nethermind RLP sequence validation (`Invalid proof wrapper RLP: Expected a sequence prefix to be in the range of <192, 255>`)

## Proposed Shared Vector Set

1. **ERC-8499 BIP-39 → `leanSPHINCS` Recovery Vectors:** Share deterministic `BIP39-Seed -> HKDF-Extract("HBKD/v1") -> HKDF-Expand(0x01 || account || L || key_type) -> lean_sphincs::key_gen` vectors so a recovery phrase imported into NiceTry, Kohaku, or Cloak derives the exact same 32-byte `leanSPHINCS` public key.
2. **Daisugi Proof Wrapper RLP & Canonical Signing Hash Vectors:** Align RLP wire encoding (`eth_sendProofWrapper`), EIPs#12502 signature-length commitment (`7,740 B`), and schemes `0x10`/`0x11` (`eip8288/leanstark-deps`) across NiceTry and `cloak-lean-interop`.
3. **ZKNOX Clear-Signing Approval Chain:** Publish fixtures binding `HumanReadableIntent -> CanonicalTxEncoding -> CanonicalProtocolSigningHash -> LocalClearSigningDigest -> AuthorizationSignature` so hardware/PQ signers never blind-sign opaque 32-byte digests.
