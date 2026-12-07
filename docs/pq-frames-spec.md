# Experimental Post-Quantum Account Signing — `LeanSPHINCS` & Versioned `Frames` (EIP-8141) Specification

> **Status:** Stage A–D Complete — Frozen Compatibility Record, Real `LeanSPHINCS` Signer, Brokered `FramesAccountAdapter`, Formal TLA+ Model & Dev-Gated Swift Surface (Verified 2026-12-06)  
> **Release Gate:** Strictly **dev-gated** (`-DCLOAK_SHIELDED_WALLET_DEV`, `0` symbols & `0` artifacts in Production `Cloak.app`, verified by `scripts/verify_prod_exclusion.py`).  
> **Honest Security Label:** **Experimental post-quantum account signing** — upgrades Layer 1 (account authorization & transaction encoding) using disposable software-held devnet keys sealed at rest in `0o600` `CSW2` AEAD+AAD. It does **not** make Privacy Pools v2 Groth16 proofs, X25519 note encryption, cloud receipts, or underlying L1/L2 consensus post-quantum, and existing USB Ledger/Trezor hardware support does **not** cover `LeanSPHINCS`.

---

## 1. Three-Layer Separation (Hard Architectural Boundaries)

1. **Layer 1 — Account Authorization & Transaction Encoding (`wallet/engine/src/pq_frames.rs`):**
   - `AccountSigner` trait with algorithm-tagged, variable-length signatures (`TaggedSignature`) and explicit `PROTOCOL_VERSION` checking.
   - Separate routing address (`Address`) vs. full 32-byte authorized PQ public key (`PqPublicKey32 = PK.seed || PK.root`).
   - Versioned `FramesProfile` (`DaisugiDemo` vs. `Eip8141ProofFrame` vs. `StandardEip1559`) — never inferred from `chainId` alone; native Frames disabled fail-closed on Ethereum Mainnet (`1`), Base (`8453`), and ordinary Sepolia (`11155111`).
   - `AccountCapabilityRegistry` + native `0o600` `CSW2` `PqTxJournal` (nonce reservation, approved `intent_sha256` immutability, per-frame receipt reconciliation).
2. **Layer 2 — Asset Privacy (Strictly Untouched in Stages A–D):**
   - Privacy Pools v2 (`wallet/engine/src/privacy_pools*.rs`, requiring 65-byte ECDSA EIP-712 derivation) and RAILGUN (`kohaku-rs`) remain completely separate.
   - EIP-8141 protocol verifiers are claim-only addresses (direct `CALL`/`STATICCALL` halts exceptionally per EIP-8141 §Proof Frames), not general EVM precompiles for ERC-1271. A dedicated PQ-account-to-pool adapter is evaluated separately in Stage E.
3. **Layer 3 — Network Privacy (Single Shared Broker):**
   - 100% of RPC traffic routes through Cloak's existing Rust `PrivacyPoolsBroker` / `crate::http::build_client` (TLS session resumption disabled, `pool_max_idle_per_host(0)`, `redirect::Policy::none()`, mandatory `HTTPS_PROXY` + Tor `IsolateSOCKSAuth`). Zero second networking stack.

---

## 2. Frozen Upstream Pins (Directly Verified 2026-12-06)

### 2.1 `leanEthereum/leanVM` (`lean_sphincs`)

- **Repository:** `https://github.com/leanEthereum/leanVM`
- **Pinned HEAD Commit:** `56f4864cba0a9505c0faa607707daf831db704d0`
- **Workspace Version:** `0.1.0` (`edition = "2024"`, `publish = false`)
- **Pinned `PROTOCOL_VERSION`:** **`5`** (`crates/aggregation/src/lib.rs:67`: `pub const PROTOCOL_VERSION: u32 = 5;`)
- **Selected Scheme:** Stateless **`lean_sphincs`** (`crates/lean_sphincs`, depends strictly on workspace `keccak256` — zero zkVM/Plonky3/WHIR required for individual account signing or verification; `no_std` verifier, `std` `key_gen` & `sign`).
  - **Explicit Exclusions:** Stateful `lean_xmss` is **excluded** (one-time leaf-index state-reuse footgun). Block-level signature aggregation (`crates/aggregation`) is **excluded** from v1 wallet signing.
