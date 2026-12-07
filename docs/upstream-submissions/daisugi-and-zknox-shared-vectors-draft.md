# Upstream Collaboration Draft — Daisugi `devnet-0` / Project Eleven (`NiceTry`) & `ZKNOX` Shared Vectors

**Targets:**
- Project Eleven (`NiceTry`) & EthPandaOps (`ethpandaops/daisugi-devnets`)
- `ZKNOX` (`ZKNOX-HW-PRIVACY` clear-signing approval chain)
- `ethereum/kohaku` / `kohaku-rs` (ERC-8499 PQ key derivation & authorization vectors)

---

## Live `daisugi-devnet-0` Verification Snapshot (2026-12-06)

Executed via `cargo test -p cloak-lean-interop --release --test daisugi_live -- --ignored --nocapture` against `https://rpc.daisugi-devnet-0.ethpandaops.io`:

- **Verified head block:** `132,088` (`0x203f8`)
- **Chain ID:** `701563864` (`0x29d103d8`) — exact match to `daisugi-devnet-0-spec.md @ abc42c65`
- **EL genesis block 0 hash:** `0x3c3a46744395b7beae03e0f994ec80c46d1b8d7646aced7e7b0501dcded7765d` — exact match
- **EIP-8141 expiry predeploy (`0x81413f0cF12e9b6a49B1D0439E081c577D57FfFf`):** `0x60083614600a575f5ffd5b5f3560c01c4211601657005b5f5ffd` — exact match
- **EIP-8250 `NONCE_MANAGER` (`0x8250968C12e01A19d6F667b9B2F3b3A4d0e51cB7`):** `0x60006000fd` — exact match
- **Live byte-exact `eth_sendProofWrapper` RLP verification:**
  - `cloak-lean-interop`'s canonical RLP encoder (`daisugi_rlp.rs`, implementing Nethermind `af50ed19`'s `MempoolWrapperDecoder`, `FrameTxDecoder`, EIP-8250 `FrameTxNonceCalldata`, and EIP-8288 `DepVerifyFrameMode = 4` exact gas sum `3,000` per `0x10`) passes **every structural, gas, and nonce check** on live `daisugi-devnet-0` all the way into `Eip8288Verifier`!
  - **Live Mined EIP-8141 (`0x06`) + EIP-8250 Keyed-Nonce Frame Transaction (block `133,000`):** Broadcast and mined [`0x3e4c6e5bbe711006678ebb1242da959a7b4b15ab3647e4cd35d050923b0b7f27`](https://dora.daisugi-devnet-0.ethpandaops.io/tx/0x3e4c6e5bbe711006678ebb1242da959a7b4b15ab3647e4cd35d050923b0b7f27) (`type = 0x6`, `status = 0x1`, 2 frame receipts: `VERIFY` with EIP-8250 `key = 0x01` + `SENDER` sending `0.001 ETH` to derived ERC-8499 `leanSPHINCS` recipient `0xdb0f43e7a29ed22a26abf5a50c414b92f6d93a21`).
  - **Empirical protocol divergence caught on live devnet:** Live Nethermind `af50ed19` (`Eip8288Constants.cs`) currently enforces `LeanSphincsWitnessBytes = 32 + 6,176 B` (earlier `Nethermind.Crypto.Lean` ABI 23/24), whereas upstream `leanEthereum/leanVM HEAD @ 5e77be1c` (`lean_sphincs`) emits **7,740-byte** signatures (`32 + 7,740 = 7,772 B`), yielding `"a wrapper dependency proof failed verification"` at `Eip8288Verifier`. Aligning `daisugi-devnet-1` / NiceTry / Nethermind onto a single pinned `leanVM` commit is a high-value immediate win.

## Proposed Shared Vector Set

1. **ERC-8499 BIP-39 → `leanSPHINCS` Recovery Vectors:** Share deterministic `BIP39-Seed -> HKDF-Extract("HBKD/v1") -> HKDF-Expand(0x01 || account || L || key_type) -> lean_sphincs::key_gen` vectors so a recovery phrase imported into NiceTry, Kohaku, or Cloak derives the exact same 32-byte `leanSPHINCS` public key.
2. **Daisugi Proof Wrapper RLP, EIP-8250 Nonce, & `leanVM` ABI Alignment Vectors:** Align RLP wire encoding (`eth_sendProofWrapper`), EIP-8250 `nonce_keys` encoding, EIPs#12502 signature-length commitment, and `leanSPHINCS` witness length (`6,176 B` in Daisugi `af50ed19` vs `7,740 B` in `leanVM @ 5e77be1c`) across NiceTry, Nethermind, and `cloak-lean-interop`.
3. **ZKNOX Clear-Signing Approval Chain:** Publish fixtures binding `HumanReadableIntent -> CanonicalTxEncoding -> CanonicalProtocolSigningHash -> LocalClearSigningDigest -> AuthorizationSignature` so hardware/PQ signers never blind-sign opaque 32-byte digests.