- **Exact `lean_sphincs` Parameter Profile (`KeccakN16W2V64T128H8810F24A10`):**

| Parameter | Exact Value (`crates/lean_sphincs/src/lib.rs`) | Notes |
| --- | --- | --- |
| Hash primitive | Keccak-256 truncated to `N = 16` bytes | Replaces FIPS 205 SHAKE256 |
| Seed domain tag | `b"leanSPHINCS"` (`SEED_TAG`) | `PK.seed = Trunc_16(H(tag \|\| SK.seed \|\| 0))`, `SK.prf = H(tag \|\| SK.seed \|\| 1)` |
| `SECRET_KEY_LEN` | `32` bytes (`SK.seed`) | Sealed at rest in `0o600` `CSW2` AEAD+AAD |
| `PUB_KEY_SIZE` | `32` bytes (`PK.seed \|\| PK.root`) | Stored separately from EVM 20-byte `Address` |
| `MESSAGE_LEN` | `32` bytes | Canonical transaction signing digest |
| `SIG_SIZE` | **`7,740` bytes** | `515` Keccak permutations to verify |
| WOTS+C | `W = 2`, `CHAIN_LEN = 4`, `V = 64`, `TARGET_SUM = 128`, `COUNTER_LEN = 4` | Signer grinds counter for target sum `128` |
| Hypertree | `LAYERS = 3`, `LAYER_HEIGHTS = [8, 8, 10]` (`H = 26`) | Bottom-first layer signatures + paths |
| FORS | `FORS_TREES = 24`, `FORS_HEIGHT = 10` | `MD_BYTES = 30` |
| `LOG_LIFETIME` | `30` (2^30 messages) | 127-bit SUF security in ROM |

> **Readiness Warning:** Upstream `leanEthereum/leanVM` explicitly states it is **not production ready** (formal spec correspondence incomplete). Cloak pins commit + `PROTOCOL_VERSION = 5` + parameter profile and fails closed (`pq signer protocol_mismatch`) on any mismatch.

---

### 2.2 Versioned `Frames` Profiles (Strictly Separated)

Never infer a `Frames` wire format from `chainId` alone. Every signing, encoding, and submission call requires an explicit `FramesProfile` validated against `(chainId, profile)`.

#### Profile A — `FramesProfile::DaisugiDemo` (Live Devnet Metadata Verified 2026-12-06 via `https://daisugi.fyi/site-config.js`)

| Field | Verified Value |
| --- | --- |
| `chainId` | **`701563864`** |
| `networkName` | `Daisugi Devnet` |
| `nativeAccountScheme` | `lean-sphincs` |
| `eip8288Format` | `eip8288-lean` |
| `entryPoint` | `0x00000000000000000000000000000000000e4337` |
| `nativeVerifier` | `0x6965C62Ad830067492f1b5528AAeF376a4AC4f76` |
| `nativeFactory` | `0x605C0B9e96313679805deF28e5CBDf11Bc6d7579` |
| `nativeImplementation` | `0x80983a0815Bd01709E14515bD02C58DB48Af184D` |
| Explorer / Faucet | `https://dora.daisugi-devnet-0.ethpandaops.io` / `https://faucet.daisugi-devnet-0.ethpandaops.io` |

#### Profile B — `FramesProfile::Eip8141ProofFrame` (Verified 2026-12-06 via `ethereum/EIPs` @ `7188434ff8a816c192663fb8b150ae344ad52fa3`, PR `#12714`, merged `2026-12-05T14:18:42Z`)

- **Transaction Type:** `FRAME_TX_TYPE = 0x06` (EIP-2718).
- **RLP Payload:** `[chain_id, nonce, sender, frames, fees, blob_versioned_hashes]`
  - `frames = [[mode, flags, target, limits, value, data], ...]`
  - `limits = [execution, state]` (EIP-8037 2D gas; no reservoir split inside frame transactions)
  - `fees = [max_fee, max_priority_fee_per_gas]`
- **Frame Modes:** `0 = DEFAULT` (as `ENTRY_POINT`), `1 = VERIFY`, `2 = SENDER`, `3 = PROOF` (all `PROOF` frames MUST be leading; `value == 0`; `limits.state == 0`; `data = key_32 || msg_32 || proof`, `key_32 != 0`, `msg_32 == 0` resolves to `compute_sig_hash(tx)`).
- **Frame Flags:**
  - Bits `0..1`: Approval scope (`DEFAULT`, `VERIFY`, `SENDER`)
  - Bit `2` (`0x4`): `ATOMIC_BATCH_FLAG` (`DEFAULT`, `SENDER` only; batches never contain `VERIFY` frames)
  - Bit `3` (`0x8`): `PROOF_COMMIT_FLAG` (`PROOF` only; requires explicit non-zero `msg_32` and commits to `keccak256(proof)` in `sig_hash`)
  - Bits `4..`: Reserved (invalid)
- **Canonical `compute_sig_hash(tx)`:** Elides every `PROOF` frame's `data` into `[claim_64, len(proof)]` (or `[claim_64, len(proof), keccak256(proof)]` when `PROOF_COMMIT_FLAG` is set) and hashes `keccak256(0x06 || rlp(elided))`.
- **Canonical `compute_tx_hash(tx)`:** `witness_hash = keccak256(concat(keccak256(proof_i) for PROOF frames))`; `tx_hash = keccak256(0x06 || rlp([compute_sig_hash(tx), witness_hash]))`.
- **Per-Frame Receipts:** `ReceiptPayload` carries **no** transaction-level status; each frame reports `0x0` (revert), `0x1` (success), or `0x2` (skipped due to failed atomic batch). Cloak MUST derive overall status from all frame receipts and explicitly surface partial reverts.

#### Profile C — Existing Mainnet/Testnet Lockout

Native `Frames` (`DaisugiDemo` and `Eip8141ProofFrame`) are **disabled fail-closed** (`frames profile_not_activated`) on:
- Ethereum Mainnet (`chainId = 1`)
- Base Mainnet (`chainId = 8453`)
- Ethereum Sepolia (`chainId = 11155111`)

---

## 3. Verified Gap List Awaiting `FramesSphincsDemo` Author Confirmation

Verified against `https://github.com/Nethereum/Nethereum` HEAD (`cde9ee8d69a08f700398abfd5a8c5d1a7bbdfd3f`) on 2026-12-06: `src/demos` contains 9 projects (`Nethereum.AccountAbstraction.*`, `Nethereum.Wallet.*`, `Nethereum.X402.*`, `Nethereum.ZkProofs.*`) and does **not** yet include the `FramesSphincsDemo` C# source projects.

Before switching Cloak's `LeanSphincs` signer from Stage B interface/keystore verification to live Daisugi devnet broadcast (Stage C live interop), confirm with the `FramesSphincsDemo` author:
1. Exact Nethereum source branch/commit SHA and build manifest matching deployed `FramesSphincsDemo`.
2. Exact Daisugi (`701563864`) genesis hash, RPC URL/methods, and any RLP / `sig_hash` / `eip8288-lean` wire divergence from post-Dec-5 `EIP-8141` (`EIPs#12714`).
3. Exact `nativeFactory` (`0x605C0B9e…`) `CREATE2` salt/initCode derivation from the 32-byte `LeanSPHINCS` public key, `nativeImplementation` (`0x80983a08…`) ABI, and `nativeVerifier` (`0x6965C62A…`) claim format.
4. Cross-implementation JSON test vectors (`sk_seed`, `pk_32`, `msg_32`, `sig_7740`, `sig_hash`, encoded `0x06` tx bytes, expected valid/invalid outcomes) confirming exact `lean_sphincs` commit & `PROTOCOL_VERSION` parity.
5. Current message-signing / ERC-1271 posture and target Frames revision post-Daisugi.

---

## 4. Stage B/C Rust Interface Contracts (`wallet/engine/src/pq_frames.rs`)

- **`AccountSigner`:** Algorithm-aware signer returning variable-length `TaggedSignature { scheme, public_key_bytes, signature_bytes }` and enforcing exact `SignatureScheme` / `PROTOCOL_VERSION` match (`pq signer protocol_mismatch`).
- **`LeanSphincsKeystore`:** Generates 32-byte `SK.seed` from `SysRng`, seals at rest in `0o600` `CSW2` AEAD+AAD derived via keyed HMAC-SHA256 from high-entropy 32-byte host secret key material (matching `wallet/engine/src/privacy_pools_lifecycle.rs`), and rejects wrong `PROTOCOL_VERSION` or tampered `CSW2` files (`Code::StateUnreadable`).
- **`AccountCapabilityRegistry`:** Returns verified per-`(chain_id, SignatureScheme)` capability matrix (`native_frames`, `message_signing`, `erc1271_validation`, `first_use_deployment`, `atomic_batching`, `sponsorship`, `pool_compatibility`) and enforces `validate_frames_activation(chain_id, profile)`.
- **`Eip8141FrameTx`:** Pure, network-free EIP-8141 (`EIPs#12714`) static validator, RLP serializer, proof-eliding `compute_sig_hash`, `compute_tx_hash`, and per-frame receipt interpreter (`FramesExecutionOutcome`).
- **`PqTxJournal`:** Native `0o600` `CSW2` AEAD+AAD durable tx journal reserving `(account, nonce)` before submission, pinning `approved_intent_sha256` (refusing silent intent mutation on rebuild), recording attempts/tx hashes, and reconciling per-frame outcomes across crashes or restarts.

---

## 5. Stage C & D Implementation, Measured Apple Silicon Benchmarks & Verification

### 5.1 Standalone Keccak-256 `LeanSPHINCS` Signer (`wallet/engine/src/lean_sphincs.rs`)

- Exact bit-for-bit port of `leanEthereum/leanVM` @ `56f4864cba0a9505c0faa607707daf831db704d0` (`PROTOCOL_VERSION = 5`, `SIG_SIZE = 7740`, `PUB_KEY_SIZE = 32`, `VERIFY_PERMUTATIONS = 515`) using `alloy::primitives::Keccak256` already locked in `wallet/Cargo.lock` (**zero** new Cargo dependencies).
- Wired into `LeanSphincsAccountSigner` (`wallet/engine/src/pq_frames.rs`) with zeroized `SK.seed`, deterministic `CREATE2` routing address (`keccak256(0xff || factory || keccak256(pk_32) || init_code_hash)[12..32]`), and in-process self-verification before broadcast.
- **Measured Apple Silicon (`aarch64`) Release Benchmarks** (`cargo test --release --locked --test pq_signer_vectors -- --nocapture`):
  - **Key generation (`key_gen`):** `38.67 ms` avg
  - **Deterministic signing (`sign`, `7,740` bytes):** `78.04 ms` avg
  - **Verification (`verify`, `515` Keccak permutations):** `81.5 µs` avg (`0.0815 ms`)
  - **Peak process RSS (`getrusage` `ru_maxrss`):** `6.88 MiB`

### 5.2 Brokered `FramesAccountAdapter` (`wallet/engine/src/frames_account.rs`)

- 100% of JSON-RPC calls (`eth_getCode`, `eth_getTransactionCount`, `eth_gasPrice`, `eth_sendRawTransaction`, `eth_getTransactionReceipt`) route strictly through Cloak's shared Rust `PrivacyPoolsBroker` (`BrokerRole::PpRpc`) with mandatory `HTTPS_PROXY`, `CLOAK_WALLET_NO_PROXY` blocking, TLS session resumption disabled, zero redirects, and per-operation `IsolateSOCKSAuth`.
- Proven by `wallet/engine/tests/pq_frames_adapter.rs`:
  - Single transfer + automatic first-use `CREATE2` deployment frame insertion (`eth_getCode == "0x"`) and post-deployment omission.
  - Atomic 2-call contract batch (`EIP8141_ATOMIC_BATCH_FLAG` + `AllSucceeded`) and partial frame-revert reporting (`PartialRevert`, never falsely reported as `ConfirmedAllSucceeded`).
  - Fail-closed blocking on Mainnet (`1`), Base (`8453`), and Sepolia (`11155111`); altered intent rejection; missing owner-auth rejection; fee-ceiling rejection; duplicate active nonce rejection.
  - Interrupted submission recovered cleanly across cold restart via encrypted `0o600` `CSW2` `PqTxJournal`.
  - Broken Tor tunnel test with **0 clearnet canary hits**.

### 5.3 Formal Verification & Dev-Only macOS Surface

- **Formal TLA+ Model (`formal/models/PqFramesAccountLifecycle.tla`):** Registered as state machine #18 in `formal/check.py` (83 configs across 18 state machines + 6 OpenShell Z3 policies), proving `NoSigningWithMismatchedProfileOrVersion`, `FullIntentApprovalCoversAllFrames`, `NoFalseSuccessOnPartialFrameRevert`, `NoDoubleSubmitOrSilentIntentMutation`, `NoClearnetBrokerBypass`, and liveness `PendingFramesOpEventuallyReconciles`.
- **Dev-Only IPC & Swift Surface:** `pqFramesCapabilities` & `pqFramesPlanPreview` in `wallet/engine/src/{protocol,session}.rs` and `#if CLOAK_SHIELDED_WALLET_DEV || DEBUG` complete-intent review & policy surface in `app/Sources/CloakChat/ShieldedWalletPqFrames.swift` (`0` Production `Cloak.app` symbols verified by `scripts/verify_prod_exclusion.py`).

### 5.4 Live Daisugi `devnet-0` (`701563864`) On-Chain Interop & Cross-Crate Unification

Directly verified live over `PrivacyPoolsBroker` (`HTTPS_PROXY`) against `https://rpc.daisugi-devnet-0.ethpandaops.io` (`Nethermind/v2.3.0-preview+af50ed19-f`, genesis `0x3c3a46744395b7beae03e0f994ec80c46d1b8d7646aced7e7b0501dcded7765d`):
- **Distinct Contract Roles:**
  - `EIP8141_EXPIRY_VERIFIER` (`0x81413f0cF12e9b6a49B1D0439E081c577D57FfFf`): EIP-8141 expiry predeploy (`24` bytes).
  - `EIP8250_NONCE_MANAGER` (`0x8250968C12e01A19d6F667b9B2F3b3A4d0e51cB7`): EIP-8250 keyed-nonce predeploy.
  - `DAISUGI_NATIVE_VERIFIER` (`0x6965C62Ad830067492f1b5528AAeF376a4AC4f76`, `14,000` bytes): EVM `LeanSPHINCS` verifier (`0xde12c640(bytes32 pubkey, bytes32 sigHash, bytes signature) -> bool`).
  - `DAISUGI_NATIVE_FACTORY` (`0x605C0B9e96313679805deF28e5CBDf11Bc6d7579`, `964` bytes): `predict` (`0xd3a39686`), `deploy` (`0x183815c8`), `runtimeCode` (`0x829133ee`) deploying 77-byte EIP-1167 clone + appended 32-byte PQ pubkey (`0x3d604d80600a3d3981f3 || 0x363d3d373d3d3d363d73 || nativeImplementation || 0x5af43d82803e903d91602b57fd5bf3 || pubkey`).
- **Proven Live EVM Verification (`wallet/engine/tests/pq_daisugi_live_interop.rs`):**
  - Local `compute_daisugi_create2_address` and `daisugi_clone_runtime_code` match live `nativeFactory` byte-for-byte.
  - Real `7,740`-byte signature produced by Cloak's Rust `lean_sphincs::sign` returns **`true` (`0x...01`)** from live Daisugi `nativeVerifier.0xde12c640`, while 1-bit signature tamper and 1-bit message tamper both return **`false` (`0x...00`)**.
- **Cross-Crate & Wire Unification (`wallet/engine/tests/pq_lean_unification.rs`):**
  - `cloak_wallet::lean_sphincs` (`leanVM @ 56f4864c`) and upstream `cloak_lean_interop::auth_pq::LeanSphincsProvider` (`leanVM @ 5e77be1c`, zero diff in `crates/lean_sphincs`) produce bit-for-bit identical 32-byte public keys and 7,740-byte signatures.
  - `FramesAccountAdapter::submit_daisugi_proof_wrapper` delegates Daisugi EIP-8141/8250/8288 `MempoolWrapper` encoding to `cloak_lean_interop::daisugi_rlp` while routing 100% of RPC traffic through Tor `PrivacyPoolsBroker`.
